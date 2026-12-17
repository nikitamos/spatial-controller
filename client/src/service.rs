//! gRPC service backed by a live controller and an in-process event bus.
//!
//! All clients share one broadcast channel. Device reports and daemon logs are
//! published into it, and each streaming RPC subscribes and forwards only the
//! events it is interested in.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use docking::reports::{
    calibration,
    fault::{Kind as DockingFaultKind, Module as DockingModule},
};
use tokio::{
    net::UnixListener,
    sync::broadcast::{self, Receiver},
};
use tokio_stream::{
    Stream, StreamExt,
    wrappers::{BroadcastStream, UnixListenerStream, errors::BroadcastStreamRecvError},
};
use tonic::{Request, Response, Status, transport::Server};

use crate::{
    ControllerEventSource, ControllerHandle, FaultEvent, daemon,
    grpc::contracts::{
        CalibrationProfile, CalibrationResult, CalibrationStatus, Fault, FaultFilter, FaultKind,
        FaultSnapshot, LogEntry, LogFilter, LogSeverity, ModuleId, PositionHealth, RawPosition,
        RawRotation, RotationMeasurement,
        spatial_controller_daemon_server::{
            SpatialControllerDaemon, SpatialControllerDaemonServer,
        },
    },
};

const LOG_ORIGIN: &str = "host-daemon";

/// How long the daemon waits for the device to finish a calibration.
const CALIBRATION_TIMEOUT: Duration = Duration::from_secs(15);

/// How long the daemon waits for the device to report its calibration profile.
const CALIBRATION_PROFILE_TIMEOUT: Duration = Duration::from_secs(5);

type ResponseStream<T> =
    Box<dyn Stream<Item = Result<T, tonic::Status>> + Unpin + Send + Sync + 'static>;

/// Shared state for the daemon service.
#[derive(Clone)]
pub struct DaemonState {
    last_log: Arc<Mutex<LogEntry>>,
    logs: broadcast::Sender<LogEntry>,
    calibration_busy: Arc<AtomicBool>,
    /// Overrides `~/.config/spatial-controller/calibration.pb` (used by tests).
    profile_path: Option<Arc<PathBuf>>,
    calibration_timeout: Duration,
}

impl Default for DaemonState {
    fn default() -> Self {
        let last_log = LogEntry {
            content: "spatial daemon started".to_owned(),
            origin: LOG_ORIGIN.to_owned(),
            severity: LogSeverity::Info as i32,
            timestamp: now_timestamp(),
        };
        let (logs, _) = broadcast::channel(64);
        let _ = logs.send(last_log.clone());

        Self {
            last_log: Arc::new(Mutex::new(last_log)),
            logs,
            calibration_busy: Arc::new(AtomicBool::new(false)),
            profile_path: None,
            calibration_timeout: CALIBRATION_TIMEOUT,
        }
    }
}

/// Releases the calibration lock when the RPC completes or is cancelled.
struct CalibrationGuard {
    busy: Arc<AtomicBool>,
}

impl Drop for CalibrationGuard {
    fn drop(&mut self) {
        self.busy.store(false, Ordering::Release);
    }
}

