#![no_std]
pub mod reports;

mod descriptor;
pub use descriptor::DESCRIPTOR;

macro_rules! enum_from_variants {
    ($($s:ident)*) => {
        $(
            impl From<$s> for Report {
                fn from(value: $s) -> Report {
                    Report::$s(value)
                }
            }
        )*
    };
}
