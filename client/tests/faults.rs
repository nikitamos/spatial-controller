//! Tests for the fault reporting path: HID report decoding, daemon latching and
//! the gRPC representation.

use client::{
    ControllerEventSource, FaultEvent, FaultRegistry, LogRegistry, daemon,
    grpc::contracts::{
        FaultFilter, FaultKind, LogEntry, LogFilter, LogSeverity, ModuleId, RotationSensorId,
        fault, spatial_controller_daemon_server::SpatialControllerDaemon,
    },
    service::{DaemonState, SpatialService},
};
use docking::reports::{
    DeserializedReport, HidReport, REPORT_BUFFER_SIZE, deserialize_report,
    fault::{Fault, Kind, Module, RotationSensor},
};
use tokio_stream::StreamExt;
use tonic::Request;

fn decode(fault: Fault) -> Fault {
    let mut buffer = [0u8; REPORT_BUFFER_SIZE];
    // The first byte on the wire is the report ID.
    buffer[0] = <Fault as HidReport>::REPORT_ID;
    buffer[1] = fault.module;
    buffer[2] = fault.sensor;
    buffer[3] = fault.kind;
    buffer[4] = fault.state;

    match deserialize_report(&buffer[..5]) {
        Some(DeserializedReport::Fault(fault)) => fault,
        other => panic!("expected a fault report, got {other:?}"),
    }
}

#[test]
fn fault_report_is_decoded_from_the_wire() {
    let report = Fault::raised(
        Module::Rotation,
        RotationSensor::Mlx90393.wire(),
        Kind::InvalidData,
    );
    let decoded = decode(report);

    assert_eq!(decoded, report);
    assert_eq!(decoded.module(), Ok(Module::Rotation));
    assert_eq!(decoded.kind(), Ok(Kind::InvalidData));
    assert!(decoded.is_active());
}

#[test]
fn registry_latches_transitions_and_deduplicates_repeats() {
    let registry = FaultRegistry::default();
    let mut events = registry.subscribe();

    let raised = Fault::raised(
        Module::Rotation,
        RotationSensor::Tle493d.wire(),
        Kind::OutOfRange,
    );

    // A raise is published and latched.
    assert!(registry.publish(raised));
    assert_eq!(registry.active().len(), 1);
    assert_eq!(events.try_recv().unwrap().fault, raised);

    // A repeated raise changes nothing and produces no event.
    assert!(!registry.publish(raised));
    assert!(events.try_recv().is_err());

    // A change of kind is a new transition.
    let changed = Fault::raised(
        Module::Rotation,
        RotationSensor::Tle493d.wire(),
        Kind::InvalidData,
    );
    assert!(registry.publish(changed));
    assert_eq!(registry.active()[0].fault, changed);
    assert_eq!(events.try_recv().unwrap().fault, changed);

    // Clearing removes the fault and reports the kind that was active.
    let cleared = Fault::cleared(
        Module::Rotation,
        RotationSensor::Tle493d.wire(),
        Kind::InvalidData,
    );
    assert!(registry.publish(cleared));
    assert!(registry.active().is_empty());
    assert_eq!(events.try_recv().unwrap().fault, cleared);

    // Clearing an inactive fault is a no-op.
    assert!(!registry.publish(cleared));
    assert!(events.try_recv().is_err());
}

#[test]
fn registry_keeps_sensors_independent() {
    let registry = FaultRegistry::default();

    registry.publish(Fault::raised(
        Module::Rotation,
        RotationSensor::Tle493d.wire(),
        Kind::OutOfRange,
    ));
    registry.publish(Fault::raised(Module::Position, 3, Kind::InvalidData));

    let active = registry.active();
    assert_eq!(active.len(), 2);

    // Ordered by (module, sensor): rotation (0) before position (1).
    assert_eq!(active[0].fault.sensor, RotationSensor::Tle493d.wire());
    assert_eq!(active[1].fault.sensor, 3);
}

#[test]
fn registry_clear_all_publishes_a_clear_per_fault() {
    let registry = FaultRegistry::default();
    let mut events = registry.subscribe();

    registry.publish(Fault::raised(Module::Position, 1, Kind::OutOfRange));
    registry.publish(Fault::raised(
        Module::Rotation,
        RotationSensor::Mlx90393.wire(),
        Kind::InvalidData,
    ));
    assert!(events.try_recv().unwrap().fault.is_active());
    assert!(events.try_recv().unwrap().fault.is_active());

    registry.clear_all();
    assert!(registry.active().is_empty());

    let first = events.try_recv().unwrap();
    let second = events.try_recv().unwrap();
    assert!(!first.fault.is_active());
    assert!(!second.fault.is_active());
    // Cleared in (module, sensor) order: rotation before position.
    assert_eq!(first.fault.kind(), Ok(Kind::InvalidData));
    assert_eq!(second.fault.kind(), Ok(Kind::OutOfRange));

    // Nothing is published for an empty registry.
    registry.clear_all();
    assert!(events.try_recv().is_err());
}