impl DaemonState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create state that stores the calibration profile at `path` instead of
    /// the default `~/.config/spatial-controller/calibration.pb`.
    pub fn with_profile_path(path: impl Into<PathBuf>) -> Self {
        Self {
            profile_path: Some(Arc::new(path.into())),
            ..Self::default()
        }
    }

    /// Override how long calibration may run (used by tests).
    pub fn with_calibration_timeout(mut self, timeout: Duration) -> Self {
        self.calibration_timeout = timeout;
        self
    }

    /// Return the most recent log entry.
    pub fn last_log(&self) -> LogEntry {
        self.last_log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Subscribe to the live daemon log stream.
    pub fn subscribe_logs(&self) -> broadcast::Receiver<LogEntry> {
        self.logs.subscribe()
    }

    /// Publish a daemon log entry to `WatchLogs` subscribers and update
    /// `LastLog`.
    pub fn publish_log(&self, severity: LogSeverity, content: impl Into<String>) {
        let entry = LogEntry {
            content: content.into(),
            origin: LOG_ORIGIN.to_owned(),
            severity: severity as i32,
            timestamp: now_timestamp(),
        };
        *self
            .last_log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = entry.clone();
        // No subscribers is not an error.
        let _ = self.logs.send(entry);
    }

    /// Store or replace the persisted calibration profile.
    fn store_calibration_profile(&self, profile: &CalibrationProfile) -> Result<(), String> {
        let path = match &self.profile_path {
            Some(path) => path.as_ref().clone(),
            None => crate::profile::default_profile_path()?,
        };
        crate::profile::store_profile_at(&path, profile)
    }

    /// Claim the single calibration slot, or return `None` if one is running.
    fn begin_calibration(&self) -> Option<CalibrationGuard> {
        self.calibration_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| CalibrationGuard {
                busy: self.calibration_busy.clone(),
            })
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

    /// Read the device's current calibration profile over the HID channel.
    async fn download_calibration_profile_from_device(&self) -> Result<CalibrationProfile, Status> {
        // Subscribe before asking the device so a fast response cannot race
        // past the receiver.
        let mut reports = self.controller.subscribe_calibration_profile();
        self.controller
            .request_calibration_profile()
            .map_err(|error| {
                Status::unavailable(format!("cannot request calibration profile: {error}"))
            })?;

        let result = tokio::time::timeout(CALIBRATION_PROFILE_TIMEOUT, async {
            loop {
                match reports.recv().await {
                    Ok(profile) => {
                        return Ok::<CalibrationProfile, Status>(
                            daemon::calibration_profile_to_proto(&profile),
                        );
                    }
                    Err(broadcast::error::RecvError::Lagged(count)) => {
                        tracing::warn!(count, "calibration profile reports were lost");
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        return Err(Status::unavailable(
                            "the controller stopped while reading the calibration profile",
                        ));
                    }
                }
            }
        })
        .await;

        match result {
            Ok(Ok(profile)) => Ok(profile),
            Ok(Err(status)) => Err(status),
            Err(_) => Err(Status::deadline_exceeded(
                "the device did not return the calibration profile in time",
            )),
        }
    }

    /// Download the calibration profile after a calibration finishes and
    /// persist it on the host.
    async fn download_and_store_calibration_profile(&self) {
        match self.download_calibration_profile_from_device().await {
            Ok(profile) => {
                if let Err(error) = self.state.store_calibration_profile(&profile) {
                    tracing::error!(error = %error, "failed to store calibration profile");
                    self.state.publish_log(
                        LogSeverity::Error,
                        format!("failed to store calibration profile: {error}"),
                    );
                }
            }
            Err(status) => {
                tracing::warn!(
                    code = ?status.code(),
                    detail = %status.message(),
                    "failed to download calibration profile after calibration"
                );
                self.state.publish_log(
                    LogSeverity::Warning,
                    format!(
                        "failed to download calibration profile: {}",
                        status.message()
                    ),
                );
            }
        }
    }

    /// Shared implementation of orientation- and shift-module calibration.
    async fn calibrate_module(
        &self,
        module: calibration::Module,
    ) -> Result<CalibrationResult, Status> {
        let guard = self
            .state
            .begin_calibration()
            .ok_or_else(|| Status::already_exists("a calibration is already in progress"))?;

        // Subscribe before asking the device, so a fast completion cannot race
        // past the receiver.
        let mut completions = self.controller.subscribe_calibration();
        let request = match module {
            calibration::Module::Rotation => self.controller.request_calibration(),
            calibration::Module::Position => self.controller.request_shift_calibration(),
        };
        if let Err(error) = request {
            self.state.publish_log(
                LogSeverity::Error,
                format!("cannot request calibration: {error}"),
            );
            return Err(Status::unavailable(format!(
                "cannot request calibration: {error}"
            )));
        }

        let module_name = match module {
            calibration::Module::Rotation => "orientation",
            calibration::Module::Position => "shift",
        };
        self.state.publish_log(
            LogSeverity::Info,
            format!("{module_name} calibration started"),
        );

        let result = tokio::time::timeout(self.state.calibration_timeout, async {
            loop {
                match completions.recv().await {
                    Ok(report) => {
                        let report_module = report.module().map_err(|raw| {
                            Status::internal(format!(
                                "device reported unknown calibration module {raw}"
                            ))
                        })?;
                        let status = report.status().map_err(|raw| {
                            Status::internal(format!(
                                "device reported unknown calibration status {raw}"
                            ))
                        })?;

                        // A stale completion for the other module must not
                        // satisfy this request.
                        if report_module != module {
                            tracing::debug!(
                                ?report_module,
                                ?module,
                                "ignoring calibration completion for another module"
                            );
                            continue;
                        }

                        return Ok::<CalibrationResult, Status>(CalibrationResult {
                            module: match report_module {
                                calibration::Module::Rotation => ModuleId::Rotation as i32,
                                calibration::Module::Position => ModuleId::Position as i32,
                            },
                            status: match status {
                                calibration::Status::Success => CalibrationStatus::Success as i32,
                                calibration::Status::Failed => CalibrationStatus::Failed as i32,
                            },
                        });
                    }
                    Err(broadcast::error::RecvError::Lagged(count)) => {
                        tracing::warn!(count, "calibration reports were lost");
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        return Err(Status::unavailable(
                            "the controller stopped while calibrating",
                        ));
                    }
                }
            }
        })
        .await;

        let result = match result {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(status)) => Err(status),
            Err(_) => Err(Status::deadline_exceeded(
                "the device did not finish calibration in time",
            )),
        };

        // Every finished calibration refreshes the host's stored profile.
        if let Ok(result) = &result {
            let status = if result.status == CalibrationStatus::Success as i32 {
                "success"
            } else {
                "failed"
            };
            self.state.publish_log(
                LogSeverity::Info,
                format!("{module_name} calibration finished: {status}"),
            );
            self.download_and_store_calibration_profile().await;
        } else if let Err(status) = &result {
            self.state.publish_log(
                LogSeverity::Warning,
                format!(
                    "{module_name} calibration did not finish: {}",
                    status.message()
                ),
            );
        }

        drop(guard);
        result
    }
}

