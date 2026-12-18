//! Host-side collection and decoding of `defmt` logs.
//!
//! The firmware sends `defmt` frames either over RTT or over a USB CDC-ACM
//! serial port. This module implements the serial-port variant: it reads
//! encoded frames from the device and decodes them using the `.defmt` table
//! embedded in the firmware ELF.
//!
//! The same machinery backs the standalone `client` binary and the daemon's
//! background log collector.

use std::{
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    thread::JoinHandle,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use defmt_decoder::{DecodeError, Frame, Locations, StreamDecoder, Table};
use serialport::SerialPortType;

use crate::grpc::contracts::{LogEntry, LogSeverity};

const DEVICE_VID: u16 = 0xc0de;
const DEVICE_PID: u16 = 0xcafe;

/// Baud rate used for the device's USB CDC-ACM log interface.
pub const DEFAULT_BAUD: u32 = 115_200;

/// Default location of the firmware ELF whose `.defmt` table decodes logs.
pub const DEFAULT_FIRMWARE_ELF: &str = "device/target/thumbv7em-none-eabihf/debug/spatial";

/// Environment variable overriding the firmware ELF path used by the daemon.
pub const FIRMWARE_ELF_ENV: &str = "SPATIAL_FIRMWARE_ELF";

/// Environment variable overriding the serial port used by the daemon.
pub const LOG_PORT_ENV: &str = "SPATIAL_LOG_PORT";

/// Environment variable overriding the serial baud rate used by the daemon.
pub const LOG_BAUD_ENV: &str = "SPATIAL_LOG_BAUD";

/// Origin attached to log entries decoded from the device.
pub const DEVICE_LOG_ORIGIN: &str = "device";

const RETRY_DELAY: Duration = Duration::from_millis(500);

/// Configuration for the daemon's device log collector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogConfig {
    pub elf_path: PathBuf,
    pub port: Option<String>,
    pub baud: u32,
}

impl LogConfig {
    /// Read the log configuration from the environment.
    ///
    /// The firmware ELF defaults to the debug firmware build path used by the
    /// `Makefile`; the serial port is auto-detected by USB VID/PID and the
    /// baud rate defaults to [`DEFAULT_BAUD`].
    pub fn from_env() -> Result<Self> {
        let elf_path = env::var_os(FIRMWARE_ELF_ENV)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_FIRMWARE_ELF));

        let port = env::var(LOG_PORT_ENV)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());

        let baud = match env::var(LOG_BAUD_ENV) {
            Ok(value) if !value.trim().is_empty() => value
                .trim()
                .parse()
                .with_context(|| format!("invalid {LOG_BAUD_ENV} value `{value}`"))?,
            _ => DEFAULT_BAUD,
        };

        Ok(Self {
            elf_path,
            port,
            baud,
        })
    }
}

/// Decoder for `defmt` frames using the `.defmt` table from a firmware ELF.
pub struct DefmtDecoder {
    table: Table,
    locations: Option<Locations>,
}

impl DefmtDecoder {
    pub fn from_elf(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let elf = fs::read(path)
            .with_context(|| format!("failed to read firmware ELF file `{}`", path.display()))?;
        let table = Table::parse(&elf)?
            .ok_or_else(|| anyhow!("no `.defmt` data found in `{}`", path.display()))?;
        let locations = table.get_locations(&elf).ok();

        Ok(Self { table, locations })
    }

    fn new_stream(&self) -> Box<dyn StreamDecoder + Send + Sync + '_> {
        self.table.new_stream_decoder()
    }

    fn decode_available(
        &self,
        stream: &mut dyn StreamDecoder,
        mut on_frame: impl FnMut(&Frame<'_>),
    ) -> std::result::Result<(), DecodeError> {
        loop {
            match stream.decode() {
                Ok(frame) => on_frame(&frame),
                Err(DecodeError::UnexpectedEof) => return Ok(()),
                Err(DecodeError::Malformed) => {
                    if self.table.encoding().can_recover() {
                        continue;
                    }
                    return Err(DecodeError::Malformed);
                }
            }
        }
    }

    /// Convert a decoded frame into a gRPC log entry stamped with host time.
    pub fn log_entry(&self, frame: &Frame<'_>) -> LogEntry {
        let location = self
            .locations
            .as_ref()
            .and_then(|locations| locations.get(&frame.index()));
        let message = frame.display_message().to_string();
        let content = match location {
            Some(location) => format!("{}:{}: {message}", location.file.display(), location.line),
            None => message,
        };

        LogEntry {
            content,
            origin: DEVICE_LOG_ORIGIN.to_owned(),
            severity: frame_severity(frame) as i32,
            timestamp: crate::now_timestamp(),
        }
    }
}

fn frame_severity(frame: &Frame<'_>) -> LogSeverity {
    match frame.level().map(|level| level.as_str()) {
        Some("trace") => LogSeverity::Trace,
        Some("debug") => LogSeverity::Debug,
        Some("info") | None => LogSeverity::Info,
        Some("warn") => LogSeverity::Warning,
        Some("error") => LogSeverity::Error,
        _ => LogSeverity::Info,
    }
}

