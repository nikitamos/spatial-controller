pub mod daemon;
pub mod logs;
pub mod mock;
pub mod profile;
pub mod service;

/// Default Unix domain socket path used by the daemon and its clients.
pub const DEFAULT_SOCKET_PATH: &str = "\0spatial-daemon";

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::grpc::contracts::{PositionHealth, PositionSystemState};
use docking::reports::{
    DeserializedReport, HidReport, HidReportPacket, REPORT_BUFFER_SIZE, calibration,
    deserialize_report,
    fault::{Fault, State as FaultState},
    health::{Health as HealthReport, SystemState as HealthSystemState},
    nav::{Position, RawRotationMeasurements, Rotation},
};
use hidapi::{HidApi, HidDevice, HidError};
use tokio::sync::broadcast;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::EnvFilter;

use crate::grpc::contracts::{LogEntry, LogSeverity};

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

/// A fault transition together with the host time it was observed at.
#[derive(Clone, Debug)]
pub struct FaultEvent {
    pub fault: Fault,
    pub timestamp_micros: u64,
}

/// Latch of the faults that are currently active on the device.
///
/// The device reports state changes (and repeats active faults as a heartbeat),
/// so the daemon keeps the active set to answer a state query without waiting
/// for a transition.
#[derive(Clone, Debug)]
pub struct FaultRegistry {
    events: broadcast::Sender<FaultEvent>,
    active: Arc<Mutex<BTreeMap<(u8, u8), FaultEvent>>>,
}

impl Default for FaultRegistry {
    fn default() -> Self {
        Self {
            events: broadcast::Sender::new(16),
            active: Arc::default(),
        }
    }
}

impl FaultRegistry {
    pub fn subscribe(&self) -> broadcast::Receiver<FaultEvent> {
        self.events.subscribe()
    }

    /// The currently active faults, ordered by module and sensor.
    pub fn active(&self) -> Vec<FaultEvent> {
        self.active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Latch a fault report and publish the transition.
    ///
    /// Returns `false` when the report does not change the latched state, e.g.
    /// when the device repeats the fault it has already reported.
    pub fn publish(&self, fault: Fault) -> bool {
        let event = FaultEvent {
            fault,
            timestamp_micros: timestamp_micros(),
        };
        let key = (fault.module, fault.sensor);
        let changed = {
            let mut active = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            if fault.is_active() {
                match active.get(&key) {
                    Some(previous) if previous.fault.kind == fault.kind => false,
                    _ => {
                        active.insert(key, event.clone());
                        true
                    }
                }
            } else {
                active.remove(&key).is_some()
            }
        };

        if changed {
            // An error only means that no one is subscribed, which is fine.
            let _ = self.events.send(event);
        }

        changed
    }

    /// Forget every latched fault, publishing a clear for each.
    ///
    /// Called when the device goes away: its fault state cannot be observed
    /// while it is disconnected, and keeping the old faults latched would
    /// present stale data. A device that is still faulted re-announces its
    /// faults when it reconnects.
    pub fn clear_all(&self) {
        let latched = {
            let mut active = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            core::mem::take(&mut *active)
        };

        for (_, event) in latched {
            let mut fault = event.fault;
            fault.state = FaultState::Cleared.wire();

            let _ = self.events.send(FaultEvent {
                fault,
                timestamp_micros: timestamp_micros(),
            });
        }
    }
}

/// Host time, microseconds since the Unix epoch.
pub fn timestamp_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros() as u64)
        .unwrap_or(0)
}

/// Format the current host time the way log entries are timestamped.
pub fn now_timestamp() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);

    format!("t={millis}ms")
}

/// Origin used for entries generated by the host daemon itself.
pub const DAEMON_LOG_ORIGIN: &str = "host-daemon";

/// Broadcasts log entries and remembers the most recent one.
///
/// Device logs collected from the firmware and daemon startup messages share
/// this registry, so `WatchLogs` streams new entries while `LastLog` can answer
/// a snapshot without an active subscription.
#[derive(Clone, Debug)]
pub struct LogRegistry {
    events: broadcast::Sender<LogEntry>,
    last: Arc<Mutex<LogEntry>>,
}

impl Default for LogRegistry {
    fn default() -> Self {
        let last = LogEntry {
            content: "spatial daemon started".to_owned(),
            origin: DAEMON_LOG_ORIGIN.to_owned(),
            severity: LogSeverity::Info as i32,
            timestamp: now_timestamp(),
        };

        Self {
            events: broadcast::Sender::new(128),
            last: Arc::new(Mutex::new(last)),
        }
    }
}

