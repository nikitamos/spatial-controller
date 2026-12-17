#![no_std]
#![no_main]

use defmt::*;
use embassy_executor::Spawner;
use embassy_futures::join::{join, join3};
use embassy_stm32::adc::{Adc, AdcChannel, AnyAdcChannel};
use embassy_stm32::exti::{self, ExtiInput};
use embassy_stm32::gpio::Input;
use embassy_stm32::i2c::I2c;
use embassy_stm32::mode::Async;
use embassy_stm32::time::Hertz;
use embassy_stm32::{Config, bind_interrupts, i2c, peripherals, usb};
use embassy_time::{Delay, Timer};
use embassy_usb::Builder;
use mlx90393::data::ScaledMeasurements;
use panic_probe as _;

// use embedded_hal::Pwm;

use spatial::orientation::{MlxSensor, OrientationModule, OrientationModuleConfig};
use spatial::shift::{ShiftModule, ShiftModuleConfig};
use spatial::status::{StatusModule, StatusModuleBuilder};
use spatial::usb::{UsbHidProvider, UsbHidProviderBuilder};
use spatial::{Module, ModuleBuilder, ModuleCollection, init_module};
use tle493d::Tlx493d;
use tle493d::i2c::{I2cInterface, I2cInterfaceVTable};
use tle493d::types::{SensorType, W2B6};

bind_interrupts!(struct Irqs {
    OTG_FS => usb::InterruptHandler<peripherals::USB_OTG_FS>;
    EXTI0 => exti::InterruptHandler<embassy_stm32::interrupt::typelevel::EXTI0>;
});

type Driver = embassy_stm32::usb::Driver<'static, peripherals::USB_OTG_FS>;
type EmbassyI2c =
    embassy_stm32::i2c::I2c<'static, embassy_stm32::mode::Blocking, embassy_stm32::i2c::Master>;

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let mut config = Config::default();
    {
        use embassy_stm32::rcc::*;
        config.rcc.hse = Some(Hse {
            freq: Hertz(25_000_000),
            mode: HseMode::Oscillator,
        });
        config.rcc.pll_src = PllSource::HSE;
        config.rcc.pll = Some(Pll {
            prediv: PllPreDiv::DIV25,
            mul: PllMul::MUL192,
            divp: Some(PllPDiv::DIV2), // 25mhz / 25 * 192 / 2 = 96mhz
            divq: Some(PllQDiv::DIV4), // 25mhz / 25 * 192 / 4 = 48mhz
            divr: None,
        });
        config.rcc.mux.clk48sel = mux::Clk48sel::PLL1_Q;
        config.rcc.ahb_pre = AHBPrescaler::DIV1;
        config.rcc.apb1_pre = APBPrescaler::DIV2;
        config.rcc.apb2_pre = APBPrescaler::DIV1;
        config.rcc.sys = Sysclk::PLL1_P;
    }
    let p = embassy_stm32::init(config);

    let adc = Adc::new(p.ADC1);
    // 2x2 square with a 10 mm side, plus the central sensor for Z.
    let hall: [AnyAdcChannel<'static, peripherals::ADC1>; 5] = [
        p.PA0.degrade_adc(), // 0: top-left
        p.PA7.degrade_adc(), // 1: top-right
        p.PA5.degrade_adc(), // 2: bottom-left
        p.PA6.degrade_adc(), // 3: bottom-right
        p.PA1.degrade_adc(), // 4: centre (Z)
    ];

    let mut i2c_cfg = i2c::Config::default();
    i2c_cfg.frequency = Hertz::khz(400);
    i2c_cfg.scl_pullup = false;
    i2c_cfg.sda_pullup = false;

    let i2c = I2c::new_blocking(p.I2C1, p.PB6, p.PB7, i2c_cfg);
    // SAFETY: this function is called only here, exactly once
    let tle = unsafe { init_tle(i2c) };

    // ===== MLX90393 on I2C2 (PB10 = SCL, PB9 = SDA) =====
    let mut orientation_sensors = tle.and_then(move |tle| {
        let mut cfg = i2c::Config::default();
        cfg.frequency = Hertz::khz(100);
        cfg.scl_pullup = false;
        cfg.sda_pullup = false;
        let mut i2c = I2c::new_blocking(p.I2C2, p.PB10, p.PB9, cfg);
        let mut mlx = init_mlx(i2c)?;
        Ok((tle, mlx))
    });

    // ===== USB setup =====

    let driver = {
        static mut EP_OUT: [u8; 256] = [0; 256];
        let mut config = embassy_stm32::usb::Config::default();
        config.vbus_detection = false;
        Driver::new_fs(
            // this operation can not fail
            p.USB_OTG_FS,
            Irqs,
            p.PA12,
            p.PA11,
            // SAFETY: no other reference is created to the static variable
            unsafe { (&raw mut EP_OUT).as_mut_unchecked() },
            config,
        )
    };

    // let driver = *DRIVER.get().await;
    let config = make_usb_config();

    let mut usb_builder = unsafe {
        static mut CONFIG_BUF: [u8; 256] = [0; 256];
        static mut BOS_BUF: [u8; 512] = [0; 512];
        static mut CTRL_BUF: [u8; 48] = [0; 48];
        Builder::new(
            driver,
            config,
            // SAFETY: static variables are accessed only via mutable references
            // created here. No other references are created
            (&raw mut CONFIG_BUF).as_mut_unchecked(),
            (&raw mut BOS_BUF).as_mut_unchecked(),
            &mut [], // no msos
            (&raw mut CTRL_BUF).as_mut_unchecked(),
        )
    };

    // PA0 is ADC1_IN0 for Hall sensor D1, so the orientation button uses the
    // free PB0 pin (also on EXTI line 0).
    let button = ExtiInput::new(p.PB0, p.EXTI0, embassy_stm32::gpio::Pull::Up, Irqs);

    let modules = create_modules(&mut usb_builder, orientation_sensors, button, adc, hall);

    let mut dev = usb_builder.build();
    debug!("buffer usage: {}", dev.buffer_usage());

    join(dev.run(), modules.run(&spawner)).await;
    // x.run
}

