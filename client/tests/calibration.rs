//! Tests for the orientation-module calibration protocol.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use client::{
    ControllerEventSource, FaultEvent, FaultRegistry, LogRegistry, daemon,
    grpc::contracts::{
        CalibrationProfile, CalibrationStatus, LogEntry, ModuleId, PositionHealth,
        PositionSystemState, spatial_controller_daemon_server::SpatialControllerDaemon,
    },
    profile,
    service::{DaemonState, SpatialService},
};
use docking::reports::{
    DeserializedReport, HidReport, HidReportPacket,
    calibration::{
        CalibrationFinished, CalibrationRequest, Module, Profile, ProfileReport, ProfileRequest,
        ProfileUpload, ResetRequest, Status as DeviceStatus,
    },
    deserialize_report,
    health::{Health as HealthReport, SystemState as HealthSystemState},
    nav::Rotation,
};
use tokio::sync::broadcast;
use tokio_stream::StreamExt;
use tonic::{Code, Request};

fn default_profile() -> Profile {
    Profile {
        tle_x: 0.1,
        tle_y: 0.2,
        tle_z: 0.3,
        mlx_x: 0.4,
        mlx_y: 0.5,
        mlx_z: 0.6,
        shift_d1: 2048.0,
        shift_d2: 2047.0,
        shift_d3: 2046.0,
        shift_d4: 2045.0,
        shift_d5: 2044.0,
        shift_valid: 1,
    }
}

#[derive(Clone)]
struct TestController {
    faults: FaultRegistry,
    rotation: broadcast::Sender<Rotation>,
    position: broadcast::Sender<docking::reports::nav::Position>,
    logs: LogRegistry,
    measurements: broadcast::Sender<docking::reports::nav::RawRotationMeasurements>,
    calibration: broadcast::Sender<CalibrationFinished>,
    profile: broadcast::Sender<Profile>,
    device_profile: Arc<Mutex<Profile>>,
    uploaded_profile: Arc<Mutex<Option<Profile>>>,
    health: broadcast::Sender<PositionHealth>,
    last_health: Arc<Mutex<Option<PositionHealth>>>,
    calibration_delay: Duration,
    calibration_status: DeviceStatus,
    send_completion: Arc<std::sync::atomic::AtomicBool>,
    calibration_requests: Arc<AtomicUsize>,
    shift_calibration_requests: Arc<AtomicUsize>,
    profile_requests: Arc<AtomicUsize>,
    reset_requests: Arc<AtomicUsize>,
}

