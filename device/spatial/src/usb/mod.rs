use core::sync::atomic::{AtomicBool, Ordering};

use docking::{
    constants::USB_POLL_MS,
    reports::{
        HidReport, HidReportPacket, calibration,
        calibration::{CalibrationFinished, Status as CalibrationStatus},
    },
};
use embassy_futures::join::join;
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, signal::Signal,
};
use embassy_usb::{
    Builder,
    class::hid::{
        Config, HidBootProtocol, HidReader, HidReaderWriter, HidSubclass, HidWriter, ReadError,
        State,
    },
    driver::{Driver, EndpointError},
};
use glam::Vec3;
use zerocopy::FromBytes;

use crate::{
    Module, ModuleBuilder, StaticStorage,
    orientation::{install_orientation_offsets, orientation_offsets},
    shift::hall::{install_offsets as install_shift_offsets, offsets as shift_offsets, offsets_are_valid as shift_offsets_are_valid},
};

/// Determines the size of the buffer used by IN endpoints
/// This corresponds to the maximal descriptor length
pub const INPUT_BUFFER_SIZE: usize = 48;
pub const OUTPUT_BUFFER_SIZE: usize = 48;
pub const REPORT_DESCRIPTOR_SIZE: usize = 1024;
type InputBuffer = [u8; INPUT_BUFFER_SIZE];

pub struct UsbHidStorage<'s> {
    // handler: GenericHidRequestHandler,
    state: embassy_usb::class::hid::State<'s>,
    comm: UsbHidSink,
    report_descriptor: [u8; REPORT_DESCRIPTOR_SIZE],
}

impl<'s> StaticStorage for UsbHidStorage<'s> {
    const DEFAULT: Self = Self {
        state: State::new(),
        comm: UsbHidSink {
            tx: Channel::new(),
            calibration_rotation: Signal::new(),
            calibration_position: Signal::new(),
            calibration_busy_rotation: AtomicBool::new(false),
            calibration_busy_position: AtomicBool::new(false),
        },
        report_descriptor: [0; REPORT_DESCRIPTOR_SIZE],
    };
}

pub struct UsbHidProvider<'d, D: Driver<'d>, const READ_N: usize, const WRITE_N: usize> {
    reader: HidReader<'d, D, READ_N>,
    writer: HidWriter<'d, D, WRITE_N>,
    comm: &'static UsbHidSink,
}

// #[derive(Default)]
pub struct UsbHidSink {
    tx: Channel<CriticalSectionRawMutex, (InputBuffer, usize), 64>,
    /// Per-module calibration requests. Orientation and position are separate
    /// so a request for one module cannot be lost while the other is pending.
    calibration_rotation: Signal<CriticalSectionRawMutex, ()>,
    calibration_position: Signal<CriticalSectionRawMutex, ()>,
    calibration_busy_rotation: AtomicBool,
    calibration_busy_position: AtomicBool,
}

impl Default for UsbHidSink {
    fn default() -> Self {
        Self {
            tx: Channel::new(),
            calibration_rotation: Signal::new(),
            calibration_position: Signal::new(),
            calibration_busy_rotation: AtomicBool::new(false),
            calibration_busy_position: AtomicBool::new(false),
        }
    }
}

impl UsbHidSink {
    /// Sends value to the host
    pub fn send<T: HidReport>(&self, val: T) {
        let mut buf = [0; INPUT_BUFFER_SIZE];
        let packet = HidReportPacket::from(val);
        let bytes = packet.wire_bytes();
        if bytes.len() >= INPUT_BUFFER_SIZE - 1 {
            defmt::error!(
                "failed to serialize report {}: buffer overflow (allocated {}b)",
                core::any::type_name::<T>(),
                INPUT_BUFFER_SIZE
            );
        } else {
            let end = bytes.len();
            buf[..end].copy_from_slice(bytes);
            // Drop rather than logging when the bounded queue is full (for
            // example before the host enables the IN endpoint): logging from
            // the sampling loop can block on RTT and starve the USB stack.
            let _ = self.tx.try_send((buf, end));
        }
    }

    fn busy_flag(&self, module: calibration::Module) -> &AtomicBool {
        match module {
            calibration::Module::Rotation => &self.calibration_busy_rotation,
            calibration::Module::Position => &self.calibration_busy_position,
        }
    }

    /// Records a calibration request received from the host.
    ///
    /// If the module is already calibrating, reports `Failed` immediately
    /// instead of silently dropping the request or hanging the host.
    pub fn request_calibration(&self, module: calibration::Module) -> bool {
        let busy = self.busy_flag(module);
        if busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.send(CalibrationFinished::new(
                module,
                CalibrationStatus::Failed,
            ));
            return false;
        }

