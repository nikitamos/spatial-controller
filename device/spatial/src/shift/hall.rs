//! Sampling and calibration of the five SS49E Hall sensors.
//!
//! Four sensors sit at the corners of a square under the magnet, the fifth
//! sits in the centre and is used for the Z axis. Sensor order (top view,
//! +X to the right, +Y away from the user):
//! 0 = top-left, 1 = top-right, 2 = bottom-left, 3 = bottom-right, 4 = centre.

use core::{
    cell::RefCell,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};

use embassy_stm32::{
    adc::{Adc, AnyAdcChannel, SampleTime},
    pac,
    peripherals::ADC1,
};
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex};

/// Default quiescent ADC code of an SS49E at 3.3 V.
pub const DEFAULT_OFFSET: f32 = 2048.0;

/// Quiescent offsets applied to the five sensors.
///
/// The USB OUT handler and the shift task both access this state, so it is
/// kept behind a critical-section mutex rather than inside `HallArray`.
static OFFSETS: Mutex<CriticalSectionRawMutex, RefCell<[f32; SENSORS]>> =
    Mutex::new(RefCell::new([DEFAULT_OFFSET; SENSORS]));
static OFFSETS_VALID: AtomicBool = AtomicBool::new(false);
static OFFSETS_GENERATION: AtomicU32 = AtomicU32::new(0);

/// Read the offsets currently applied to the sensor features.
pub fn offsets() -> [f32; SENSORS] {
    OFFSETS.lock(|offsets| *offsets.borrow())
}

/// Whether the offsets came from an explicit shift calibration/profile.
pub fn offsets_are_valid() -> bool {
    OFFSETS_VALID.load(Ordering::Acquire)
}

/// A counter that changes whenever the offsets are replaced.
pub fn offsets_generation() -> u32 {
    OFFSETS_GENERATION.load(Ordering::Acquire)
}

/// Install a calibrated set of quiescent offsets.
pub fn install_offsets(offsets: [f32; SENSORS]) {
    OFFSETS.lock(|current| *current.borrow_mut() = offsets);
    OFFSETS_VALID.store(true, Ordering::Release);
    OFFSETS_GENERATION.fetch_add(1, Ordering::AcqRel);
}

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
/// value is about half of the ADC range. The quiescent offsets are stored
/// separately in [`OFFSETS`] so they can be updated by the USB profile handler.
#[derive(Clone, Copy)]
pub struct HallCalibration {
    pub gain: [f32; SENSORS],
    pub sign: [f32; SENSORS],
}

impl HallCalibration {
    pub const DEFAULT: Self = Self {
        gain: [1.0; SENSORS],
        sign: [1.0; SENSORS],
    };
}

pub use shift_core::{HallFrame, SENSORS};

pub struct HallArray {
    _adc: Adc<'static, ADC1>,
    channels: [u8; SENSORS],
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
        // Keep the embassy ADC handle for clock/power initialization, but
        // configure the ADC once and start conversions directly. Calling
        // `blocking_read` for every sample stops the ADC, waits for it to
        // restart and reconfigures the sequence for all 5 x 32 conversions;
        // that overshot the 10 ms shift period by itself and starved every
        // other future joined into the main task.
        let regs = pac::ADC1;
        regs.cr2().modify(|w| {
            w.set_adon(true);
            w.set_cont(false);
            w.set_dma(false);
        });
        regs.cr1().modify(|w| {
            w.set_scan(false);
            w.set_discen(false);
            w.set_eocie(false);
            w.set_ovrie(false);
        });
        regs.sqr1().modify(|w| w.set_l(0));
        let mut hw_channels = [0u8; SENSORS];
        for (i, channel) in channels.iter().enumerate() {
            let hw_channel = channel.get_hw_channel();
            hw_channels[i] = hw_channel;
            let sample_time = SAMPLE_TIME;
            if hw_channel <= 9 {
                regs.smpr2()
                    .modify(|w| w.set_smp(hw_channel as _, sample_time));
            } else {
                regs.smpr1()
                    .modify(|w| w.set_smp((hw_channel - 10) as _, sample_time));
            }
        }
        regs.sqr3().modify(|w| w.set_sq(0, hw_channels[0]));
        regs.sr().modify(|w| {
            w.set_eoc(false);
            w.set_ovr(false);
        });

        Self {
            _adc: adc,
            channels: hw_channels,
            calibration,
            faulty: [false; SENSORS],
            counter: [0; SENSORS],
        }
    }

    pub fn sample(&mut self) -> HallFrame {
        let mut frame = HallFrame {
            raw: [0; SENSORS],
            spread: [0; SENSORS],
            field: [0.0; SENSORS],
            faulted: [false; SENSORS],
            saturated: [false; SENSORS],
            valid: [true; SENSORS],
        };

        let regs = pac::ADC1;
        let mut sums = [0u32; SENSORS];
        let mut lows = [u16::MAX; SENSORS];
        let mut highs = [0u16; SENSORS];
        for _ in 0..OVERSAMPLING {
            for i in 0..SENSORS {
                regs.sqr3().modify(|w| w.set_sq(0, self.channels[i]));
                regs.sr().modify(|w| w.set_eoc(false));
                regs.cr2().modify(|w| w.set_swstart(true));
                while !regs.sr().read().strt() {}
                while !regs.sr().read().eoc() {}
                let sample = regs.dr().read().data();
                sums[i] += sample as u32;
                lows[i] = lows[i].min(sample);
                highs[i] = highs[i].max(sample);
            }
        }

        let offsets = offsets();
        for i in 0..SENSORS {
            let raw = (sums[i] / OVERSAMPLING) as u16;

            self.update_fault(i, !(FAULT_LOW..=FAULT_HIGH).contains(&raw));

            let c = &self.calibration;
            frame.raw[i] = raw;
            frame.spread[i] = highs[i] - lows[i];
            frame.faulted[i] = self.faulty[i];
            frame.saturated[i] = !(SAT_LOW..=SAT_HIGH).contains(&raw);
            frame.valid[i] = !frame.faulted[i] && !frame.saturated[i];
            if frame.valid[i] {
                frame.field[i] = c.sign[i] * c.gain[i] * (raw as f32 - offsets[i]);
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