impl Default for TestController {
    fn default() -> Self {
        Self {
            faults: FaultRegistry::default(),
            rotation: broadcast::Sender::new(1),
            position: broadcast::Sender::new(1),
            logs: LogRegistry::default(),
            measurements: broadcast::Sender::new(1),
            calibration: broadcast::Sender::new(4),
            profile: broadcast::Sender::new(4),
            device_profile: Arc::new(Mutex::new(default_profile())),
            uploaded_profile: Arc::new(Mutex::new(None)),
            health: broadcast::Sender::new(4),
            last_health: Arc::new(Mutex::new(None)),
            calibration_delay: Duration::from_millis(10),
            calibration_status: DeviceStatus::Success,
            send_completion: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            calibration_requests: Arc::new(AtomicUsize::new(0)),
            shift_calibration_requests: Arc::new(AtomicUsize::new(0)),
            profile_requests: Arc::new(AtomicUsize::new(0)),
            reset_requests: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl ControllerEventSource for TestController {
    fn subscribe_rotation(&self) -> broadcast::Receiver<Rotation> {
        self.rotation.subscribe()
    }
    fn subscribe_position(&self) -> broadcast::Receiver<docking::reports::nav::Position> {
        self.position.subscribe()
    }
    fn subscribe_logs(&self) -> broadcast::Receiver<LogEntry> {
        self.logs.subscribe()
    }
    fn last_log(&self) -> LogEntry {
        self.logs.last()
    }
    fn subscribe_rotation_measurements(
        &self,
    ) -> broadcast::Receiver<docking::reports::nav::RawRotationMeasurements> {
        self.measurements.subscribe()
    }
    fn subscribe_faults(&self) -> broadcast::Receiver<FaultEvent> {
        self.faults.subscribe()
    }
    fn active_faults(&self) -> Vec<FaultEvent> {
        self.faults.active()
    }
    fn subscribe_calibration(&self) -> broadcast::Receiver<CalibrationFinished> {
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
        self.calibration_requests.fetch_add(1, Ordering::SeqCst);
        if !self.send_completion.load(Ordering::Acquire) {
            return Ok(());
        }
        let tx = self.calibration.clone();
        let delay = self.calibration_delay;
        let status = self.calibration_status;
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = tx.send(CalibrationFinished::new(Module::Rotation, status));
        });
        Ok(())
    }
    fn request_shift_calibration(&self) -> Result<(), String> {
        self.shift_calibration_requests
            .fetch_add(1, Ordering::SeqCst);
        if !self.send_completion.load(Ordering::Acquire) {
            return Ok(());
        }
        let tx = self.calibration.clone();
        let delay = self.calibration_delay;
        let status = self.calibration_status;
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = tx.send(CalibrationFinished::new(Module::Position, status));
        });
        Ok(())
    }
    fn subscribe_calibration_profile(&self) -> broadcast::Receiver<Profile> {
        self.profile.subscribe()
    }
    fn upload_calibration_profile(&self, profile: Profile) -> Result<(), String> {
        *self
            .uploaded_profile
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(profile);
        *self
            .device_profile
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = profile;
        Ok(())
    }
    fn request_calibration_profile(&self) -> Result<(), String> {
        self.profile_requests.fetch_add(1, Ordering::SeqCst);
        let tx = self.profile.clone();
        let profile = *self
            .device_profile
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(5)).await;
            let _ = tx.send(profile);
        });
        Ok(())
    }
    fn reset_device(&self) -> Result<(), String> {
        self.reset_requests.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

static STATE_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn temp_profile_path(name: &str) -> PathBuf {
    std::env::temp_dir()
        .join(format!(
            "spatial-profile-test-{}-{}-{name}",
            std::process::id(),
            STATE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ))
        .join("calibration.pb")
}

fn cleanup_profile(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::remove_dir_all(parent);
    }
}

fn test_state(name: &str) -> (DaemonState, PathBuf) {
    let path = temp_profile_path(name);
    (DaemonState::with_profile_path(path.clone()), path)
}

#[test]
fn calibration_request_is_an_out_report() {
    let packet = HidReportPacket::from(CalibrationRequest::new(Module::Rotation));
    assert_eq!(packet.wire_bytes(), &[6, 0]);
    assert_eq!(<CalibrationRequest as HidReport>::REPORT_ID, 6);
    assert_eq!(<CalibrationFinished as HidReport>::REPORT_ID, 7);
}

#[test]
fn calibration_finished_report_round_trips() {
    let report = CalibrationFinished::new(Module::Rotation, DeviceStatus::Failed);
    let packet = HidReportPacket::from(report);
    let bytes = packet.wire_bytes();

    assert_eq!(bytes, &[7, 0, 1]);

    let decoded = match deserialize_report(bytes) {
        Some(DeserializedReport::CalibrationFinished(report)) => report,
        other => panic!("expected a calibration finished report, got {other:?}"),
    };
    assert_eq!(decoded, report);
    assert_eq!(decoded.module(), Ok(Module::Rotation));
    assert_eq!(decoded.status(), Ok(DeviceStatus::Failed));
}

#[test]
fn calibration_profile_reports_round_trip() {
    let profile = default_profile();

    let upload = HidReportPacket::from(ProfileUpload::from(profile));
    let upload_bytes = upload.wire_bytes();
    assert_eq!(upload_bytes.len(), 1 + 6 * 4 + 5 * 4 + 1);
    assert_eq!(upload_bytes[0], 8);

    let request = HidReportPacket::from(ProfileRequest::new());
    assert_eq!(request.wire_bytes(), &[9, 0]);

    let report_packet = HidReportPacket::from(ProfileReport::from(profile));
    let bytes = report_packet.wire_bytes();
    assert_eq!(bytes.len(), 1 + 6 * 4 + 5 * 4 + 1);
    assert_eq!(bytes[0], 10);
    assert_eq!(&upload_bytes[1..], &bytes[1..]);
    let report = match deserialize_report(bytes) {
        Some(DeserializedReport::ProfileReport(report)) => report,
        other => panic!("expected a calibration profile report, got {other:?}"),
    };
    assert_eq!(report.profile(), profile);

    let reset = HidReportPacket::from(ResetRequest::new());
    assert_eq!(reset.wire_bytes(), &[11, 0]);
}

