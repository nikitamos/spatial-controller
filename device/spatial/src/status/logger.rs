//! Global [`defmt`] logger.
//!
//! When the `usb-logging` feature is enabled, encoded frames are staged in a
//! small ring buffer and sent to the host over a USB CDC-ACM serial interface.
//! Otherwise the [`defmt_rtt`] logger is linked instead.

#[cfg(not(feature = "usb-logging"))]
use defmt_rtt as _;

#[cfg(feature = "usb-logging")]
mod usb {
    use core::cell::UnsafeCell;

    use embassy_futures::select::select;
    use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
    use embassy_time::Timer;
    use embassy_usb::{
        class::cdc_acm::CdcAcmClass,
        driver::{Driver, EndpointError},
    };

    /// Size of the ring buffer used to stage encoded defmt frames.
    ///
    /// One byte is reserved to distinguish an empty buffer from a full one,
    /// so the usable capacity is `LOG_BUFFER_SIZE - 1`.
    const LOG_BUFFER_SIZE: usize = 1024;

    /// Maximum size of a single USB CDC packet.
    pub(crate) const PACKET_SIZE: usize = 64;

    /// Signals the status task that a complete log frame has been committed.
    static LOG_SIGNAL: Signal<CriticalSectionRawMutex, ()> = Signal::new();

    /// A single-producer, single-consumer byte ring buffer.
    ///
    /// The logger is the producer and the status task is the consumer.
    /// Frames are staged until they are complete, so a frame that does not fit
    /// is dropped as a whole instead of corrupting the defmt stream.
    struct LogBuffer {
        data: [u8; LOG_BUFFER_SIZE],
        read: usize,
        write: usize,
        staged_write: usize,
        frame_start: usize,
        overflowed: bool,
    }

    impl LogBuffer {
        const fn new() -> Self {
            Self {
                data: [0; LOG_BUFFER_SIZE],
                read: 0,
                write: 0,
                staged_write: 0,
                frame_start: 0,
                overflowed: false,
            }
        }

        /// Starts staging a new defmt frame.
        fn start_frame(&mut self) {
            self.frame_start = self.write;
            self.staged_write = self.write;
            self.overflowed = false;
        }

        /// Number of bytes that can still be written to the current frame.
        fn available(&self) -> usize {
            if self.staged_write >= self.read {
                LOG_BUFFER_SIZE - (self.staged_write - self.read) - 1
            } else {
                self.read - self.staged_write - 1
            }
        }

        /// Stages encoded bytes. If the frame does not fit, it is dropped.
        fn write(&mut self, bytes: &[u8]) {
            if self.overflowed || bytes.len() > self.available() {
                self.overflowed = true;
                return;
            }

            let mut remaining = bytes;
            while !remaining.is_empty() {
                let contiguous = (LOG_BUFFER_SIZE - self.staged_write).min(remaining.len());
                self.data[self.staged_write..self.staged_write + contiguous]
                    .copy_from_slice(&remaining[..contiguous]);
                self.staged_write = (self.staged_write + contiguous) % LOG_BUFFER_SIZE;
                remaining = &remaining[contiguous..];
            }
        }

        /// Commits the staged frame. Returns `false` if it was dropped.
        fn commit(&mut self) -> bool {
            if self.overflowed {
                self.staged_write = self.frame_start;
                false
            } else {
                self.write = self.staged_write;
                true
            }
        }

        /// Copies the next contiguous chunk of committed data into `out`.
        fn read_into(&mut self, out: &mut [u8]) -> usize {
            if self.read == self.write || out.is_empty() {
                return 0;
            }

            let contiguous = if self.read < self.write {
                (self.write - self.read).min(out.len())
            } else {
                (LOG_BUFFER_SIZE - self.read).min(out.len())
            };

            out[..contiguous].copy_from_slice(&self.data[self.read..self.read + contiguous]);
            self.read = (self.read + contiguous) % LOG_BUFFER_SIZE;
            contiguous
        }

        /// Drops all buffered data.
        fn clear(&mut self) {
            self.read = self.write;
            self.staged_write = self.write;
            self.frame_start = self.write;
            self.overflowed = false;
        }
    }

    struct LoggerState {
        encoder: defmt::Encoder,
        buffer: LogBuffer,
        restore: critical_section::RestoreState,
        taken: bool,
    }

