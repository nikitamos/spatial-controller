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

use super::HallFrame;

/// Fraction of the full scale below which a zeroed axis stays at zero.
const ZERO_ENTER: f32 = 0.015;
/// Fraction of the full scale above which an axis leaves the dead zone.
const ZERO_EXIT: f32 = 0.03;
/// Maximum change of the normalized position per 10 ms tick.
///
/// 0.08 FS per tick is 8 FS/s, at the upper end of the mechanical speed of the
/// control element. It is a safety limit, not the main smoothing filter.
const MAX_STEP: f32 = 0.08;
/// Maximum cross-talk correction of Z caused by full X/Y displacement.
///
/// The measured coefficient is clipped to this fraction of the Z full scale so
/// a bad calibration or out-of-range X/Y cannot saturate Z on its own.
const MAX_Z_XY_CORRECTION: f32 = 0.08;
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
    /// Quadratic correction of the normalized Z axis for full X/Y
    /// displacement. It is dimensionless and applied after normalizing X, Y
    /// and Z to the same [-1, 1] range. Its contribution is clipped to
    /// [`MAX_Z_XY_CORRECTION`] of the Z full scale.
    pub z_xy_k: f32,
    /// Cubic linearization of the central sensor:
    /// `z' = c0 + c1*z + c2*z^2 + c3*z^3`, result in millimetres.
    pub z_poly: [f32; 4],
}

impl PositionCalibration {
    pub const DEFAULT: Self = Self {
        matrix: Mat3::IDENTITY,
        // Starting point for a ~19x4 mm magnet at a ~10 mm air gap.
        // X/Y are ADC counts, Z is millimetres after `z_poly`.
        // Recalibrate on the assembled device; see the calibration notes.
        full_scale: Vec3::new(550.0, 550.0, 3.0),
        // 2% of the Z scale at full X/Y. The correction is a calibration
        // parameter; the clip above bounds its worst-case effect.
        z_xy_k: 0.02,
        z_poly: [0.0, 0.010_654, -9.839e-6, 9.468e-9],
    };
}

pub struct PositionFilter {
    calibration: PositionCalibration,
    bias: Vec3,
    axis_ready: [bool; 3],
    warmup_count: [u16; 3],
    warmup_retries: [u8; 3],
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
            axis_ready: [false; 3],
            warmup_count: [0; 3],
            warmup_retries: [0; 3],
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

    /// Discard all runtime baselines after the sensor offsets changed.
    ///
    /// The calibration coefficients stay installed; only the captured zero,
    /// filter history and output are reset so the next frames start from a
    /// clean state.
    pub fn reset(&mut self) {
        self.bias = Vec3::ZERO;
        self.axis_ready = [false; 3];
        self.warmup_count = [0; 3];
        self.warmup_retries = [0; 3];
        self.accumulator = Vec3::ZERO;
        self.warmup_min = Vec3::ZERO;
        self.warmup_max = Vec3::ZERO;
        self.history = [Vec3::ZERO; MEDIAN_LEN];
        self.index = 0;
        self.history_ready = false;
        self.smoothed = Vec3::ZERO;
        self.derivative = Vec3::ZERO;
        self.previous = Vec3::ZERO;
        self.filter_ready = false;
        self.zeroed = [true; 3];
        self.output = Vec3::ZERO;
    }