#[test]
fn rotation_report_carries_quaternion() {
    let report = Rotation {
        rx: 1,
        ry: -2,
        rz: 3,
        qx: 0.5,
        qy: -0.5,
        qz: 0.5,
        qw: 0.5,
    };
    let packet = HidReportPacket::from(report);
    let bytes = packet.wire_bytes();
    assert_eq!(bytes.len(), 1 + 3 * 2 + 4 * 4);
    assert_eq!(bytes[0], 2);

    let decoded = match deserialize_report(bytes) {
        Some(DeserializedReport::Rotation(rotation)) => rotation,
        other => panic!("expected a rotation report, got {other:?}"),
    };
    assert_eq!((decoded.rx, decoded.ry, decoded.rz), (1, -2, 3));
    assert_eq!(
        (decoded.qx, decoded.qy, decoded.qz, decoded.qw),
        (0.5, -0.5, 0.5, 0.5)
    );
}

#[test]
fn raw_rotation_includes_the_quaternion() {
    let report = Rotation {
        rx: 1,
        ry: -2,
        rz: 3,
        qx: 0.5,
        qy: -0.5,
        qz: 0.5,
        qw: -0.5,
    };
    let raw = daemon::raw_rotation(report);
    assert_eq!((raw.raw_x, raw.raw_y, raw.raw_z), (1, -2, 3));
    let quat = raw.quat.expect("raw rotation should carry a quaternion");
    assert_eq!((quat.x, quat.y, quat.z, quat.w), (0.5, -0.5, 0.5, -0.5));
}

#[tokio::test]
async fn calibration_rpc_completes_when_the_device_reports_success() {
    let controller = TestController::default();
    let expected_profile = *controller
        .device_profile
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (state, path) = test_state("calibration");
    let service = SpatialService::new(state, controller.clone());

    let result = service
        .calibrate_orientation_module(Request::new(()))
        .await
        .unwrap()
        .into_inner();

    assert_eq!(result.module, ModuleId::Rotation as i32);
    assert_eq!(result.status, CalibrationStatus::Success as i32);
    assert_eq!(controller.calibration_requests.load(Ordering::SeqCst), 1);
    assert_eq!(controller.profile_requests.load(Ordering::SeqCst), 1);

    let stored = profile::load_profile_from(&path)
        .unwrap()
        .expect("calibration should store the downloaded profile");
    assert_eq!(
        stored,
        daemon::calibration_profile_to_proto(&expected_profile)
    );
    cleanup_profile(&path);
}

