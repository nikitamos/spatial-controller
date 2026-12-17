use usbd_hid::descriptor::generator_prelude::*;
use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout, Unaligned};

// #[gen_hid_descriptor(
//     (collection = APPLICATION, usage_page = GENERIC_DESKTOP, usage = MULTI_AXIS_CONTROLLER) = {
//         (collection = PHYSICAL,) = {
//             (report_id=1,) = {
//                 (usage = 0x33,) = {
//                     #[item_settings(data,variable,absolute)] input
//                 };
//                 (usage = 0x34,) = {
//                     #[item_settings(data,variable,absolute)] input
//                 };
//                 (usage = 0x35,) = {
//                     #[item_settings(data,variable,absolute)] input;
//                 };
//             };
//         };
//         (collection = PHYSICAL,) = {
//             (report_id=2,) = {
//                 (usage = 0x33,) = {
//                     #[item_settings(data,variable,absolute)] input
//                 };
//                 (usage = 0x34,) = {
//                     #[item_settings(data,variable,absolute)] input
//                 };
//                 (usage = 0x35,) = {
//                     #[item_settings(data,variable,absolute)] input;
//                 };
//             };
//         };
//     }
// )]

pub trait HidReport: IntoBytes + Immutable + KnownLayout {
    const REPORT_ID: u8;
}
pub mod nav {
    use super::HidReport;
    use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout, Unaligned};
    #[derive(IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Debug)]
    #[repr(C, packed)]
    pub struct Rotation {
        pub rx: i16,
        pub ry: i16,
        pub rz: i16,
        /// Absolute orientation quaternion (Hamilton, right-handed, unit
        /// length), components in `x, y, z, w` order.
        pub qx: f32,
        pub qy: f32,
        pub qz: f32,
        pub qw: f32,
    }

    impl HidReport for Rotation {
        const REPORT_ID: u8 = 2;
    }

    #[repr(C, packed)]
    #[derive(IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Debug)]
    pub struct Position {
        pub x: i16,
        pub y: i16,
        pub z: i16,
    }
    impl HidReport for Position {
        const REPORT_ID: u8 = 1;
    }

    #[repr(C, packed)]
    #[derive(IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Debug)]
    pub struct RawRotationMeasurements {
        pub tle_x: f32,
        pub tle_y: f32,
        pub tle_z: f32,
        pub mlx_x: f32,
        pub mlx_y: f32,
        pub mlx_z: f32,
        pub timestamp_micros: u64,
    }
    impl HidReport for RawRotationMeasurements {
        const REPORT_ID: u8 = 4;
    }

    #[repr(C, packed)]
    #[derive(IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Debug)]
    pub struct Buttons(pub u32);
    impl HidReport for Buttons {
        const REPORT_ID: u8 = 3;
    }
}

#[repr(C, packed)]
#[derive(IntoBytes, FromBytes, Immutable, Unaligned)]
pub struct RotationCalibration {
    pub x: u8,
}

#[repr(C, packed)]
#[derive(IntoBytes, FromBytes, Immutable, Unaligned)]
pub struct PositionCalibration {
    pub z: u8,
}

