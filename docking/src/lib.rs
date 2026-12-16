#![no_std]
pub mod reports;

mod descriptor;
pub use descriptor::DESCRIPTOR;

pub mod constants {
    pub const USB_POLL_MS: u8 = 20;
    pub const ORIENTATION_DELAY: u64 = 20;
    pub const CALIBRATION_DELAY: u64 = 20;
}