/// SAFETY: this function must be called no more than once during the whole lifespan of the program
#[inline(always)]
unsafe fn init_tle(i2c: EmbassyI2c) -> spatial::Result<Tlx493d<'static, EmbassyI2c>> {
    #[allow(static_mut_refs)]
    // SAFETY: this function is called once, hence only one mutable reference to each static is created
    {
        static mut REG_MAP: [u8; W2B6::REG_MAP_SIZE] = [0; W2B6::REG_MAP_SIZE];
        static VTABLE: I2cInterfaceVTable<EmbassyI2c> = I2cInterfaceVTable::new();
        static mut I2_IFACE: Option<I2cInterface<EmbassyI2c>> = None;

        let i2c = unsafe { I2_IFACE.insert(I2cInterface::new(i2c)) };
        let mut sensor = Tlx493d::new(W2B6::A0, unsafe { &mut REG_MAP }, i2c, &VTABLE)?;
        sensor.set_sensitivity(tle493d::SensitivityType::ShortRange)?;
        Ok(sensor)
    }
}

fn init_mlx(i2c: EmbassyI2c) -> spatial::Result<MlxSensor<EmbassyI2c>> {
    let mut mlx = mlx90393::MLX90393::new(
        i2c,
        mlx90393::constants::DeviceAddress::A1_1_A0_0,
        Delay,
        true,
        true,
        true,
        true,
        None::<Input<'static>>,
    );
    mlx.init_device()?;
    mlx.set_gain(0)?;
    mlx.set_resolution(1, 1, 1)?;
    mlx.set_over_sampling(2)?;
    mlx.set_digital_filter(3)?;
    Ok(mlx)
}

fn create_modules(
    usb_builder: &mut Builder<'static, Driver>,
    orientation_sensors: spatial::Result<(
        Tlx493d<'static, EmbassyI2c>,
        spatial::orientation::MlxSensor<EmbassyI2c>,
    )>,
    btn: ExtiInput<'static, Async>,
    adc: Adc<'static, peripherals::ADC1>,
    hall: [AnyAdcChannel<'static, peripherals::ADC1>; 5],
) -> impl ModuleCollection + use<> {
    let hid_module = init_module!(
        UsbHidProvider<'static, Driver, {spatial::usb::INPUT_BUFFER_SIZE}, {spatial::usb::OUTPUT_BUFFER_SIZE}> :
        UsbHidProviderBuilder::new(usb_builder)
            .add_report_descriptor(&docking::DESCRIPTOR)
    );

    let sink = hid_module.comm();
    let orientation_config =
        orientation_sensors.map(|(tle, mlx)| OrientationModuleConfig::new(sink, tle, mlx, btn));
    if let Err(ref e) = orientation_config {
        defmt::error!("failed to initialize orientation module: {}", Display2Format(e));
    }

    init_module!(
        hid_module,;
        Option<OrientationModule<EmbassyI2c, EmbassyI2c>> : orientation_config.ok(),
        ShiftModule : ShiftModuleConfig::new(sink, adc, hall),
        StatusModule<'static, Driver> : StatusModuleBuilder::new(usb_builder, sink),
    )
}

fn make_usb_config() -> embassy_usb::Config<'static> {
    let mut config = embassy_usb::Config::new(0xc0de, 0xcafe);
    config.manufacturer = Some("Nikand");
    config.product = Some("Spatial Controller");
    config.serial_number = Some("0");
    config.composite_with_iads = true;
    // TODO: change to true when more classes are added
    config.device_class = 0xEF;
    config.device_sub_class = 0x02;
    config.device_protocol = 0x01;
    config
}

// fn make_i2c(p: Peripherals) -> impl embedded_hal::i2c::ErrorType {

// }

async fn i2c_scan(i2c: &mut impl embedded_hal::i2c::I2c) {
    defmt::debug!("Scanning I2C bus...");
    for address in 0x03..0x78 {
        match i2c.write(address, &[0x00]) {
            Ok(()) => {
                defmt::debug!("Found device at address: 0x{:02X}", address);
            }
            Err(e) => {
                defmt::debug!("No I2C device at 0x{:02X}: {}", address, Debug2Format(&e));
            }
        }
    }
    defmt::debug!("Scan finished.");
}
