//! Pure processing for the five-sensor Hall positioning module.
//!
//! This crate has no STM32 dependencies so the filter, calibration math and
//! health state machine can be unit-tested on the host. The firmware wraps it
//! with ADC sampling, HID reports and logging in `device/spatial`.

#![no_std]

#[cfg(test)]
extern crate std;

pub mod diagnostics;
pub mod position;

/// Number of Hall sensors: D1..D4 corners and D5 centre.
pub const SENSORS: usize = 5;

/// One sampled frame of the five Hall sensors.
#[derive(Clone, Copy)]
pub struct HallFrame {
    /// Averaged ADC codes.
    pub raw: [u16; SENSORS],
    /// Peak-to-peak spread of the oversamples behind `raw`, in ADC counts.
    /// A connected sensor is typically quiet within a burst; a noisy or
    /// floating input often has a much larger spread.
    pub spread: [u16; SENSORS],
    /// Deviation from the quiescent level, in ADC counts.
    pub field: [f32; SENSORS],
    /// Electrical fault confirmed by the range check.
    pub faulted: [bool; SENSORS],
    /// Reading is outside the sensor's linear range (magnet too close),
    /// which is not an electrical fault.
    pub saturated: [bool; SENSORS],
    /// The sample can be used for the position: not faulted and not
    /// saturated.
    pub valid: [bool; SENSORS],
}
