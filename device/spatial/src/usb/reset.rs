//! Compatibility workaround for `embassy-usb-synopsys-otg` 0.3.3.
//!
//! The driver keeps a single snapshot of `GINTSTS` for each poll. If
//! `USBSUSP` was already latched and a host bus reset arrives, the driver can
//! process `USBRST` and then still return `Event::Suspend` from the stale
//! snapshot. `embassy-usb` then waits for a resume and never polls control
//! endpoint setup packets, leaving enumeration stuck.
//!
//! Upstream fixed this in `embassy-usb-synopsys-otg` 0.5.0 (PR #6687) by
//! clearing the stale suspend together with reset. This wrapper backports the
//! same behaviour until `embassy-stm32` can be updated to a driver release
//! containing that fix.

use core::marker::PhantomData;

use embassy_stm32::pac;
use embassy_usb::driver::{
    Bus, Driver, EndpointAddress, EndpointAllocError, EndpointType, Event, Unsupported,
};
use embassy_usb_synopsys_otg::otg_v1::Otg;

/// USB driver adapter that keeps a bus reset from being hidden by a stale
/// suspend interrupt.
pub struct ResetSafeDriver<'d, D: Driver<'d>> {
    inner: D,
    regs: Otg,
    _lifetime: PhantomData<&'d ()>,
}

impl<'d, D: Driver<'d>> ResetSafeDriver<'d, D> {
    /// Wraps an initialized USB driver.
    pub fn new(inner: D) -> Self {
        // SAFETY: `USB_OTG_FS` is the peripheral backing `D` in this device.
        let regs = unsafe { Otg::from_ptr(pac::USB_OTG_FS.as_ptr()) };
        Self {
            inner,
            regs,
            _lifetime: PhantomData,
        }
    }
}

impl<'d, D: Driver<'d>> Driver<'d> for ResetSafeDriver<'d, D> {
    type EndpointOut = D::EndpointOut;
    type EndpointIn = D::EndpointIn;
    type ControlPipe = D::ControlPipe;
    type Bus = ResetSafeBus<D::Bus>;

    fn alloc_endpoint_out(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Self::EndpointOut, EndpointAllocError> {
        self.inner
            .alloc_endpoint_out(ep_type, ep_addr, max_packet_size, interval_ms)
    }

    fn alloc_endpoint_in(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Self::EndpointIn, EndpointAllocError> {
        self.inner
            .alloc_endpoint_in(ep_type, ep_addr, max_packet_size, interval_ms)
    }

    fn start(self, control_max_packet_size: u16) -> (Self::Bus, Self::ControlPipe) {
        let (bus, control) = self.inner.start(control_max_packet_size);
        (
            ResetSafeBus {
                inner: bus,
                regs: self.regs,
                initialized: false,
                reconnected: false,
            },
            control,
        )
    }
}

/// Bus adapter used by [`ResetSafeDriver`].
pub struct ResetSafeBus<B> {
    inner: B,
    regs: Otg,
    initialized: bool,
    reconnected: bool,
}

impl<B: Bus> Bus for ResetSafeBus<B> {
    async fn enable(&mut self) {
        if !self.reconnected {
            self.reconnected = true;
            // The board may be connected while the firmware is being flashed.
            // A short and explicit disconnect makes the host notice a fresh
            // attach and issue a bus reset even though the cable never moved.
            defmt::trace!(
                "forcing USB reconnect after startup (sdis={})",
                self.regs.dctl().read().sdis()
            );
            self.regs.dctl().modify(|w| w.set_sdis(true));
            defmt::trace!(
                "USB reconnect disconnect asserted (sdis={})",
                self.regs.dctl().read().sdis()
            );
            // Busy-wait instead of awaiting a timer: this runs once at startup
            // before the USB peripheral is enabled, and avoids relying on the
            // async timer state machine while `enable()` is still in progress.
            // 1.6M iterations of a 3-cycle loop at 96 MHz is about 50 ms.
            cortex_m::asm::delay(1_600_000);
            defmt::trace!(
                "USB reconnect timer elapsed (sdis={})",
                self.regs.dctl().read().sdis()
            );
            self.regs.dctl().modify(|w| w.set_sdis(false));
            // While SDIS held the device off the bus, the core could latch
            // USBSUSP. Clear it before resuming polls, otherwise the first
            // poll reports a stale suspend and the device misses enumeration.
            self.regs.gintsts().write(|w| w.set_usbsusp(true));
            defmt::trace!(
                "USB reconnect released (sdis={})",
                self.regs.dctl().read().sdis()
            );
        }
        self.inner.enable().await;
    }

    async fn disable(&mut self) {
        self.inner.disable().await;
    }

    async fn poll(&mut self) -> Event {
        // The first poll initializes the peripheral and returns
        // `PowerDetected`, so don't touch its registers before that.
        if !self.initialized {
            self.initialized = true;
            return self.inner.poll().await;
        }

        loop {
            // A reset supersedes an earlier suspend. Clear the stale suspend
            // before the inner driver snapshots `GINTSTS`, so one poll cannot
            // process the reset and still report `Event::Suspend`.
            let ints = self.regs.gintsts().read();
            let saw_reset = ints.usbrst() || ints.enumdne();
            if ints.usbsusp() && saw_reset {
                defmt::trace!("clearing stale USB suspend across reset");
                self.regs.gintsts().write(|w| w.set_usbsusp(true));
            }

            let event = self.inner.poll().await;

            // The inner driver may have processed the reset and returned an
            // event while the core latched a new USBSUSP. Clear it after the
            // reset handling as well, matching upstream's reset and
            // enumeration-done branches.
            if saw_reset || event == Event::Reset {
                defmt::trace!("clearing stale USB suspend after reset");
                self.regs.gintsts().write(|w| w.set_usbsusp(true));
            }

            // During initial attach the core can latch USBSUSP while the host
            // is still debouncing the connection, before it sends the first
            // bus reset/SETUP. Reporting Suspend here makes `embassy-usb` stop
            // polling the control endpoint, so GET_DESCRIPTOR times out. Stay
            // in the normal polling loop instead; a real bus event will still
            // wake the bus through the interrupt handler.
            if event == Event::Suspend {
                defmt::trace!("ignoring early USB suspend before enumeration");
                continue;
            }

            return event;
        }
    }

    fn endpoint_set_enabled(&mut self, ep_addr: EndpointAddress, enabled: bool) {
        self.inner.endpoint_set_enabled(ep_addr, enabled);
    }

    fn endpoint_set_stalled(&mut self, ep_addr: EndpointAddress, stalled: bool) {
        self.inner.endpoint_set_stalled(ep_addr, stalled);
    }

    fn endpoint_is_stalled(&mut self, ep_addr: EndpointAddress) -> bool {
        self.inner.endpoint_is_stalled(ep_addr)
    }

    fn force_reset(&mut self) -> Result<(), Unsupported> {
        self.inner.force_reset()
    }

    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        self.inner.remote_wakeup().await
    }
}
