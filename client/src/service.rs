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
    sync::{broadcast, mpsc},
};
use tokio_stream::{
    Stream,
    wrappers::{ReceiverStream, UnixListenerStream},
};
use tonic::{Request, Response, Status, transport::Server};

use crate::grpc::contracts::{
    LogEntry, LogFilter, LogSeverity, RawPosition, RawRotation,
    spatial_controller_daemon_server::{SpatialControllerDaemon, SpatialControllerDaemonServer},
};

const LOG_ORIGIN: &str = "host-daemon";
const EVENT_BUFFER: usize = 1024;
const CLIENT_BUFFER: usize = 64;

type ResponseStream<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send + 'static>>;

/// An event published to connected clients.
#[derive(Clone, Debug)]
pub enum Event {
    Log(LogEntry),
    Rotation(RawRotation),
    Position(RawPosition),
}

/// Shared state for the daemon service.
#[derive(Clone)]
pub struct DaemonState {
    events: broadcast::Sender<Event>,
    last_log: Arc<Mutex<LogEntry>>,
}

impl Default for DaemonState {
    fn default() -> Self {
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let last_log = LogEntry {
            content: "spatial daemon started".to_owned(),
            origin: LOG_ORIGIN.to_owned(),
            severity: LogSeverity::Info as i32,
            timestamp: now_timestamp(),
        };

        Self {
            events,
            last_log: Arc::new(Mutex::new(last_log)),
        }
    }
}

impl DaemonState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Publish an event to all current subscribers.
    pub fn publish(&self, event: Event) {
        println!("publishing event: {event:?}");
        if let Event::Log(entry) = &event {
            let mut last_log = self
                .last_log
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *last_log = entry.clone();
        }

        let _ = self.events.send(event);
    }

    /// Publish a daemon log entry.
    pub fn log(&self, severity: LogSeverity, content: impl Into<String>) {
        self.publish(Event::Log(LogEntry {
            content: content.into(),
            origin: LOG_ORIGIN.to_owned(),
            severity: severity as i32,
            timestamp: now_timestamp(),
        }));
    }

    /// Return the most recent log entry.
    pub fn last_log(&self) -> LogEntry {
        self.last_log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }
}

/// Tonic service implementation.
#[derive(Clone)]
pub struct SpatialService {
    state: DaemonState,
}

impl SpatialService {
    pub fn new(state: DaemonState) -> Self {
        Self { state }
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

        let stream = event_stream(&self.state, move |event| match event {
            Event::Log(entry) => LogSeverity::try_from(entry.severity)
                .ok()
                .filter(|severity| *severity >= min_severity)
                .map(|_| entry),
            _ => None,
        });

        Ok(Response::new(stream))
    }

    async fn last_log(&self, _request: Request<()>) -> Result<Response<LogEntry>, Status> {
        Ok(Response::new(self.state.last_log()))
    }

    type RawRotationsStream = ResponseStream<RawRotation>;

    async fn raw_rotations(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::RawRotationsStream>, Status> {
        let stream = event_stream(&self.state, |event| match event {
            Event::Rotation(rotation) => Some(rotation),
            _ => None,
        });

        Ok(Response::new(stream))
    }

    type RawPositionsStream = ResponseStream<RawPosition>;

    async fn raw_positions(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::RawPositionsStream>, Status> {
        let stream = event_stream(&self.state, |event| match event {
            Event::Position(position) => Some(position),
            _ => None,
        });

        Ok(Response::new(stream))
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
        .add_service(SpatialControllerDaemonServer::new(service))
        .serve_with_incoming(incoming)
        .await
        .map_err(std::io::Error::other)
}

fn event_stream<T, F>(state: &DaemonState, mut map: F) -> ResponseStream<T>
where
    T: Send + 'static,
    F: FnMut(Event) -> Option<T> + Send + 'static,
{
    let mut events = state.subscribe();
    let (tx, rx) = mpsc::channel(CLIENT_BUFFER);

    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    let Some(item) = map(event) else {
                        continue;
                    };

                    if tx.send(Ok(item)).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    Box::pin(ReceiverStream::new(rx))
}

fn now_timestamp() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);

    format!("t={millis}ms")
}
