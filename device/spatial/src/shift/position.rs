//! Conversion of the five sensor readings into normalized X/Y/Z coordinates.
//!
//! The implementation lives in the host-testable `shift-core` crate; this
//! wrapper preserves the firmware module path.

pub use shift_core::position::*;
