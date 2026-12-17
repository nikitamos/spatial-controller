//! Sampling and calibration of the five SS49E Hall sensors.
//!
//! Four sensors sit at the corners of a square under the magnet, the fifth
//! sits in the centre and is used for the Z axis. Sensor order (top view,
//! +X to the right, +Y away from the user):
//! 0 = top-left, 1 = top-right, 2 = bottom-left, 3 = bottom-right, 4 = centre.

use embassy_stm32::{
    adc::{Adc, AnyAdcChannel, SampleTime},
    peripherals::ADC1,
};

pub const SENSORS: usize = 5;

const OVERSAMPLING: u32 = 32;
const SAMPLE_TIME: SampleTime = SampleTime::CYCLES112;
/// ADC codes outside of this range indicate a broken sensor circuit.
const FAULT_LOW: u16 = 100;
const FAULT_HIGH: u16 = 4000;
/// SS49E leaves its linear range at about +-1000 Gs; at 3.3 V this maps to
/// roughly 900..3200 ADC codes. A reading outside of this window is treated
/// as saturated and is not used for the position.
const SAT_LOW: u16 = 900;
const SAT_HIGH: u16 = 3200;
/// A new state has to be confirmed by this many consecutive samples.
const CONFIRM: u8 = 5;

/// Per-sensor calibration. The sensors are ratiometric, so their quiescent
/// value is about half of the ADC range.
#[derive(Clone, Copy)]
pub struct HallCalibration {
    pub offset: [f32; SENSORS],
    pub gain: [f32; SENSORS],
    pub sign: [f32; SENSORS],
}

impl HallCalibration {
    pub const DEFAULT: Self = Self {
        offset: [2048.0; SENSORS],
        gain: [1.0; SENSORS],
        sign: [1.0; SENSORS],
    };
}

pub struct HallFrame {
    /// Averaged ADC codes.
    pub raw: [u16; SENSORS],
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

pub struct HallArray {
    adc: Adc<'static, ADC1>,
    channels: [AnyAdcChannel<'static, ADC1>; SENSORS],
    calibration: HallCalibration,
    faulty: [bool; SENSORS],
    counter: [u8; SENSORS],
}

impl HallArray {
    pub fn new(
        adc: Adc<'static, ADC1>,
        channels: [AnyAdcChannel<'static, ADC1>; SENSORS],
        calibration: HallCalibration,
    ) -> Self {
        Self {
            adc,
            channels,
            calibration,
            faulty: [false; SENSORS],
            counter: [0; SENSORS],
        }
    }

    pub fn sample(&mut self) -> HallFrame {
        let mut frame = HallFrame {
            raw: [0; SENSORS],
            field: [0.0; SENSORS],
            faulted: [false; SENSORS],
            saturated: [false; SENSORS],
            valid: [true; SENSORS],
        };

        for i in 0..SENSORS {
            let mut sum = 0u32;
            for _ in 0..OVERSAMPLING {
                sum += self.adc.blocking_read(&mut self.channels[i], SAMPLE_TIME) as u32;
            }
            let raw = (sum / OVERSAMPLING) as u16;

            self.update_fault(i, !(FAULT_LOW..=FAULT_HIGH).contains(&raw));

            let c = &self.calibration;
            frame.raw[i] = raw;
            frame.faulted[i] = self.faulty[i];
            frame.saturated[i] = !(SAT_LOW..=SAT_HIGH).contains(&raw);
            frame.valid[i] = !frame.faulted[i] && !frame.saturated[i];
            if frame.valid[i] {
                frame.field[i] = c.sign[i] * c.gain[i] * (raw as f32 - c.offset[i]);
            }
        }

        frame
    }

    fn update_fault(&mut self, i: usize, faulty: bool) {
        if faulty == self.faulty[i] {
            self.counter[i] = 0;
            return;
        }
        self.counter[i] += 1;
        if self.counter[i] >= CONFIRM {
            self.faulty[i] = faulty;
            self.counter[i] = 0;
        }
    }
}
