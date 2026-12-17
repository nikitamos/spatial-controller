use core::any::type_name;

use docking::{
    constants::USB_POLL_MS,
    reports::{HidReport, HidReportPacket, calibration},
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
    driver::Driver,
};
use glam::Vec3;
use zerocopy::FromBytes;

use crate::{
    Module, ModuleBuilder, StaticStorage,
    orientation::{install_orientation_offsets, orientation_offsets},
};

/// Determines the size of the buffer used by IN endpoints
/// This corresponds to the maximal descriptor length
pub const INPUT_BUFFER_SIZE: usize = 48;
pub const OUTPUT_BUFFER_SIZE: usize = 48;
pub const REPORT_DESCRIPTOR_SIZE: usize = 512;
type InputBuffer = [u8; INPUT_BUFFER_SIZE];
type OutputBuffer = [u8; OUTPUT_BUFFER_SIZE];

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
            rx: Channel::new(),
            calibration: Signal::new(),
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
    tx: Channel<CriticalSectionRawMutex, (InputBuffer, usize), 8>,
    rx: Channel<CriticalSectionRawMutex, OutputBuffer, 4>,
    /// Set when the host sends a calibration request over the OUT endpoint.
    calibration: Signal<CriticalSectionRawMutex, ()>,
}

impl Default for UsbHidSink {
    fn default() -> Self {
        Self {
            tx: Channel::new(),
            rx: Channel::new(),
            calibration: Signal::new(),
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
            if let Err(embassy_sync::channel::TrySendError::Full(_msg)) =
                self.tx.try_send((buf, end))
            {
                defmt::error!(
                    "failed to send report `{}`: queue is overfull",
                    type_name::<T>()
                );
            }
        }
    }

    /// Records a calibration request received from the host.
    pub fn request_calibration(&self) {
        self.calibration.signal(());
    }

    /// Takes the pending calibration request, if the host sent one.
    pub fn take_calibration_request(&self) -> bool {
        self.calibration.try_take().is_some()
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
                Ok(calibration::Module::Rotation) => comm.request_calibration(),
                Ok(calibration::Module::Position) => {
                    defmt::warn!("calibration of the position module is not supported")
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
            defmt::info!("calibration profile installed");
        }
        calibration::ProfileRequest::REPORT_ID => {
            if calibration::ProfileRequest::read_from_prefix(payload).is_err() {
                defmt::warn!("short calibration profile request report");
                return;
            }
            let (tle, mlx) = orientation_offsets();
            comm.send(calibration::ProfileReport::from(calibration::Profile {
                tle_x: tle.x,
                tle_y: tle.y,
                tle_z: tle.z,
                mlx_x: mlx.x,
                mlx_y: mlx.y,
                mlx_z: mlx.z,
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
    fn sleep_ms(&self) -> u64 {
        100
    }
    fn poll_ms(&self) -> u64 {
        100
    }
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
                    if let Err(e) = writer.write(&value[..size]).await {
                        defmt::error!("Failed to send report: {}", e);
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
