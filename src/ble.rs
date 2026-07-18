use embassy_executor::Spawner;
use embassy_futures::select::select;
use esp_radio::ble::controller::BleConnector;
use heapless::String;
use static_cell::StaticCell;
use trouble_host::prelude::*;

use crate::sensors;

const CONNECTIONS_MAX: usize = 1;
const L2CAP_CHANNELS_MAX: usize = 1;
type BleHostResources = HostResources<DefaultPacketPool, CONNECTIONS_MAX, L2CAP_CHANNELS_MAX>;
type BleController = ExternalController<BleConnector<'static>, 20>;

#[embassy_executor::task]
async fn ble_host_task(mut runner: Runner<'static, BleController, DefaultPacketPool>) {
    runner.run().await.unwrap()
}

pub async fn run(spawner: Spawner, controller: BleController) -> ! {
    let address = Address::random([0xff, 0x8f, 0x1a, 0x05, 0xe4, 0xff]);

    static RESOURCES: StaticCell<BleHostResources> = StaticCell::new();
    let resources = RESOURCES.init(HostResources::new());

    static STACK: StaticCell<Stack<'static, BleController, DefaultPacketPool>> = StaticCell::new();
    let stack = STACK.init(trouble_host::new(controller, resources).set_random_address(address));

    let host = stack.build();
    spawner.spawn(ble_host_task(host.runner).unwrap());

    let peripheral_config = PeripheralConfig {
        name: BLE_NAME,
        appearance: &appearance::power_device::GENERIC_POWER_DEVICE,
    };

    let mut peripheral = host.peripheral;
    let server = Server::new_with_config(GapConfig::Peripheral(peripheral_config)).unwrap();

    loop {
        match advertise(&mut peripheral, &server).await {
            Ok(conn) => {
                select(gatt_events(&conn), env_notifier(&conn, &server)).await;
            }

            Err(err) => defmt::warn!("[adv] {}", err),
        }
    }
}

async fn advertise<'stack, 'server, C: Controller>(
    peripheral: &mut Peripheral<'stack, C, DefaultPacketPool>,
    server: &'server Server<'_>,
) -> Result<GattConnection<'stack, 'server, DefaultPacketPool>, BleHostError<C::Error>> {
    let mut adv_data = [0; 31];
    let adv_len = AdStructure::encode_slice(
        &[
            AdStructure::Flags(LE_GENERAL_DISCOVERABLE | BR_EDR_NOT_SUPPORTED),
            AdStructure::ServiceUuids128(&[TCS.into()]),
            AdStructure::CompleteLocalName(BLE_NAME.as_bytes()),
        ],
        &mut adv_data[..],
    )?;

    let mut scan_data = [0; 31];
    let scan_len = AdStructure::encode_slice(
        &[AdStructure::ManufacturerSpecificData {
            company_identifier: MSP_NORDIC_COMPANY_ID,
            payload: &MSP_PAYLOAD,
        }],
        &mut scan_data,
    )?;

    let advertiser = peripheral
        .advertise(
            &Default::default(),
            Advertisement::ConnectableScannableUndirected {
                adv_data: &adv_data[..adv_len],
                scan_data: &scan_data[..scan_len],
            },
        )
        .await?;

    let conn = advertiser.accept().await?.with_attribute_server(server)?;
    Ok(conn)
}

async fn gatt_events(conn: &GattConnection<'_, '_, DefaultPacketPool>) {
    loop {
        match conn.next().await {
            GattConnectionEvent::Disconnected { reason } => {
                defmt::info!("[gatt] disconnected: {:?}", reason);
                break;
            }

            GattConnectionEvent::Gatt { event } => match event.accept() {
                Ok(reply) => reply.send().await,
                Err(err) => defmt::warn!("[gatt] error processing request: {:?}", err),
            },

            _ => {}
        }
    }
}

async fn env_notifier(conn: &GattConnection<'_, '_, DefaultPacketPool>, server: &Server<'_>) {
    let environment = &server.environment;
    let mut rx = sensors::get_receiver().unwrap();

    loop {
        let data = rx.changed().await;

        if let Err(err) = environment
            .temperature
            .notify(conn, &data.temperature.into())
            .await
        {
            defmt::warn!("[gatt] notification error: {}", err);
        }

        if let Err(err) = environment
            .pressure
            .notify(conn, &data.pressure.into())
            .await
        {
            defmt::warn!("[gatt] notification error: {}", err);
        }

        if let Err(err) = environment
            .humidity
            .notify(conn, &(data.humidity as u8))
            .await
        {
            defmt::warn!("[gatt] notification error: {}", err);
        }
    }
}

