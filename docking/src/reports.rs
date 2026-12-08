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
        pub mlx_z: f32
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

#[gen_hid_descriptor(
    (collection=APPLICATION, usage_page=0xFF00, report_id=2) = {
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

impl<T: HidReport> From<T> for HidReportPacket<T> {
    fn from(value: T) -> HidReportPacket<T> {
        HidReportPacket {
            report_id: T::REPORT_ID,
            value,
        }
    }
}

// pub const DESCRIPTOR: [u8; 86] = [
//     0x05, 0x01, 0x09, 0x08, 0xA1, 0x01, // Translation report / Rapport de translation
//     0xA1, 0x00, 0x85, 0x01, 0x16, 0x00, 0x80, 0x26, 0xFF, 0x7F, 0x36, 0x00, 0x80, 0x46, 0xFF, 0x7F,
//     0x09, 0x30, 0x09, 0x31, 0x09, 0x32, 0x75, 0x10, 0x95, 0x03, 0x81, 0x02, 0xC0,
//     // Rotation report / Rapport de rotation
//     0xA1, 0x00, 0x85, 0x02, 0x16, 0x00, 0x80, 0x26, 0xFF, 0x7F, 0x36, 0x00, 0x80, 0x46, 0xFF, 0x7F,
//     0x09, 0x33, 0x09, 0x34, 0x09, 0x35, 0x75, 0x10, 0x95, 0x03, 0x81, 0x02, 0xC0,
//     // Button report / Rapport des boutons
//     0xA1, 0x00, 0x85, 0x03, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 32, 0x05, 0x09, 0x19, 1, 0x29,
//     32, 0x81, 0x02, 0xC0, 0xC0,
// ];
// pub const DESCRIPTOR: [u8; 146] = [
//     0x05, 0x01, 0x09, 0x08, 0xa1, 0x01, 0xa1, 0x00, 0x85, 0x01, 0x17, 0x00, 0x80, 0xff, 0xff, 0x27,
//     0xff, 0x7f, 0x00, 0x00, 0x37, 0x00, 0x80, 0xff, 0xff, 0x47, 0xff, 0x7f, 0x00, 0x00, 0x09, 0x30,
//     0x09, 0x31, 0x09, 0x32, 0x75, 0x10, 0x95, 0x03, 0x81, 0x02, 0xc0, 0xc0, 0xa1, 0x00, 0x85, 0x02,
//     0x17, 0x00, 0x80, 0xff, 0xff, 0x27, 0xff, 0x7f, 0x00, 0x00, 0x37, 0x00, 0x80, 0xff, 0xff, 0x47,
//     0xff, 0x7f, 0x00, 0x00, 0x09, 0x33, 0x09, 0x34, 0x09, 0x35, 0x75, 0x10, 0x95, 0x03, 0x81, 0x02,
//     0xc0, 0xa1, 0x00, 0x85, 0x03, 0x17, 0x00, 0x00, 0x00, 0x00, 0x27, 0x01, 0x00, 0x00, 0x00, 0x75,
//     0x01, 0x95, 0x20, 0x05, 0x09, 0x81, 0x02, 0xc0, 0x05, 0x20, 0xa1, 0x00, 0x85, 0x04, 0x17, 0x00,
//     0x80, 0xff, 0xff, 0x27, 0xff, 0x7f, 0x00, 0x00, 0x37, 0x00, 0x80, 0xff, 0xff, 0x47, 0xff, 0x7f,
//     0x00, 0x00, 0x0a, 0x85, 0x04, 0x0a, 0x85, 0x04, 0x0a, 0x85, 0x04, 0x75, 0x10, 0x95, 0x03, 0x81,
//     0x02, 0xc0,
// ];

mod de {
    macro_rules! max {
        () => ();
        ($a: expr, $b: expr $(,)?) => {
            $a.max($b)
        };
        ($a: expr, $($tail: expr),* $(,)?) => {
            $a.max(max!($($tail,)*))
        };
    }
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

    use crate::reports::nav::*;
    gen_report_deserializer!(Position, Rotation, Buttons);
}

pub use de::{DeserializedReport, deserialize_report};
pub const REPORT_BUFFER_SIZE: usize = 32;
