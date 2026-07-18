use bme280::i2c::AsyncBME280;
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_sync::{
    blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex},
    mutex::Mutex,
    watch::{DynReceiver, Watch},
};
use embassy_time::{Delay, Timer};
use embedded_hal_async::delay::DelayNs;
use esp_hal::{Async, Blocking, i2c::master::I2c};
use static_cell::StaticCell;

#[derive(Debug, Clone, Copy)]
pub struct EnvironmentData {
    pub temperature: f32,
    pub pressure: f32,
    pub humidity: f32,
}

static ENVIRONMENT: Watch<CriticalSectionRawMutex, EnvironmentData, 1> = Watch::new();

pub fn get_receiver() -> Option<DynReceiver<'static, EnvironmentData>> {
    ENVIRONMENT.dyn_receiver()
}

#[embassy_executor::task]
pub async fn i2c_task(i2c: I2c<'static, Blocking>) {
    static I2C_BUS: StaticCell<Mutex<NoopRawMutex, I2c<'_, Async>>> = StaticCell::new();
    let i2c = I2C_BUS.init(Mutex::new(i2c.into_async()));

    let aht20_i2c = I2cDevice::new(i2c);
    let bme280_i2c = I2cDevice::new(i2c);

    let mut aht20 = Aht20::new(aht20_i2c, 0x38);
    let mut bme280 = AsyncBME280::new(bme280_i2c, 0x77);

    aht20.init(&mut Delay).await.unwrap();
    bme280.init(&mut Delay).await.unwrap();

    let tx = ENVIRONMENT.sender();
    loop {
        let aht20_measurement = aht20.measure(&mut Delay).await.unwrap();
        let bme280_measurement = bme280.measure(&mut Delay).await.unwrap();

        let humidity = aht20_measurement.0;
        let temperature = bme280_measurement.temperature;
        let pressure = bme280_measurement.pressure;

        let data = EnvironmentData {
            temperature,
            pressure,
            humidity,
        };

        tx.send(data);

        Timer::after_secs(1).await;
    }
}

struct Aht20<I2C> {
    i2c: I2C,
    address: u8,
}

impl<I2C> Aht20<I2C>
where
    I2C: embedded_hal_async::i2c::I2c,
{
    pub fn new(i2c: I2C, address: u8) -> Self {
        Self { i2c, address }
    }

    pub async fn init<D: DelayNs>(&mut self, delay: &mut D) -> Result<(), I2C::Error> {
        delay.delay_ms(40).await;
        self.reset(delay).await?;

        if !self.is_calibrated().await? {
            self.calibrate(delay).await?;
        }

        Ok(())
    }

    pub async fn reset<D: DelayNs>(&mut self, delay: &mut D) -> Result<(), I2C::Error> {
        self.i2c.write(self.address, &[0xBA]).await?;
        delay.delay_ms(20).await;
        Ok(())
    }

    pub async fn calibrate<D: DelayNs>(&mut self, delay: &mut D) -> Result<(), I2C::Error> {
        self.i2c.write(self.address, &[0xBE, 0x08, 0x00]).await?;
        delay.delay_ms(10).await;
        Ok(())
    }

    pub async fn status(&mut self) -> Result<u8, I2C::Error> {
        let buf = &mut [0; 1];
        self.i2c.write_read(self.address, &[0x71], buf).await?;
        Ok(buf[0])
    }

    pub async fn is_busy(&mut self) -> Result<bool, I2C::Error> {
        let status = self.status().await?;
        Ok(status & 0x80 != 0)
    }

    pub async fn is_calibrated(&mut self) -> Result<bool, I2C::Error> {
        let status = self.status().await?;
        Ok(status & 0x08 != 0)
    }

    pub async fn measure<D: DelayNs>(&mut self, delay: &mut D) -> Result<(f32, f32), I2C::Error> {
        self.i2c.write(self.address, &[0xAC, 0x33, 0x00]).await?;
        delay.delay_ms(80).await;
        while self.is_busy().await? {
            delay.delay_ms(80).await;
        }

        let buf = &mut [0; 7];
        self.i2c.read(self.address, buf).await?;
        defmt::dbg!(&buf);

        let humidity_raw = u32::from_be_bytes([0, buf[1], buf[2], buf[3]]) >> 4;
        let temperature_raw = u32::from_be_bytes([0, buf[3] & 0xf, buf[4], buf[5]]);

        let humidity = 100. * humidity_raw as f32 / (1 << 20) as f32;
        let temperature = ((temperature_raw as f32 * 200.) / (1 << 20) as f32) - 50.;
        defmt::dbg!(humidity, temperature);

        Ok((humidity, temperature))
    }
}