        match module {
            calibration::Module::Rotation => self.calibration_rotation.signal(()),
            calibration::Module::Position => self.calibration_position.signal(()),
        }
        true
    }

    /// Takes the pending calibration request for `module`, if any.
    pub fn take_calibration_request(&self, module: calibration::Module) -> bool {
        match module {
            calibration::Module::Rotation => self.calibration_rotation.try_take().is_some(),
            calibration::Module::Position => self.calibration_position.try_take().is_some(),
        }
    }

    /// Releases the busy flag after a calibration run finished.
    pub fn finish_calibration(&self, module: calibration::Module) {
        self.busy_flag(module).store(false, Ordering::Release);
    }

    async fn recv_from_device(&self) -> (InputBuffer, usize) {
        self.tx.receive().await
    }
}

fn handle_out_report(comm: &'static UsbHidSink, report: &[u8]) {
    let Some((&id, payload)) = report.split_first() else {
        return;
    };

    match id {
        calibration::CalibrationRequest::REPORT_ID => {
            let Ok((request, _)) = calibration::CalibrationRequest::read_from_prefix(payload)
            else {
                defmt::warn!("short calibration request report");
                return;
            };

            match request.module() {
                Ok(module) => {
                    comm.request_calibration(module);
                }
                Err(raw) => defmt::warn!("unknown calibration module: {}", raw),
            }
        }
        calibration::ProfileUpload::REPORT_ID => {
            let Ok((upload, _)) = calibration::ProfileUpload::read_from_prefix(payload) else {
                defmt::warn!("short calibration profile upload report");
                return;
            };
            let profile = upload.profile();
            install_orientation_offsets(
                Vec3::new(profile.tle_x, profile.tle_y, profile.tle_z),
                Vec3::new(profile.mlx_x, profile.mlx_y, profile.mlx_z),
            );
            // A profile written by an older host has no position-module
            // fields. Keep the current/default offsets instead of treating
            // the missing zeros as a valid calibration.
            if profile.shift_is_valid() {
                install_shift_offsets([
                    profile.shift_d1,
                    profile.shift_d2,
                    profile.shift_d3,
                    profile.shift_d4,
                    profile.shift_d5,
                ]);
            }
            defmt::info!(
                "calibration profile installed (shift valid={})",
                profile.shift_is_valid()
            );
        }
        calibration::ProfileRequest::REPORT_ID => {
            if calibration::ProfileRequest::read_from_prefix(payload).is_err() {
                defmt::warn!("short calibration profile request report");
                return;
            }
            let (tle, mlx) = orientation_offsets();
            let shift = shift_offsets();
            comm.send(calibration::ProfileReport::from(calibration::Profile {
                tle_x: tle.x,
                tle_y: tle.y,
                tle_z: tle.z,
                mlx_x: mlx.x,
                mlx_y: mlx.y,
                mlx_z: mlx.z,
                shift_d1: shift[0],
                shift_d2: shift[1],
                shift_d3: shift[2],
                shift_d4: shift[3],
                shift_d5: shift[4],
                shift_valid: u8::from(shift_offsets_are_valid()),
            }));
        }
        calibration::ResetRequest::REPORT_ID => {
            if calibration::ResetRequest::read_from_prefix(payload).is_err() {
                defmt::warn!("short device reset request report");
                return;
            }
            defmt::warn!("device reset requested by host");
            cortex_m::peripheral::SCB::sys_reset();
        }
        _ => defmt::warn!("unknown output report id: {}", id),
    }
}

impl<'d, D, const READ_N: usize, const WRITE_N: usize> UsbHidProvider<'d, D, READ_N, WRITE_N>
where
    D: Driver<'d>,
{
    #[inline(always)]
    pub async fn serve(&mut self) -> ! {
        let Self {
            reader,
            writer,
            comm,
        } = self;
        let comm: &'static UsbHidSink = *comm;
        join(
            async {
                loop {
                    let mut buf = [0u8; READ_N];
                    match reader.read(&mut buf).await {
                        Ok(size) => handle_out_report(comm, &buf[..size]),
                        Err(ReadError::Disabled) => reader.ready().await,
                        Err(error) => {
                            defmt::error!("failed to read output report: {}", error)
                        }
                    }
                }
            },
            async {
                loop {
                    let (value, size) = comm.recv_from_device().await;
                    // Before USB enumeration (and across bus resets) the IN
                    // endpoint is disabled. Wait for it to come back instead
                    // of discarding the report with an error log every sample.
                    loop {
                        match writer.write(&value[..size]).await {
                            Ok(()) => break,
                            Err(EndpointError::Disabled) => writer.ready().await,
                            Err(error) => {
                                defmt::error!("failed to send input report: {}", error);
                                break;
                            }
                        }
                    }
                }
            },
        )
        .await;

        unreachable!()
    }
    pub fn comm(&self) -> &'static UsbHidSink {
        self.comm
    }
}

