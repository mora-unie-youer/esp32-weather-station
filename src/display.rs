use core::fmt::Debug;

use alloc::vec::{self, Vec};
use embassy_embedded_hal::shared_bus::asynch::spi::SpiDevice;
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, mutex::Mutex};
use embassy_time::Delay;
use embedded_graphics::{
    Drawable,
    mono_font::{MonoTextStyle, ascii::FONT_10X20},
    pixelcolor::Rgb565,
    prelude::{DrawTarget, Point, Primitive, RgbColor, Size},
    primitives::{PrimitiveStyle, Rectangle},
    text::{Alignment, Baseline, Text, TextStyleBuilder},
};
use esp_hal::{Async, Blocking, gpio::Output, spi::master::Spi};
use heapless::format;
use lcd_async::{
    Builder,
    interface::SpiInterface,
    models::ILI9341Rgb565,
    options::{Orientation, Rotation},
    raw_framebuf::RawFrameBuf,
};
use static_cell::StaticCell;
use u8g2_fonts::FontRenderer;

use crate::sensors::{self, EnvironmentData};

const TEMPERATURE_RANGES: [(f32, u8, u8, u8); 5] = [
    (f32::MIN, 74, 144, 217),
    (18., 74, 144, 217),
    (24., 245, 132, 12),
    (30., 208, 49, 45),
    (f32::MAX, 208, 49, 45),
];

const PRESSURE_RANGES: [(f32, u8, u8, u8); 4] = [
    (f32::MIN, 188, 237, 186),
    (730., 188, 237, 186),
    (755., 23, 107, 28),
    (f32::MAX, 23, 107, 28),
];

const HUMIDITY_RANGES: [(f32, u8, u8, u8); 4] = [
    (f32::MIN, 210, 230, 250),
    (10., 210, 230, 250),
    (90., 24, 90, 190),
    (f32::MAX, 24, 90, 190),
];

const WIDTH: usize = 240;
const HEIGHT: usize = 320;
const FRAMEBUFFER_SIZE: usize = WIDTH * HEIGHT;
static FRAMEBUFFER: StaticCell<[u8; FRAMEBUFFER_SIZE]> = StaticCell::new();

#[embassy_executor::task]
pub async fn spi_task(
    spi: Spi<'static, Blocking>,
    cs_pin: Output<'static>,
    dc_pin: Output<'static>,
    reset_pin: Output<'static>,
) {
    let framebuffer = FRAMEBUFFER.init_with(|| [0; FRAMEBUFFER_SIZE]);

    static SPI_BUS: StaticCell<Mutex<NoopRawMutex, Spi<'_, Async>>> = StaticCell::new();
    let spi = SPI_BUS.init(Mutex::new(spi.into_async()));
    let display_spi = SpiDevice::new(spi, cs_pin);
    let interface = SpiInterface::new(display_spi, dc_pin);
    let mut display = Builder::new(ILI9341Rgb565, interface)
        .reset_pin(reset_pin)
        .display_size(WIDTH as u16, HEIGHT as u16)
        .orientation(Orientation::default().rotate(Rotation::Deg180))
        .init(&mut Delay)
        .await
        .unwrap();

    let mut rx = sensors::get_receiver().unwrap();

    loop {
        let data = rx.changed().await;
        let EnvironmentData {
            temperature,
            pressure,
            humidity,
        } = data;

        let pressure_hpa = pressure / 100.;
        let pressure_mmhg = pressure_hpa * 0.750062;
        // defmt::dbg!(temperature, pressure, pressure_hpa, pressure_mmhg, humidity);

        let mut rfb = RawFrameBuf::<Rgb565, _>::new(framebuffer.as_mut_slice(), WIDTH, HEIGHT / 2);
        rfb.clear(Rgb565::BLACK).unwrap();

        let temperature_color = color_at(temperature, &TEMPERATURE_RANGES);
        let humidity_color = color_at(humidity, &HUMIDITY_RANGES);
        let pressure_color = color_at(pressure_mmhg, &PRESSURE_RANGES);

        let temperature_text = format!(8; "{:.1}°C", temperature).unwrap();
        let humidity_text = format!(7; "{:.1}%", humidity).unwrap();
        let pressure_text = format!(12; "{:.1} hPa", pressure_hpa).unwrap();
        let pressure_mmhg_text = format!(11; "{:.1} mmHg", pressure_mmhg).unwrap();

        draw_widget(
            &mut rfb,
            Point::new(0, 0),
            Size::new(WIDTH as u32 / 2, HEIGHT as u32 / 2),
            "Temperature",
            &[temperature_text.as_str()],
            temperature_color,
        )
        .unwrap();

        draw_widget(
            &mut rfb,
            Point::new(WIDTH as i32 / 2, 0),
            Size::new(WIDTH as u32 / 2, HEIGHT as u32 / 2),
            "Humidity",
            &[humidity_text.as_str()],
            humidity_color,
        )
        .unwrap();

        display
            .show_raw_data(0, 0, WIDTH as u16, HEIGHT as u16 / 2, framebuffer)
            .await
            .unwrap();

        let mut rfb = RawFrameBuf::<Rgb565, _>::new(framebuffer.as_mut_slice(), WIDTH, HEIGHT / 2);
        rfb.clear(Rgb565::BLACK).unwrap();

        draw_widget(
            &mut rfb,
            Point::new(0, 0),
            Size::new(WIDTH as u32, HEIGHT as u32 / 2),
            "Pressure",
            &[pressure_text.as_str(), pressure_mmhg_text.as_str()],
            pressure_color,
        )
        .unwrap();

        display
            .show_raw_data(
                0,
                HEIGHT as u16 / 2,
                WIDTH as u16,
                HEIGHT as u16 / 2,
                framebuffer,
            )
            .await
            .unwrap();

        // Timer::after_secs(60).await;
    }
}