/// Start a background thread that collects and decodes device logs.
///
/// This fails only when the firmware ELF cannot provide a `.defmt` table. Once
/// started, the thread retries opening the serial port until a device appears
/// and reconnects after disconnects.
pub fn spawn_collector(
    config: LogConfig,
    mut on_entry: impl FnMut(LogEntry) + Send + 'static,
) -> Result<JoinHandle<()>> {
    let decoder = DefmtDecoder::from_elf(&config.elf_path)?;

    Ok(std::thread::spawn(move || {
        let mut waiting_logged = false;

        loop {
            let port_path = match resolve_port(&config) {
                Ok(port) => port,
                Err(error) => {
                    if !waiting_logged {
                        tracing::info!(error = %error, "waiting for device log port");
                        waiting_logged = true;
                    }
                    std::thread::sleep(RETRY_DELAY);
                    continue;
                }
            };

            let mut port = match open_port(&port_path, config.baud) {
                Ok(port) => {
                    waiting_logged = false;
                    tracing::info!(port = %port_path, baud = config.baud, "collecting device logs");
                    port
                }
                Err(error) => {
                    if !waiting_logged {
                        tracing::warn!(error = %error, "failed to open device log port");
                        waiting_logged = true;
                    }
                    std::thread::sleep(RETRY_DELAY);
                    continue;
                }
            };

            let mut stream = decoder.new_stream();
            let mut buf = [0u8; 1024];

            loop {
                match port.read(&mut buf) {
                    Ok(0) => {
                        tracing::info!(port = %port_path, "device log port closed");
                        break;
                    }
                    Ok(len) => {
                        stream.received(&buf[..len]);

                        let result = {
                            let decoder = &decoder;
                            decoder.decode_available(stream.as_mut(), |frame| {
                                on_entry(decoder.log_entry(frame));
                            })
                        };

                        if let Err(error) = result {
                            tracing::warn!(error = %error, "failed to decode device log stream");
                            break;
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::TimedOut => continue,
                    Err(error) => {
                        tracing::info!(
                            error = %error,
                            port = %port_path,
                            "device log port disconnected"
                        );
                        break;
                    }
                }
            }

            std::thread::sleep(RETRY_DELAY);
        }
    }))
}

fn resolve_port(config: &LogConfig) -> Result<String> {
    match &config.port {
        Some(port) => Ok(port.clone()),
        None => find_device_port(),
    }
}

fn open_port(port_path: &str, baud: u32) -> Result<Box<dyn serialport::SerialPort>> {
    let mut port = serialport::new(port_path, baud)
        .timeout(Duration::from_millis(100))
        .open()
        .with_context(|| format!("failed to open serial port `{port_path}`"))?;

    // Opening a CDC-ACM port does not always raise DTR on its own.
    let _ = port.write_data_terminal_ready(true);
    Ok(port)
}

pub fn run() -> Result<()> {
    let mut args = env::args().skip(1);

    let elf_path = args
        .next()
        .ok_or_else(|| anyhow!("usage: client <firmware.elf> [serial-port] [baud]"))?;

    let port_arg = args.next();
    let baud = match args.next() {
        Some(value) => value.parse().context("invalid baud rate")?,
        None => DEFAULT_BAUD,
    };

    if args.next().is_some() {
        bail!("usage: client <firmware.elf> [serial-port] [baud]");
    }

    let decoder = DefmtDecoder::from_elf(&elf_path)?;

    let port_path = match port_arg {
        Some(path) => path,
        None => find_device_port()?,
    };

    let mut port = open_port(&port_path, baud)?;

    println!("Listening for defmt logs on {port_path} at {baud} baud");

    let mut stream = decoder.new_stream();
    let mut buf = [0u8; 1024];

    loop {
        match port.read(&mut buf) {
            Ok(0) => break,
            Ok(len) => {
                stream.received(&buf[..len]);
                decoder.decode_available(stream.as_mut(), |frame| {
                    print_frame(frame, &decoder.locations);
                })?;
            }
            Err(error) if error.kind() == ErrorKind::TimedOut => continue,
            Err(error) => return Err(error).context("failed to read from serial port"),
        }
    }

    Ok(())
}

fn print_frame(frame: &Frame<'_>, locations: &Option<Locations>) {
    let location = locations
        .as_ref()
        .and_then(|locations| locations.get(&frame.index()));

    match location {
        Some(location) => println!(
            "{}:{}: {}",
            location.file.display(),
            location.line,
            frame.display(true)
        ),
        None => println!("{}", frame.display(true)),
    }
}

fn find_device_port() -> Result<String> {
    let ports = serialport::available_ports().context("failed to list serial ports")?;
    let mut fallback = None;

    for port in ports {
        if let SerialPortType::UsbPort(info) = &port.port_type {
            if info.vid == DEVICE_VID && info.pid == DEVICE_PID {
                return Ok(port.port_name);
            }

            fallback.get_or_insert(port.port_name);
        }
    }

    fallback.ok_or_else(|| anyhow!("no USB serial port found; pass the port explicitly"))
}
