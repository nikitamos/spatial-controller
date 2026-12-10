//! gRPC service backed by a live controller and an in-process event bus.
//!
//! All clients share one broadcast channel. Device reports and daemon logs are
//! published into it, and each streaming RPC subscribes and forwards only the
//! events it is interested in.

use std::{
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use docking::reports::fault::{Kind as DockingFaultKind, Module as DockingModule};
use tokio::{net::UnixListener, sync::broadcast::Receiver};
use tokio_stream::{
    Stream, StreamExt,
    wrappers::{BroadcastStream, UnixListenerStream, errors::BroadcastStreamRecvError},
};
use tonic::{Request, Response, Status, transport::Server};

use crate::{
    ControllerEventSource, ControllerHandle, FaultEvent, daemon,
    grpc::contracts::{
        Fault, FaultFilter, FaultKind, FaultSnapshot, LogEntry, LogFilter, LogSeverity, ModuleId,
        RawPosition, RawRotation, RotationMeasurement,
        spatial_controller_daemon_server::{
            SpatialControllerDaemon, SpatialControllerDaemonServer,
        },
    },
};

const LOG_ORIGIN: &str = "host-daemon";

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

/// Validated [`FaultFilter`].
///
/// The filter is expressed in the wire enums, but matching happens on the
/// device-side fault representation, so the two are translated once when the
/// stream is created.
#[derive(Clone, Debug, Default)]
struct FaultFilterSpec {
    modules: Vec<DockingModule>,
    kinds: Vec<DockingFaultKind>,
}

impl FaultFilterSpec {
    fn parse(filter: FaultFilter) -> Result<Self, Status> {
        let modules = filter
            .modules
            .into_iter()
            .map(|value| match ModuleId::try_from(value) {
                Ok(ModuleId::Rotation) => Ok(DockingModule::Rotation),
                Ok(ModuleId::Position) => Ok(DockingModule::Position),
                Ok(ModuleId::Unspecified) => Err(Status::invalid_argument(
                    "MODULE_ID_UNSPECIFIED is not a valid filter value",
                )),
                Err(_) => Err(Status::invalid_argument(format!(
                    "unknown module id: {value}"
                ))),
            })
            .collect::<Result<Vec<_>, _>>()?;

        let kinds = filter
            .kinds
            .into_iter()
            .map(|value| match FaultKind::try_from(value) {
                Ok(FaultKind::SensorOutOfRange) => Ok(DockingFaultKind::OutOfRange),
                Ok(FaultKind::InvalidData) => Ok(DockingFaultKind::InvalidData),
                Ok(FaultKind::Unspecified) => Err(Status::invalid_argument(
                    "FAULT_KIND_UNSPECIFIED is not a valid filter value",
                )),
                Err(_) => Err(Status::invalid_argument(format!(
                    "unknown fault kind: {value}"
                ))),
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self { modules, kinds })
    }

    /// Whether a fault transition passes the filter.
    ///
    /// A fault whose identifiers the daemon does not understand only passes a
    /// filter that does not constrain that dimension.
    fn matches(&self, event: &FaultEvent) -> bool {
        let module = event.fault.module().ok();
        let kind = event.fault.kind().ok();

        let module_matches =
            self.modules.is_empty() || module.is_some_and(|m| self.modules.contains(&m));
        let kind_matches = self.kinds.is_empty() || kind.is_some_and(|k| self.kinds.contains(&k));

        module_matches && kind_matches
    }
}

/// Tonic service implementation.
#[derive(Clone)]
pub struct SpatialService<Ctrl: ControllerEventSource + Clone = ControllerHandle> {
    state: DaemonState,
    controller: Ctrl,
}

impl<C: ControllerEventSource + Clone> SpatialService<C> {
    pub fn new(state: DaemonState, controller: C) -> Self {
        Self { state, controller }
    }

    pub fn state(&self) -> &DaemonState {
        &self.state
    }
}

#[tonic::async_trait]
impl<C: ControllerEventSource + Clone> SpatialControllerDaemon for SpatialService<C> {
    type WatchLogsStream = ResponseStream<LogEntry>;

    async fn watch_logs(
        &self,
        request: Request<LogFilter>,
    ) -> Result<Response<Self::WatchLogsStream>, Status> {
        let _min_severity = LogSeverity::try_from(request.into_inner().min_severity)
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

    type RotationMagneticFieldStream = ResponseStream<RotationMeasurement>;

    async fn rotation_magnetic_field(
        &self,
        _request: tonic::Request<()>,
    ) -> Result<Response<Self::RotationMagneticFieldStream>, Status> {
        let stream = Self::map_box_receiver(
            self.controller.subscribe_rotation_measurements(),
            daemon::raw_rotation_measurement,
        );
        Ok(Response::new(stream))
    }

    type WatchFaultsStream = ResponseStream<Fault>;

    async fn watch_faults(
        &self,
        request: Request<FaultFilter>,
    ) -> Result<Response<Self::WatchFaultsStream>, Status> {
        let filter = FaultFilterSpec::parse(request.into_inner())?;

        // Subscribe before taking the snapshot, otherwise a transition that
        // happens between the two would be lost. The overlap may deliver a
        // transition twice; clients can deduplicate by timestamp.
        let live = self.controller.subscribe_faults();
        let active = self.controller.active_faults();

        let head_filter = filter.clone();
        let head = active
            .into_iter()
            .filter(move |event| head_filter.matches(event));
        let head = tokio_stream::iter(head.map(|event| Ok::<_, Status>(daemon::fault(event))));
        let tail_filter = filter;
        let tail = BroadcastStream::new(live).filter_map(move |item| match item {
            Ok(event) => tail_filter
                .matches(&event)
                .then(|| Ok(daemon::fault(event))),
            Err(BroadcastStreamRecvError::Lagged(count)) => {
                tracing::warn!(count, "some fault reports were lost");
                Some(Err(Status::data_loss("fault reports lost")))
            }
        });

        Ok(Response::new(Box::new(head.chain(tail))))
    }

    async fn active_faults(
        &self,
        _request: Request<()>,
    ) -> Result<Response<FaultSnapshot>, Status> {
        let faults = self
            .controller
            .active_faults()
            .into_iter()
            .map(daemon::fault)
            .collect();

        Ok(Response::new(FaultSnapshot { faults }))
    }
}

impl<C: ControllerEventSource + Clone> SpatialService<C> {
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

/// Serve the daemon gRPC service on an abstract Unix domain socket.
pub async fn serve(
    path: impl AsRef<std::path::Path>,
    service: SpatialService,
) -> std::io::Result<()> {
    let listener = UnixListener::bind(path.as_ref())?;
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