fn draw_widget<D>(
    display: &mut D,
    top_left: Point,
    size: Size,
    name: &str,
    values: &[&str],
    value_color: Rgb565,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
    D::Error: Debug,
{
    Rectangle::new(top_left, size)
        .into_styled(PrimitiveStyle::with_stroke(Rgb565::WHITE, 1))
        .draw(display)?;

    let style = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);
    let text_style = TextStyleBuilder::new()
        .alignment(Alignment::Center)
        .baseline(Baseline::Top)
        .build();

    Text::with_text_style(
        name,
        Point::new(top_left.x + size.width as i32 / 2, top_left.y),
        style,
        text_style,
    )
    .draw(display)?;

    let rest_top_left = Point::new(top_left.x, top_left.y + 20);
    let rest_size = Size::new(size.width, size.height - 20);

    for (i, value) in values.iter().enumerate() {
        let pos = Point::new(
            rest_top_left.x + rest_size.width as i32 / 2,
            rest_top_left.y + (i + 1) as i32 * rest_size.height as i32 / (values.len() + 1) as i32,
        );

        let font = FontRenderer::new::<u8g2_fonts::fonts::u8g2_font_logisoso32_tf>();
        font.render_aligned(
            *value,
            pos,
            u8g2_fonts::types::VerticalPosition::Center,
            u8g2_fonts::types::HorizontalAlignment::Center,
            u8g2_fonts::types::FontColor::Transparent(value_color),
            display,
        )
        .unwrap();
    }

    Ok(())
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t) as u8
}

fn color_at(value: f32, ranges: &[(f32, u8, u8, u8)]) -> Rgb565 {
    for i in 0..ranges.len() - 1 {
        let (t0, r0, g0, b0) = ranges[i];
        let (t1, r1, g1, b1) = ranges[i + 1];
        if value >= t0 && value <= t1 {
            let f = if t1 == t0 {
                0.0
            } else {
                (value - t0) / (t1 - t0)
            };

            let r = lerp_u8(r0, r1, f);
            let g = lerp_u8(g0, g1, f);
            let b = lerp_u8(b0, b1, f);

            let r = (r >> 3) & 0x1F;
            let g = (g >> 2) & 0x3F;
            let b = (b >> 3) & 0x1F;
            return Rgb565::new(r, g, b);
        }
    }

    Rgb565::default()
}