#[tonic::async_trait]
impl<C: ControllerEventSource + Clone> SpatialControllerDaemon for SpatialService<C> {
    type WatchLogsStream = ResponseStream<LogEntry>;

    async fn watch_logs(
        &self,
        request: Request<LogFilter>,
    ) -> Result<Response<Self::WatchLogsStream>, Status> {
        let min_severity = LogSeverity::try_from(request.into_inner().min_severity)
            .map_err(|_| Status::invalid_argument("unknown log severity"))?;

        let live = self.state.subscribe_logs();
        let head = self.state.last_log();
        let head = (LogSeverity::try_from(head.severity)
            .ok()
            .is_some_and(|severity| severity >= min_severity))
        .then(|| Ok::<_, Status>(head));
        let tail = BroadcastStream::new(live).filter_map(move |item| match item {
            Ok(entry) => LogSeverity::try_from(entry.severity)
                .ok()
                .filter(|severity| *severity >= min_severity)
                .map(|_| Ok(entry)),
            Err(BroadcastStreamRecvError::Lagged(count)) => {
                tracing::warn!(count, "some log entries were lost");
                None
            }
        });

        Ok(Response::new(Box::new(
            tokio_stream::iter(head).chain(tail),
        )))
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
                None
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

    type WatchPositionHealthStream = ResponseStream<PositionHealth>;

    async fn watch_position_health(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::WatchPositionHealthStream>, Status> {
        let live = self.controller.subscribe_position_health();
        let head = self.controller.position_health().map(Ok::<_, Status>);
        let tail = BroadcastStream::new(live).filter_map(|item| match item {
            Ok(health) => Some(Ok(health)),
            Err(BroadcastStreamRecvError::Lagged(count)) => {
                tracing::warn!(count, "some position health reports were lost");
                None
            }
        });

        Ok(Response::new(Box::new(
            tokio_stream::iter(head).chain(tail),
        )))
    }

    async fn calibrate_orientation_module(
        &self,
        _request: Request<()>,
    ) -> Result<Response<CalibrationResult>, Status> {
        self.calibrate_module(calibration::Module::Rotation)
            .await
            .map(Response::new)
    }

    async fn calibrate_shift_module(
        &self,
        _request: Request<()>,
    ) -> Result<Response<CalibrationResult>, Status> {
        self.calibrate_module(calibration::Module::Position)
            .await
            .map(Response::new)
    }

    async fn upload_calibration_profile(
        &self,
        request: Request<CalibrationProfile>,
    ) -> Result<Response<()>, Status> {
        let profile = request.into_inner();
        self.state
            .store_calibration_profile(&profile)
            .map_err(|error| {
                Status::internal(format!("failed to store calibration profile: {error}"))
            })?;

        let device_profile = daemon::calibration_profile_from_proto(&profile);
        self.controller
            .upload_calibration_profile(device_profile)
            .map_err(|error| {
                Status::unavailable(format!("cannot upload calibration profile: {error}"))
            })?;
        self.state.publish_log(
            LogSeverity::Info,
            format!(
                "calibration profile uploaded (shift_valid={})",
                profile.shift_valid
            ),
        );

        Ok(Response::new(()))
    }

    async fn download_calibration_profile(
        &self,
        _request: Request<()>,
    ) -> Result<Response<CalibrationProfile>, Status> {
        let profile = self.download_calibration_profile_from_device().await?;
        Ok(Response::new(profile))
    }

    async fn reset_device(&self, _request: Request<()>) -> Result<Response<()>, Status> {
        self.controller
            .reset_device()
            .map_err(|error| Status::unavailable(format!("cannot reset device: {error}")))?;
        Ok(Response::new(()))
    }
}

impl<C: ControllerEventSource + Clone> SpatialService<C> {
    fn wrap_receiver<T: Clone + Send + 'static>(
        recv: Receiver<T>,
    ) -> impl Stream<Item = Result<T, tonic::Status>> + Send + Sync + 'static {
        // A slow client may lag behind the device's report rate. Dropping that
        // report is preferable to ending the stream; telemetry keeps flowing
        // as soon as the receiver catches up.
        BroadcastStream::new(recv).filter_map(|item| match item {
            Ok(value) => Some(Ok(value)),
            Err(BroadcastStreamRecvError::Lagged(count)) => {
                tracing::warn!(count, "some reports were lost");
                None
            }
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