/// Defines a single-byte enum together with its wire conversions.
macro_rules! wire_enum {
    (
        $(#[$meta:meta])*
        $name:ident { $($(#[$vmeta:meta])* $variant:ident = $value:expr),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[repr(u8)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($(#[$vmeta])* $variant = $value),+
        }

        impl $name {
            /// The value used on the wire.
            pub const fn wire(self) -> u8 {
                self as u8
            }
        }

        impl TryFrom<u8> for $name {
            type Error = u8;

            fn try_from(value: u8) -> Result<Self, u8> {
                match value {
                    $($value => Ok(Self::$variant),)+
                    other => Err(other),
                }
            }
        }
    };
}

/// Vendor-defined fault reporting.
///
/// A sensor (or its module) raises a fault when it cannot produce usable data.
/// The report carries one fault record. The device reports every state change
/// immediately and repeats active faults once per second as a heartbeat, so a
/// host that reconnects can rebuild the full state by latching the records.
pub mod fault {
    use super::HidReport;
    use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout, Unaligned};

    /// Report ID of the vendor-defined fault report.
    pub const REPORT_ID: u8 = 5;

    wire_enum! {
        /// Module which owns the faulted sensor.
        Module {
            /// Orientation module (TLE493D, MLX90393).
            Rotation = 0,
            /// Position module (sensors 1..=5).
            Position = 1,
        }
    }

    wire_enum! {
        /// Sensor of the orientation module.
        RotationSensor {
            /// Infineon TLE493D on I2C1.
            Tle493d = 0,
            /// Melexis MLX90393 on I2C2.
            Mlx90393 = 1,
        }
    }

    wire_enum! {
        /// Why a sensor is faulted.
        Kind {
            /// No usable sample: the sensor did not answer on its bus, or the
            /// sample is outside the range the module can represent.
            OutOfRange = 1,
            /// The sensor answered with data that failed validation.
            InvalidData = 2,
        }
    }

    wire_enum! {
        /// Whether the fault was raised or cleared.
        State {
            Cleared = 0,
            Active = 1,
        }
    }

    /// Payload of the vendor-defined fault report.
    ///
    /// Wire format (after the report ID): `module`, `sensor`, `kind`, `state`.
    /// All fields are single bytes; see [`Module`], [`RotationSensor`],
    /// [`Kind`] and [`State`] for the allowed values.
    ///
    /// For [`Module::Rotation`] the `sensor` field carries a [`RotationSensor`]
    /// value; for [`Module::Position`] it carries the position sensor number
    /// `1..=5`.
    #[repr(C, packed)]
    #[derive(
        IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Copy, Debug, PartialEq, Eq,
    )]
    pub struct Fault {
        pub module: u8,
        pub sensor: u8,
        pub kind: u8,
        pub state: u8,
    }

    impl HidReport for Fault {
        const REPORT_ID: u8 = REPORT_ID;
    }

    impl Fault {
        /// A fault that has just been raised.
        pub const fn raised(module: Module, sensor: u8, kind: Kind) -> Self {
            Self {
                module: module.wire(),
                sensor,
                kind: kind.wire(),
                state: State::Active.wire(),
            }
        }

        /// A fault that has just been cleared. `kind` is the fault that was
        /// active before, so that the host can report what went away.
        pub const fn cleared(module: Module, sensor: u8, kind: Kind) -> Self {
            Self {
                module: module.wire(),
                sensor,
                kind: kind.wire(),
                state: State::Cleared.wire(),
            }
        }

        pub fn module(&self) -> Result<Module, u8> {
            Module::try_from(self.module)
        }

        pub fn kind(&self) -> Result<Kind, u8> {
            Kind::try_from(self.kind)
        }

        pub fn is_active(&self) -> bool {
            self.state == State::Active.wire()
        }
    }
}

/// Vendor-defined health/status report for the position module.
///
/// The position report carries only X/Y/Z. This additive input report tells
/// the host whether those coordinates are live, held because an axis is
/// unavailable, or forced to zero because the module failed. Masks use bit
/// `i` for Hall sensor `i` (D1 = bit 0, ..., D5 = bit 4).
pub mod health {
    use super::HidReport;
    use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout, Unaligned};

    /// Report ID of the position-module health report.
    pub const REPORT_ID: u8 = 12;

    wire_enum! {
        /// Overall health of the position module.
        SystemState {
            /// Startup: sensors are still being validated.
            Init = 0,
            /// All sensors are usable.
            Running = 1,
            /// One sensor is unavailable; affected axes are held.
            Degraded = 2,
            /// Two or more sensors are unavailable; position is forced to zero.
            Failed = 3,
        }
    }

    /// Payload of the health report (after the report ID).
    #[repr(C, packed)]
    #[derive(
        IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Copy, Debug, PartialEq, Eq,
    )]
    pub struct Health {
        pub system: u8,
        pub fault_mask: u8,
        pub suspect_mask: u8,
        pub saturated_mask: u8,
        pub sustained_saturation_mask: u8,
        pub verified: u8,
    }

    impl HidReport for Health {
        const REPORT_ID: u8 = REPORT_ID;
    }

    impl Health {
        pub const fn new(
            system: SystemState,
            fault_mask: u8,
            suspect_mask: u8,
            saturated_mask: u8,
            sustained_saturation_mask: u8,
            verified: bool,
        ) -> Self {
            Self {
                system: system.wire(),
                fault_mask,
                suspect_mask,
                saturated_mask,
                sustained_saturation_mask,
                verified: if verified { 1 } else { 0 },
            }
        }

        pub fn system(&self) -> Result<SystemState, u8> {
            SystemState::try_from(self.system)
        }

        pub const fn is_verified(&self) -> bool {
            self.verified != 0
        }
    }
}

