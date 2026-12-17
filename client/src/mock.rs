//! Mock implementation of the daemon gRPC service.
//!
//! This service does not talk to the USB device. It emits deterministic stub
//! reports and logs so that the Python and C++ clients can be exercised
//! without hardware.

use std::{
    path::Path,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::net::UnixListener;
use tokio::sync::mpsc;
use tokio_stream::{
    Stream,
    wrappers::{ReceiverStream, UnixListenerStream},
};
use tonic::{Request, Response, Status, transport::Server};

use crate::grpc::contracts::{
    CalibrationProfile, CalibrationResult, CalibrationStatus, Fault, FaultFilter, FaultKind,
    FaultSnapshot, LogEntry, LogFilter, LogSeverity, ModuleId, PositionHealth, PositionModuleFault,
    PositionSystemState, Quaternion, RawPosition, RawRotation, RotationMeasurement,
    RotationModuleFault, RotationSensorId, fault,
    spatial_controller_daemon_server::{SpatialControllerDaemon, SpatialControllerDaemonServer},
};

pub use crate::DEFAULT_SOCKET_PATH;

type ResponseStream<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send + 'static>>;

/// Mock daemon service emitting stub data.
#[derive(Debug, Default, Clone)]
pub struct MockDaemon {
    calibration_busy: Arc<AtomicBool>,
    calibration_profile: Arc<Mutex<Option<CalibrationProfile>>>,
}

/// Deterministic profile returned before the client uploads or calibrates one.
fn default_profile() -> CalibrationProfile {
    CalibrationProfile {
        tle_x: -0.104198,
        tle_y: -0.036746,
        tle_z: 0.036746,
        mlx_x: -0.062323,
        mlx_y: -0.128542,
        mlx_z: -0.013726,
        shift_d1: 0.0,
        shift_d2: 0.0,
        shift_d3: 0.0,
        shift_d4: 0.0,
        shift_d5: 0.0,
        shift_valid: false,
    }
}

fn severity_cycle(step: u64) -> LogSeverity {
    match step % 5 {
        0 => LogSeverity::Trace,
        1 => LogSeverity::Debug,
        2 => LogSeverity::Info,
        3 => LogSeverity::Warning,
        _ => LogSeverity::Error,
    }
}

/// Whether a fault passes a client filter. Mirrors the daemon's matching:
/// empty filter fields match everything.
fn fault_matches(filter: &FaultFilter, fault: &Fault) -> bool {
    let (module, kind) = match &fault.source {
        Some(fault::Source::Rotation(rotation)) => (
            Some(ModuleId::Rotation),
            FaultKind::try_from(rotation.kind).ok(),
        ),
        Some(fault::Source::Position(position)) => (
            Some(ModuleId::Position),
            FaultKind::try_from(position.kind).ok(),
        ),
        None => (None, None),
    };

    let module_matches =
        filter.modules.is_empty() || module.is_some_and(|m| filter.modules.contains(&(m as i32)));
    let kind_matches =
        filter.kinds.is_empty() || kind.is_some_and(|k| filter.kinds.contains(&(k as i32)));

    module_matches && kind_matches
}

#[tonic::async_trait]
impl SpatialControllerDaemon for MockDaemon {
    type WatchLogsStream = ResponseStream<LogEntry>;

    async fn watch_logs(
        &self,
        request: Request<LogFilter>,
    ) -> Result<Response<Self::WatchLogsStream>, Status> {
        let min_severity =
            LogSeverity::try_from(request.into_inner().min_severity).unwrap_or(LogSeverity::Trace);

        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(50));
            let mut step = 0_u64;

            loop {
                ticker.tick().await;

                let severity = severity_cycle(step);
                step += 1;

                if severity < min_severity {
                    continue;
                }

                let entry = LogEntry {
                    content: format!("mock log message #{step}"),
                    origin: "mock-daemon".to_owned(),
                    severity: severity as i32,
                    timestamp: format!("t={}ms", step * 50),
                };

                if tx.send(Ok(entry)).await.is_err() {
                    break;
                }
            }
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    async fn last_log(&self, _request: Request<()>) -> Result<Response<LogEntry>, Status> {
        Ok(Response::new(LogEntry {
            content: "mock daemon ready".to_owned(),
            origin: "mock-daemon".to_owned(),
            severity: LogSeverity::Info as i32,
            timestamp: "t=0ms".to_owned(),
        }))
    }

    type RawRotationsStream = ResponseStream<RawRotation>;

    async fn raw_rotations(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::RawRotationsStream>, Status> {
        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(20));
            let mut first = true;
            let mut yaw_degrees = 0_i32;

            loop {
                ticker.tick().await;
                // First valid sample has zero delta; later samples rotate by
                // one degree around Z. This matches the firmware's relative
                // Euler-degree deltas plus absolute quaternion convention.
                let delta_y = if first {
                    first = false;
                    0
                } else {
                    1
                };
                yaw_degrees = yaw_degrees.wrapping_add(delta_y);

                let half_angle = (yaw_degrees as f64).to_radians() * 0.5;
                let rotation = RawRotation {
                    raw_x: 0,
                    raw_y: delta_y,
                    raw_z: 0,
                    quat: Some(Quaternion {
                        x: 0.0,
                        y: 0.0,
                        z: half_angle.sin(),
                        w: half_angle.cos(),
                    }),
                };

                if tx.send(Ok(rotation)).await.is_err() {
                    break;
                }
            }
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    type RawPositionsStream = ResponseStream<RawPosition>;

    async fn raw_positions(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::RawPositionsStream>, Status> {
        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(20));
            let mut step = 0_i32;

            loop {
                ticker.tick().await;
                step = step.wrapping_add(1);

                let position = RawPosition {
                    raw_x: step,
                    raw_y: step.wrapping_mul(2),
                    raw_z: step.wrapping_mul(3),
                };

                if tx.send(Ok(position)).await.is_err() {
                    break;
                }
            }
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    type RotationMagneticFieldStream = ResponseStream<RotationMeasurement>;

    async fn rotation_magnetic_field(
        &self,
        _request: tonic::Request<()>,
    ) -> Result<Response<Self::RotationMagneticFieldStream>, Status> {
        Ok(Response::new(Box::pin(tokio_stream::empty())))
    }

    type WatchFaultsStream = ResponseStream<Fault>;

    async fn watch_faults(
        &self,
        request: Request<FaultFilter>,
    ) -> Result<Response<Self::WatchFaultsStream>, Status> {
        let filter = request.into_inner();
        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(async move {
            // A fixed script that exercises both modules and both kinds:
            // raise and clear a rotation fault, then a position fault.
            let script = [
                (
                    500,
                    Fault {
                        source: Some(fault::Source::Rotation(RotationModuleFault {
                            sensor: RotationSensorId::Tle493d as i32,
                            kind: FaultKind::SensorOutOfRange as i32,
                        })),
                        active: true,
                        timestamp_micros: 0,
                    },
                ),
                (
                    2_000,
                    Fault {
                        source: Some(fault::Source::Rotation(RotationModuleFault {
                            sensor: RotationSensorId::Tle493d as i32,
                            kind: FaultKind::SensorOutOfRange as i32,
                        })),
                        active: false,
                        timestamp_micros: 0,
                    },
                ),
                (
                    500,
                    Fault {
                        source: Some(fault::Source::Position(PositionModuleFault {
                            sensor: 2,
                            kind: FaultKind::InvalidData as i32,
                        })),
                        active: true,
                        timestamp_micros: 0,
                    },
                ),
                (
                    2_000,
                    Fault {
                        source: Some(fault::Source::Position(PositionModuleFault {
                            sensor: 2,
                            kind: FaultKind::InvalidData as i32,
                        })),
                        active: false,
                        timestamp_micros: 0,
                    },
                ),
            ];

            loop {
                for (delay_ms, mut fault) in script {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;

                    if !fault_matches(&filter, &fault) {
                        continue;
                    }

                    fault.timestamp_micros = crate::timestamp_micros();

                    if tx.send(Ok(fault)).await.is_err() {
                        return;
                    }
                }
            }
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    async fn active_faults(
        &self,
        _request: Request<()>,
    ) -> Result<Response<FaultSnapshot>, Status> {
        // The mock does not latch the synthetic stream above.
        Ok(Response::new(FaultSnapshot { faults: Vec::new() }))
    }

    type WatchPositionHealthStream = ResponseStream<PositionHealth>;

    async fn watch_position_health(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::WatchPositionHealthStream>, Status> {
        let (tx, rx) = mpsc::channel(4);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(1));
            loop {
                ticker.tick().await;
                let health = PositionHealth {
                    state: PositionSystemState::Running as i32,
                    fault_mask: 0,
                    suspect_mask: 0,
                    saturated_mask: 0,
                    sustained_saturation_mask: 0,
                    verified: true,
                };
                if tx.send(Ok(health)).await.is_err() {
                    break;
                }
            }
        });
        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    async fn calibrate_orientation_module(
        &self,
        _request: Request<()>,
    ) -> Result<Response<CalibrationResult>, Status> {
        if self
            .calibration_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(Status::already_exists(
                "a calibration is already in progress",
            ));
        }

        struct Guard<'a>(&'a AtomicBool);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _guard = Guard(&self.calibration_busy);

        // Simulate the device-side calibration duration.
        tokio::time::sleep(Duration::from_millis(200)).await;

        self.calibration_profile
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_or_insert_with(default_profile);

        Ok(Response::new(CalibrationResult {
            module: ModuleId::Rotation as i32,
            status: CalibrationStatus::Success as i32,
        }))
    }

    async fn calibrate_shift_module(
        &self,
        _request: Request<()>,
    ) -> Result<Response<CalibrationResult>, Status> {
        if self
            .calibration_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(Status::already_exists(
                "a calibration is already in progress",
            ));
        }

        struct Guard<'a>(&'a AtomicBool);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _guard = Guard(&self.calibration_busy);

        tokio::time::sleep(Duration::from_millis(200)).await;

        let mut profile = (*self
            .calibration_profile
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()))
        .unwrap_or_else(default_profile);
        profile.shift_d1 = 2048.0;
        profile.shift_d2 = 2047.5;
        profile.shift_d3 = 2048.5;
        profile.shift_d4 = 2047.0;
        profile.shift_d5 = 2048.0;
        profile.shift_valid = true;
        *self
            .calibration_profile
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(profile);

        Ok(Response::new(CalibrationResult {
            module: ModuleId::Position as i32,
            status: CalibrationStatus::Success as i32,
        }))
    }

    async fn upload_calibration_profile(
        &self,
        request: Request<CalibrationProfile>,
    ) -> Result<Response<()>, Status> {
        let profile = request.into_inner();
        *self
            .calibration_profile
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(profile);
        Ok(Response::new(()))
    }

    async fn download_calibration_profile(
        &self,
        _request: Request<()>,
    ) -> Result<Response<CalibrationProfile>, Status> {
        let profile = self
            .calibration_profile
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .unwrap_or_else(default_profile);
        Ok(Response::new(profile))
    }

    async fn reset_device(&self, _request: Request<()>) -> Result<Response<()>, Status> {
        Ok(Response::new(()))
    }
}

/// Runs the mock daemon on the given abstract Unix domain socket until the
/// server stops.
pub async fn serve(path: impl AsRef<Path>) -> std::io::Result<()> {
    let listener = UnixListener::bind(path.as_ref())?;
    let incoming = UnixListenerStream::new(listener);

    Server::builder()
        .layer(tower_http::trace::TraceLayer::new_for_grpc())
        .add_service(SpatialControllerDaemonServer::new(MockDaemon::default()))
        .serve_with_incoming(incoming)
        .await
        .map_err(std::io::Error::other)
}

/// Convenience wrapper that keeps the API symmetrical with `serve`.
pub async fn serve_default() -> std::io::Result<()> {
    serve(DEFAULT_SOCKET_PATH).await
}