impl LogRegistry {
    /// Subscribe to entries published from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<LogEntry> {
        self.events.subscribe()
    }

    /// Return the most recent log entry.
    pub fn last(&self) -> LogEntry {
        self.last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Remember the entry as the latest one and publish it to subscribers.
    pub fn publish(&self, entry: LogEntry) {
        {
            let mut last = self
                .last
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *last = entry.clone();
        }

        // An error only means that no one is subscribed, which is fine.
        let _ = self.events.send(entry);
    }
}

#[derive(Debug)]
enum ControllerCommand {
    CalibrateOrientationModule,
    CalibrateShiftModule,
    UploadCalibrationProfile(calibration::Profile),
    DownloadCalibrationProfile,
    ResetDevice,
}

#[derive(Clone, Debug)]
pub struct ControllerHandle {
    rotation: broadcast::Sender<Rotation>,
    position: broadcast::Sender<Position>,
    logs: LogRegistry,
    rot_mes: broadcast::Sender<RawRotationMeasurements>,
    faults: FaultRegistry,
    calibration: broadcast::Sender<calibration::CalibrationFinished>,
    calibration_profile: broadcast::Sender<calibration::Profile>,
    health: broadcast::Sender<PositionHealth>,
    last_health: Arc<Mutex<Option<PositionHealth>>>,
    commands: std::sync::mpsc::Sender<ControllerCommand>,
    connected: Arc<AtomicBool>,
}

pub trait ControllerEventSource: Send + Sync + 'static {
    fn subscribe_rotation(&self) -> broadcast::Receiver<Rotation>;
    fn subscribe_position(&self) -> broadcast::Receiver<Position>;
    fn subscribe_logs(&self) -> broadcast::Receiver<LogEntry>;
    /// Return the most recent log entry.
    fn last_log(&self) -> LogEntry;
    /// Publish a daemon-generated entry to the shared log registry.
    fn publish_log(&self, _entry: LogEntry) {}
    fn subscribe_rotation_measurements(&self) -> broadcast::Receiver<RawRotationMeasurements>;
    fn subscribe_faults(&self) -> broadcast::Receiver<FaultEvent>;
    /// Snapshot of the faults that are active right now.
    fn active_faults(&self) -> Vec<FaultEvent>;
    /// Completion reports of module calibration runs.
    fn subscribe_calibration(&self) -> broadcast::Receiver<calibration::CalibrationFinished>;
    /// Stream of position-module health updates.
    fn subscribe_position_health(&self) -> broadcast::Receiver<PositionHealth> {
        let (_sender, receiver) = broadcast::channel(1);
        receiver
    }
    /// The most recently reported position-module health, if any.
    fn position_health(&self) -> Option<PositionHealth> {
        None
    }
    /// Ask the controller to start an orientation module calibration.
    fn request_calibration(&self) -> Result<(), String>;
    /// Ask the controller to start a shift/position module calibration.
    fn request_shift_calibration(&self) -> Result<(), String> {
        Err("shift calibration is not supported by this controller".to_owned())
    }

    /// Calibration profiles received from the device.
    fn subscribe_calibration_profile(&self) -> broadcast::Receiver<calibration::Profile> {
        let (_sender, receiver) = broadcast::channel(1);
        receiver
    }
    /// Send a calibration profile to the device.
    fn upload_calibration_profile(&self, _profile: calibration::Profile) -> Result<(), String> {
        Err("calibration profile upload is not supported by this controller".to_owned())
    }
    /// Ask the device to report its current calibration profile.
    fn request_calibration_profile(&self) -> Result<(), String> {
        Err("calibration profile download is not supported by this controller".to_owned())
    }
    /// Ask the device to reset itself.
    fn reset_device(&self) -> Result<(), String> {
        Err("device reset is not supported by this controller".to_owned())
    }
}

impl ControllerEventSource for ControllerHandle {
    fn subscribe_rotation(&self) -> broadcast::Receiver<Rotation> {
        self.rotation.subscribe()
    }
    fn subscribe_position(&self) -> broadcast::Receiver<Position> {
        self.position.subscribe()
    }
    fn subscribe_logs(&self) -> broadcast::Receiver<LogEntry> {
        self.logs.subscribe()
    }
    fn last_log(&self) -> LogEntry {
        self.logs.last()
    }
    fn publish_log(&self, entry: LogEntry) {
        self.logs.publish(entry);
    }
    fn subscribe_rotation_measurements(&self) -> broadcast::Receiver<RawRotationMeasurements> {
        self.rot_mes.subscribe()
    }
    fn subscribe_faults(&self) -> broadcast::Receiver<FaultEvent> {
        self.faults.subscribe()
    }
    fn active_faults(&self) -> Vec<FaultEvent> {
        self.faults.active()
    }
    fn subscribe_calibration(&self) -> broadcast::Receiver<calibration::CalibrationFinished> {
        self.calibration.subscribe()
    }
    fn subscribe_position_health(&self) -> broadcast::Receiver<PositionHealth> {
        self.health.subscribe()
    }
    fn position_health(&self) -> Option<PositionHealth> {
        *self
            .last_health
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
    fn request_calibration(&self) -> Result<(), String> {
        self.queue_command(ControllerCommand::CalibrateOrientationModule)
    }
    fn request_shift_calibration(&self) -> Result<(), String> {
        self.queue_command(ControllerCommand::CalibrateShiftModule)
    }
    fn subscribe_calibration_profile(&self) -> broadcast::Receiver<calibration::Profile> {
        self.calibration_profile.subscribe()
    }
    fn upload_calibration_profile(&self, profile: calibration::Profile) -> Result<(), String> {
        self.queue_command(ControllerCommand::UploadCalibrationProfile(profile))
    }
    fn request_calibration_profile(&self) -> Result<(), String> {
        self.queue_command(ControllerCommand::DownloadCalibrationProfile)
    }
    fn reset_device(&self) -> Result<(), String> {
        self.queue_command(ControllerCommand::ResetDevice)
    }
}

impl ControllerHandle {
    /// Shared log registry fed by the daemon's device log collector.
    pub fn log_registry(&self) -> LogRegistry {
        self.logs.clone()
    }