/// Vendor-defined calibration protocol.
///
/// The host starts a calibration by sending [`CalibrationRequest`] on the OUT
/// endpoint. The device runs the calibration and reports the outcome with
/// [`CalibrationFinished`] on the IN endpoint. Both reports use the
/// vendor-defined usage page `0xFF00`.
pub mod calibration {
    use super::HidReport;
    use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout, Unaligned};

    /// Report ID of the OUT calibration request.
    pub const REQUEST_REPORT_ID: u8 = 6;
    /// Report ID of the IN calibration completion report.
    pub const FINISHED_REPORT_ID: u8 = 7;
    /// Report ID of the OUT calibration profile upload.
    pub const PROFILE_UPLOAD_REPORT_ID: u8 = 8;
    /// Report ID of the OUT calibration profile request.
    pub const PROFILE_REQUEST_REPORT_ID: u8 = 9;
    /// Report ID of the IN calibration profile report.
    pub const PROFILE_REPORT_ID: u8 = 10;
    /// Report ID of the OUT device reset request.
    pub const RESET_REPORT_ID: u8 = 11;

    wire_enum! {
        /// Module whose calibration is being requested or reported.
        Module {
            /// Orientation module (TLE493D, MLX90393).
            Rotation = 0,
            /// Position module (sensors 1..=5).
            Position = 1,
        }
    }

    wire_enum! {
        /// Outcome of a calibration run.
        Status {
            /// The calibration completed and the new offsets were applied.
            Success = 0,
            /// The calibration could not complete; the previous offsets are
            /// kept.
            Failed = 1,
        }
    }

    /// OUT report that asks the device to calibrate a module.
    ///
    /// Wire format (after the report ID): one byte, the [`Module`] value.
    #[repr(C, packed)]
    #[derive(
        IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Copy, Debug, PartialEq, Eq,
    )]
    pub struct CalibrationRequest {
        pub module: u8,
    }

    impl HidReport for CalibrationRequest {
        const REPORT_ID: u8 = REQUEST_REPORT_ID;
    }

    impl CalibrationRequest {
        pub const fn new(module: Module) -> Self {
            Self {
                module: module.wire(),
            }
        }

        pub fn module(&self) -> Result<Module, u8> {
            Module::try_from(self.module)
        }
    }

    /// IN report that announces the outcome of a calibration run.
    ///
    /// Wire format (after the report ID): `module`, `status`.
    #[repr(C, packed)]
    #[derive(
        IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Copy, Debug, PartialEq, Eq,
    )]
    pub struct CalibrationFinished {
        pub module: u8,
        pub status: u8,
    }

    impl HidReport for CalibrationFinished {
        const REPORT_ID: u8 = FINISHED_REPORT_ID;
    }

    impl CalibrationFinished {
        pub const fn new(module: Module, status: Status) -> Self {
            Self {
                module: module.wire(),
                status: status.wire(),
            }
        }

        pub fn module(&self) -> Result<Module, u8> {
            Module::try_from(self.module)
        }

        pub fn status(&self) -> Result<Status, u8> {
            Status::try_from(self.status)
        }
    }

    /// Calibration offsets shared by the calibration profile reports.
    ///
    /// Wire format: six little-endian `f32` orientation offsets in millitesla
    /// (`tle_x`, `tle_y`, `tle_z`, `mlx_x`, `mlx_y`, `mlx_z`), followed by
    /// five little-endian `f32` position-module quiescent ADC offsets
    /// (`shift_d1`..`shift_d5`) and one validity byte.
    #[repr(C, packed)]
    #[derive(
        IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Copy, Debug, PartialEq,
    )]
    pub struct Profile {
        pub tle_x: f32,
        pub tle_y: f32,
        pub tle_z: f32,
        pub mlx_x: f32,
        pub mlx_y: f32,
        pub mlx_z: f32,
        pub shift_d1: f32,
        pub shift_d2: f32,
        pub shift_d3: f32,
        pub shift_d4: f32,
        pub shift_d5: f32,
        /// Non-zero when the position-module fields are calibrated.
        pub shift_valid: u8,
    }

    impl Profile {
        /// Whether the position-module part of the profile is present.
        pub const fn shift_is_valid(&self) -> bool {
            self.shift_valid != 0
        }
    }

    /// OUT report that uploads a calibration profile to the device.
    #[repr(C, packed)]
    #[derive(
        IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Copy, Debug, PartialEq,
    )]
    pub struct ProfileUpload {
        pub tle_x: f32,
        pub tle_y: f32,
        pub tle_z: f32,
        pub mlx_x: f32,
        pub mlx_y: f32,
        pub mlx_z: f32,
        pub shift_d1: f32,
        pub shift_d2: f32,
        pub shift_d3: f32,
        pub shift_d4: f32,
        pub shift_d5: f32,
        pub shift_valid: u8,
    }

    impl HidReport for ProfileUpload {
        const REPORT_ID: u8 = PROFILE_UPLOAD_REPORT_ID;
    }

    impl From<Profile> for ProfileUpload {
        fn from(profile: Profile) -> Self {
            Self {
                tle_x: profile.tle_x,
                tle_y: profile.tle_y,
                tle_z: profile.tle_z,
                mlx_x: profile.mlx_x,
                mlx_y: profile.mlx_y,
                mlx_z: profile.mlx_z,
                shift_d1: profile.shift_d1,
                shift_d2: profile.shift_d2,
                shift_d3: profile.shift_d3,
                shift_d4: profile.shift_d4,
                shift_d5: profile.shift_d5,
                shift_valid: profile.shift_valid,
            }
        }
    }

    impl ProfileUpload {
        pub const fn profile(&self) -> Profile {
            Profile {
                tle_x: self.tle_x,
                tle_y: self.tle_y,
                tle_z: self.tle_z,
                mlx_x: self.mlx_x,
                mlx_y: self.mlx_y,
                mlx_z: self.mlx_z,
                shift_d1: self.shift_d1,
                shift_d2: self.shift_d2,
                shift_d3: self.shift_d3,
                shift_d4: self.shift_d4,
                shift_d5: self.shift_d5,
                shift_valid: self.shift_valid,
            }
        }
    }

    /// OUT report that asks the device to send its current calibration profile.
    ///
    /// The payload is a single reserved byte for the HID descriptor.
    #[repr(C, packed)]
    #[derive(
        IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Copy, Debug, PartialEq, Eq,
    )]
    pub struct ProfileRequest {
        pub reserved: u8,
    }

    impl HidReport for ProfileRequest {
        const REPORT_ID: u8 = PROFILE_REQUEST_REPORT_ID;
    }

    impl ProfileRequest {
        pub const fn new() -> Self {
            Self { reserved: 0 }
        }
    }

    impl Default for ProfileRequest {
        fn default() -> Self {
            Self::new()
        }
    }

    /// IN report that returns the device's current calibration profile.
    #[repr(C, packed)]
    #[derive(
        IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Copy, Debug, PartialEq,
    )]
    pub struct ProfileReport {
        pub tle_x: f32,
        pub tle_y: f32,
        pub tle_z: f32,
        pub mlx_x: f32,
        pub mlx_y: f32,
        pub mlx_z: f32,
        pub shift_d1: f32,
        pub shift_d2: f32,
        pub shift_d3: f32,
        pub shift_d4: f32,
        pub shift_d5: f32,
        pub shift_valid: u8,
    }

    impl HidReport for ProfileReport {
        const REPORT_ID: u8 = PROFILE_REPORT_ID;
    }

    impl From<Profile> for ProfileReport {
        fn from(profile: Profile) -> Self {
            Self {
                tle_x: profile.tle_x,
                tle_y: profile.tle_y,
                tle_z: profile.tle_z,
                mlx_x: profile.mlx_x,
                mlx_y: profile.mlx_y,
                mlx_z: profile.mlx_z,
                shift_d1: profile.shift_d1,
                shift_d2: profile.shift_d2,
                shift_d3: profile.shift_d3,
                shift_d4: profile.shift_d4,
                shift_d5: profile.shift_d5,
                shift_valid: profile.shift_valid,
            }
        }
    }

    impl ProfileReport {
        pub const fn profile(&self) -> Profile {
            Profile {
                tle_x: self.tle_x,
                tle_y: self.tle_y,
                tle_z: self.tle_z,
                mlx_x: self.mlx_x,
                mlx_y: self.mlx_y,
                mlx_z: self.mlx_z,
                shift_d1: self.shift_d1,
                shift_d2: self.shift_d2,
                shift_d3: self.shift_d3,
                shift_d4: self.shift_d4,
                shift_d5: self.shift_d5,
                shift_valid: self.shift_valid,
            }
        }
    }

    /// OUT report that asks the device to reset itself.
    ///
    /// The payload is a single reserved byte for the HID descriptor.
    #[repr(C, packed)]
    #[derive(
        IntoBytes, FromBytes, Immutable, Unaligned, KnownLayout, Clone, Copy, Debug, PartialEq, Eq,
    )]
    pub struct ResetRequest {
        pub reserved: u8,
    }

    impl HidReport for ResetRequest {
        const REPORT_ID: u8 = RESET_REPORT_ID;
    }

    impl ResetRequest {
        pub const fn new() -> Self {
            Self { reserved: 0 }
        }
    }

    impl Default for ResetRequest {
        fn default() -> Self {
            Self::new()
        }
    }
}

