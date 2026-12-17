//! Conversion of the five sensor readings into normalized X/Y/Z coordinates.
//!
//! Four sensors form a 2x2 square and give X/Y by column/row differences.
//! The central sensor gives Z; its reading is linearized by a cubic
//! polynomial and does not depend on X/Y to the first order.
//!
//! The neutral position is captured automatically at startup. The calibrated
//! position is median-filtered, smoothed by a one-euro filter, and then
//! normalized with a dead zone and a slew-rate limit.

use glam::{Mat3, Vec3};

use super::hall::HallFrame;

/// Fraction of the full scale below which a zeroed axis stays at zero.
const ZERO_ENTER: f32 = 0.015;
/// Fraction of the full scale above which an axis leaves the dead zone.
const ZERO_EXIT: f32 = 0.03;
/// Maximum change of the normalized position per 10 ms tick.
const MAX_STEP: f32 = 3000.0;
/// Number of frames averaged to capture the neutral position at startup.
const WARMUP: u16 = 50;
/// Maximum peak-to-peak feature spread accepted for the neutral position.
const WARMUP_MAX_SPREAD: f32 = 20.0;
/// Number of unstable warmup windows before falling back to their average.
///
/// Without this fallback a moving control element would keep the position at
/// zero forever, because every window would be rejected.
const WARMUP_MAX_RETRIES: u8 = 5;
/// Length of the median filter window.
const MEDIAN_LEN: usize = 5;
/// Minimum cutoff frequency of the one-euro filter.
const MIN_CUTOFF: f32 = 1.0;
/// One-euro speed coefficient: higher values react faster to motion.
const BETA: f32 = 0.03;
/// Cutoff frequency of the derivative estimate inside the one-euro filter.
const DERIVATIVE_CUTOFF: f32 = 1.0;
/// Physical frame period of the shift module.
const DT: f32 = 0.01;
/// Sign of the central sensor, selected so that pressing the handle down
/// increases Z. Flip it if the magnet or the wiring is reversed.
const Z_SIGN: f32 = 1.0;

#[derive(Clone, Copy)]
pub struct PositionCalibration {
    /// Maps the sensor features to the coordinate axes.
    pub matrix: Mat3,
    /// Feature value corresponding to the full-scale displacement.
    /// X/Y are in ADC counts, Z is in millimetres (see `z_poly`).
    pub full_scale: Vec3,
    /// Quadratic correction of the Z axis for the lateral displacement.
    pub z_xy_k: f32,
    /// Cubic linearization of the central sensor:
    /// `z' = c0 + c1*z + c2*z^2 + c3*z^3`, result in millimetres.
    pub z_poly: [f32; 4],
}

impl PositionCalibration {
    pub const DEFAULT: Self = Self {
        matrix: Mat3::IDENTITY,
        // Starting point for a ~19x4 mm magnet at a ~10 mm air gap.
        // Recalibrate on the assembled device; see the calibration notes.
        full_scale: Vec3::new(550.0, 550.0, 3.0),
        z_xy_k: 2.213_5e-4,
        z_poly: [0.0, 0.010_654, -9.839e-6, 9.468e-9],
    };
}

pub struct PositionFilter {
    calibration: PositionCalibration,
    bias: Vec3,
    warmup: u16,
    warmup_retries: u8,
    accumulator: Vec3,
    warmup_min: Vec3,
    warmup_max: Vec3,
    history: [Vec3; MEDIAN_LEN],
    index: usize,
    history_ready: bool,
    smoothed: Vec3,
    derivative: Vec3,
    previous: Vec3,
    filter_ready: bool,
    zeroed: [bool; 3],
    output: Vec3,
}

impl PositionFilter {
    pub fn new(calibration: PositionCalibration) -> Self {
        Self {
            calibration,
            bias: Vec3::ZERO,
            warmup: 0,
            warmup_retries: 0,
            accumulator: Vec3::ZERO,
            warmup_min: Vec3::ZERO,
            warmup_max: Vec3::ZERO,
            history: [Vec3::ZERO; MEDIAN_LEN],
            index: 0,
            history_ready: false,
            smoothed: Vec3::ZERO,
            derivative: Vec3::ZERO,
            previous: Vec3::ZERO,
            filter_ready: false,
            zeroed: [true; 3],
            output: Vec3::ZERO,
        }
    }

