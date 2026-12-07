//! gRPC service backed by a live controller and an in-process event bus.
//!
//! All clients share one broadcast channel. Device reports and daemon logs are
//! published into it, and each streaming RPC subscribes and forwards only the
//! events it is interested in.

use std::{
    pin::Pin,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use tokio::{
    net::UnixListener,
    sync::{
        broadcast::{self, Receiver},
        mpsc,
    },
};
use tokio_stream::{
    Stream, StreamExt,
    wrappers::{
        BroadcastStream, ReceiverStream, UnixListenerStream, errors::BroadcastStreamRecvError,
    },
};
use tonic::{Request, Response, Status, transport::Server};
use tracing::Instrument;

use crate::{
    ControllerHandle, daemon,
    grpc::contracts::{
        LogEntry, LogFilter, LogSeverity, RawPosition, RawRotation,
        spatial_controller_daemon_server::{
            SpatialControllerDaemon, SpatialControllerDaemonServer,
        },
    },
};

const LOG_ORIGIN: &str = "host-daemon";
const EVENT_BUFFER: usize = 1024;
const CLIENT_BUFFER: usize = 64;

type ResponseStream<T> =
    Box<dyn Stream<Item = Result<T, tonic::Status>> + Unpin + Send + Sync + 'static>;

/// Shared state for the daemon service.
#[derive(Clone)]
pub struct DaemonState {
    last_log: Arc<Mutex<LogEntry>>,
}

impl Default for DaemonState {
    fn default() -> Self {
        let last_log = LogEntry {
            content: "spatial daemon started".to_owned(),
            origin: LOG_ORIGIN.to_owned(),
            severity: LogSeverity::Info as i32,
            timestamp: now_timestamp(),
        };

        Self {
            last_log: Arc::new(Mutex::new(last_log)),
        }
    }
}

impl DaemonState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the most recent log entry.
    pub fn last_log(&self) -> LogEntry {
        self.last_log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// Tonic service implementation.
#[derive(Clone)]
pub struct SpatialService {
    state: DaemonState,
    controller: ControllerHandle,
}

impl SpatialService {
    pub fn new(state: DaemonState, controller: ControllerHandle) -> Self {
        Self { state, controller }
    }

    pub fn state(&self) -> &DaemonState {
        &self.state
    }
}

#[tonic::async_trait]
impl SpatialControllerDaemon for SpatialService {
    type WatchLogsStream = ResponseStream<LogEntry>;

    async fn watch_logs(
        &self,
        request: Request<LogFilter>,
    ) -> Result<Response<Self::WatchLogsStream>, Status> {
        let min_severity = LogSeverity::try_from(request.into_inner().min_severity)
            .map_err(|_| Status::invalid_argument("unknown log severity"))?;

        // let stream = event_stream(&self.state, move |event| match event {
        //     Event::Log(entry) => LogSeverity::try_from(entry.severity)
        //         .ok()
        //         .filter(|severity| *severity >= min_severity)
        //         .map(|_| entry),
        //     _ => None,
        // });

        Ok(Response::new(Box::new(tokio_stream::empty())))
    }

    async fn last_log(&self, _request: Request<()>) -> Result<Response<LogEntry>, Status> {
        Ok(Response::new(self.state.last_log()))
    }

    type RawRotationsStream = ResponseStream<RawRotation>;

    async fn raw_rotations(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::RawRotationsStream>, Status> {
        let stream =
            Self::map_box_receiver(self.controller.subscribe_rotation(), daemon::raw_rotation);
        Ok(Response::new(stream))
    }

    type RawPositionsStream = ResponseStream<RawPosition>;

    async fn raw_positions(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::RawPositionsStream>, Status> {
        let stream =
            Self::map_box_receiver(self.controller.subscribe_position(), daemon::raw_position);

        Ok(Response::new(stream))
    }
}

impl SpatialService {
    fn wrap_receiver<T: Clone + Send + 'static>(
        recv: Receiver<T>,
    ) -> impl Stream<Item = Result<T, tonic::Status>> + Send + Sync + 'static {
        BroadcastStream::new(recv).map(|x| {
            x.map_err(|e| match e {
                BroadcastStreamRecvError::Lagged(l) => {
                    // TODO: instrument the stream properly
                    tracing::warn!(count = l, "some reports were lost");
                    tonic::Status::data_loss("reports lost")
                }
            })
        })
    }
    fn map_box_receiver<T: Clone + Send + 'static, U: Clone + Send + 'static>(
        recv: Receiver<T>,
        mapper: impl FnMut(T) -> U + Send + Sync + Clone + 'static,
    ) -> ResponseStream<U> {
        Box::new(Self::wrap_receiver(recv).map(move |x| x.map(mapper.clone())))
    }
}

/// Serve the daemon gRPC service on a Unix domain socket.
pub async fn serve(
    path: impl AsRef<std::path::Path>,
    service: SpatialService,
) -> std::io::Result<()> {
    let path = path.as_ref();

    if path.exists() {
        std::fs::remove_file(path)?;
    }

    let listener = UnixListener::bind(path)?;
    let incoming = UnixListenerStream::new(listener);

    Server::builder()
        .layer(tower_http::trace::TraceLayer::new_for_grpc())
        .add_service(SpatialControllerDaemonServer::new(service))
        .serve_with_incoming(incoming)
        .await
        .map_err(std::io::Error::other)
}

fn now_timestamp() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);

    format!("t={millis}ms")
}