    fn queue_command(&self, command: ControllerCommand) -> Result<(), String> {
        if !self.connected.load(Ordering::Acquire) {
            return Err("device is not connected".to_owned());
        }
        self.commands
            .send(command)
            .map_err(|_| "controller thread is not running".to_owned())
    }
}

pub struct Controller {
    rotation: broadcast::Sender<Rotation>,
    position: broadcast::Sender<Position>,
    rot_mes: broadcast::Sender<RawRotationMeasurements>,
    faults: FaultRegistry,
    calibration: broadcast::Sender<calibration::CalibrationFinished>,
    calibration_profile: broadcast::Sender<calibration::Profile>,
    health: broadcast::Sender<PositionHealth>,
    last_health: Arc<Mutex<Option<PositionHealth>>>,
    commands: std::sync::mpsc::Receiver<ControllerCommand>,
    connected: Arc<AtomicBool>,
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
        let (commands, command_rx) = std::sync::mpsc::channel();
        let connected = Arc::new(AtomicBool::new(false));
        let health = broadcast::Sender::new(4);
        let last_health = Arc::new(Mutex::new(None));
        let logs = LogRegistry::default();
        let controller = Self {
            rotation: broadcast::Sender::new(4),
            position: broadcast::Sender::new(4),
            rot_mes: broadcast::Sender::new(4),
            faults: FaultRegistry::default(),
            calibration: broadcast::Sender::new(4),
            calibration_profile: broadcast::Sender::new(4),
            health,
            last_health,
            commands: command_rx,
            connected: connected.clone(),
            hidapi,
            device: None,
        };
        let handle = ControllerHandle {
            rotation: controller.rotation.clone(),
            position: controller.position.clone(),
            rot_mes: controller.rot_mes.clone(),
            logs,
            faults: controller.faults.clone(),
            calibration: controller.calibration.clone(),
            calibration_profile: controller.calibration_profile.clone(),
            health: controller.health.clone(),
            last_health: controller.last_health.clone(),
            commands,
            connected,
        };

        Ok((
            handle,
            std::thread::spawn(move || controller.serve_impl(interval)),
        ))
    }

    fn write_report<T: HidReport>(&self, report: T) {
        let Some(device) = &self.device else {
            tracing::warn!("output report requested but no device is connected");
            return;
        };
        let packet = HidReportPacket::from(report);
        if let Err(error) = device.write(packet.wire_bytes()) {
            tracing::error!(
                error = %error,
                report = core::any::type_name::<T>(),
                "failed to send output report"
            );
        }
    }

    fn handle_commands(&mut self) {
        while let Ok(command) = self.commands.try_recv() {
            match command {
                ControllerCommand::CalibrateOrientationModule => {
                    self.write_report(calibration::CalibrationRequest::new(
                        calibration::Module::Rotation,
                    ));
                }
                ControllerCommand::CalibrateShiftModule => {
                    self.write_report(calibration::CalibrationRequest::new(
                        calibration::Module::Position,
                    ));
                }
                ControllerCommand::UploadCalibrationProfile(profile) => {
                    self.write_report(calibration::ProfileUpload::from(profile));
                }
                ControllerCommand::DownloadCalibrationProfile => {
                    self.write_report(calibration::ProfileRequest::new());
                }
                ControllerCommand::ResetDevice => {
                    self.write_report(calibration::ResetRequest::new());
                }
            }
        }
    }

    /// Upload the stored calibration profile after the device connects.
    fn upload_stored_profile(&self) {
        let profile = match crate::profile::load_calibration_profile() {
            Ok(Some(profile)) => profile,
            Ok(None) => return,
            Err(error) => {
                tracing::error!(error = %error, "failed to load stored calibration profile");
                return;
            }
        };

        let profile = crate::daemon::calibration_profile_from_proto(&profile);
        self.write_report(calibration::ProfileUpload::from(profile));
        tracing::info!("uploaded stored calibration profile");
    }