    /// Consumes one frame and returns the position scaled to the `i16` range.
    ///
    /// `available` selects which normalized axes may use this frame:
    /// `[x_and_y, x_and_y, z]`. An axis whose sensors are unavailable keeps
    /// its last output instead of being fed a zeroed sensor value. This
    /// allows Z (D5) to keep working while a corner sensor is faulted and X/Y
    /// to keep working while D5 is faulted.
    ///
    /// The first [`WARMUP`] usable frames of each axis capture its neutral
    /// position. If readings are not stable during that window, the capture
    /// is restarted. After [`WARMUP_MAX_RETRIES`] unstable windows the average
    /// of the last window is used anyway, so a moving control element cannot
    /// keep the output at zero forever.
    pub fn update(&mut self, frame: &HallFrame, available: [bool; 3]) -> Vec3 {
        let features = features(frame).to_array();
        let mut bias = self.bias.to_array();
        let mut accumulator = self.accumulator.to_array();
        let mut warmup_min = self.warmup_min.to_array();
        let mut warmup_max = self.warmup_max.to_array();

        // Capture the zero of each axis independently. This is important at
        // start-up: a faulted corner must not prevent the centre sensor from
        // calibrating Z, and vice versa.
        for i in 0..3 {
            if self.axis_ready[i] || !available[i] {
                continue;
            }
            let value = features[i];
            if self.warmup_count[i] == 0 {
                accumulator[i] = value;
                warmup_min[i] = value;
                warmup_max[i] = value;
            } else {
                warmup_min[i] = warmup_min[i].min(value);
                warmup_max[i] = warmup_max[i].max(value);
                accumulator[i] += value;
            }
            self.warmup_count[i] += 1;

            if self.warmup_count[i] == WARMUP {
                let spread = warmup_max[i] - warmup_min[i];
                let stable = spread <= WARMUP_MAX_SPREAD;
                if stable {
                    bias[i] = accumulator[i] / WARMUP as f32;
                    self.warmup_retries[i] = 0;
                    self.axis_ready[i] = true;
                } else if self.warmup_retries[i] + 1 >= WARMUP_MAX_RETRIES {
                    // The control element was moving during the whole
                    // start-up phase. Start with the average anyway;
                    // otherwise the position would stay at zero forever.
                    bias[i] = accumulator[i] / WARMUP as f32;
                    self.warmup_retries[i] = 0;
                    self.axis_ready[i] = true;
                } else {
                    self.warmup_count[i] = 0;
                    accumulator[i] = 0.0;
                    self.warmup_retries[i] = self.warmup_retries[i].saturating_add(1);
                }
            }
        }

        self.bias = Vec3::from_array(bias);
        self.accumulator = Vec3::from_array(accumulator);
        self.warmup_min = Vec3::from_array(warmup_min);
        self.warmup_max = Vec3::from_array(warmup_max);

        let full_scale = self.calibration.full_scale.to_array();
        let raw = [
            features[0] - bias[0],
            features[1] - bias[1],
            features[2] - bias[2],
        ];

        // Normalize every sensor feature before applying the calibration
        // matrix. This keeps X/Y (ADC counts), Z (millimetres) and the matrix
        // (dimensionless) in one coordinate system, so a small rotation of
        // the matrix cannot turn hundreds of counts into millimetres.
        let x = (raw[0] / full_scale[0]).clamp(-1.0, 1.0);
        let y = (raw[1] / full_scale[1]).clamp(-1.0, 1.0);
        let z_mm = self.calibration.z_poly[0]
            + raw[2]
                * (self.calibration.z_poly[1]
                    + raw[2] * (self.calibration.z_poly[2] + raw[2] * self.calibration.z_poly[3]));
        let mut z = (z_mm / full_scale[2]).clamp(-1.0, 1.0);

        if available[0] && available[1] && self.axis_ready[0] && self.axis_ready[1] {
            let correction = (self.calibration.z_xy_k * (x * x + y * y))
                .clamp(-MAX_Z_XY_CORRECTION, MAX_Z_XY_CORRECTION);
            z = (z + correction).clamp(-1.0, 1.0);
        }

        let mut position = self.calibration.matrix * Vec3::new(x, y, z);
        position = Vec3::new(
            position.x.clamp(-1.0, 1.0),
            position.y.clamp(-1.0, 1.0),
            position.z.clamp(-1.0, 1.0),
        );

        // A disabled axis keeps its current output; only the healthy axes
        // advance through the filter and output stage. The held output is
        // re-applied after each filter stage so stale history cannot move a
        // frozen axis while it is degraded.
        let axes = [
            available[0] && self.axis_ready[0],
            available[1] && self.axis_ready[1],
            available[2] && self.axis_ready[2],
        ];
        let previous = self.output;
        if !axes[0] {
            position.x = previous.x;
        }
        if !axes[1] {
            position.y = previous.y;
        }
        if !axes[2] {
            position.z = previous.z;
        }

        if !self.history_ready {
            self.history = [position; MEDIAN_LEN];
            self.history_ready = true;
        }
        self.history[self.index] = position;
        self.index = (self.index + 1) % MEDIAN_LEN;
        let mut position = median5(self.history);
        if !axes[0] {
            position.x = previous.x;
        }
        if !axes[1] {
            position.y = previous.y;
        }
        if !axes[2] {
            position.z = previous.z;
        }

        position = self.one_euro(position);
        if !axes[0] {
            position.x = previous.x;
        }
        if !axes[1] {
            position.y = previous.y;
        }
        if !axes[2] {
            position.z = previous.z;
        }
        position = self.dead_zone(position);
        if !axes[0] {
            position.x = previous.x;
        }
        if !axes[1] {
            position.y = previous.y;
        }
        if !axes[2] {
            position.z = previous.z;
        }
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
        self.output = (self.output + delta).clamp(Vec3::splat(-1.0), Vec3::splat(1.0));
        self.output
    }
}

