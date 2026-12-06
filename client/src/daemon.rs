//! Live daemon: polls the USB controller and serves the gRPC service.

use std::{path::Path, thread, time::Duration};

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

    match Controller::new() {
        Ok(controller) => {
            state.log(LogSeverity::Info, "controller connected");
            spawn_publisher(controller, state.clone());
        }
        Err(error) => state.log(
            LogSeverity::Error,
            format!("failed to open controller: {error}"),
        ),
    }

    state.log(
        LogSeverity::Info,
        format!("serving gRPC on {}", path.display()),
    );

    crate::service::serve(path, SpatialService::new(state)).await
}

fn spawn_publisher(controller: Controller, state: DaemonState) {
    thread::spawn(move || {
        let mut last_buttons = None;

        loop {
            match controller.try_poll() {
                Ok(DeserializedReport::Rotation(rotation)) => {
                    state.publish(Event::Rotation(raw_rotation(rotation)));
                }
                Ok(DeserializedReport::Position(position)) => {
                    state.publish(Event::Position(raw_position(position)));
                }
                Ok(DeserializedReport::Buttons(buttons)) => {
                    let raw = buttons.0;
                    if last_buttons != Some(raw) {
                        last_buttons = Some(raw);
                        state.log(LogSeverity::Info, format!("buttons changed: 0x{raw:08x}"));
                    }
                }
                Err(error) => {
                    state.log(
                        LogSeverity::Error,
                        format!("failed to read controller report: {error}"),
                    );
                    thread::sleep(POLL_RETRY_DELAY);
                }
            }
        }
    });
}

fn raw_rotation(rotation: Rotation) -> RawRotation {
    RawRotation {
        raw_x: rotation.rx as u32,
        raw_y: rotation.ry as u32,
        raw_z: rotation.rz as u32,
    }
}

fn raw_position(position: Position) -> RawPosition {
    RawPosition {
        raw_x: position.x as u32,
        raw_y: position.y as u32,
        raw_z: position.z as u32,
    }
}
