#![no_std]
pub mod reports;

mod descriptor;
pub use descriptor::DESCRIPTOR;

pub mod constants {
    pub const USB_POLL_MS: u8 = 5;
    pub const ORIENTATION_DELAY: u64 = 3;
    pub const CALIBRATION_DELAY: u64 = 5;
}
