use std::{collections::VecDeque, time::Duration};

use docking::reports::{
    DeserializedReport, REPORT_BUFFER_SIZE, deserialize_report,
    nav::{Position, Rotation},
};
use hidapi::{HidApi, HidDevice};

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("HID error: {0}")]
    HidApi(#[from] hidapi::HidError),
    #[error("Invalid report descriptor")]
    ReportDescriptor,
}

type Result<T, E = Error> = std::result::Result<T, E>;

pub struct ControllerConfig {}

pub struct Controller {
    device: HidDevice,
    rotation_buffer: VecDeque<Rotation>,
    position_buffer: VecDeque<Position>,
}

impl Controller {
    pub fn new() -> Result<Self> {
        let device = HidApi::new()?.open(0xC0DE, 0xCAFE)?;
        Ok(Self {
            device,
            position_buffer: VecDeque::new(),
            rotation_buffer: VecDeque::new(),
        })
    }

    pub fn try_poll(&self) -> Result<DeserializedReport> {
        let mut buf = [0; REPORT_BUFFER_SIZE];
        let size = self.device.read(&mut buf)?;
        deserialize_report(&buf[..size]).ok_or_else(|| Error::ReportDescriptor)
    }

    pub fn watch_in_thread(
        self,
        mut callback: impl FnMut(DeserializedReport) -> () + Send + 'static,
        interval_ms: u64,
    ) {
        let interval = Duration::from_millis(interval_ms);
        std::thread::spawn(move || {
            loop {
                match self.try_poll() {
                    Ok(r) => callback(r),
                    Err(e) => eprintln!("{e}"),
                }
                std::thread::sleep(interval);
            }
        });
    }
}

pub mod grpc {
    use std::result::Result;

    use tonic::{Response, Status};

    use crate::grpc::contracts::{
        LogEntry, LogFilter, RawPosition, RawRotation,
        spatial_controller_daemon_server::SpatialControllerDaemon,
    };

    pub mod contracts {
        include!(concat!(env!("OUT_DIR"), "/some.spatial.daemon.rs"));
    }

    type VecStream<T> =
        tokio_stream::Iter<<Vec<Result<T, tonic::Status>> as IntoIterator>::IntoIter>;

    struct Server;
    #[async_trait::async_trait]
    impl SpatialControllerDaemon for Server {
        /// Server streaming response type for the WatchLogs method.
        type WatchLogsStream = VecStream<LogEntry>;
        async fn watch_logs(
            &self,
            request: tonic::Request<LogFilter>,
        ) -> Result<Response<Self::WatchLogsStream>, tonic::Status> {
            Err(tonic::Status::unimplemented("not implemented"))
        }

        async fn last_log(
            &self,
            request: tonic::Request<()>,
        ) -> Result<Response<LogEntry>, tonic::Status> {
            Err(Status::unimplemented("not implemented"))
        }

        /// Server streaming response type for the RawRotations method.
        type RawRotationsStream = VecStream<RawRotation>;
        async fn raw_rotations(
            &self,
            request: tonic::Request<()>,
        ) -> Result<Response<Self::RawRotationsStream>, tonic::Status> {
            Err(Status::unimplemented("not implemented"))
        }
        /// Server streaming response type for the RawPositions method.
        type RawPositionsStream = VecStream<RawPosition>;
        async fn raw_positions(
            &self,
            request: tonic::Request<()>,
        ) -> Result<Response<Self::RawPositionsStream>, tonic::Status> {
            Err(Status::unimplemented("not implemented"))
        }
    }
}
