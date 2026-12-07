pub mod daemon;
pub mod logs;
pub mod mock;
pub mod service;

/// Default Unix domain socket path used by the daemon and its clients.
pub const DEFAULT_SOCKET_PATH: &str = "\0spatial-daemon";

use std::{collections::VecDeque, pin::Pin, time::Duration};

use docking::reports::{
    DeserializedReport, REPORT_BUFFER_SIZE, deserialize_report,
    nav::{Position, Rotation},
};
use hidapi::{HidApi, HidDevice};
use tokio::sync::broadcast;
use tower::Service;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::EnvFilter;

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("HID error: {0}")]
    HidApi(#[from] hidapi::HidError),
    #[error("Invalid report descriptor")]
    ReportDescriptor,
}

type Result<T, E = Error> = std::result::Result<T, E>;

pub struct ControllerConfig {}

#[derive(Debug, Clone)]
pub struct ControllerHandle {
    rotation: broadcast::Sender<Rotation>,
    position: broadcast::Sender<Position>,
    log: broadcast::Sender<()>,
}

impl ControllerHandle {
    fn new() -> Self {
        ControllerHandle {
            rotation: broadcast::Sender::new(4),
            position: broadcast::Sender::new(4),
            log: broadcast::Sender::new(4),
        }
    }
    pub fn subscribe_rotation(&self) -> broadcast::Receiver<Rotation> {
        self.rotation.subscribe()
    }
    pub fn subscribe_position(&self) -> broadcast::Receiver<Position> {
        self.position.subscribe()
    }
    pub fn subscribe_logs(&self) -> broadcast::Receiver<()> {
        self.log.subscribe()
    }
}

#[derive(Debug)]
pub struct Controller {
    device: HidDevice,
    handle: ControllerHandle,
}

impl Controller {
    pub fn new() -> Result<Self> {
        let device = HidApi::new()?.open(0xC0DE, 0xCAFE)?;
        Ok(Self {
            device,
            handle: ControllerHandle::new(),
        })
    }

    pub fn try_poll(&self) -> Result<DeserializedReport> {
        let mut buf = [0; REPORT_BUFFER_SIZE];
        let size = self.device.read(&mut buf)?;
        deserialize_report(&buf[..size]).ok_or_else(|| Error::ReportDescriptor)
    }

    pub fn spawn_in_thread(
        self,
        interval: Duration,
    ) -> (ControllerHandle, std::thread::JoinHandle<()>) {
        let handle = self.handle.clone();
        let join = std::thread::spawn(move || {
            let span = tracing::info_span!("hid_listener");
            let _guard = span.enter();
            loop {
                match self.try_poll() {
                    Ok(r) => match r {
                        // Error can occur if and only if there are no active
                        // receivers, which is not an error from the domain perspective
                        DeserializedReport::Position(position) => {
                            let _ = self.handle.position.send(position);
                        }
                        DeserializedReport::Rotation(rotation) => {
                            let _ = self.handle.rotation.send(rotation);
                        }
                        DeserializedReport::Buttons(buttons) => todo!(),
                    },
                    Err(Error::ReportDescriptor) => tracing::error!("invalid report descriptor"),
                    Err(Error::HidApi(e)) => {
                        tracing::error!(error=%e,"device communication failed")
                    }
                }
                std::thread::sleep(interval);
            }
        });
        (handle, join)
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
