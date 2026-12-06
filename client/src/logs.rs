//! Host-side collection and decoding of `defmt` logs.
//!
//! The firmware sends `defmt` frames either over RTT or over a USB CDC-ACM
//! serial port. This module implements the serial-port variant: it reads
//! encoded frames from the device and decodes them using the `.defmt` table
//! embedded in the firmware ELF.

use std::{env, fs, io::ErrorKind, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use defmt_decoder::{DecodeError, Frame, Locations, Table};
use serialport::SerialPortType;

const DEVICE_VID: u16 = 0xc0de;
const DEVICE_PID: u16 = 0xcafe;
const DEFAULT_BAUD: u32 = 115_200;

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

    let elf = fs::read(&elf_path)
        .with_context(|| format!("failed to read firmware ELF file `{elf_path}`"))?;
    let table =
        Table::parse(&elf)?.ok_or_else(|| anyhow!("no `.defmt` data found in `{elf_path}`"))?;
    let locations = table.get_locations(&elf).ok();

    let port_path = match port_arg {
        Some(path) => path,
        None => find_device_port()?,
    };

    let mut port = serialport::new(&port_path, baud)
        .timeout(Duration::from_millis(100))
        .open()
        .with_context(|| format!("failed to open serial port `{port_path}`"))?;

    // Opening a CDC-ACM port does not always raise DTR on its own.
    let _ = port.write_data_terminal_ready(true);

    println!("Listening for defmt logs on {port_path} at {baud} baud");

    let mut stream = table.new_stream_decoder();
    let mut buf = [0u8; 1024];

    loop {
        match port.read(&mut buf) {
            Ok(0) => break,
            Ok(len) => {
                stream.received(&buf[..len]);

                loop {
                    match stream.decode() {
                        Ok(frame) => print_frame(&frame, &locations),
                        Err(DecodeError::UnexpectedEof) => break,
                        Err(DecodeError::Malformed) => {
                            if table.encoding().can_recover() {
                                continue;
                            }

                            return Err(DecodeError::Malformed.into());
                        }
                    }
                }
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
