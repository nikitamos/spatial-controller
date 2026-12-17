//! # Shift (positioning) module
//!
//! Five Hall sensors measure the magnetic field of a ~19×4 mm magnet attached
//! to the control element. Four of them form a 2×2 square and give X/Y by
//! column/row differences; the fifth sits in the centre and gives Z. The
//! result is reported to the host as a HID input report.

pub mod diagnostics;
pub mod hall;
pub mod position;

use docking::reports::nav::Position as PositionReport;
use embassy_executor::Spawner;
use embassy_stm32::{
    adc::{Adc, AnyAdcChannel},
    peripherals::ADC1,
};
use embassy_time::{Duration, Ticker};
use glam::Vec3;

use self::{
    diagnostics::{Diagnostics, SystemState},
    hall::{HallArray, HallCalibration, SENSORS},
    position::{PositionCalibration, PositionFilter, features},
};
use crate::{Module, ModuleBuilder, StaticStorage, usb::UsbHidSink};

/// Debug sample period in 10 ms frames. Set to 5 (20 Hz) during calibration.
const LOG_EVERY: u32 = 50;

pub struct ShiftModule {
    sink: &'static UsbHidSink,
    hall: HallArray,
    position: PositionFilter,
    diagnostics: Diagnostics,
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
        } = self;

        let mut ticker = Ticker::every(Duration::from_millis(10));
        let mut last = Vec3::ZERO;
        let mut frames: u32 = 0;

        loop {
            ticker.next().await;

            let frame = hall.sample();
            let health = diagnostics.update(&frame);

            if health.changed {
                match health.system {
                    SystemState::Failed => defmt::warn!(
                        "hall array failed: {}/{} sensors unavailable (mask=0x{:x}); check connections",
                        health.fault_mask.count_ones(),
                        SENSORS,
                        health.fault_mask
                    ),
                    SystemState::Degraded => defmt::warn!(
                        "hall array degraded: mask=0x{:x}; position held",
                        health.fault_mask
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

            let all_valid = frame.valid.iter().all(|valid| *valid);
            match health.system {
                SystemState::Running if all_valid => last = position.update(&frame),
                // Two or more unavailable sensors: do not report bogus
                // coordinates.
                SystemState::Failed => last = Vec3::ZERO,
                // One unavailable sensor, a saturated sample or the start-up
                // phase: keep the last valid position.
                _ => {}
            }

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

            frames = frames.wrapping_add(1);
            if frames.is_multiple_of(LOG_EVERY) {
                defmt::debug!(
                    "raw={} feat={} pos={} fault=0x{:x} suspect=0x{:x} sat=0x{:x}",
                    frame.raw,
                    features(&frame).to_array(),
                    last.to_array(),
                    health.fault_mask,
                    health.suspect_mask,
                    health.saturated_mask
                );
            }
        }
    }
}
