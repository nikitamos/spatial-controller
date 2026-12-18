#![no_std]
pub mod reports;

mod descriptor;
pub use descriptor::DESCRIPTOR;

pub mod constants {
    pub const USB_POLL_MS: u8 = 3;
    pub const ORIENTATION_DELAY: u64 = 6;
    pub const POSITION_DELAY: u64 = ORIENTATION_DELAY;
    pub const CALIBRATION_DELAY: u64 = 6;
}
