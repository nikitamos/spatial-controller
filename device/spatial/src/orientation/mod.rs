use core::{
    f32,
    marker::PhantomData,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};
// use libm::Float;

use defmt::Debug2Format;
use docking::reports::{self, nav::{Buttons, RawRotationMeasurements, Rotation}};
use embassy_futures::join::join;
use embassy_stm32::{exti::ExtiInput, gpio::Input, mode::Async};
use embassy_time::{Delay, Timer};
use embedded_hal::i2c::I2c;
use glam::{I16Vec3, IVec3, Vec3};
use tle493d::{
    Tlx493d,
    i2c::{I2cInterface, I2cInterfaceVTable},
    types::SensorType,
};

use crate::{Module, ModuleBuilder, StaticStorage, usb::UsbHidSink};

/// MLX90393 driver as wired on the device: blocking I2C on `I2C2`, no DRDY pin.
pub type MlxSensor<I> = mlx90393::MLX90393<I, Delay, Input<'static>>;

/// Hard-iron offset of the TLE493D, in millitesla, in the sensor's own frame.
///
/// Measured with the ball removed and the device still; everything the sensor
/// sees then — its own offset, PCB/soft-iron bias and Earth's field — is
/// constant because the sensor is fixed to the lab frame, so subtracting this
/// vector removes it from the field used for orientation and reporting.
pub const TLE_HARD_IRON_OFFSET_MT: Vec3 = Vec3::new(0.000000, 0.027829, -0.037819);

/// Hard-iron offset of the MLX90393, in millitesla, in the sensor's own frame.
///
/// Measured by holding the button while resetting the device with the ball
/// removed; the calibration result is logged as a line that can be pasted
/// here. Everything the sensor sees with the ball absent — its own offset,
/// PCB/soft-iron bias and Earth's field, all constant because the sensor is
/// fixed to the lab frame — is removed by subtracting this vector.
pub const MLX_HARD_IRON_OFFSET_MT: Vec3 = Vec3::new(-0.146334, -0.067464, 0.647432);

pub struct OrientationModule<I: I2c + 'static, M: I2c + 'static> {
    sink: &'static UsbHidSink,
    tle: Tlx493d<'static, I>,
    mlx: MlxSensor<M>,
    mlx_offset: Vec3,
    button: ExtiInput<'static, Async>,
}

type Sensor = tle493d::types::W2B6;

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

