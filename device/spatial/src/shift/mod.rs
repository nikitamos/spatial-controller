//! # Shift (positioning) module
//!
//! Five Hall sensors measure the magnetic field of a ~19×4 mm magnet attached
//! to the control element. Four of them form a 2×2 square and give X/Y by
//! column/row differences; the fifth sits in the centre and gives Z. The
//! result is reported to the host as a HID input report.

pub mod diagnostics;
pub mod hall;
pub mod position;

use docking::reports::{
    calibration::{CalibrationFinished, Module as CalibrationModule, Status as CalibrationStatus},
    fault::{Fault, Kind as FaultKind, Module as FaultModule},
    health::{Health as HealthReport, SystemState as HealthSystemState},
    nav::Position as PositionReport,
};
use embassy_executor::Spawner;
use embassy_stm32::{
    adc::{Adc, AnyAdcChannel},
    peripherals::ADC1,
};
use embassy_time::{Duration, Instant, Ticker, Timer};
use glam::Vec3;

use self::{
    diagnostics::{Diagnostics, SensorState, SystemState},
    hall::{HallArray, HallCalibration, SENSORS, install_offsets, offsets_generation},
    position::{PositionCalibration, PositionFilter, features},
};
use crate::{Module, ModuleBuilder, StaticStorage, usb::UsbHidSink};

/// Number of 10 ms samples averaged by a shift calibration (2 s).
const CALIBRATION_SAMPLES: u32 = 200;
/// Active faults are repeated once per second so a reconnecting host can
/// rebuild the active set even if it missed the transition.
const FAULT_REFRESH: Duration = Duration::from_secs(1);

/// Tracks the fault last reported for one position sensor.
struct ShiftFaultLatch {
    sensor: u8,
    current: Option<FaultKind>,
    last_report: Option<Instant>,
}

impl ShiftFaultLatch {
    const fn new(sensor: u8) -> Self {
        Self {
            sensor,
            current: None,
            last_report: None,
        }
    }

    fn update(&mut self, sink: &UsbHidSink, fault: Option<FaultKind>) {
        let changed = self.current != fault;
        let refresh = !changed
            && self.current.is_some()
            && self
                .last_report
                .is_none_or(|last| last.elapsed() >= FAULT_REFRESH);

        if !changed && !refresh {
            return;
        }

        let report = match (fault, self.current) {
            (Some(kind), _) => Fault::raised(FaultModule::Position, self.sensor, kind),
            (None, Some(previous)) => Fault::cleared(FaultModule::Position, self.sensor, previous),
            (None, None) => return,
        };

        self.current = fault;
        self.last_report = fault.map(|_| Instant::now());
        sink.send(report);
    }
}

fn sensor_fault_kind(
    index: usize,
    state: SensorState,
    frame: &self::hall::HallFrame,
) -> Option<FaultKind> {
    if frame.faulted[index] {
        Some(FaultKind::OutOfRange)
    } else if matches!(state, SensorState::Faulted | SensorState::Recovering) {
        Some(FaultKind::InvalidData)
    } else {
        None
    }
}

async fn calibrate(hall: &mut HallArray) -> Option<[f32; SENSORS]> {
    let mut ticker = Ticker::every(Duration::from_millis(10));
    let mut sum = [0.0f32; SENSORS];

    for _ in 0..CALIBRATION_SAMPLES {
        ticker.next().await;
        let frame = hall.sample();
        for i in 0..SENSORS {
            if !frame.valid[i] {
                defmt::warn!(
                    "shift calibration aborted: sensor {} invalid (raw={})",
                    i + 1,
                    frame.raw[i]
                );
                return None;
            }
            sum[i] += frame.raw[i] as f32;
        }
    }

    let samples = CALIBRATION_SAMPLES as f32;
    let mut offsets = [0.0f32; SENSORS];
    for i in 0..SENSORS {
        let value = sum[i] / samples;
        if !value.is_finite() || !(100.0..=4000.0).contains(&value) {
            defmt::warn!(
                "shift calibration aborted: invalid offset {} for sensor {}",
                value,
                i + 1
            );
            return None;
        }
        offsets[i] = value;
    }

    Some(offsets)
}

/// Debug sample period in 10 ms frames. Set to 5 (20 Hz) during calibration.
const LOG_EVERY: u32 = 50;

pub struct ShiftModule {
    sink: &'static UsbHidSink,
    hall: HallArray,
    position: PositionFilter,
    diagnostics: Diagnostics,
    faults: [ShiftFaultLatch; SENSORS],
}

pub struct ShiftModuleConfig {
    sink: &'static UsbHidSink,
    adc: Adc<'static, ADC1>,
    channels: [AnyAdcChannel<'static, ADC1>; SENSORS],
}

impl ShiftModuleConfig {
    pub fn new(
        sink: &'static UsbHidSink,
        adc: Adc<'static, ADC1>,
        channels: [AnyAdcChannel<'static, ADC1>; SENSORS],
    ) -> Self {
        Self {
            sink,
            adc,
            channels,
        }
    }
}

impl ModuleBuilder for ShiftModuleConfig {
    type Target = ShiftModule;

    fn build(self, storage: &'static mut ShiftModuleStorage) -> Self::Target {
        ShiftModule {
            sink: self.sink,
            hall: HallArray::new(self.adc, self.channels, storage.hall),
            position: PositionFilter::new(storage.position),
            diagnostics: Diagnostics::new(),
            faults: [
                ShiftFaultLatch::new(1),
                ShiftFaultLatch::new(2),
                ShiftFaultLatch::new(3),
                ShiftFaultLatch::new(4),
                ShiftFaultLatch::new(5),
            ],
        }
    }
}

pub struct ShiftModuleStorage {
    hall: HallCalibration,
    position: PositionCalibration,
}

impl StaticStorage for ShiftModuleStorage {
    const DEFAULT: Self = Self {
        hall: HallCalibration::DEFAULT,
        position: PositionCalibration::DEFAULT,
    };
}

impl Module for ShiftModule {
    type Storage = ShiftModuleStorage;