#[gen_hid_descriptor(
    (collection=APPLICATION, usage_page=0xFF00, report_id=13) = {
        (usage_page=0xFF00,) = {
            (usage = 0x01,) = {
                #[item_settings(data,variable)] w=feature
            };
        };
    }
)]
#[derive(IntoBytes, Immutable, Unaligned)]
pub struct Status {
    pub w: u8,
}

#[derive(IntoBytes, Immutable, Unaligned, KnownLayout)]
#[repr(C, packed)]
pub struct HidReportPacket<T: IntoBytes + Immutable + KnownLayout> {
    report_id: u8,
    value: T,
}

impl<T: IntoBytes + Immutable + KnownLayout> HidReportPacket<T> {
    /// The report ID followed by the packed payload, as written to the wire.
    pub fn wire_bytes(&self) -> &[u8] {
        <Self as IntoBytes>::as_bytes(self)
    }
}

impl<T: HidReport> From<T> for HidReportPacket<T> {
    fn from(value: T) -> HidReportPacket<T> {
        HidReportPacket {
            report_id: T::REPORT_ID,
            value,
        }
    }
}

mod de {
    macro_rules! gen_report_deserializer {
        ($($report:ident),+ $(,)?) => {
            #[derive(Debug)]
            pub enum DeserializedReport {
                $($report($report),)+
            }

            pub fn deserialize_report(
                buffer: &[u8],
            ) -> ::core::option::Option<DeserializedReport> {
                // First byte is the report ID; the rest is the payload.
                let (&id, payload) = match buffer.split_first() {
                    ::core::option::Option::Some(pair) => pair,
                    ::core::option::Option::None => return ::core::option::Option::None,
                };

                $(
                    if id == <$report as $crate::reports::HidReport>::REPORT_ID {
                        // `?` returns `None` if `payload` is too short for this type.
                        let (value, _rest) =
                            <$report as ::zerocopy::FromBytes>::read_from_prefix(payload).ok()?;
                        return ::core::option::Option::Some(
                            DeserializedReport::$report(value),
                        );
                    }
                )+

                ::core::option::Option::None
            }
        };
    }

    use crate::reports::calibration::{CalibrationFinished, ProfileReport};
    use crate::reports::fault::Fault;
    use crate::reports::health::Health;
    use crate::reports::nav::*;
    gen_report_deserializer!(
        Position,
        Rotation,
        Buttons,
        RawRotationMeasurements,
        Fault,
        CalibrationFinished,
        ProfileReport,
        Health
    );
}

pub use de::{DeserializedReport, deserialize_report};
pub const REPORT_BUFFER_SIZE: usize = 48;