#[tokio::test]
async fn concurrent_calibration_calls_are_rejected() {
    let controller = TestController {
        calibration_delay: Duration::from_millis(100),
        ..Default::default()
    };
    let (state, path) = test_state("concurrent");
    let service = SpatialService::new(state, controller.clone());

    let (first, second) = tokio::join!(
        service.calibrate_orientation_module(Request::new(())),
        service.calibrate_orientation_module(Request::new(())),
    );

    let results = [first, second];
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    let error = results.into_iter().find_map(Result::err).unwrap();
    assert_eq!(error.code(), Code::AlreadyExists);
    assert_eq!(controller.calibration_requests.load(Ordering::SeqCst), 1);

    // The slot is released once the first call finishes.
    let result = service
        .calibrate_orientation_module(Request::new(()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(result.status, CalibrationStatus::Success as i32);
    cleanup_profile(&path);
}

#[tokio::test]
async fn upload_calibration_profile_stores_and_replaces_the_profile() {
    let controller = TestController::default();
    let (state, path) = test_state("upload");
    let service = SpatialService::new(state, controller.clone());

    let first = CalibrationProfile {
        tle_x: 1.0,
        tle_y: 2.0,
        tle_z: 3.0,
        mlx_x: 4.0,
        mlx_y: 5.0,
        mlx_z: 6.0,
        ..Default::default()
    };
    service
        .upload_calibration_profile(Request::new(first))
        .await
        .unwrap();

    assert_eq!(profile::load_profile_from(&path).unwrap(), Some(first));
    let uploaded = *controller
        .uploaded_profile
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert_eq!(
        daemon::calibration_profile_to_proto(&uploaded.unwrap()),
        first
    );

    let second = CalibrationProfile {
        tle_x: -1.0,
        tle_y: -2.0,
        tle_z: -3.0,
        mlx_x: -4.0,
        mlx_y: -5.0,
        mlx_z: -6.0,
        shift_d1: 2048.0,
        shift_d2: 2047.0,
        shift_d3: 2046.0,
        shift_d4: 2045.0,
        shift_d5: 2044.0,
        shift_valid: true,
    };
    service
        .upload_calibration_profile(Request::new(second))
        .await
        .unwrap();

    assert_eq!(profile::load_profile_from(&path).unwrap(), Some(second));
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1,
        "replacing the profile must not leave temporary files behind"
    );
    cleanup_profile(&path);
}

#[tokio::test]
async fn download_calibration_profile_returns_the_device_profile() {
    let controller = TestController::default();
    let device_profile = Profile {
        tle_x: -0.5,
        tle_y: 0.25,
        tle_z: 1.5,
        mlx_x: 2.5,
        mlx_y: -3.5,
        mlx_z: 4.5,
        shift_d1: 2048.0,
        shift_d2: 2047.0,
        shift_d3: 2046.0,
        shift_d4: 2045.0,
        shift_d5: 2044.0,
        shift_valid: 1,
    };
    *controller
        .device_profile
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = device_profile;

    let (state, path) = test_state("download");
    let service = SpatialService::new(state, controller.clone());

    let profile = service
        .download_calibration_profile(Request::new(()))
        .await
        .unwrap()
        .into_inner();

    assert_eq!(
        profile,
        daemon::calibration_profile_to_proto(&device_profile)
    );
    assert_eq!(controller.profile_requests.load(Ordering::SeqCst), 1);
    cleanup_profile(&path);
}

#[tokio::test]
async fn reset_device_forwards_the_request() {
    let controller = TestController::default();
    let (state, path) = test_state("reset");
    let service = SpatialService::new(state, controller.clone());

    service.reset_device(Request::new(())).await.unwrap();

    assert_eq!(controller.reset_requests.load(Ordering::SeqCst), 1);
    cleanup_profile(&path);
}

#[tokio::test]
async fn shift_module_calibration_completes_and_refreshes_profile() {
    let controller = TestController::default();
    let expected_profile = *controller
        .device_profile
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (state, path) = test_state("shift");
    let service = SpatialService::new(state, controller.clone());

    let result = service
        .calibrate_shift_module(Request::new(()))
        .await
        .unwrap()
        .into_inner();

    assert_eq!(result.module, ModuleId::Position as i32);
    assert_eq!(result.status, CalibrationStatus::Success as i32);
    assert_eq!(
        controller.shift_calibration_requests.load(Ordering::SeqCst),
        1
    );
    assert_eq!(controller.calibration_requests.load(Ordering::SeqCst), 0);
    assert_eq!(controller.profile_requests.load(Ordering::SeqCst), 1);

    let stored = profile::load_profile_from(&path)
        .unwrap()
        .expect("shift calibration should store the downloaded profile");
    assert_eq!(
        stored,
        daemon::calibration_profile_to_proto(&expected_profile)
    );
    assert!(stored.shift_valid);
    assert_eq!(stored.shift_d1, 2048.0);
    cleanup_profile(&path);
}

#[test]
fn calibration_profile_round_trips_shift_fields() {
    let profile = default_profile();
    let proto = daemon::calibration_profile_to_proto(&profile);
    assert!(proto.shift_valid);
    assert_eq!(proto.shift_d5, 2044.0);
    assert_eq!(daemon::calibration_profile_from_proto(&proto), profile);

    let old = CalibrationProfile {
        tle_x: 1.0,
        ..Default::default()
    };
    let converted = daemon::calibration_profile_from_proto(&old);
    assert!(!converted.shift_is_valid());
    let shift_d1 = converted.shift_d1;
    assert_eq!(shift_d1, 0.0);
}

#[test]
fn health_report_round_trips_with_masks() {
    let report = HealthReport::new(
        HealthSystemState::Degraded,
        0b00001,
        0b00010,
        0b00100,
        0b01000,
        true,
    );
    let packet = HidReportPacket::from(report);
    let bytes = packet.wire_bytes();
    assert_eq!(bytes.len(), 1 + 6);
    assert_eq!(bytes[0], 12);

    let decoded = match deserialize_report(bytes) {
        Some(DeserializedReport::Health(report)) => report,
        other => panic!("expected a health report, got {other:?}"),
    };
    assert_eq!(decoded, report);
    assert_eq!(decoded.system(), Ok(HealthSystemState::Degraded));
    assert_eq!(decoded.fault_mask, 0b00001);
    assert_eq!(decoded.suspect_mask, 0b00010);
    assert_eq!(decoded.saturated_mask, 0b00100);
    assert_eq!(decoded.sustained_saturation_mask, 0b01000);
    assert!(decoded.is_verified());
}

#[tokio::test]
async fn shift_calibration_failure_keeps_old_profile_and_refreshes() {
    let controller = TestController {
        calibration_status: DeviceStatus::Failed,
        ..Default::default()
    };
    let expected_profile = *controller
        .device_profile
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (state, path) = test_state("shift-failure");
    let service = SpatialService::new(state, controller.clone());

    let result = service
        .calibrate_shift_module(Request::new(()))
        .await
        .unwrap()
        .into_inner();

    assert_eq!(result.module, ModuleId::Position as i32);
    assert_eq!(result.status, CalibrationStatus::Failed as i32);
    assert_eq!(controller.profile_requests.load(Ordering::SeqCst), 1);
    let stored = profile::load_profile_from(&path)
        .unwrap()
        .expect("a finished failed calibration still refreshes the profile");
    assert_eq!(
        stored,
        daemon::calibration_profile_to_proto(&expected_profile)
    );
    cleanup_profile(&path);
}

#[tokio::test]
async fn shift_calibration_times_out_and_releases_the_slot() {
    let controller = TestController::default();
    controller.send_completion.store(false, Ordering::Release);
    let (state, path) = test_state("shift-timeout");
    let state = state.with_calibration_timeout(Duration::from_millis(100));
    let service = SpatialService::new(state, controller.clone());

    let error = service
        .calibrate_shift_module(Request::new(()))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::DeadlineExceeded);
    assert_eq!(controller.profile_requests.load(Ordering::SeqCst), 0);

    // The single-calibration slot must be released after the timeout.
    controller.send_completion.store(true, Ordering::Release);
    let result = service
        .calibrate_shift_module(Request::new(()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(result.status, CalibrationStatus::Success as i32);
    cleanup_profile(&path);
}

#[tokio::test]
async fn concurrent_orientation_and_shift_calibrations_are_rejected() {
    let controller = TestController {
        calibration_delay: Duration::from_millis(100),
        ..Default::default()
    };
    let (state, path) = test_state("concurrent-modules");
    let service = SpatialService::new(state, controller.clone());

    let (rotation, position) = tokio::join!(
        service.calibrate_orientation_module(Request::new(())),
        service.calibrate_shift_module(Request::new(())),
    );
    let results = [rotation, position];
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    let error = results.into_iter().find_map(Result::err).unwrap();
    assert_eq!(error.code(), Code::AlreadyExists);
    cleanup_profile(&path);
}

#[tokio::test]
async fn watch_position_health_sends_snapshot_then_updates() {
    let controller = TestController::default();
    let snapshot = PositionHealth {
        state: PositionSystemState::Degraded as i32,
        fault_mask: 1,
        suspect_mask: 2,
        saturated_mask: 4,
        sustained_saturation_mask: 8,
        verified: true,
    };
    *controller
        .last_health
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(snapshot);
    let (state, path) = test_state("health");
    let service = SpatialService::new(state, controller.clone());

    let mut stream = service
        .watch_position_health(Request::new(()))
        .await
        .unwrap()
        .into_inner();
    let first = tokio::time::timeout(Duration::from_secs(1), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(first, snapshot);

    let update = PositionHealth {
        state: PositionSystemState::Running as i32,
        fault_mask: 0,
        ..snapshot
    };
    controller.health.send(update).unwrap();
    let second = tokio::time::timeout(Duration::from_secs(1), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(second, update);
    cleanup_profile(&path);
}