    async fn run_on(self, _spawner: &Spawner) {
        let Self {
            sink,
            mut hall,
            mut position,
            mut diagnostics,
            mut faults,
        } = self;

        let mut ticker = Ticker::every(Duration::from_millis(10));
        let mut frames: u32 = 0;
        let mut applied_offsets_generation = offsets_generation();

        loop {
            let start= Instant::now();
            Timer::after_millis(50).await;
            defmt::debug!("loop enter");

            // A profile upload or a finished calibration may replace the
            // sensor offsets asynchronously. Restart the runtime baseline so
            // the filter does not mix data from two calibration states.
            if applied_offsets_generation != offsets_generation() {
                position.reset();
                applied_offsets_generation = offsets_generation();
            }

            if sink.take_calibration_request(CalibrationModule::Position) {
                defmt::info!("shift calibration started");
                let status = match calibrate(&mut hall).await {
                    Some(offsets) => {
                        install_offsets(offsets);
                        position.reset();
                        applied_offsets_generation = offsets_generation();
                        CalibrationStatus::Success
                    }
                    None => CalibrationStatus::Failed,
                };
                sink.send(CalibrationFinished::new(
                    CalibrationModule::Position,
                    status,
                ));
                sink.finish_calibration(CalibrationModule::Position);
                defmt::info!("shift calibration finished: {}", status.wire());
                continue;
            }

            let frame = hall.sample();
            let health = diagnostics.update(&frame);

            for (i, latch) in faults.iter_mut().enumerate() {
                let kind = sensor_fault_kind(i, health.sensors[i], &frame);
                latch.update(sink, kind);
            }
            embassy_futures::yield_now().await;

            if health.changed {
                match health.system {
                    SystemState::Failed => defmt::warn!(
                        "hall array failed: {}/{} sensors unavailable (fault=0x{:x} sat=0x{:x} sustained=0x{:x}); check connections",
                        health.fault_mask.count_ones(),
                        SENSORS,
                        health.fault_mask,
                        health.saturated_mask,
                        health.sustained_saturation_mask
                    ),
                    SystemState::Degraded => defmt::warn!(
                        "hall array degraded: fault=0x{:x} sat=0x{:x} sustained=0x{:x}; affected axes held",
                        health.fault_mask,
                        health.saturated_mask,
                        health.sustained_saturation_mask
                    ),
                    SystemState::Running => defmt::info!(
                        "hall array ok: suspect=0x{:x} saturated=0x{:x} verified={}",
                        health.suspect_mask,
                        health.saturated_mask,
                        health.verified
                    ),
                    SystemState::Init => defmt::debug!("hall array init"),
                }
            }

            // Update axes independently. If at least one corner sensor is
            // unusable, X/Y are held while D5 can keep updating Z; if D5 is
            // unusable, Z is held while the corner sensors can keep updating
            // X/Y. A failed module (two or more unavailable sensors) is forced
            // to zero so the host never sees stale data as valid.
            let sensor_usable = |i: usize| {
                frame.valid[i]
                    && !matches!(
                        health.sensors[i],
                        SensorState::Faulted | SensorState::Recovering
                    )
            };
            let corners_usable = (0..4).all(sensor_usable);
            let z_usable = sensor_usable(4);
            let last = match health.system {
                SystemState::Failed => {
                    position.reset();
                    Vec3::ZERO
                }
                _ => position.update(&frame, [corners_usable, corners_usable, z_usable]),
            };

            // `last` is normalized to [-1, 1].  The HID descriptor declares
            // 16-bit logical values, so scale it to the full i16 range before
            // sending.  Casting the normalized value directly would produce
            // only -1, 0 or 1.
            let report = last * i16::MAX as f32;
            sink.send(PositionReport {
                x: report.x as i16,
                y: report.y as i16,
                z: report.z as i16,
            });

            // Report health on changes, at startup and as a 5 Hz heartbeat so
            // a reconnecting host can resynchronize without reading defmt.
            if frames == 0 || health.changed || frames.is_multiple_of(20) {
                let system = match health.system {
                    SystemState::Init => HealthSystemState::Init,
                    SystemState::Running => HealthSystemState::Running,
                    SystemState::Degraded => HealthSystemState::Degraded,
                    SystemState::Failed => HealthSystemState::Failed,
                };
                sink.send(HealthReport::new(
                    system,
                    health.fault_mask,
                    health.suspect_mask,
                    health.saturated_mask,
                    health.sustained_saturation_mask,
                    health.verified,
                ));
            }

            frames = frames.wrapping_add(1);
            if frames.is_multiple_of(LOG_EVERY) {
                defmt::debug!(
                    "raw={} spread={} feat={} pos={} fault=0x{:x} suspect=0x{:x} sat=0x{:x}",
                    frame.raw,
                    frame.spread,
                    features(&frame).to_array(),
                    last.to_array(),
                    health.fault_mask,
                    health.suspect_mask,
                    health.saturated_mask
                );
            }
            let loop_dur = Instant::now() - start;
            defmt::debug!("iteration took {}us", loop_dur.as_micros());

            // `Ticker::next` does not yield once a period has been missed, so
            // a slow frame would otherwise monopolize the main task and starve
            // the USB stack joined with the modules. Always give the other
            // futures a poll before waiting for the next period.
            embassy_futures::yield_now().await;
        }
    }
}
