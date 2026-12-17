//! Health supervision for the five Hall sensors.
//!
//! `HallArray` only performs the electrical range check. A disconnected
//! sensor leaves the ADC input floating, and such an input often stays in
//! the middle of the range, so the range check alone does not notice it.
//!
//! This module adds two dynamic checks on top of the range check:
//!
//! * `Rough` - the reading changes much faster than a real magnet can move.
//!   A floating input, a bad ground or a loose contact produces this.
//! * `Stuck` - a corner sensor does not move while the other sensors do.
//!   A shorted output, a lost supply or a frozen ADC channel produces this.
//!
//! A fault is confirmed only after several consecutive bad frames and is
//! cleared after a longer run of good frames, so contact bounce does not make
//! the state chatter.
//!
//! Note: a disconnected sensor whose floating input happens to be stable and
//! near the middle of the range cannot be distinguished from a real sensor by
//! software alone. Add a pull-down resistor on every ADC input so an open
//! circuit reads 0 and is caught by the electrical range check.

use super::{HallFrame, SENSORS};

/// Number of frames in the activity window (250 ms at 10 ms per frame).
pub const WINDOW: usize = 25;
/// Consecutive rough frames needed to confirm a noise fault (100 ms).
/// Electrical faults are confirmed immediately because `HallArray` already
/// debounces them.
pub const FAULT_CONFIRM: u8 = 10;
/// Consecutive bad frames needed to confirm a stuck corner (200 ms).
pub const STUCK_CONFIRM: u8 = 20;
/// Consecutive good frames before a faulted sensor is marked as recovering.
pub const RECOVER_START: u8 = 10;
/// Consecutive good frames needed to clear a fault (500 ms).
pub const RECOVER_CONFIRM: u8 = 50;
/// Consecutive saturated frames before the module treats the sensor as
/// unavailable (50 ms). A single saturated sample is still enough to hold the
/// affected axis immediately; the delay only avoids flapping the system state.
pub const SATURATION_DEGRADE: u8 = 5;
/// A corner that moves less than this while the array moves is stuck.
const STUCK_SPAN: u16 = 4;
/// The array is considered to be moving when the median span exceeds this.
const MOVE_SPAN: u16 = 30;
/// A floating input changes direction many times per window, while a real
/// magnet movement is smooth even when it is fast. Roughness is therefore
/// detected by the number of direction reversals, not by the acceleration
/// alone: a quick but monotonic movement must not look like a fault.
const REVERSALS_MIN: u16 = 10;
/// Minimum activity and acceleration for the checks to be meaningful.
const ROUGH_DIFF: f32 = 15.0;
const ROUGH_ABS: f32 = 30.0;
/// A sustained high acceleration-to-activity ratio also indicates noise.
const ROUGH_RATIO: f32 = 0.8;
/// Smoothing coefficient of the activity estimates.
const ALPHA: f32 = 0.2;
/// Number of corner sensors. The fifth sensor (index 4) is the Z sensor and
/// is deliberately excluded from the stuck test: during pure X/Y motion its
/// reading is almost flat even when the sensor is healthy.
const CORNERS: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SensorState {
    /// Not enough samples to decide yet.
    Init,
    /// Confirmed healthy.
    Ok,
    /// One or more bad frames, but not confirmed yet.
    Suspect,
    /// Confirmed fault; the sensor is not used.
    Faulted,
    /// The sensor has been clean for a while; waiting for confirmation.
    Recovering,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SystemState {
    /// The first frames are still being collected.
    Init,
    /// All sensors are usable.
    Running,
    /// Exactly one sensor is unavailable; position is held.
    Degraded,
    /// Two or more sensors are unavailable; position is forced to zero.
    Failed,
}

#[derive(Clone, Copy)]
pub struct Health {
    pub system: SystemState,
    pub sensors: [SensorState; SENSORS],
    /// Confirmed faults (including sensors that are recovering).
    pub fault_mask: u8,
    /// Sensors with unconfirmed bad frames.
    pub suspect_mask: u8,
    /// Sensors whose current sample is outside the linear range.
    pub saturated_mask: u8,
    /// Sensors saturated long enough to make the module degraded/failed.
    pub sustained_saturation_mask: u8,
    /// True once the array has been seen moving, which makes the stuck test
    /// meaningful. Before that, a still handle and a stuck sensor look alike.
    pub verified: bool,
    /// True when the reported state differs from the previous frame.
    pub changed: bool,
}

pub struct Diagnostics {
    history: [[u16; WINDOW]; SENSORS],
    head: usize,
    filled: usize,
    previous: [u16; SENSORS],
    previous2: [u16; SENSORS],
    /// Number of samples used to prime the derivative estimates.
    primed: u8,
    /// Smoothed mean absolute first difference (activity).
    diff: [f32; SENSORS],
    /// Smoothed mean absolute second difference (roughness).
    accel: [f32; SENSORS],
    /// Peak-to-peak spread inside the activity window.
    span: [u16; SENSORS],
    /// Number of direction changes inside the activity window.
    reversals: [u16; SENSORS],
    state: [SensorState; SENSORS],
    rough_bad: [u8; SENSORS],
    stuck_bad: [u8; SENSORS],
    sat_bad: [u8; SENSORS],
    good: [u8; SENSORS],
    last_state: [SensorState; SENSORS],
    last_system: SystemState,
    last_verified: bool,
    last_saturated: u8,
    last_sustained: u8,
    motion_seen: bool,
}

impl Diagnostics {
    pub const fn new() -> Self {
        Self {
            history: [[0; WINDOW]; SENSORS],
            head: 0,
            filled: 0,
            previous: [0; SENSORS],
            previous2: [0; SENSORS],
            primed: 0,
            diff: [0.0; SENSORS],
            accel: [0.0; SENSORS],
            span: [0; SENSORS],
            reversals: [0; SENSORS],
            state: [SensorState::Init; SENSORS],
            rough_bad: [0; SENSORS],
            stuck_bad: [0; SENSORS],
            sat_bad: [0; SENSORS],
            good: [0; SENSORS],
            last_state: [SensorState::Init; SENSORS],
            last_system: SystemState::Init,
            last_verified: false,
            last_saturated: 0,
            last_sustained: 0,
            motion_seen: false,
        }
    }

    pub fn update(&mut self, frame: &HallFrame) -> Health {
        self.push(frame);

        let peer_span = median_span(&self.span, &self.state);
        let moving = peer_span > MOVE_SPAN;
        if moving {
            self.motion_seen = true;
        }

        for i in 0..SENSORS {
            let out_of_range = frame.faulted[i];
            let rough = self.diff[i] >= ROUGH_DIFF
                && self.accel[i] >= ROUGH_ABS
                && (self.reversals[i] >= REVERSALS_MIN
                    || self.accel[i] > ROUGH_RATIO * (self.diff[i] + 1.0));
            // The centre sensor is excluded: during pure X/Y motion its
            // reading is nearly constant even for a healthy sensor.
            let stuck = i < CORNERS && moving && self.span[i] <= STUCK_SPAN;

            if rough {
                self.rough_bad[i] = self.rough_bad[i].saturating_add(1);
            } else {
                self.rough_bad[i] = 0;
            }
            if stuck {
                self.stuck_bad[i] = self.stuck_bad[i].saturating_add(1);
            } else {
                self.stuck_bad[i] = 0;
            }

            if frame.saturated[i] {
                self.sat_bad[i] = self.sat_bad[i].saturating_add(1);
            } else {
                self.sat_bad[i] = 0;
            }

            let clean = !out_of_range && !rough && !stuck && !frame.saturated[i];
            if clean {
                self.good[i] = self.good[i].saturating_add(1);
            } else {
                self.good[i] = 0;
            }

            // `frame.faulted` is already debounced by `HallArray`, so an
            // electrical fault is confirmed immediately here.
            let confirmed = out_of_range
                || self.rough_bad[i] >= FAULT_CONFIRM
                || self.stuck_bad[i] >= STUCK_CONFIRM;
            self.advance(i, clean, confirmed);
        }

        let mut fault_mask = 0u8;
        let mut suspect_mask = 0u8;
        let mut any_init = false;
        for i in 0..SENSORS {
            match self.state[i] {
                SensorState::Init => any_init = true,
                SensorState::Suspect => suspect_mask |= 1 << i,
                SensorState::Faulted | SensorState::Recovering => fault_mask |= 1 << i,
                SensorState::Ok => {}
            }
        }

        let mut sustained_saturation_mask = 0u8;
        for i in 0..SENSORS {
            if self.sat_bad[i] >= SATURATION_DEGRADE {
                sustained_saturation_mask |= 1 << i;
            }
        }

        // A sustained saturation makes the sensor unavailable even though it
        // is not an electrical fault: the corresponding axis must be held and
        // the host must see that the system is no longer fully healthy.
        let unavailable = (fault_mask | sustained_saturation_mask).count_ones();
        let system = if any_init {
            SystemState::Init
        } else if unavailable >= 2 {
            SystemState::Failed
        } else if unavailable == 1 {
            SystemState::Degraded
        } else {
            SystemState::Running
        };

        let saturated = saturated_mask(&frame.saturated);
        let changed = system != self.last_system
            || self.state != self.last_state
            || self.motion_seen != self.last_verified
            || saturated != self.last_saturated
            || sustained_saturation_mask != self.last_sustained;
        self.last_system = system;
        self.last_state = self.state;
        self.last_verified = self.motion_seen;
        self.last_saturated = saturated;
        self.last_sustained = sustained_saturation_mask;

        Health {
            system,
            sensors: self.state,
            fault_mask,
            suspect_mask,
            saturated_mask: saturated,
            sustained_saturation_mask,
            verified: self.motion_seen,
            changed,
        }
    }

    fn push(&mut self, frame: &HallFrame) {
        for i in 0..SENSORS {
            let raw = frame.raw[i];
            self.history[i][self.head] = raw;

            if self.primed >= 2 {
                let diff = raw.abs_diff(self.previous[i]) as f32;
                let accel = (raw as i32 - 2 * self.previous[i] as i32 + self.previous2[i] as i32)
                    .unsigned_abs() as f32;
                self.diff[i] = self.diff[i] * (1.0 - ALPHA) + diff * ALPHA;
                self.accel[i] = self.accel[i] * (1.0 - ALPHA) + accel * ALPHA;
                self.previous2[i] = self.previous[i];
                self.previous[i] = raw;
            } else {
                // The first two samples have no meaningful derivative.
                self.previous2[i] = self.previous[i];
                self.previous[i] = raw;
                self.diff[i] = 0.0;
                self.accel[i] = 0.0;
            }
        }
        self.primed = self.primed.saturating_add(1);
        self.head = (self.head + 1) % WINDOW;
        if self.filled < WINDOW {
            self.filled += 1;
        }

        let oldest = (self.head + WINDOW - self.filled) % WINDOW;
        for i in 0..SENSORS {
            let mut low = u16::MAX;
            let mut high = 0u16;
            let mut reversals = 0u16;
            let mut previous_sign = 0i32;
            let mut have_sign = false;

            for j in 0..self.filled {
                let value = self.history[i][(oldest + j) % WINDOW];
                low = low.min(value);
                high = high.max(value);

                if j > 0 {
                    let before = self.history[i][(oldest + j - 1) % WINDOW] as i32;
                    let delta = value as i32 - before;
                    if delta.unsigned_abs() >= 3 {
                        let sign = delta.signum();
                        if have_sign && sign != previous_sign {
                            reversals = reversals.saturating_add(1);
                        }
                        previous_sign = sign;
                        have_sign = true;
                    }
                }
            }

            self.span[i] = high.saturating_sub(low);
            self.reversals[i] = reversals;
        }
    }

    fn advance(&mut self, i: usize, clean: bool, confirmed: bool) {
        let next = match self.state[i] {
            SensorState::Init => {
                if confirmed {
                    SensorState::Faulted
                } else if (clean && self.good[i] >= FAULT_CONFIRM) || self.filled >= WINDOW {
                    // Do not stay in Init forever if a sensor is only
                    // intermittently noisy: after one full window take the
                    // best decision available and let the normal state
                    // machine refine it.
                    SensorState::Ok
                } else {
                    SensorState::Init
                }
            }
            SensorState::Ok => {
                if confirmed {
                    SensorState::Faulted
                } else if clean {
                    SensorState::Ok
                } else {
                    SensorState::Suspect
                }
            }
            SensorState::Suspect => {
                if confirmed {
                    SensorState::Faulted
                } else if clean && self.good[i] >= FAULT_CONFIRM {
                    SensorState::Ok
                } else {
                    SensorState::Suspect
                }
            }
            SensorState::Faulted => {
                if !clean {
                    SensorState::Faulted
                } else if self.good[i] >= RECOVER_CONFIRM {
                    SensorState::Ok
                } else if self.good[i] >= RECOVER_START {
                    SensorState::Recovering
                } else {
                    SensorState::Faulted
                }
            }
            SensorState::Recovering => {
                if !clean {
                    SensorState::Faulted
                } else if self.good[i] >= RECOVER_CONFIRM {
                    SensorState::Ok
                } else {
                    SensorState::Recovering
                }
            }
        };

        if next != self.state[i] {
            self.state[i] = next;
            // A sensor that just changed state starts its confirmation
            // counters from scratch.
            if next == SensorState::Faulted {
                self.rough_bad[i] = 0;
                self.stuck_bad[i] = 0;
            } else if next == SensorState::Ok {
                self.rough_bad[i] = 0;
                self.stuck_bad[i] = 0;
                self.good[i] = 0;
            }
        }
    }
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self::new()
    }
}

