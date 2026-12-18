//! Live daemon: polls the USB controller and serves the gRPC service.

use std::{path::Path, process::exit, time::Duration};

use docking::{
    constants::{ORIENTATION_DELAY, USB_POLL_MS},
    reports::{
        calibration,
        fault::{Module as FaultModule, RotationSensor},
        nav::{Position, RawRotationMeasurements, Rotation},
    },
};

use crate::{
    Controller, FaultEvent,
    grpc::contracts::{
        CalibrationProfile, Fault, FaultKind, PositionModuleFault, Quaternion, RawPosition,
        RawRotation, RotationMeasurement, RotationModuleFault, RotationSensorId, fault,
    },
    logs::{self, LogConfig},
    service::{DaemonState, SpatialService},
};

/// Start the controller poller and serve the gRPC API on `path`.
pub async fn serve(path: impl AsRef<Path>) -> std::io::Result<()> {
    let path = path.as_ref();
    let state = DaemonState::new();

    let poll_interval = USB_POLL_MS as u64;

    let (ctrl, _join) = match Controller::serve(Duration::from_millis(poll_interval * 7 / 8)) {
        Ok(x) => {
            tracing::info!("controller connected");
            x
        }
        Err(error) => {
            tracing::error!(error=%error, "failed to setup the controller");
            exit(1);
        }
    };

    // Collect decoded device logs in the background. A missing ELF only
    // disables this optional stream; the gRPC daemon still runs.
    match LogConfig::from_env() {
        Ok(config) => {
            let registry = ctrl.log_registry();
            match logs::spawn_collector(config, move |entry| registry.publish(entry)) {
                Ok(_collector) => {}
                Err(error) => {
                    tracing::warn!(error = %error, "device log collection disabled");
                }
            }
        }
        Err(error) => tracing::warn!(error = %error, "invalid device log configuration"),
    }

    crate::service::serve(path, SpatialService::new(state, ctrl)).await
}

pub fn raw_rotation(rotation: Rotation) -> RawRotation {
    RawRotation {
        raw_x: rotation.rx as i32,
        raw_y: rotation.ry as i32,
        raw_z: rotation.rz as i32,
        quat: Some(Quaternion {
            x: rotation.qx as f64,
            y: rotation.qy as f64,
            z: rotation.qz as f64,
            w: rotation.qw as f64,
        }),
    }
}

/// Convert a calibration profile reported by the device into its gRPC form.
pub fn calibration_profile_to_proto(profile: &calibration::Profile) -> CalibrationProfile {
    CalibrationProfile {
        tle_x: profile.tle_x,
        tle_y: profile.tle_y,
        tle_z: profile.tle_z,
        mlx_x: profile.mlx_x,
        mlx_y: profile.mlx_y,
        mlx_z: profile.mlx_z,
        shift_d1: profile.shift_d1,
        shift_d2: profile.shift_d2,
        shift_d3: profile.shift_d3,
        shift_d4: profile.shift_d4,
        shift_d5: profile.shift_d5,
        shift_valid: profile.shift_is_valid(),
    }
}

/// Convert a gRPC calibration profile into the device-side representation.
pub fn calibration_profile_from_proto(profile: &CalibrationProfile) -> calibration::Profile {
    calibration::Profile {
        tle_x: profile.tle_x,
        tle_y: profile.tle_y,
        tle_z: profile.tle_z,
        mlx_x: profile.mlx_x,
        mlx_y: profile.mlx_y,
        mlx_z: profile.mlx_z,
        shift_d1: profile.shift_d1,
        shift_d2: profile.shift_d2,
        shift_d3: profile.shift_d3,
        shift_d4: profile.shift_d4,
        shift_d5: profile.shift_d5,
        shift_valid: u8::from(profile.shift_valid),
    }
}

pub fn raw_position(position: Position) -> RawPosition {
    RawPosition {
        raw_x: position.x as i32,
        raw_y: position.y as i32,
        raw_z: position.z as i32,
    }
}

pub fn raw_rotation_measurement(
    RawRotationMeasurements {
        tle_x,
        tle_y,
        tle_z,
        mlx_x,
        mlx_y,
        mlx_z,
        timestamp_micros,
    }: RawRotationMeasurements,
) -> RotationMeasurement {
    RotationMeasurement {
        tle_x,
        tle_y,
        tle_z,
        mlx_x,
        mlx_y,
        mlx_z,
        timestamp_micros,
    }
}

/// Convert a fault reported by the device into its gRPC representation.
pub fn fault(event: FaultEvent) -> Fault {
    let FaultEvent {
        fault,
        timestamp_micros,
    } = event;

    let source = match fault.module().ok() {
        Some(FaultModule::Rotation) => fault::Source::Rotation(RotationModuleFault {
            sensor: rotation_sensor(fault.sensor).into(),
            kind: fault_kind(fault.kind()).into(),
        }),
        Some(FaultModule::Position) => fault::Source::Position(PositionModuleFault {
            sensor: u32::from(fault.sensor),
            kind: fault_kind(fault.kind()).into(),
        }),
        None => {
            // Unknown module: the transition is still published (so clients
            // see that something changed), but without a source, because
            // pretending it belongs to a known module would be misleading.
            tracing::warn!(
                module = fault.module,
                sensor = fault.sensor,
                "unknown fault module"
            );
            return Fault {
                source: None,
                active: fault.is_active(),
                timestamp_micros,
            };
        }
    };

    Fault {
        source: Some(source),
        active: fault.is_active(),
        timestamp_micros,
    }
}

fn rotation_sensor(sensor: u8) -> RotationSensorId {
    match RotationSensor::try_from(sensor) {
        Ok(RotationSensor::Tle493d) => RotationSensorId::Tle493d,
        Ok(RotationSensor::Mlx90393) => RotationSensorId::Mlx90393,
        Err(sensor) => {
            tracing::warn!(sensor, "unknown rotation sensor in fault report");
            RotationSensorId::Unspecified
        }
    }
}

fn fault_kind(kind: Result<docking::reports::fault::Kind, u8>) -> FaultKind {
    match kind {
        Ok(docking::reports::fault::Kind::OutOfRange) => FaultKind::SensorOutOfRange,
        Ok(docking::reports::fault::Kind::InvalidData) => FaultKind::InvalidData,
        Err(kind) => {
            tracing::warn!(kind, "unknown fault kind in fault report");
            FaultKind::Unspecified
        }
    }
}
