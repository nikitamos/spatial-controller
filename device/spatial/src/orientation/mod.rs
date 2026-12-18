use core::{
    cell::RefCell,
    f32,
    marker::PhantomData,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};
// use libm::Float;

use defmt::Display2Format;
use docking::{
    constants::ORIENTATION_DELAY,
    reports::{
        calibration::{
            CalibrationFinished, Module as CalibrationModule, Status as CalibrationStatus,
        },
        fault::{Fault, Kind as FaultKind, Module as FaultModule, RotationSensor as FaultSensor},
        nav::{RawRotationMeasurements, Rotation},
    },
};
use embassy_futures::join::join;
use embassy_stm32::{exti::ExtiInput, gpio::Input, mode::Async};
use embassy_sync::blocking_mutex::{Mutex as BlockingMutex, raw::CriticalSectionRawMutex};
use embassy_time::{Delay, Duration, Instant, Timer};
use embedded_hal::i2c::I2c;
use glam::Vec3;
use tle493d::Tlx493d;

use crate::{Module, ModuleBuilder, StaticStorage, usb::UsbHidSink};

mod field_map;

/// MLX90393 driver as wired on the device: blocking I2C on `I2C2`, no DRDY pin.
pub type MlxSensor<I> = mlx90393::MLX90393<I, Delay, Input<'static>>;

/// Hard-iron offset of the TLE493D, in millitesla, in the sensor's own frame.
///
/// Measured with the ball removed and the device still; everything the sensor
/// sees then — its own offset, PCB/soft-iron bias and Earth's field — is
/// constant because the sensor is fixed to the lab frame, so subtracting this
/// vector removes it from the field used for orientation and reporting.
pub const TLE_HARD_IRON_OFFSET_MT: Vec3 = Vec3::new(-0.104198, -0.036746, 0.036746); //Vec3::new(0.000000, 0.027829, -0.037819);
// Vec3::new(-0.062323, -0.128542, -0.013726)

/// Hard-iron offset of the MLX90393, in millitesla, in the sensor's own frame.
///
/// Measured by holding the button while resetting the device with the ball
/// removed; the calibration result is logged as a line that can be pasted
/// here. Everything the sensor sees with the ball absent — its own offset,
/// PCB/soft-iron bias and Earth's field, all constant because the sensor is
/// fixed to the lab frame — is removed by subtracting this vector.
pub const MLX_HARD_IRON_OFFSET_MT: Vec3 = Vec3::new(-0.062323, -0.128542, -0.013726);

/// Offsets currently applied to the orientation sensors.
#[derive(Clone, Copy)]
struct SensorOffsets {
    tle: Vec3,
    mlx: Vec3,
}

const INITIAL_OFFSETS: SensorOffsets = SensorOffsets {
    tle: TLE_HARD_IRON_OFFSET_MT,
    mlx: MLX_HARD_IRON_OFFSET_MT,
};

/// Shared between the USB OUT handler (profile upload/download) and the
/// orientation polling loop.
static OFFSETS: BlockingMutex<CriticalSectionRawMutex, RefCell<SensorOffsets>> =
    BlockingMutex::new(RefCell::new(INITIAL_OFFSETS));

/// Read the calibration offsets currently applied to the sensors.
pub fn orientation_offsets() -> (Vec3, Vec3) {
    OFFSETS.lock(|offsets| {
        let offsets = offsets.borrow();
        (offsets.tle, offsets.mlx)
    })
}

/// Replace the calibration offsets applied to the sensors.
pub fn install_orientation_offsets(tle: Vec3, mlx: Vec3) {
    OFFSETS.lock(|offsets| {
        *offsets.borrow_mut() = SensorOffsets { tle, mlx };
    });
}

pub struct OrientationModule<I: I2c + 'static, M: I2c + 'static> {
    sink: &'static UsbHidSink,
    tle: Option<Tlx493d<'static, I>>,
    mlx: MlxSensor<M>,
    button: ExtiInput<'static, Async>,
}

struct VecFmt(pub Vec3);

impl defmt::Format for VecFmt {
    fn format(&self, fmt: defmt::Formatter) {
        defmt::write!(fmt, "[");
        for (k, c) in self.0.to_array().into_iter().enumerate() {
            let i = libm::roundf(c * 100.0) as i32;
            let whole = i / 100;
            let frac = (i % 100).abs();
            defmt::write!(fmt, "{}.{=i32:02}", whole, frac);

            if k < 2 {
                defmt::write!(fmt, " ");
            }
        }
        defmt::write!(fmt, "]");
    }
}