pub struct UsbHidProviderBuilder<'b, 'd, D: Driver<'d>> {
    report_descriptor: [u8; REPORT_DESCRIPTOR_SIZE],
    descriptor_pointer: usize,
    builder: &'b mut Builder<'d, D>,
}

impl<'b, 'd, D: Driver<'d>> ModuleBuilder for UsbHidProviderBuilder<'b, 'd, D> {
    type Target = UsbHidProvider<'d, D, INPUT_BUFFER_SIZE, OUTPUT_BUFFER_SIZE>;

    fn build(self, storage: &'static mut <Self::Target as Module>::Storage) -> Self::Target {
        storage.report_descriptor = self.report_descriptor;
        let (reader, writer) = HidReaderWriter::new(
            self.builder,
            &mut storage.state,
            Config {
                report_descriptor: &storage.report_descriptor[..self.descriptor_pointer], // TODO
                request_handler: None,
                poll_ms: USB_POLL_MS,
                max_packet_size: INPUT_BUFFER_SIZE.max(OUTPUT_BUFFER_SIZE) as u16,
                hid_subclass: HidSubclass::No,
                hid_boot_protocol: HidBootProtocol::None,
            },
        )
        .split();

        UsbHidProvider {
            reader,
            writer,
            comm: &storage.comm,
        }
    }
}

impl<'b, 'd, D: Driver<'d>> UsbHidProviderBuilder<'b, 'd, D> {
    pub const fn new(builder: &'b mut Builder<'d, D>) -> Self {
        Self {
            report_descriptor: [0; REPORT_DESCRIPTOR_SIZE],
            descriptor_pointer: 0,
            builder,
        }
    }
    pub fn add_report_descriptor(mut self, descriptor: &[u8]) -> Self {
        let end = self.descriptor_pointer + descriptor.len();
        if end > REPORT_DESCRIPTOR_SIZE {
            panic!("report descriptor buffer is too small");
        }
        self.report_descriptor[self.descriptor_pointer..end].copy_from_slice(descriptor);
        self.descriptor_pointer = end;
        self
    }
}

impl<'d, D: Driver<'d>, const READ_N: usize, const WRITE_N: usize> Module
    for UsbHidProvider<'d, D, READ_N, WRITE_N>
{
    type Storage = UsbHidStorage<'d>;

    async fn run_on(mut self, _spawner: &embassy_executor::Spawner) {
        self.serve().await;
    }
}

// The following code is derived from the tutorial.
// It will be required in future, when we will deal with
// host-to-device transmissions.

// struct GenericHidRequestHandler {
//     mode: AtomicU8,
// }

// impl Default for GenericHidRequestHandler {
//     fn default() -> Self {
//         Self {
//             mode: AtomicU8::new(HidProtocolMode::Boot as u8),
//         }
//     }
// }

// impl RequestHandler for GenericHidRequestHandler {
//     fn get_report(&mut self, id: ReportId, _buf: &mut [u8]) -> Option<usize> {
//         info!("Get report for {:?}", Debug2Format(&id));
//         None
//     }

//     fn set_report(&mut self, id: ReportId, data: &[u8]) -> OutResponse {
//         info!("Set report for {:?}: {=[u8]}", Debug2Format(&id), data);
//         OutResponse::Accepted
//     }

//     fn get_protocol(&self) -> HidProtocolMode {
//         let protocol = HidProtocolMode::from(self.mode.load(Ordering::Relaxed));
//         info!(
//             "The current HID protocol mode is: {}",
//             Debug2Format(&protocol)
//         );
//         protocol
//     }

//     fn set_protocol(&mut self, protocol: HidProtocolMode) -> OutResponse {
//         info!(
//             "Switching to HID protocol mode: {}",
//             Debug2Format(&protocol)
//         );
//         self.mode.store(protocol as u8, Ordering::Relaxed);
//         OutResponse::Accepted
//     }

//     fn set_idle_ms(&mut self, id: Option<ReportId>, dur: u32) {
//         info!("Set idle rate for {:?} to {:?}", Debug2Format(&id), dur);
//     }

//     fn get_idle_ms(&mut self, id: Option<ReportId>) -> Option<u32> {
//         info!("Get idle rate for {:?}", Debug2Format(&id));
//         None
//     }
// }
