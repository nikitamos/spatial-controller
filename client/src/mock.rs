//! Mock implementation of the daemon gRPC service.
//!
//! This service does not talk to the USB device. It emits deterministic stub
//! reports and logs so that the Python and C++ clients can be exercised
//! without hardware.

use std::{path::Path, pin::Pin, time::Duration};

use tokio::net::UnixListener;
use tokio::sync::mpsc;
use tokio_stream::{
    Stream,
    wrappers::{ReceiverStream, UnixListenerStream},
};
use tonic::{Request, Response, Status, transport::Server};

use crate::grpc::contracts::{
    LogEntry, LogFilter, LogSeverity, RawPosition, RawRotation, RotationMeasurement, spatial_controller_daemon_server::{SpatialControllerDaemon, SpatialControllerDaemonServer},
};

pub use crate::DEFAULT_SOCKET_PATH;

type ResponseStream<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send + 'static>>;

/// Mock daemon service emitting stub data.
#[derive(Debug, Default, Clone, Copy)]
pub struct MockDaemon;

fn severity_cycle(step: u64) -> LogSeverity {
    match step % 5 {
        0 => LogSeverity::Trace,
        1 => LogSeverity::Debug,
        2 => LogSeverity::Info,
        3 => LogSeverity::Warning,
        _ => LogSeverity::Error,
    }
}

#[tonic::async_trait]
impl SpatialControllerDaemon for MockDaemon {
    type WatchLogsStream = ResponseStream<LogEntry>;

    async fn watch_logs(
        &self,
        request: Request<LogFilter>,
    ) -> Result<Response<Self::WatchLogsStream>, Status> {
        let min_severity =
            LogSeverity::try_from(request.into_inner().min_severity).unwrap_or(LogSeverity::Trace);

        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(50));
            let mut step = 0_u64;

            loop {
                ticker.tick().await;

                let severity = severity_cycle(step);
                step += 1;

                if severity < min_severity {
                    continue;
                }

                let entry = LogEntry {
                    content: format!("mock log message #{step}"),
                    origin: "mock-daemon".to_owned(),
                    severity: severity as i32,
                    timestamp: format!("t={}ms", step * 50),
                };

                if tx.send(Ok(entry)).await.is_err() {
                    break;
                }
            }
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    async fn last_log(&self, _request: Request<()>) -> Result<Response<LogEntry>, Status> {
        Ok(Response::new(LogEntry {
            content: "mock daemon ready".to_owned(),
            origin: "mock-daemon".to_owned(),
            severity: LogSeverity::Info as i32,
            timestamp: "t=0ms".to_owned(),
        }))
    }

    type RawRotationsStream = ResponseStream<RawRotation>;

    async fn raw_rotations(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::RawRotationsStream>, Status> {
        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(20));
            let mut step = 0_i32;

            loop {
                ticker.tick().await;
                step = step.wrapping_add(1);

                let rotation = RawRotation {
                    raw_x: step,
                    raw_y: step.wrapping_mul(2),
                    raw_z: step.wrapping_mul(3),
                };

                if tx.send(Ok(rotation)).await.is_err() {
                    break;
                }
            }
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    type RawPositionsStream = ResponseStream<RawPosition>;

    async fn raw_positions(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::RawPositionsStream>, Status> {
        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(20));
            let mut step = 0_i32;

            loop {
                ticker.tick().await;
                step = step.wrapping_add(1);

                let position = RawPosition {
                    raw_x: step,
                    raw_y: step.wrapping_mul(2),
                    raw_z: step.wrapping_mul(3),
                };

                if tx.send(Ok(position)).await.is_err() {
                    break;
                }
            }
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    type RotationMagneticFieldStream = ResponseStream<RotationMeasurement>;

    async fn rotation_magnetic_field(
        &self,
        request: tonic::Request<()>,
    ) -> Result<Response<Self::RotationMagneticFieldStream>, Status> {
        Ok(Response::new(Box::pin(tokio_stream::empty())))
    }
}

/// Runs the mock daemon on the given abstract Unix domain socket until the
/// server stops.
pub async fn serve(path: impl AsRef<Path>) -> std::io::Result<()> {
    let listener = UnixListener::bind(path.as_ref())?;
    let incoming = UnixListenerStream::new(listener);

    Server::builder()
        .layer(tower_http::trace::TraceLayer::new_for_grpc())
        .add_service(SpatialControllerDaemonServer::new(MockDaemon))
        .serve_with_incoming(incoming)
        .await
        .map_err(std::io::Error::other)
}

/// Convenience wrapper that keeps the API symmetrical with `serve`.
pub async fn serve_default() -> std::io::Result<()> {
    serve(DEFAULT_SOCKET_PATH).await
}