/// Sensor order (top view): 0 = top-left, 1 = top-right, 2 = bottom-left,
/// 3 = bottom-right, 4 = centre. X is the right column minus the left
/// column, Y is the top row minus the bottom row, Z is the central sensor.
pub fn features(frame: &HallFrame) -> Vec3 {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(fields: [f32; 5]) -> HallFrame {
        HallFrame {
            raw: [2048; 5],
            spread: [0; 5],
            field: fields,
            faulted: [false; 5],
            saturated: [false; 5],
            valid: [true; 5],
        }
    }

    /// Build corner fields that give the requested raw X/Y feature values.
    fn fields_for_xy(x: f32, y: f32) -> [f32; 5] {
        [0.0, (x + y) / 2.0, 0.0, (x - y) / 2.0, 0.0]
    }

    fn warmup(filter: &mut PositionFilter) {
        for _ in 0..(WARMUP + 5) {
            let out = filter.update(&frame([0.0; 5]), [true; 3]);
            assert!(out.length() < 1e-6);
        }
    }

    #[test]
    fn slew_limits_each_axis_step_and_reaches_target() {
        let mut filter = PositionFilter::new(PositionCalibration::DEFAULT);
        warmup(&mut filter);

        let moved = fields_for_xy(550.0, 0.0);
        let mut previous = Vec3::ZERO;
        let mut out = previous;
        for _ in 0..200 {
            out = filter.update(&frame(moved), [true; 3]);
            assert!(
                (out.x - previous.x).abs() <= MAX_STEP + 1e-4,
                "step {} exceeded slew limit",
                out.x - previous.x
            );
            assert!(out.x <= 1.0 && out.x >= -1.0);
            assert!(out.y.abs() < 1e-3);
            previous = out;
        }
        assert!(out.x > 0.9, "position did not converge: {}", out.x);
    }

    #[test]
    fn matrix_rotation_uses_normalized_units_and_does_not_saturate_z() {
        let mut calibration = PositionCalibration::DEFAULT;
        // Rotate 2 degrees about Y: with raw ADC counts mixed into millimetres
        // this would drive Z to its clip; normalized inputs keep it ~0.035.
        // Disable the X/Y->Z cross-talk term to isolate the matrix effect.
        calibration.z_xy_k = 0.0;
        calibration.matrix = Mat3::from_rotation_y(2_f32.to_radians());
        let mut filter = PositionFilter::new(calibration);
        warmup(&mut filter);

        let moved = fields_for_xy(550.0, 0.0);
        let mut out = Vec3::ZERO;
        for _ in 0..300 {
            out = filter.update(&frame(moved), [true; 3]);
        }
        assert!(out.x > 0.9, "x did not converge: {}", out.x);
        assert!(
            out.z.abs() < 0.1,
            "2 degree rotation saturated Z: {}",
            out.z
        );
        assert!(out.z < -0.02, "rotation direction missing: {}", out.z);
    }

    #[test]
    fn z_xy_cross_talk_is_clipped_to_the_maximum_correction() {
        let mut calibration = PositionCalibration::DEFAULT;
        calibration.z_xy_k = 10.0;
        let mut filter = PositionFilter::new(calibration);
        warmup(&mut filter);

        let moved = fields_for_xy(550.0, 550.0);
        let mut out = Vec3::ZERO;
        for _ in 0..250 {
            out = filter.update(&frame(moved), [true; 3]);
        }
        assert!(
            (out.z - MAX_Z_XY_CORRECTION).abs() < 0.01,
            "cross-talk correction was not clipped: {}",
            out.z
        );
    }

    #[test]
    fn degraded_corner_holds_xy_while_center_updates_z() {
        let mut filter = PositionFilter::new(PositionCalibration::DEFAULT);
        warmup(&mut filter);

        let moved = fields_for_xy(550.0, 0.0);
        let mut out = Vec3::ZERO;
        for _ in 0..120 {
            out = filter.update(&frame(moved), [true; 3]);
        }
        assert!(out.x > 0.5);
        let held = out;

        for _ in 0..120 {
            out = filter.update(&frame([0.0, 0.0, 0.0, 0.0, 100.0]), [false, false, true]);
            assert!((out.x - held.x).abs() < 1e-6, "x moved while held");
            assert!((out.y - held.y).abs() < 1e-6, "y moved while held");
        }
        assert!(out.z > 0.2, "z did not update from the centre sensor");

        let z_held = out;
        let neg = fields_for_xy(-550.0, 0.0);
        for _ in 0..120 {
            out = filter.update(
                &frame([neg[0], neg[1], neg[2], neg[3], 200.0]),
                [true, true, false],
            );
            assert!((out.z - z_held.z).abs() < 1e-6, "z moved while held");
        }
        assert!(out.x < -0.5, "x did not update after recovery");
    }

    #[test]
    fn startup_with_a_faulted_corner_still_calibrates_z() {
        let mut filter = PositionFilter::new(PositionCalibration::DEFAULT);
        for _ in 0..(WARMUP + 5) {
            let out = filter.update(&frame([0.0; 5]), [false, false, true]);
            assert!(out.x.abs() < 1e-6 && out.y.abs() < 1e-6 && out.z.abs() < 1e-6);
        }
        let mut out = Vec3::ZERO;
        for _ in 0..120 {
            out = filter.update(&frame([0.0, 0.0, 0.0, 0.0, 100.0]), [false, false, true]);
        }
        assert!(out.z > 0.2, "z stayed at zero after startup warmup");
        assert!(out.x.abs() < 1e-6 && out.y.abs() < 1e-6);
    }
}