#[test]
fn rotation_fault_maps_to_the_grpc_contract() {
    let event = FaultEvent {
        fault: Fault::raised(
            Module::Rotation,
            RotationSensor::Mlx90393.wire(),
            Kind::OutOfRange,
        ),
        timestamp_micros: 42,
    };

    let fault = daemon::fault(event);
    assert!(fault.active);
    assert_eq!(fault.timestamp_micros, 42);

    match fault.source {
        Some(fault::Source::Rotation(rotation)) => {
            assert_eq!(rotation.sensor, RotationSensorId::Mlx90393 as i32);
            assert_eq!(rotation.kind, FaultKind::SensorOutOfRange as i32);
        }
        other => panic!("expected a rotation fault, got {other:?}"),
    }
}

#[test]
fn position_fault_maps_to_the_grpc_contract() {
    let event = FaultEvent {
        fault: Fault::cleared(Module::Position, 5, Kind::InvalidData),
        timestamp_micros: 7,
    };

    let fault = daemon::fault(event);
    assert!(!fault.active);

    match fault.source {
        Some(fault::Source::Position(position)) => {
            assert_eq!(position.sensor, 5);
            assert_eq!(position.kind, FaultKind::InvalidData as i32);
        }
        other => panic!("expected a position fault, got {other:?}"),
    }
}

/// Test double for the device, with an empty measurement bus.
#[derive(Clone)]
struct TestController {
    faults: FaultRegistry,
    rotation: tokio::sync::broadcast::Sender<docking::reports::nav::Rotation>,
    position: tokio::sync::broadcast::Sender<docking::reports::nav::Position>,
    logs: LogRegistry,
    measurements: tokio::sync::broadcast::Sender<docking::reports::nav::RawRotationMeasurements>,
    calibration: tokio::sync::broadcast::Sender<docking::reports::calibration::CalibrationFinished>,
}

impl Default for TestController {
    fn default() -> Self {
        Self {
            faults: FaultRegistry::default(),
            rotation: tokio::sync::broadcast::Sender::new(1),
            position: tokio::sync::broadcast::Sender::new(1),
            logs: LogRegistry::default(),
            measurements: tokio::sync::broadcast::Sender::new(1),
            calibration: tokio::sync::broadcast::Sender::new(1),
        }
    }
}

impl ControllerEventSource for TestController {
    fn subscribe_rotation(
        &self,
    ) -> tokio::sync::broadcast::Receiver<docking::reports::nav::Rotation> {
        self.rotation.subscribe()
    }
    fn subscribe_position(
        &self,
    ) -> tokio::sync::broadcast::Receiver<docking::reports::nav::Position> {
        self.position.subscribe()
    }
    fn subscribe_logs(&self) -> tokio::sync::broadcast::Receiver<LogEntry> {
        self.logs.subscribe()
    }
    fn last_log(&self) -> LogEntry {
        self.logs.last()
    }
    fn subscribe_rotation_measurements(
        &self,
    ) -> tokio::sync::broadcast::Receiver<docking::reports::nav::RawRotationMeasurements> {
        self.measurements.subscribe()
    }
    fn subscribe_faults(&self) -> tokio::sync::broadcast::Receiver<FaultEvent> {
        self.faults.subscribe()
    }
    fn active_faults(&self) -> Vec<FaultEvent> {
        self.faults.active()
    }
    fn subscribe_calibration(
        &self,
    ) -> tokio::sync::broadcast::Receiver<docking::reports::calibration::CalibrationFinished> {
        self.calibration.subscribe()
    }
    fn request_calibration(&self) -> Result<(), String> {
        Ok(())
    }
}

fn service(controller: TestController) -> SpatialService<TestController> {
    SpatialService::new(DaemonState::new(), controller)
}

