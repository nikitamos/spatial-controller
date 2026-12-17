//! Tests for the orientation-module calibration protocol.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use client::{
    ControllerEventSource, FaultEvent, FaultRegistry,
    grpc::contracts::{
        CalibrationStatus, ModuleId, spatial_controller_daemon_server::SpatialControllerDaemon,
    },
    service::{DaemonState, SpatialService},
};
use docking::reports::{
    DeserializedReport, HidReport, HidReportPacket,
    calibration::{CalibrationFinished, CalibrationRequest, Module, Status as DeviceStatus},
    deserialize_report,
};
use tokio::sync::broadcast;
use tonic::{Code, Request};

#[derive(Clone)]
struct TestController {
    faults: FaultRegistry,
    rotation: broadcast::Sender<docking::reports::nav::Rotation>,
    position: broadcast::Sender<docking::reports::nav::Position>,
    log: broadcast::Sender<()>,
    measurements: broadcast::Sender<docking::reports::nav::RawRotationMeasurements>,
    calibration: broadcast::Sender<CalibrationFinished>,
    calibration_delay: Duration,
    calibration_requests: Arc<AtomicUsize>,
}

impl Default for TestController {
    fn default() -> Self {
        Self {
            faults: FaultRegistry::default(),
            rotation: broadcast::Sender::new(1),
            position: broadcast::Sender::new(1),
            log: broadcast::Sender::new(1),
            measurements: broadcast::Sender::new(1),
            calibration: broadcast::Sender::new(4),
            calibration_delay: Duration::from_millis(10),
            calibration_requests: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl ControllerEventSource for TestController {
    fn subscribe_rotation(&self) -> broadcast::Receiver<docking::reports::nav::Rotation> {
        self.rotation.subscribe()
    }
    fn subscribe_position(&self) -> broadcast::Receiver<docking::reports::nav::Position> {
        self.position.subscribe()
    }
    fn subscribe_logs(&self) -> broadcast::Receiver<()> {
        self.log.subscribe()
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

#[tokio::test]
async fn calibration_rpc_completes_when_the_device_reports_success() {
    let controller = TestController::default();
    let service = SpatialService::new(DaemonState::new(), controller.clone());

    let result = service
        .calibrate_orientation_module(Request::new(()))
        .await
        .unwrap()
        .into_inner();

    assert_eq!(result.module, ModuleId::Rotation as i32);
    assert_eq!(result.status, CalibrationStatus::Success as i32);
    assert_eq!(controller.calibration_requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn concurrent_calibration_calls_are_rejected() {
    let controller = TestController {
        calibration_delay: Duration::from_millis(100),
        ..Default::default()
    };
    let service = SpatialService::new(DaemonState::new(), controller.clone());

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
}