// #[embassy_executor::task]
async fn fetch_readings<I: I2c + 'static, M: I2c + 'static>(
    sender: &'static UsbHidSink,
    mut sensor: Tlx493d<'static, I>,
    mut mlx: MlxSensor<M>,
    mlx_offset: Vec3,
) {
    let mut prev_angles = Vec3::ZERO;
    let mut prev_smoothed: Vec3 = Vec3::ZERO;
    let mut prev_raw = I16Vec3::ZERO;
    let mut send_raw = true;
    const ALPHA: f32 = 0.4;
    loop {
        Timer::after_millis(100).await;

        // Second sensor: MLX90393 on I2C2. Same role as the TLE493D, but on a
        // different bus and with the hard-iron offset removed.
        let mlx_field = match mlx.read_data_by_txyz_params(true, true, true, true) {
            Ok(data) => {
                let b = Vec3::new(data.x, data.y, data.z) * 1e-3 - mlx_offset;
                defmt::debug!("mlx={} t={}", VecFmt(b), data.t);
                Some(b)
            }
            Err(e) => {
                defmt::error!("MLX90393 measurement failed: {}", Debug2Format(&e));
                None
            }
        };

        match sensor.get_magnetic_field_and_temperature() {
            Ok((field, t)) => {
                if let Ok(f) = sensor.get_raw_magnetic_field() {
                    defmt::debug!("raw={}", f);
                    // let f = I16Vec3::from(f);
                    // if (prev_raw - f).abs().max_element() < 3 {
                    //     continue;
                    // }
                    // prev_raw = f;
                }

                let b = glam::Vec3::from(field) - TLE_HARD_IRON_OFFSET_MT;
                if send_raw {
                    defmt::debug!("Sending raw measurement");
                    let mlx = mlx_field.unwrap_or(Vec3::ZERO);
                    sender.send(RawRotationMeasurements {
                        tle_x: b.x,
                        tle_y: b.y,
                        tle_z: b.z,
                        mlx_x: mlx.x,
                        mlx_y: mlx.y,
                        mlx_z: mlx.z,
                    });
                }
                if b.is_nan() {
                    continue;
                }
                let f = ALPHA * b + prev_smoothed * (1.0 - ALPHA);
                prev_smoothed = f;
                defmt::debug!(
                    "b={}, F={}, t={}, prev={}",
                    VecFmt(b),
                    VecFmt(f),
                    t,
                    VecFmt(prev_smoothed)
                );
                // defmt::debug!("F={}", &f.to_array());

                if f.length() < 0.5 {
                    continue;
                }

                let f = f.normalize();

                let yaw = libm::atan2f(-f.x, -f.z); // radians, around +Y
                let pitch = libm::asinf(f.y.clamp(-1.0, 1.0)); // radians, around +X (clamp for FP safety)
                let roll = 0.0_f32;

                // convert to degrees
                let euler = Vec3::new(pitch, yaw, roll) * 180.0 / f32::consts::PI;
                let d = euler - prev_angles;
                sender.send(Rotation {
                    rx: d.x as i16,
                    ry: d.y as i16,
                    rz: d.z as i16,
                });
                prev_angles = euler;
                if BUTTON_DOWN.load(Relaxed) {
                    send_raw = !send_raw;
                } 
            }
            Err(e) => {
                defmt::error!("Failed to perform measurement: {}", Debug2Format(&e));
            }
        }
    }
}

use embassy_time::Duration;

async fn button_task(mut button: ExtiInput<'_, Async>, notifier: &AtomicBool) {
    loop {
        notifier.store(false, Relaxed);
        button.wait_for_falling_edge().await;

        Timer::after(Duration::from_millis(30)).await;

        while button.is_low() {
            notifier.store(true, Relaxed);
            defmt::debug!("button pressed");
            button.wait_for_rising_edge().await;
            Timer::after(Duration::from_millis(30)).await;
        }
    }
}

pub struct OrientationModuleConfig<I: I2c + 'static, M: I2c + 'static> {
    sink: &'static UsbHidSink,
    tle: Tlx493d<'static, I>,
    mlx: MlxSensor<M>,
    mlx_offset: Vec3,
    button: ExtiInput<'static, Async>,
}

impl<'m, I: I2c + 'static, M: I2c + 'static> ModuleBuilder for OrientationModuleConfig<I, M> {
    type Target = OrientationModule<I, M>;
    fn build(self, _storage: &'static mut <Self::Target as Module>::Storage) -> Self::Target {
        Self::Target {
            sink: self.sink,
            tle: self.tle,
            mlx: self.mlx,
            mlx_offset: self.mlx_offset,
            button: self.button,
        }
    }
}

impl<I: I2c, M: I2c> OrientationModuleConfig<I, M> {
    pub fn new(
        sink: &'static UsbHidSink,
        tle: Tlx493d<'static, I>,
        mlx: MlxSensor<M>,
        mlx_offset: Vec3,
        button: ExtiInput<'static, Async>,
    ) -> Self {
        Self {
            sink,
            tle,
            mlx,
            mlx_offset,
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
            fetch_readings(comm, self.tle, self.mlx, self.mlx_offset),
            button_task(self.button, &BUTTON_DOWN),
        )
        .await;
    }

    type Storage = OrientationModuleStaticStorage<I, M>;
}

static BUTTON_DOWN: AtomicBool = AtomicBool::new(false);