    #[tracing::instrument(name = "hid_listener", skip(self, interval))]
    fn serve_impl(mut self, interval: Duration) {
        const MIN_RETRY: Duration = Duration::from_millis(50);
        const MAX_RETRY: Duration = Duration::from_millis(500);
        let base_retry = interval.clamp(MIN_RETRY, MAX_RETRY);
        let mut retry = base_retry;
        loop {
            if !self.try_open() {
                // Polling the USB bus at report rate while no device is
                // attached burns CPU. Back off to 500 ms; a newly connected
                // device is still picked up within a second.
                std::thread::sleep(retry);
                retry = (retry * 2).min(MAX_RETRY);
                continue;
            }
            retry = base_retry;

            self.handle_commands();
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
                    DeserializedReport::Fault(fault) => {
                        self.faults.publish(fault);
                        match (fault.module(), fault.kind()) {
                            (Ok(module), Ok(kind)) => tracing::warn!(
                                ?module,
                                sensor = fault.sensor,
                                ?kind,
                                active = fault.is_active(),
                                "device fault"
                            ),
                            _ => tracing::warn!(
                                module = fault.module,
                                sensor = fault.sensor,
                                kind = fault.kind,
                                state = fault.state,
                                "device fault with unknown identifier"
                            ),
                        }
                    }
                    DeserializedReport::CalibrationFinished(finished) => {
                        tracing::info!(?finished, "calibration finished");
                        let _ = self.calibration.send(finished);
                    }
                    DeserializedReport::ProfileReport(report) => {
                        let profile = report.profile();
                        tracing::info!("calibration profile received from device");
                        let _ = self.calibration_profile.send(profile);
                    }
                    DeserializedReport::Buttons(buttons) => {
                        // Bit i corresponds to button i on the device. Logging
                        // it is enough for the daemon; never panic on a valid
                        // input report from the firmware.
                        let bits = buttons.0;
                        tracing::debug!(bits, "device buttons");
                    }
                    DeserializedReport::Health(report) => {
                        let health = position_health_to_proto(&report);
                        tracing::debug!(?health, "position module health");
                        *self
                            .last_health
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(health);
                        let _ = self.health.send(health);
                    }
                },
                Err(Error::ReportDescriptor) => {
                    tracing::error!("invalid report descriptor");
                    std::thread::sleep(retry);
                    retry = (retry * 2).min(MAX_RETRY);
                    self.device = None;
                }
                Err(Error::NoDevice | Error::HidApi(HidError::HidApiError { .. })) => {
                    // device probably disconnected
                    tracing::info!("device disconnected");
                    self.device = None;
                    self.connected.store(false, Ordering::Release);
                    self.faults.clear_all();
                    std::thread::sleep(retry);
                    retry = (retry * 2).min(MAX_RETRY);
                }
                Err(Error::HidApi(error)) => {
                    tracing::error!(error=%error, "device communication failed");
                    std::thread::sleep(retry);
                    retry = (retry * 2).min(MAX_RETRY);
                }
            }
        }
    }
    fn try_open(&mut self) -> bool {
        if self.device.is_none() {
            self.device = self.hidapi.open(0xC0DE, 0xCAFE).ok();
            if self.device.is_some() {
                tracing::info!("device connected");
                self.upload_stored_profile();
            }
        }
        let connected = self.device.is_some();
        self.connected.store(connected, Ordering::Release);
        connected
    }
}

pub mod grpc {
    pub mod contracts {
        include!(concat!(env!("OUT_DIR"), "/some.spatial.daemon.rs"));
    }
}

fn position_health_to_proto(report: &HealthReport) -> PositionHealth {
    let state = match report.system() {
        Ok(HealthSystemState::Init) => PositionSystemState::Init,
        Ok(HealthSystemState::Running) => PositionSystemState::Running,
        Ok(HealthSystemState::Degraded) => PositionSystemState::Degraded,
        Ok(HealthSystemState::Failed) => PositionSystemState::Failed,
        Err(_) => PositionSystemState::Unspecified,
    };
    PositionHealth {
        state: state as i32,
        fault_mask: report.fault_mask as u32,
        suspect_mask: report.suspect_mask as u32,
        saturated_mask: report.saturated_mask as u32,
        sustained_saturation_mask: report.sustained_saturation_mask as u32,
        verified: report.is_verified(),
    }
}

/// Initializes the [`tracing_subscriber`] from environment
pub fn init_tracing() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::builder()
                .with_default_directive(LevelFilter::INFO.into())
                .from_env_lossy(),
        )
        .init();
}