/// How often an active fault is re-announced when it does not change.
///
/// The host latches faults, but a daemon that starts or reconnects after the
/// initial announcement would otherwise never learn about a fault that stays
/// active, so the device repeats it at a low rate. The daemon ignores repeats
/// that do not change its latched state.
const FAULT_REFRESH: Duration = Duration::from_secs(1);

/// Tracks the fault last reported for one sensor.
///
/// A state change is reported immediately; an unchanged active fault is
/// repeated once per [`FAULT_REFRESH`] as a heartbeat. The host latches the
/// records and ignores repeats.
struct FaultLatch {
    sensor: FaultSensor,
    current: Option<FaultKind>,
    last_report: Option<Instant>,
}

impl FaultLatch {
    const fn new(sensor: FaultSensor) -> Self {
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
            (Some(kind), _) => Fault::raised(FaultModule::Rotation, self.sensor.wire(), kind),
            (None, Some(previous)) => {
                Fault::cleared(FaultModule::Rotation, self.sensor.wire(), previous)
            }
            (None, None) => return,
        };

        self.current = fault;
        self.last_report = fault.map(|_| Instant::now());
        sink.send(report);
    }
}

/// How long to wait before retrying MLX90393 initialization after a failure.
const MLX_RETRY_DELAY: Duration = Duration::from_millis(500);

fn fault_kind<E>(error: &crate::Error<E>) -> FaultKind {
    match error {
        crate::Error::Infinite => FaultKind::InvalidData,
        _ => FaultKind::OutOfRange,
    }
}

struct TleState<I: I2c + 'static> {
    sensor: Option<Tlx493d<'static, I>>,
    fault: Option<FaultKind>,
}

impl<I: I2c + 'static> TleState<I> {
    fn new(sensor: Option<Tlx493d<'static, I>>) -> Self {
        let fault = sensor.is_none().then_some(FaultKind::OutOfRange);
        Self { sensor, fault }
    }

    fn available(&self) -> bool {
        self.sensor.is_some()
    }

    fn read(&mut self, tle_offset: Vec3) -> Option<Vec3> {
        let result = match self.sensor.as_mut() {
            Some(sensor) => read_tle(sensor, tle_offset),
            None => return None,
        };

        match result {
            Ok(field) => {
                self.fault = None;
                Some(field)
            }
            Err(crate::Error::Infinite) => {
                self.fault = Some(FaultKind::InvalidData);
                None
            }
            Err(error) => {
                defmt::error!("failed to read TLE: {}", Display2Format(&error));
                self.fault = Some(FaultKind::OutOfRange);
                // A dead TLE493D must not be addressed again: every further
                // transfer would only block the loop until the I2C timeout.
                self.sensor = None;
                None
            }
        }
    }
}

struct MlxState<M: I2c> {
    sensor: MlxSensor<M>,
    ready: bool,
    fault: Option<FaultKind>,
    retry_at: Instant,
}

impl<M: I2c> MlxState<M> {
    fn new(sensor: MlxSensor<M>) -> Self {
        Self {
            sensor,
            ready: false,
            fault: None,
            retry_at: Instant::now(),
        }
    }

    fn ready(&self) -> bool {
        self.ready
    }

    /// Initializes the MLX90393, or retries initialization after the backoff.
    fn poll_retry(&mut self) {
        if self.ready || Instant::now() < self.retry_at {
            return;
        }

        match configure_mlx(&mut self.sensor) {
            Ok(()) => {
                defmt::info!("MLX90393 initialized");
                self.ready = true;
                self.fault = None;
            }
            Err(error) => {
                defmt::error!("failed to initialize MLX: {}", Display2Format(&error));
                self.fault = Some(fault_kind(&error));
                self.retry_at = Instant::now() + MLX_RETRY_DELAY;
            }
        }
    }

    fn read(&mut self, mlx_offset: Vec3) -> Option<Vec3> {
        if !self.ready {
            return None;
        }

        match read_mlx(&mut self.sensor, mlx_offset) {
            Ok(field) => {
                self.fault = None;
                Some(field)
            }
            Err(crate::Error::Infinite) => {
                self.fault = Some(FaultKind::InvalidData);
                None
            }
            Err(error) => {
                defmt::error!("failed to read MLX: {}", Display2Format(&error));
                self.fault = Some(FaultKind::OutOfRange);
                self.ready = false;
                self.retry_at = Instant::now() + MLX_RETRY_DELAY;
                None
            }
        }
    }
}