/// Median peak-to-peak span of the healthy corner sensors.
///
/// The central sensor is deliberately excluded: during pure X/Y motion it is
/// nearly flat even when healthy, and including it makes two stuck corners
/// look like a stationary array. If every corner is unavailable, fall back to
/// all corners so the state machine can still make progress.
fn median_span(spans: &[u16; SENSORS], states: &[SensorState; SENSORS]) -> u16 {
    let mut values = [0u16; CORNERS];
    let mut count = 0;
    for i in 0..CORNERS {
        if !matches!(states[i], SensorState::Faulted | SensorState::Recovering) {
            values[count] = spans[i];
            count += 1;
        }
    }
    if count == 0 {
        values.copy_from_slice(&spans[..CORNERS]);
        count = CORNERS;
    }
    for i in 1..count {
        let mut j = i;
        while j > 0 && values[j] < values[j - 1] {
            values.swap(j, j - 1);
            j -= 1;
        }
    }
    values[count / 2]
}

fn saturated_mask(saturated: &[bool; SENSORS]) -> u8 {
    let mut mask = 0u8;
    for (i, value) in saturated.iter().enumerate() {
        if *value {
            mask |= 1 << i;
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(raw: [u16; 5], saturated: [bool; 5], faulted: [bool; 5]) -> HallFrame {
        let mut valid = [true; 5];
        for i in 0..5 {
            valid[i] = !saturated[i] && !faulted[i];
        }
        HallFrame {
            raw,
            field: [0.0; 5],
            faulted,
            saturated,
            valid,
        }
    }

    fn settle_neutral(diag: &mut Diagnostics) -> Health {
        let mut health = diag.update(&frame([2048; 5], [false; 5], [false; 5]));
        for _ in 0..40 {
            health = diag.update(&frame([2048; 5], [false; 5], [false; 5]));
        }
        health
    }

    #[test]
    fn sustained_saturation_is_reported_and_degrades_system() {
        let mut diag = Diagnostics::new();
        let health = settle_neutral(&mut diag);
        assert_eq!(health.system, SystemState::Running);

        let health = diag.update(&frame(
            [2048; 5],
            [true, false, false, false, false],
            [false; 5],
        ));
        assert_eq!(health.saturated_mask, 1);
        assert_eq!(health.sustained_saturation_mask, 0);
        assert_eq!(health.system, SystemState::Running);
        assert!(health.changed);

        let mut health = health;
        for _ in 0..4 {
            health = diag.update(&frame(
                [2048; 5],
                [true, false, false, false, false],
                [false; 5],
            ));
        }
        assert_eq!(health.saturated_mask, 1);
        assert_eq!(health.sustained_saturation_mask, 1);
        assert_eq!(health.system, SystemState::Degraded);
        assert!(health.changed);

        for _ in 0..40 {
            health = diag.update(&frame([2048; 5], [false; 5], [false; 5]));
        }
        assert_eq!(health.saturated_mask, 0);
        assert_eq!(health.sustained_saturation_mask, 0);
        assert_eq!(health.system, SystemState::Running);
    }

    #[test]
    fn two_stuck_corners_are_confirmed_and_fail_the_module() {
        let mut diag = Diagnostics::new();
        let mut health = diag.update(&frame([2048; 5], [false; 5], [false; 5]));
        for step in 1..=80u16 {
            // Corners 0 and 1 stay frozen; corners 2 and 3 move steadily so
            // the activity window sees real motion. The centre is excluded.
            let offset = step * 20;
            let raw = [2048, 2048, 2048 + offset, 2048 + offset, 2048];
            health = diag.update(&frame(raw, [false; 5], [false; 5]));
        }
        assert_eq!(
            health.fault_mask & 0b0011,
            0b0011,
            "{:?}",
            health.fault_mask
        );
        assert_eq!(health.system, SystemState::Failed);
    }
}