    /// Consumes one frame and returns the position scaled to the `i16` range.
    ///
    /// The first [`WARMUP`] frames are used to capture the neutral position.
    /// If the readings are not stable during that window, the capture is
    /// restarted. After [`WARMUP_MAX_RETRIES`] unstable windows the average of
    /// the last window is used anyway, so a moving control element cannot keep
    /// the output at zero forever.
    pub fn update(&mut self, frame: &HallFrame) -> Vec3 {
        let features = features(frame);

        if self.warmup < WARMUP {
            if self.warmup == 0 {
                self.accumulator = Vec3::ZERO;
                self.warmup_min = features;
                self.warmup_max = features;
            } else {
                self.warmup_min = self.warmup_min.min(features);
                self.warmup_max = self.warmup_max.max(features);
            }

            self.accumulator += features;
            self.warmup += 1;

            if self.warmup == WARMUP {
                let spread = self.warmup_max - self.warmup_min;
                let stable = spread.x <= WARMUP_MAX_SPREAD
                    && spread.y <= WARMUP_MAX_SPREAD
                    && spread.z <= WARMUP_MAX_SPREAD;

                if stable {
                    self.bias = self.accumulator / WARMUP as f32;
                    self.warmup_retries = 0;
                    defmt::info!("position zero captured: bias={}", self.bias.to_array());
                } else if self.warmup_retries + 1 >= WARMUP_MAX_RETRIES {
                    // The control element was moving during the whole start-up
                    // phase. Start with the average anyway; otherwise the
                    // position would stay at zero forever. Holding the handle
                    // still at power-up still gives a better neutral point.
                    self.bias = self.accumulator / WARMUP as f32;
                    self.warmup_retries = 0;
                    defmt::warn!(
                        "position zero unstable; using average bias={}",
                        self.bias.to_array()
                    );
                } else {
                    self.warmup = 0;
                    self.accumulator = Vec3::ZERO;
                    self.warmup_retries = self.warmup_retries.saturating_add(1);
                }
            }

            return Vec3::ZERO;
        }

        let raw = features - self.bias;
        let raw = raw
            + Vec3::new(
                0.0,
                0.0,
                self.calibration.z_xy_k * (raw.x * raw.x + raw.y * raw.y),
            );
        let z = raw.z;
        let z = self.calibration.z_poly[0]
            + z * (self.calibration.z_poly[1]
                + z * (self.calibration.z_poly[2] + z * self.calibration.z_poly[3]));
        let position = self.calibration.matrix * Vec3::new(raw.x, raw.y, z);

        if !self.history_ready {
            self.history = [position; MEDIAN_LEN];
            self.history_ready = true;
        }
        self.history[self.index] = position;
        self.index = (self.index + 1) % MEDIAN_LEN;
        let position = median5(self.history);

        let position = self.one_euro(position);
        let position = normalize(position, self.calibration.full_scale);
        let position = self.dead_zone(position);
        self.slew(position)
    }

    /// One-euro filter: smooth at rest, but follow fast motion with less lag.
    fn one_euro(&mut self, input: Vec3) -> Vec3 {
        if !self.filter_ready {
            self.smoothed = input;
            self.previous = input;
            self.derivative = Vec3::ZERO;
            self.filter_ready = true;
            return input;
        }

        let derivative = (input - self.previous) / DT;
        self.derivative = self
            .derivative
            .lerp(derivative, one_euro_alpha(DERIVATIVE_CUTOFF));
        let cutoff = MIN_CUTOFF + BETA * self.derivative.length();
        self.smoothed = self.smoothed.lerp(input, one_euro_alpha(cutoff));
        self.previous = input;
        self.smoothed
    }

    /// Zeroes an axis with separate enter/exit thresholds to avoid chatter.
    fn dead_zone(&mut self, input: Vec3) -> Vec3 {
        let mut values = input.to_array();
        for (zeroed, value) in self.zeroed.iter_mut().zip(values.iter_mut()) {
            let threshold = if *zeroed { ZERO_EXIT } else { ZERO_ENTER };
            *zeroed = value.abs() < threshold;
            if *zeroed {
                *value = 0.0;
            }
        }
        Vec3::from_array(values)
    }

    /// Limits the output change per tick to reject single-sample jumps.
    fn slew(&mut self, target: Vec3) -> Vec3 {
        let delta = target - self.output;
        let delta = Vec3::new(
            delta.x.clamp(-MAX_STEP, MAX_STEP),
            delta.y.clamp(-MAX_STEP, MAX_STEP),
            delta.z.clamp(-MAX_STEP, MAX_STEP),
        );
        self.output += delta;
        self.output
    }
}

/// Sensor order (top view): 0 = top-left, 1 = top-right, 2 = bottom-left,
/// 3 = bottom-right, 4 = centre. X is the right column minus the left
/// column, Y is the top row minus the bottom row, Z is the central sensor.
pub(super) fn features(frame: &HallFrame) -> Vec3 {
    let b = &frame.field;
    let x = (b[1] + b[3]) - (b[0] + b[2]);
    let y = (b[0] + b[1]) - (b[2] + b[3]);
    let z = Z_SIGN * b[4];
    Vec3::new(x, y, z)
}

fn one_euro_alpha(cutoff: f32) -> f32 {
    let omega = 2.0 * core::f32::consts::PI * cutoff * DT;
    omega / (1.0 + omega)
}

fn median5(values: [Vec3; MEDIAN_LEN]) -> Vec3 {
    fn median(mut values: [f32; MEDIAN_LEN]) -> f32 {
        for i in 1..MEDIAN_LEN {
            let mut j = i;
            while j > 0 && values[j] < values[j - 1] {
                values.swap(j, j - 1);
                j -= 1;
            }
        }
        values[MEDIAN_LEN / 2]
    }

    Vec3::new(
        median([
            values[0].x,
            values[1].x,
            values[2].x,
            values[3].x,
            values[4].x,
        ]),
        median([
            values[0].y,
            values[1].y,
            values[2].y,
            values[3].y,
            values[4].y,
        ]),
        median([
            values[0].z,
            values[1].z,
            values[2].z,
            values[3].z,
            values[4].z,
        ]),
    )
}

fn normalize(value: Vec3, full_scale: Vec3) -> Vec3 {
    Vec3::new(
        (value.x / full_scale.x).clamp(-1.0, 1.0),
        (value.y / full_scale.y).clamp(-1.0, 1.0),
        (value.z / full_scale.z).clamp(-1.0, 1.0),
    )
}
