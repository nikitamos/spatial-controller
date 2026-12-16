use embassy_stm32::i2c;
use glam::Vec3;

pub type Error = i2c::Error;
pub type Result<T, E = Error> = core::result::Result<T, E>;

pub trait Magnetometer {
    fn reset(&mut self) {}

    fn get_magnetic_field(&self) -> crate::Result<Vec3> {
        Ok(Vec3::ZERO)
    }

    fn get_magnetic_field_and_temperature(&self) -> (Vec3, f32) {
        (Vec3::ZERO, 0.0)
    }
}