/// In current sensor configuration TLE outputs coordinates in a left-handed frame,
/// with Z axis facing outwards.
fn rotate_tle(Vec3 { x, y, z }: Vec3) -> Vec3 {
    Vec3 { x, y, z: -z }
}

fn rotate_mlx(u: Vec3) -> Vec3 {
    u
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AxisMode {
    /// Physical yaw controls logical yaw (Rz).
    Normal,
    /// Physical yaw controls logical roll (Rx); logical yaw stays fixed.
    YawAsRoll,
}

/// Maps the physical yaw/pitch estimate onto logical yaw, pitch and roll.
///
/// Logical yaw and roll are integrated independently so that switching modes
/// freezes the inactive axis at its last value instead of jumping.
struct AxisControl {
    mode: AxisMode,
    yaw_deg: f32,
    roll_deg: f32,
    last_physical_yaw_deg: f32,
    rebase_physical_yaw: bool,
}

impl AxisControl {
    const fn new() -> Self {
        Self {
            mode: AxisMode::Normal,
            yaw_deg: 0.0,
            roll_deg: 0.0,
            last_physical_yaw_deg: 0.0,
            rebase_physical_yaw: false,
        }
    }

    fn reset(&mut self) {
        self.yaw_deg = 0.0;
        self.roll_deg = 0.0;
        self.last_physical_yaw_deg = 0.0;
        self.rebase_physical_yaw = false;
    }

    fn toggle_mode(&mut self) {
        self.mode = match self.mode {
            AxisMode::Normal => AxisMode::YawAsRoll,
            AxisMode::YawAsRoll => AxisMode::Normal,
        };
        // Start the newly active axis from the current physical yaw without
        // applying any accumulated physical-yaw delta to it.
        self.rebase_physical_yaw = true;
    }

    /// Apply a new physical yaw estimate and return `(logical_yaw, roll)`.
    fn update(&mut self, physical_yaw_deg: f32) -> (f32, f32) {
        let delta = if self.rebase_physical_yaw {
            self.rebase_physical_yaw = false;
            0.0
        } else {
            field_map::angle_diff_deg(physical_yaw_deg, self.last_physical_yaw_deg)
        };
        self.last_physical_yaw_deg = physical_yaw_deg;

        match self.mode {
            AxisMode::Normal => self.yaw_deg += delta,
            AxisMode::YawAsRoll => self.roll_deg += delta,
        }
        (self.yaw_deg, self.roll_deg)
    }
}

async fn fetch_readings<I: I2c + 'static, M: I2c + 'static>(
    sender: &'static UsbHidSink,
    tle: Option<Tlx493d<'static, I>>,
    mlx: MlxSensor<M>,
) {
    let mut prev_angles = Vec3::ZERO;
    let mut axis_control = AxisControl::new();
    let mut tle_fault = FaultLatch::new(FaultSensor::Tle493d);
    let mut mlx_fault = FaultLatch::new(FaultSensor::Mlx90393);
    let mut tle = TleState::new(tle);
    let mut mlx = MlxState::new(mlx);
    let mut tracker = field_map::Tracker::new();
    let mut applied_offsets = orientation_offsets();

    loop {
        Timer::after_millis(docking::constants::ORIENTATION_DELAY).await;

        if AXIS_SWITCH_REQUESTED.swap(false, Relaxed) {
            axis_control.toggle_mode();
            match axis_control.mode {
                AxisMode::Normal => defmt::info!("axis mode: physical yaw controls yaw"),
                AxisMode::YawAsRoll => defmt::info!("axis mode: physical yaw controls roll"),
            }
        }

        // An uploaded calibration profile changes the offsets asynchronously;
        // reset the smoothing/rotation baselines when that happens.
        let offsets = orientation_offsets();
        if offsets != applied_offsets {
            applied_offsets = offsets;
            prev_angles = Vec3::ZERO;
            tracker.reset();
            axis_control.reset();
        }
        let (tle_offset, mlx_offset) = offsets;

        mlx.poll_retry();

        if sender.take_calibration_request(CalibrationModule::Rotation) {
            defmt::info!("orientation calibration started");
            let status = if tle.available() && mlx.ready() {
                match calibrate(&mut tle, &mut mlx).await {
                    Some((tle, mlx)) => {
                        install_orientation_offsets(tle, mlx);
                        applied_offsets = (tle, mlx);
                        CalibrationStatus::Success
                    }
                    None => {
                        defmt::error!("orientation calibration failed");
                        CalibrationStatus::Failed
                    }
                }
            } else {
                defmt::warn!("orientation calibration unavailable: sensor offline");
                CalibrationStatus::Failed
            };
            tle_fault.update(sender, tle.fault);
            mlx_fault.update(sender, mlx.fault);
            sender.send(CalibrationFinished::new(
                CalibrationModule::Rotation,
                status,
            ));
            sender.finish_calibration(CalibrationModule::Rotation);
            prev_angles = Vec3::ZERO;
            tracker.reset();
            axis_control.reset();
            defmt::info!("orientation calibration finished: {}", status.wire());
            continue;
        }

        let tle_field = tle.read(tle_offset);
        let mlx_field = mlx.read(mlx_offset);
        tle_fault.update(sender, tle.fault);
        mlx_fault.update(sender, mlx.fault);

        let now = Instant::now();
        defmt::debug!("Sending raw measurement");
        let tle_raw = tle_field.unwrap_or(Vec3::ZERO);
        let mlx_raw = mlx_field.unwrap_or(Vec3::ZERO);
        sender.send(RawRotationMeasurements {
            tle_x: tle_raw.x,
            tle_y: tle_raw.y,
            tle_z: tle_raw.z,
            mlx_x: mlx_raw.x,
            mlx_y: mlx_raw.y,
            mlx_z: mlx_raw.z,
            timestamp_micros: now.as_micros(),
        });

        let Some(estimate) = tracker.update(
            tle_field.map(|field| field.to_array()),
            mlx_field.map(|field| field.to_array()),
        ) else {
            continue;
        };

        // Field-map Euler convention: R = Rz(yaw) @ Ry(pitch) @ Rx(roll).
        let (logical_yaw, logical_roll) = axis_control.update(estimate.yaw_deg);
        let target = Vec3::new(logical_roll, estimate.pitch_deg, logical_yaw);
        let d = Vec3::new(
            field_map::angle_diff_deg(target.x, prev_angles.x),
            field_map::angle_diff_deg(target.y, prev_angles.y),
            field_map::angle_diff_deg(target.z, prev_angles.z),
        );
        // Keep the fractional part in `prev_angles` so slow motion
        // accumulates instead of being truncated away every sample.
        let step = Vec3::new(d.x as i16 as f32, d.y as i16 as f32, d.z as i16 as f32);

        let yaw = logical_yaw * f32::consts::PI / 180.0;
        let pitch = estimate.pitch_deg * f32::consts::PI / 180.0;
        let roll = logical_roll * f32::consts::PI / 180.0;
        let half_yaw = yaw * 0.5;
        let half_pitch = pitch * 0.5;
        let half_roll = roll * 0.5;
        let (sy, cy) = (libm::sinf(half_yaw), libm::cosf(half_yaw));
        let (sp, cp) = (libm::sinf(half_pitch), libm::cosf(half_pitch));
        let (sr, cr) = (libm::sinf(half_roll), libm::cosf(half_roll));
        // Hamilton quaternion for Rz(yaw) * Ry(pitch) * Rx(roll).
        sender.send(Rotation {
            rx: step.x as i16,
            ry: step.y as i16,
            rz: step.z as i16,
            qx: cy * cp * sr - sy * sp * cr,
            qy: cy * sp * cr + sy * cp * sr,
            qz: sy * cp * cr - cy * sp * sr,
            qw: cy * cp * cr + sy * sp * sr,
        });
        prev_angles += step;
    }
}

/// Measures the hard-iron offset of both sensors for about two seconds.
///
/// The ball must be removed and the device held still while this runs. The
/// returned vector is the mean field of each sensor, which the caller installs
/// as the offset subtracted from later samples.
async fn calibrate<I: I2c + 'static, M: I2c + 'static>(
    tle: &mut TleState<I>,
    mlx: &mut MlxState<M>,
) -> Option<(Vec3, Vec3)> {
    const SAMPLES: u64 = 2000 / ORIENTATION_DELAY;
    let mut tle_sum = Vec3::ZERO;
    let mut mlx_sum = Vec3::ZERO;

    for _ in 0..SAMPLES {
        Timer::after_millis(ORIENTATION_DELAY).await;
        mlx_sum += mlx.read(Vec3::ZERO)?;
        tle_sum += tle.read(Vec3::ZERO)?;
    }

    let samples = SAMPLES as f32;
    Some((tle_sum / samples, mlx_sum / samples))
}

fn configure_mlx<M: I2c>(mlx: &mut MlxSensor<M>) -> crate::ResultI2c<(), M::Error> {
    mlx.init_device()?;
    mlx.set_gain(0)?;
    mlx.set_resolution(1, 1, 1)?;
    mlx.set_over_sampling(2)?;
    mlx.set_digital_filter(3)?;
    Ok(())
}

fn read_tle<I: I2c>(tle: &mut Tlx493d<'static, I>, tle_offset: Vec3) -> crate::ResultI2c<Vec3, ()> {
    let (b, t) = tle.get_magnetic_field_and_temperature()?;
    let b = rotate_tle(Vec3::from(b)) - tle_offset;
    defmt::debug!("tle={} t={}", VecFmt(b), t);
    if b.is_finite() {
        Ok(b)
    } else {
        Err(crate::Error::Infinite)
    }
}

fn read_mlx<I: I2c>(
    mlx: &mut mlx90393::MLX90393<I, Delay, Input<'_>>,
    mlx_offset: Vec3,
) -> crate::ResultI2c<Vec3, I::Error> {
    let data = mlx.read_data_by_txyz_params(true, true, true, true)?;
    let b = rotate_mlx(Vec3::new(data.x, data.y, data.z) * 1e-3) - mlx_offset;
    defmt::debug!("mlx={} t={}", VecFmt(b), data.t);
    if b.is_finite() {
        Ok(b)
    } else {
        Err(crate::Error::Infinite)
    }
}

async fn button_task(mut button: ExtiInput<'_, Async>, notifier: &AtomicBool) {
    loop {
        button.wait_for_falling_edge().await;
        Timer::after(Duration::from_millis(30)).await;

        if button.is_low() {
            notifier.store(true, Relaxed);
            defmt::debug!("button pressed");
            button.wait_for_rising_edge().await;
            Timer::after(Duration::from_millis(30)).await;
        }
    }
}

pub struct OrientationModuleConfig<I: I2c + 'static, M: I2c + 'static> {
    sink: &'static UsbHidSink,
    tle: Option<Tlx493d<'static, I>>,
    mlx: MlxSensor<M>,
    button: ExtiInput<'static, Async>,
}

impl<'m, I: I2c + 'static, M: I2c + 'static> ModuleBuilder for OrientationModuleConfig<I, M> {
    type Target = OrientationModule<I, M>;
    fn build(self, _storage: &'static mut <Self::Target as Module>::Storage) -> Self::Target {
        Self::Target {
            sink: self.sink,
            tle: self.tle,
            mlx: self.mlx,
            button: self.button,
        }
    }
}

impl<I: I2c, M: I2c> OrientationModuleConfig<I, M> {
    pub fn new(
        sink: &'static UsbHidSink,
        tle: Option<Tlx493d<'static, I>>,
        mlx: MlxSensor<M>,
        button: ExtiInput<'static, Async>,
    ) -> Self {
        Self {
            sink,
            tle,
            mlx,
            button,
        }
    }
}

pub struct OrientationModuleStaticStorage<I: I2c, M: I2c> {
    _p: PhantomData<(I, M)>,
}

impl<I: I2c, M: I2c> StaticStorage for OrientationModuleStaticStorage<I, M> {
    const DEFAULT: Self = Self { _p: PhantomData };
}

impl<I: I2c + 'static, M: I2c + 'static> Module for OrientationModule<I, M> {
    async fn run_on(self, _spawner: &embassy_executor::Spawner) {
        let comm = self.sink;
        join(
            fetch_readings(comm, self.tle, self.mlx),
            button_task(self.button, &AXIS_SWITCH_REQUESTED),
        )
        .await;
    }

    type Storage = OrientationModuleStaticStorage<I, M>;
}

static AXIS_SWITCH_REQUESTED: AtomicBool = AtomicBool::new(false);