macro_rules! impl_gattvalue {
    ($type:ty) => {
        impl trouble_host::types::gatt_traits::FixedGattValue for $type {
            const SIZE: usize = core::mem::size_of::<Self>();
        }

        impl trouble_host::types::gatt_traits::AsGatt for $type {
            const MIN_SIZE: usize = Self::SIZE;
            const MAX_SIZE: usize = Self::SIZE;

            fn as_gatt(&self) -> &[u8] {
                unsafe { core::slice::from_raw_parts(self as *const Self as *const u8, Self::SIZE) }
            }
        }

        impl trouble_host::types::gatt_traits::FromGatt for $type {
            fn from_gatt(
                data: &[u8],
            ) -> Result<Self, trouble_host::types::gatt_traits::FromGattError> {
                if data.len() != Self::SIZE {
                    Err(trouble_host::types::gatt_traits::FromGattError::InvalidLength)
                } else {
                    unsafe { Ok((data.as_ptr() as *const Self).read_unaligned()) }
                }
            }
        }
    };
}

const BLE_NAME: &str = "Weather";
const MSP_NORDIC_COMPANY_ID: u16 = 0x0059;
const MSP_PAYLOAD: [u8; 4] = [0x01, 0x02, 0x03, 0x04];

#[gatt_server]
struct Server {
    configuration: ThingyConfigurationService,
    environment: ThingyEnvironmentService,
    battery: BatteryService,
}

#[gatt_service(uuid = service::BATTERY)]
struct BatteryService {
    #[characteristic(uuid = characteristic::BATTERY_LEVEL, read, notify, value = 100)]
    #[descriptor(uuid = descriptors::VALID_RANGE, read, value = [0, 100])]
    #[descriptor(uuid = descriptors::MEASUREMENT_DESCRIPTION, name = "level", read, value = "Battery Level", type = &'static str)]
    level: u8,
}

// Thingy base UUID:
// EF68xxxx-9B35-4933-9B10-52FFA9740042
const THINGY_BASE_UUID: [u8; 16] = [
    0x42, 0x00, 0x74, 0xA9, 0xFF, 0x52, 0x10, 0x9B, 0x33, 0x49, 0x35, 0x9B, 0x00, 0x00, 0x68, 0xEF,
];

pub struct ThingyUuid(pub u16);

impl ThingyUuid {
    const fn into_u128(self) -> u128 {
        u128::from_le_bytes(THINGY_BASE_UUID) | ((self.0 as u128) << 96)
    }
}

impl From<ThingyUuid> for Uuid {
    fn from(value: ThingyUuid) -> Self {
        value.into_u128().into()
    }
}

impl From<ThingyUuid> for [u8; 16] {
    fn from(value: ThingyUuid) -> Self {
        value.into_u128().to_le_bytes()
    }
}

const TCS: ThingyUuid = ThingyUuid(0x0100);
const TCS_DEVICE_NAME: ThingyUuid = ThingyUuid(0x0101);
const TCS_ADV_PARAMS: ThingyUuid = ThingyUuid(0x0102);
const TCS_CONN_PARAMS: ThingyUuid = ThingyUuid(0x0104);
const TCS_BEACON_DATA: ThingyUuid = ThingyUuid(0x0105);
const TCS_CLOUD_DATA: ThingyUuid = ThingyUuid(0x0106);
const TCS_FW_VERSION: ThingyUuid = ThingyUuid(0x0107);
const TCS_MTU: ThingyUuid = ThingyUuid(0x0108);
const TCS_NFC: ThingyUuid = ThingyUuid(0x0109);

