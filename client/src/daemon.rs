//! Live daemon: polls the USB controller and serves the gRPC service.

use std::{path::Path, process::exit, thread, time::Duration};

use docking::reports::{
    DeserializedReport,
    nav::{Position, Rotation},
};

use crate::{
    Controller,
    grpc::contracts::{LogSeverity, RawPosition, RawRotation},
    service::{DaemonState, Event, SpatialService},
};

const POLL_RETRY_DELAY: Duration = Duration::from_millis(250);

/// Start the controller poller and serve the gRPC API on `path`.
pub async fn serve(path: impl AsRef<Path>) -> std::io::Result<()> {
    let path = path.as_ref();
    let state = DaemonState::new();

    state.log(LogSeverity::Info, "spatial daemon starting");

    let (ctrl, join) = match Controller::new() {
        Ok(controller) => {
            tracing::info!("controller connected");
            controller.spawn_in_thread(Duration::from_millis(80))
        }
        Err(error) => {
            tracing::error!("It seems the controller is not connected. Exiting.");
            exit(1);
        }
    };


    crate::service::serve(path, SpatialService::new(state)).await
}

fn raw_rotation(rotation: Rotation) -> RawRotation {
    RawRotation {
        raw_x: rotation.rx as i32,
        raw_y: rotation.ry as i32,
        raw_z: rotation.rz as i32,
    }
}

fn raw_position(position: Position) -> RawPosition {
    RawPosition {
        raw_x: position.x as i32,
        raw_y: position.y as i32,
        raw_z: position.z as i32,
    }
}