    impl LoggerState {
        const fn new() -> Self {
            Self {
                encoder: defmt::Encoder::new(),
                buffer: LogBuffer::new(),
                restore: critical_section::RestoreState::invalid(),
                taken: false,
            }
        }
    }

    struct LoggerCell(UnsafeCell<LoggerState>);

    // SAFETY: all access to the inner state happens while a critical section is held.
    unsafe impl Sync for LoggerCell {}

    static LOGGER_STATE: LoggerCell = LoggerCell(UnsafeCell::new(LoggerState::new()));

    #[defmt::global_logger]
    struct Logger;

    unsafe impl defmt::Logger for Logger {
        fn acquire() {
            // SAFETY: this is paired with the `critical_section::release` in `release`.
            let restore = unsafe { critical_section::acquire() };
            // SAFETY: we are in a critical section, so we have exclusive access.
            let state = unsafe { &mut *LOGGER_STATE.0.get() };

            if state.taken {
                panic!("defmt logger taken reentrantly");
            }

            state.taken = true;
            state.restore = restore;
            state.buffer.start_frame();

            let LoggerState {
                encoder, buffer, ..
            } = state;
            encoder.start_frame(|bytes| buffer.write(bytes));
        }

        unsafe fn write(bytes: &[u8]) {
            // SAFETY: called between `acquire` and `release`, while the critical section is held.
            let state = unsafe { &mut *LOGGER_STATE.0.get() };
            let LoggerState {
                encoder, buffer, ..
            } = state;
            encoder.write(bytes, |bytes| buffer.write(bytes));
        }

        unsafe fn flush() {
            LOG_SIGNAL.signal(());
        }

        unsafe fn release() {
            // SAFETY: called exactly once after `acquire`, while the critical section is held.
            let state = unsafe { &mut *LOGGER_STATE.0.get() };

            if !state.taken {
                panic!("defmt release out of context");
            }

            let LoggerState {
                encoder,
                buffer,
                restore,
                taken,
            } = state;

            encoder.end_frame(|bytes| buffer.write(bytes));
            let committed = buffer.commit();
            *taken = false;
            let restore = *restore;
            // SAFETY: paired with the `critical_section::acquire` in `acquire`.
            unsafe { critical_section::release(restore) };

            if committed {
                LOG_SIGNAL.signal(());
            }
        }
    }

    /// Copies buffered log bytes into `out`.
    fn read_logs(out: &mut [u8]) -> usize {
        critical_section::with(|_| {
            // SAFETY: the defmt logger holds a critical section while it mutates this state.
            let state = unsafe { &mut *LOGGER_STATE.0.get() };
            state.buffer.read_into(out)
        })
    }

    /// Drops all buffered log data.
    fn clear_logs() {
        critical_section::with(|_| {
            // SAFETY: the defmt logger holds a critical section while it mutates this state.
            let state = unsafe { &mut *LOGGER_STATE.0.get() };
            state.buffer.clear();
        });
    }

    /// Sends buffered defmt frames over the given CDC-ACM interface forever.
    pub(crate) async fn run<'d, D: Driver<'d>>(mut serial: CdcAcmClass<'d, D>) -> ! {
        let mut packet = [0u8; PACKET_SIZE];

        'connection: loop {
            serial.wait_connection().await;

            loop {
                loop {
                    let len = read_logs(&mut packet);
                    if len == 0 {
                        break;
                    }

                    match serial.write_packet(&packet[..len]).await {
                        Ok(()) => {}
                        Err(EndpointError::Disabled) => {
                            clear_logs();
                            continue 'connection;
                        }
                        Err(EndpointError::BufferOverflow) => {
                            unreachable!("log packet exceeds the USB endpoint packet size")
                        }
                    }

                    // A full-size packet must be followed by a short packet or a ZLP
                    // for the host to process it.
                    if len == PACKET_SIZE {
                        if let Err(EndpointError::Disabled) = serial.write_packet(&[]).await {
                            clear_logs();
                            continue 'connection;
                        }
                    }
                }

                let _ = select(LOG_SIGNAL.wait(), Timer::after_millis(100)).await;
            }
        }
    }
}

#[cfg(feature = "usb-logging")]
pub(super) use usb::{PACKET_SIZE, run};
