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
        CalibrationProfile, CalibrationStatus, LogEntry, ModuleId,
        spatial_controller_daemon_server::SpatialControllerDaemon,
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
    nav::Rotation,
};
use tokio::sync::broadcast;
use tonic::{Code, Request};

fn default_profile() -> Profile {
    Profile {
        tle_x: 0.1,
        tle_y: 0.2,
        tle_z: 0.3,
        mlx_x: 0.4,
        mlx_y: 0.5,
        mlx_z: 0.6,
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
    calibration_delay: Duration,
    calibration_requests: Arc<AtomicUsize>,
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
            calibration_delay: Duration::from_millis(10),
            calibration_requests: Arc::new(AtomicUsize::new(0)),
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
    fn request_calibration(&self) -> Result<(), String> {
        self.calibration_requests.fetch_add(1, Ordering::SeqCst);
        let tx = self.calibration.clone();
        let delay = self.calibration_delay;
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = tx.send(CalibrationFinished::new(
                Module::Rotation,
                DeviceStatus::Success,
            ));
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
    assert_eq!(upload_bytes.len(), 1 + 6 * 4);
    assert_eq!(upload_bytes[0], 8);

    let request = HidReportPacket::from(ProfileRequest::new());
    assert_eq!(request.wire_bytes(), &[9, 0]);

    let report_packet = HidReportPacket::from(ProfileReport::from(profile));
    let bytes = report_packet.wire_bytes();
    assert_eq!(bytes.len(), 1 + 6 * 4);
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
async fn shift_module_calibration_is_an_unimplemented_stub() {
    let controller = TestController::default();
    let (state, path) = test_state("shift");
    let service = SpatialService::new(state, controller);

    let error = service
        .calibrate_shift_module(Request::new(()))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::Unimplemented);
    cleanup_profile(&path);
}