#[gatt_service(uuid = TCS)]
struct ThingyConfigurationService {
    #[characteristic(uuid = TCS_DEVICE_NAME, read, write, value = BLE_NAME.parse().unwrap())]
    device_name: String<10>,
    #[characteristic(uuid = TCS_ADV_PARAMS, read, write)]
    adv_params: TcsAdvertisingParameters,
    #[characteristic(uuid = TCS_CONN_PARAMS, read, write)]
    conn_params: TcsConnectionParameters,
    #[characteristic(uuid = TCS_BEACON_DATA, read, write, value = "\x03goo.gl/pIWdir".parse().unwrap())]
    beacon_data: String<14>,
    #[characteristic(uuid = TCS_CLOUD_DATA, read, write, value = Default::default())]
    token_data: String<20>,
    #[characteristic(uuid = TCS_FW_VERSION, read, value = [0x02, 0x02, 0x00])]
    fw_version: [u8; 3],
    #[characteristic(uuid = TCS_MTU, read, write, value = [0x00, 0x23, 0x00])]
    mtu: [u8; 3],
    #[characteristic(uuid = TCS_NFC, read, write, value = "nordicsemi.com/thingy\0".parse().unwrap())]
    nfc: String<22>,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct TcsAdvertisingParameters {
    interval: u16,
    timeout: u8,
}

impl Default for TcsAdvertisingParameters {
    fn default() -> Self {
        Self {
            interval: (380000 as u32 / 625) as u16, // 380ms
            timeout: 180,                           // 180s
        }
    }
}

impl_gattvalue!(TcsAdvertisingParameters);

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct TcsConnectionParameters {
    min_interval: u16,
    max_interval: u16,
    slave_latency: u16,
    sup_timeout: u16,
}

impl Default for TcsConnectionParameters {
    fn default() -> Self {
        Self {
            min_interval: 7500 / 25,                   // 7.5ms
            max_interval: 30000 / 25,                  // 30ms
            sup_timeout: (3200000 as u32 / 25) as u16, // 3200ms
            slave_latency: 0,
        }
    }
}

impl_gattvalue!(TcsConnectionParameters);

pub const TES: ThingyUuid = ThingyUuid(0x0200);

pub const TES_TEMPERATURE: ThingyUuid = ThingyUuid(0x0201);
pub const TES_PRESSURE: ThingyUuid = ThingyUuid(0x0202);
pub const TES_HUMIDITY: ThingyUuid = ThingyUuid(0x0203);
pub const TES_GAS: ThingyUuid = ThingyUuid(0x0204);
pub const TES_COLOR: ThingyUuid = ThingyUuid(0x0205);
pub const TES_CONFIG: ThingyUuid = ThingyUuid(0x0206);

#[gatt_service(uuid = TES)]
pub struct ThingyEnvironmentService {
    #[characteristic(uuid = TES_TEMPERATURE, notify)]
    pub temperature: TesTemperature,
    #[characteristic(uuid = TES_PRESSURE, notify)]
    pub pressure: TesPressure,
    #[characteristic(uuid = TES_HUMIDITY, notify)]
    pub humidity: u8,
    #[characteristic(uuid = TES_GAS, notify)]
    pub gas: TesGas,
    #[characteristic(uuid = TES_COLOR, notify)]
    pub color: TesColor,
    #[characteristic(uuid = TES_CONFIG, read, write)]
    pub config: TesConfiguration,
}

#[repr(C, packed)]
#[derive(Default, Clone, Copy)]
pub struct TesTemperature {
    integer: i8,
    decimal: u8,
}

impl From<f32> for TesTemperature {
    fn from(value: f32) -> Self {
        let value = (value * 100.) as i16;
        Self {
            integer: (value / 100) as i8,
            decimal: (value.abs() % 100) as u8,
        }
    }
}

impl_gattvalue!(TesTemperature);

#[repr(C, packed)]
#[derive(Default, Clone, Copy)]
pub struct TesPressure {
    integer: i32,
    decimal: u8,
}

impl From<f32> for TesPressure {
    fn from(value: f32) -> Self {
        let value = value as i32;
        Self {
            integer: value / 100,
            decimal: (value.abs() % 100) as u8,
        }
    }
}

impl_gattvalue!(TesPressure);

#[repr(C, packed)]
#[derive(Default, Clone, Copy)]
pub struct TesGas {
    co2_ppm: u16,
    tvoc_ppb: u16,
}

impl_gattvalue!(TesGas);

#[repr(C, packed)]
#[derive(Default, Clone, Copy)]
pub struct TesColor {
    red: u16,
    green: u16,
    blue: u16,
    clear: u16,
}

impl_gattvalue!(TesColor);

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct TesConfiguration {
    temperature_interval_ms: u16,
    pressure_interval_ms: u16,
    humidity_interval_ms: u16,
    color_interval_ms: u16,
    gas_interval_mode: u8,
    color_config: [u8; 3],
}

impl Default for TesConfiguration {
    fn default() -> Self {
        Self {
            temperature_interval_ms: 2000,
            pressure_interval_ms: 2000,
            humidity_interval_ms: 2000,
            color_interval_ms: 1500,
            gas_interval_mode: 2,
            color_config: [107, 78, 29],
        }
    }
}

impl_gattvalue!(TesConfiguration);
