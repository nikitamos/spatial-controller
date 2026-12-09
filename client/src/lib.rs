pub mod daemon;
pub mod logs;
pub mod mock;
pub mod service;

/// Default Unix domain socket path used by the daemon and its clients.
pub const DEFAULT_SOCKET_PATH: &str = "\0spatial-daemon";

use std::{thread::JoinHandle, time::Duration};

use docking::reports::{
    DeserializedReport, REPORT_BUFFER_SIZE, deserialize_report,
    nav::{Position, RawRotationMeasurements, Rotation},
};
use hidapi::{HidApi, HidDevice, HidError};
use tokio::sync::broadcast;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::EnvFilter;

/// Turn an abstract socket name into the path form expected by
/// [`tokio::net::UnixListener::bind`].
///
/// Abstract sockets live in the kernel's abstract namespace rather than on the
/// filesystem, so the name is prefixed with the abstract-namespace marker (a NUL
/// byte) unless the caller already supplied it.
pub fn abstract_socket_path(name: impl AsRef<str>) -> std::path::PathBuf {
    let name = name.as_ref();

    if name.starts_with('\0') {
        std::path::PathBuf::from(name)
    } else {
        std::path::PathBuf::from(format!("\0{name}"))
    }
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("HID error: {0}")]
    HidApi(#[from] hidapi::HidError),
    #[error("Device is not connected")]
    NoDevice,
    #[error("Invalid report descriptor")]
    ReportDescriptor,
}

type Result<T, E = Error> = std::result::Result<T, E>;

pub struct ControllerConfig {}

#[derive(Clone, Debug)]
pub struct ControllerHandle {
    rotation: broadcast::Sender<Rotation>,
    position: broadcast::Sender<Position>,
    log: broadcast::Sender<()>,
    rot_mes: broadcast::Sender<RawRotationMeasurements>, // join: JoinHandle<()>,
}

pub trait ControllerEventSource: Send + Sync + 'static {
    fn subscribe_rotation(&self) -> broadcast::Receiver<Rotation>;
    fn subscribe_position(&self) -> broadcast::Receiver<Position>;
    fn subscribe_logs(&self) -> broadcast::Receiver<()>;
    fn subscribe_rotation_measurements(&self) -> broadcast::Receiver<RawRotationMeasurements>;
}

impl ControllerEventSource for ControllerHandle {
    fn subscribe_rotation(&self) -> broadcast::Receiver<Rotation> {
        self.rotation.subscribe()
    }
    fn subscribe_position(&self) -> broadcast::Receiver<Position> {
        self.position.subscribe()
    }
    fn subscribe_logs(&self) -> broadcast::Receiver<()> {
        self.log.subscribe()
    }
    fn subscribe_rotation_measurements(&self) -> broadcast::Receiver<RawRotationMeasurements> {
        self.rot_mes.subscribe()
    }
}

pub struct Controller {
    rotation: broadcast::Sender<Rotation>,
    position: broadcast::Sender<Position>,
    rot_mes: broadcast::Sender<RawRotationMeasurements>,
    log: broadcast::Sender<()>,
    hidapi: HidApi,
    device: Option<HidDevice>,
}

impl Controller {
    fn try_poll(&self) -> Result<DeserializedReport> {
        let mut buf = [0; REPORT_BUFFER_SIZE];
        if let Some(ref device) = self.device {
            let size = device.read(&mut buf)?;
            deserialize_report(&buf[..size]).ok_or(Error::ReportDescriptor)
        } else {
            Err(Error::NoDevice)
        }
    }

    pub fn serve(interval: Duration) -> Result<(ControllerHandle, JoinHandle<()>)> {
        let hidapi = HidApi::new()?;
        let controller = Self {
            rotation: broadcast::Sender::new(4),
            position: broadcast::Sender::new(4),
            log: broadcast::Sender::new(4),
            rot_mes: broadcast::Sender::new(4),
            hidapi,
            device: None,
        };
        let handle = ControllerHandle {
            rotation: controller.rotation.clone(),
            position: controller.position.clone(),
            rot_mes: controller.rot_mes.clone(),
            log: controller.log.clone(),
        };

        Ok((
            handle,
            std::thread::spawn(move || controller.serve_impl(interval)),
        ))
    }

    #[tracing::instrument(name = "hid_listener", skip(self, interval))]
    fn serve_impl(mut self, interval: Duration) {
        loop {
            if !self.try_open() {
                continue;
            }
            match self.try_poll() {
                Ok(r) => match r {
                    // Error can occur if and only if there are no active
                    // receivers, which is not an error from the domain perspective
                    DeserializedReport::Position(position) => {
                        let _ = self.position.send(position);
                    }
                    DeserializedReport::Rotation(rotation) => {
                        let _ = self.rotation.send(rotation);
                    }
                    DeserializedReport::RawRotationMeasurements(raw_rotation) => {
                        tracing::trace!(?raw_rotation);
                        let _ = self.rot_mes.send(raw_rotation);
                    }
                    DeserializedReport::Buttons(_buttons) => todo!(),
                },
                Err(Error::ReportDescriptor) => tracing::error!("invalid report descriptor"),
                Err(Error::NoDevice | Error::HidApi(HidError::HidApiError { .. })) => {
                    // device probably disconnected
                    tracing::info!("device disconnected");
                    self.device = None;
                }
                Err(Error::HidApi(error)) => {
                    tracing::error!(error=%error,"device communication failed")
                }
            }
            std::thread::sleep(interval);
        }
    }
    fn try_open(&mut self) -> bool {
        if self.device.is_none() {
            self.device = self.hidapi.open(0xC0DE, 0xCAFE).ok();
            if self.device.is_some() {
                tracing::info!("device connected")
            }
        }
        self.device.is_some()
    }
}

pub mod grpc {
    pub mod contracts {
        include!(concat!(env!("OUT_DIR"), "/some.spatial.daemon.rs"));
    }
}

/// Initializes the [`tracing_subscriber`] from environment
pub fn init_tracing() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::builder()
                .with_default_directive(LevelFilter::INFO.into())
                .from_env()
                .unwrap(),
        )
        .init();
}
