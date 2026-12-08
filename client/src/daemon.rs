//! Live daemon: polls the USB controller and serves the gRPC service.

use std::{path::Path, process::exit, time::Duration};

use docking::reports::nav::{Position, RawRotationMeasurements, Rotation};

use crate::{
    Controller,
    grpc::contracts::{RawPosition, RawRotation, RotationMeasurement},
    service::{DaemonState, SpatialService},
};

/// Start the controller poller and serve the gRPC API on `path`.
pub async fn serve(path: impl AsRef<Path>) -> std::io::Result<()> {
    let path = path.as_ref();
    let state = DaemonState::new();

    let (ctrl, _join) = match Controller::serve(Duration::from_millis(80)) {
        Ok(x) => {
            tracing::info!("controller connected");
            x
        }
        Err(error) => {
            tracing::error!(error=%error, "failed to setup the controller");
            exit(1);
        }
    };

    crate::service::serve(path, SpatialService::new(state, ctrl)).await
}

pub fn raw_rotation(rotation: Rotation) -> RawRotation {
    RawRotation {
        raw_x: rotation.rx as i32,
        raw_y: rotation.ry as i32,
        raw_z: rotation.rz as i32,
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
    }: RawRotationMeasurements,
) -> RotationMeasurement {
    RotationMeasurement {
        tle_x,
        tle_y,
        tle_z,
        mlx_x,
        mlx_y,
        mlx_z,
        timestamp_micros: 0,
    }
}
