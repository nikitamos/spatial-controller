//! # Status module
//! This module is responsible for collecting logs
//! and error messages as well as reporting them to the host.
//!
//! The [`defmt`] global logger is provided by [`logger`]. With the
//! `usb-logging` feature enabled, encoded frames are sent to the host over a
//! USB CDC-ACM serial interface; otherwise they are sent over RTT.

mod logger;

use embassy_usb::{Builder, driver::Driver};

use crate::{Module, ModuleBuilder, StaticStorage, usb::UsbHidSink};

#[cfg(feature = "usb-logging")]
use embassy_usb::class::cdc_acm;

pub struct StatusModule<'d, D: Driver<'d>> {
    #[cfg(feature = "usb-logging")]
    serial: cdc_acm::CdcAcmClass<'d, D>,
    sink: &'static UsbHidSink,
    #[cfg(not(feature = "usb-logging"))]
    _driver: core::marker::PhantomData<(&'d (), fn() -> D)>,
}

#[cfg(feature = "usb-logging")]
pub struct StatusModuleStorage<'d> {
    com_state: cdc_acm::State<'d>,
}

#[cfg(feature = "usb-logging")]
impl<'d> StaticStorage for StatusModuleStorage<'d> {
    const DEFAULT: Self = Self {
        com_state: cdc_acm::State::new(),
    };
}

#[cfg(not(feature = "usb-logging"))]
pub struct StatusModuleStorage<'d>(core::marker::PhantomData<&'d ()>);

#[cfg(not(feature = "usb-logging"))]
impl<'d> StaticStorage for StatusModuleStorage<'d> {
    const DEFAULT: Self = Self(core::marker::PhantomData);
}

impl<'d, D: Driver<'d>> Module for StatusModule<'d, D> {
    type Storage = StatusModuleStorage<'d>;

    async fn run_on(self, _spawner: &embassy_executor::Spawner) {
        // The HID sink is not used by the status module yet, but it will be
        // needed for future status reporting alongside the log stream.
        let _ = self.sink;

        defmt::info!("status starting");

        #[cfg(feature = "usb-logging")]
        logger::run(self.serial).await;

        #[cfg(not(feature = "usb-logging"))]
        core::future::pending::<()>().await;
    }
}

pub struct StatusModuleBuilder<'b, 'd, D: Driver<'d>> {
    builder: &'b mut Builder<'d, D>,
    sink: &'static UsbHidSink,
}

impl<'b, 'd, D: Driver<'d>> StatusModuleBuilder<'b, 'd, D> {
    pub fn new(builder: &'b mut Builder<'d, D>, sink: &'static UsbHidSink) -> Self {
        Self { builder, sink }
    }
}

impl<'b, 'd, D: Driver<'d>> ModuleBuilder for StatusModuleBuilder<'b, 'd, D> {
    type Target = StatusModule<'d, D>;

    fn build(self, storage: &'static mut StatusModuleStorage<'d>) -> Self::Target {
        #[cfg(feature = "usb-logging")]
        let serial = cdc_acm::CdcAcmClass::new(
            self.builder,
            &mut storage.com_state,
            logger::PACKET_SIZE as u16,
        );

        #[cfg(not(feature = "usb-logging"))]
        {
            let _ = &self.builder;
            let _ = storage;
        }

        StatusModule {
            #[cfg(feature = "usb-logging")]
            serial,
            sink: self.sink,
            #[cfg(not(feature = "usb-logging"))]
            _driver: core::marker::PhantomData,
        }
    }
}
