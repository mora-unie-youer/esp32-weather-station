#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]

extern crate alloc;

// use bt_hci::controller::ExternalController;
use embassy_executor::Spawner;
use embassy_time::Timer;
use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::gpio::{Level, Output};
use esp_hal::i2c::master::I2c;
use esp_hal::spi::master::Spi;
use esp_hal::timer::timg::TimerGroup;
use esp_println as _;
// use esp_radio::ble::controller::BleConnector;

mod ble;
mod display;
mod sensors;

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    // esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 96 * 1024);
    // esp_alloc::heap_allocator!(size: 16 * 1024);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    let sw_interrupt =
        esp_hal::interrupt::software::SoftwareInterruptControl::new(peripherals.SW_INTERRUPT);
    esp_rtos::start(timg0.timer0, sw_interrupt.software_interrupt0);

    let i2c = I2c::new(peripherals.I2C0, Default::default())
        .unwrap()
        .with_sda(peripherals.GPIO21)
        .with_scl(peripherals.GPIO22);
    spawner.spawn(sensors::i2c_task(i2c).unwrap());

    let spi = Spi::new(peripherals.SPI3, Default::default())
        .unwrap()
        .with_mosi(peripherals.GPIO23)
        .with_miso(peripherals.GPIO19)
        .with_sck(peripherals.GPIO18);
    let dc_pin = Output::new(peripherals.GPIO16, Level::Low, Default::default());
    let reset_pin = Output::new(peripherals.GPIO17, Level::High, Default::default());
    let cs_pin = Output::new(peripherals.GPIO4, Level::High, Default::default());
    spawner.spawn(display::spi_task(spi, cs_pin, dc_pin, reset_pin).unwrap());

    loop {
        Timer::after_secs(1).await;
    }
    // let bluetooth = peripherals.BT;
    // let connector = BleConnector::new(bluetooth, Default::default()).unwrap();
    // let controller: ExternalController<_, 20> = ExternalController::new(connector);
    // ble::run(spawner, controller).await
}