#[tokio::test]
async fn watch_faults_sends_the_active_set_then_transitions() {
    let controller = TestController::default();
    controller
        .faults
        .publish(Fault::raised(Module::Position, 2, Kind::InvalidData));

    let mut stream = service(controller.clone())
        .watch_faults(Request::new(FaultFilter::default()))
        .await
        .unwrap()
        .into_inner();

    // The already active fault is the first message.
    let snapshot = stream.next().await.unwrap().unwrap();
    assert!(snapshot.active);
    match snapshot.source {
        Some(fault::Source::Position(position)) => assert_eq!(position.sensor, 2),
        other => panic!("expected a position fault, got {other:?}"),
    }

    // Later transitions are streamed as they happen.
    controller
        .faults
        .publish(Fault::cleared(Module::Position, 2, Kind::InvalidData));
    let cleared = stream.next().await.unwrap().unwrap();
    assert!(!cleared.active);
    assert!(cleared.timestamp_micros >= snapshot.timestamp_micros);
}

#[tokio::test]
async fn watch_faults_filters_by_module() {
    let controller = TestController::default();
    controller
        .faults
        .publish(Fault::raised(Module::Position, 1, Kind::OutOfRange));
    controller.faults.publish(Fault::raised(
        Module::Rotation,
        RotationSensor::Tle493d.wire(),
        Kind::OutOfRange,
    ));

    let filter = FaultFilter {
        modules: vec![ModuleId::Rotation as i32],
        kinds: Vec::new(),
    };
    let mut stream = service(controller.clone())
        .watch_faults(Request::new(filter))
        .await
        .unwrap()
        .into_inner();

    // The active position fault is filtered out; the rotation one passes.
    let event = stream.next().await.unwrap().unwrap();
    match event.source {
        Some(fault::Source::Rotation(rotation)) => {
            assert_eq!(rotation.sensor, RotationSensorId::Tle493d as i32)
        }
        other => panic!("expected a rotation fault, got {other:?}"),
    }

    // A filtered transition does not wake the stream; the next message is the
    // next matching one.
    controller
        .faults
        .publish(Fault::cleared(Module::Position, 1, Kind::OutOfRange));
    controller.faults.publish(Fault::cleared(
        Module::Rotation,
        RotationSensor::Tle493d.wire(),
        Kind::OutOfRange,
    ));

    let event = stream.next().await.unwrap().unwrap();
    assert!(!event.active);
}

#[tokio::test]
async fn active_faults_returns_the_latched_set() {
    let controller = TestController::default();
    controller.faults.publish(Fault::raised(
        Module::Rotation,
        RotationSensor::Mlx90393.wire(),
        Kind::OutOfRange,
    ));

    let snapshot = service(controller)
        .active_faults(Request::new(()))
        .await
        .unwrap()
        .into_inner();

    assert_eq!(snapshot.faults.len(), 1);
    assert!(snapshot.faults[0].active);
}

fn log_entry(content: &str, severity: LogSeverity) -> LogEntry {
    LogEntry {
        content: content.to_owned(),
        origin: "device".to_owned(),
        severity: severity as i32,
        timestamp: "t=0ms".to_owned(),
    }
}

#[tokio::test]
async fn watch_logs_streams_and_filters_by_severity() {
    let controller = TestController::default();
    let service = service(controller.clone());

    // LastLog starts with the daemon startup entry.
    let initial = service
        .last_log(Request::new(()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(initial.origin, client::DAEMON_LOG_ORIGIN);
    assert_eq!(initial.content, "spatial daemon started");

    let mut stream = service
        .watch_logs(Request::new(LogFilter {
            min_severity: LogSeverity::Warning as i32,
        }))
        .await
        .unwrap()
        .into_inner();

    // Entries below the minimum severity are dropped from the stream but
    // still update LastLog.
    controller
        .logs
        .publish(log_entry("debug", LogSeverity::Debug));
    controller
        .logs
        .publish(log_entry("warning", LogSeverity::Warning));
    controller
        .logs
        .publish(log_entry("error", LogSeverity::Error));

    let warning = stream.next().await.unwrap().unwrap();
    assert_eq!(warning.content, "warning");
    let error = stream.next().await.unwrap().unwrap();
    assert_eq!(error.content, "error");

    let last = service
        .last_log(Request::new(()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(last.content, "error");
    assert_eq!(last.origin, "device");
}

#[tokio::test]
async fn watch_logs_rejects_unknown_severity() {
    let controller = TestController::default();
    let status = match service(controller)
        .watch_logs(Request::new(LogFilter { min_severity: 99 }))
        .await
    {
        Ok(_) => panic!("expected INVALID_ARGUMENT"),
        Err(status) => status,
    };
    assert_eq!(status.code(), tonic::Code::InvalidArgument);
}
