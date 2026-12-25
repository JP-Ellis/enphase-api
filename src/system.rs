//! Gateway-wide information: identity, status summary, inventory, event
//! tables, cloud reporting and tariff.

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::envoy::{Body, Envoy, PathSpec, RequestSpec};
use crate::error::{Error, Result};

/// Path of the gateway identity document.
const INFO_PATH: &str = "/info";
/// Path of the tariff settings.
const TARIFF_PATH: &str = "/admin/lib/tariff.json";

// MARK: Accessor

/// Gateway-wide endpoints, created by [`Envoy::system`].
#[derive(Clone, Debug)]
#[must_use = "a `System` sends no request until one of its methods is called"]
pub struct System {
    /// Gateway the requests go to.
    envoy: Envoy,
}

impl System {
    /// Create an accessor that sends its requests through `envoy`.
    pub(crate) const fn new(envoy: Envoy) -> Self {
        Self { envoy }
    }

    /// Fetch `path` with a `GET` and decode the JSON response.
    async fn get<T>(&self, path: &str) -> Result<T>
    where
        T: serde::de::DeserializeOwned,
    {
        self.envoy
            .execute_json(RequestSpec::new(Method::GET, PathSpec::Raw(path)))
            .await
    }

    /// Read the gateway's identity and software versions (`GET /info`).
    ///
    /// The gateway serves this XML document without authentication.
    ///
    /// # Returns
    ///
    /// The serial number, part number, firmware version and installed
    /// software packages.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status,
    /// [`Error::Decode`] if the body is not the expected XML, and a transport
    /// or authentication error if the request cannot be made.
    #[inline]
    pub async fn info(&self) -> Result<Info> {
        let body = self
            .envoy
            .execute(RequestSpec::new(Method::GET, PathSpec::Raw(INFO_PATH)))
            .await?;
        quick_xml::de::from_str::<WireEnvoyInfo>(&body)
            .map(Info::from)
            .map_err(|source| Error::Decode {
                path: INFO_PATH.to_owned(),
                source: Box::new(source),
            })
    }

    /// Read the gateway's status summary (`GET /home.json`).
    ///
    /// # Returns
    ///
    /// Network, device communication and database status.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status,
    /// [`Error::Decode`] if the body is not a summary, and a transport or
    /// authentication error if the request cannot be made.
    #[inline]
    pub async fn home(&self) -> Result<Home> {
        self.get("/home.json").await
    }

    /// List the gateway's devices, grouped by type (`GET /inventory.json`).
    ///
    /// # Arguments
    ///
    /// * `query` - Whether to include deleted devices and the extended
    ///   `device_status` flags.
    ///
    /// # Returns
    ///
    /// One [`InventorySection`] per device type, in the order the gateway
    /// reports them. Inverters are in the section whose `kind` is `"PCU"`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status,
    /// [`Error::Decode`] if the body is not an inventory, and a transport or
    /// authentication error if the request cannot be made.
    #[inline]
    pub async fn inventory(&self, query: &InventoryQuery) -> Result<Vec<InventorySection>> {
        let mut pairs = Vec::new();
        if query.deep {
            pairs.push(("deep", "1"));
        }
        if query.deleted {
            pairs.push(("deleted", "1"));
        }
        let spec = RequestSpec {
            query: &pairs,
            ..RequestSpec::new(Method::GET, PathSpec::Raw("/inventory.json"))
        };
        self.envoy.execute_json(spec).await
    }

    /// Read the event log table (`GET /datatab/event_dt.rb`).
    ///
    /// # Returns
    ///
    /// Rows of event id, description, serial number, device type and time.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status (401 or 403 when
    /// the token's role may not read it), [`Error::Decode`] if the body is
    /// not a table, and a transport or authentication error if the request
    /// cannot be made.
    #[inline]
    pub async fn events(&self) -> Result<EventTable> {
        self.get("/datatab/event_dt.rb").await
    }

    /// Read the device inventory table (`GET /datatab/inventory_dt`).
    ///
    /// # Returns
    ///
    /// One row per device with its part number, install date, serial number,
    /// status and firmware.
    ///
    /// # Errors
    ///
    /// As [`System::events`].
    #[inline]
    pub async fn inventory_table(&self) -> Result<InventoryTable> {
        self.get("/datatab/inventory_dt").await
    }

    /// Read the device conditions and controls (DCC) table
    /// (`GET /datatab/admin_dcc_display_dt`).
    ///
    /// # Returns
    ///
    /// One row per device; some cells hold the HTML the gateway's own page
    /// renders.
    ///
    /// # Errors
    ///
    /// As [`System::events`].
    #[inline]
    pub async fn dcc_table(&self) -> Result<DccTable> {
        self.get("/datatab/admin_dcc_display_dt").await
    }

    /// Read how the gateway reports to the Enphase cloud
    /// (`GET /ivp/peb/reportsettings`).
    ///
    /// # Returns
    ///
    /// The reporting bandwidth and any diagnostic reporting window.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status (401 or 403 below
    /// the `support` role), [`Error::Decode`] if the body is not report
    /// settings, and a transport or authentication error if the request
    /// cannot be made.
    #[inline]
    pub async fn cloud_reporting(&self) -> Result<CloudReporting> {
        self.get::<WireReportSettings>("/ivp/peb/reportsettings")
            .await
            .map(|wrapper| wrapper.reportsettings)
    }

    /// Read the tariff and storage settings (`GET /admin/lib/tariff.json`).
    ///
    /// # Returns
    ///
    /// The `tariff` object, ready to modify and pass to
    /// [`System::set_tariff`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status,
    /// [`Error::Decode`] if the body is not a tariff, and a transport or
    /// authentication error if the request cannot be made.
    #[inline]
    pub async fn tariff(&self) -> Result<Tariff> {
        self.get::<WireTariffEnvelope<Tariff>>(TARIFF_PATH)
            .await
            .map(|envelope| envelope.tariff)
    }

    /// Read the automatic firmware update settings
    /// (`GET /ivp/firmware_manager/config`).
    ///
    /// # Returns
    ///
    /// Whether automatic updates are enabled and whether they are paused for
    /// the next 8 hours.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status,
    /// [`Error::Decode`] if the body is not firmware settings (including an
    /// empty list), and a transport or authentication error if the request
    /// cannot be made.
    #[inline]
    pub async fn firmware_config(&self) -> Result<FirmwareConfig> {
        const PATH: &str = "/ivp/firmware_manager/config";
        match self.get::<WireFirmwareConfig>(PATH).await? {
            WireFirmwareConfig::One(config) => Ok(config),
            WireFirmwareConfig::Many(configs) => {
                configs.into_iter().next().ok_or_else(|| Error::Decode {
                    path: PATH.to_owned(),
                    source: "the gateway sent no firmware settings".into(),
                })
            }
        }
    }

    /// Read the firmware update state (`GET /ivp/firmware_manager/state`).
    ///
    /// # Returns
    ///
    /// The site synchronisation status and any pending updates.
    ///
    /// # Errors
    ///
    /// As [`System::home`].
    #[inline]
    pub async fn firmware_state(&self) -> Result<FirmwareState> {
        self.get("/ivp/firmware_manager/state").await
    }

    /// Replace the tariff and storage settings (`PUT /admin/lib/tariff.json`).
    ///
    /// # Arguments
    ///
    /// * `tariff` - The settings to write, usually read with
    ///   [`System::tariff`] and modified.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if `tariff` cannot be serialized,
    /// [`Error::Status`] for a non-success status, and a transport or
    /// authentication error if the request cannot be made.
    #[inline]
    pub async fn set_tariff(&self, tariff: &Tariff) -> Result<()> {
        let spec = RequestSpec {
            body: Body::json(&WireTariffEnvelope { tariff })?,
            ..RequestSpec::new(Method::PUT, PathSpec::Raw(TARIFF_PATH))
        };
        self.envoy.execute(spec).await.map(drop)
    }
}

// MARK: Info

/// The gateway's identity, from [`System::info`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Info {
    /// Gateway serial number.
    pub serial: Option<String>,
    /// Gateway part number, such as `800-00654-r06`.
    pub part_number: Option<String>,
    /// Gateway firmware version, such as `D7.4.22`.
    pub software_version: Option<String>,
    /// Supported local API version.
    pub api_version: Option<u32>,
    /// Whether the gateway requires a token on protected endpoints.
    pub web_tokens: Option<bool>,
    /// Installed software packages.
    #[serde(default)]
    pub packages: Vec<Package>,
}

/// A software package installed on the gateway.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Package {
    /// Package name, such as `app` or `kernel`.
    pub name: Option<String>,
    /// Package part number.
    pub part_number: Option<String>,
    /// Human-readable version.
    pub version: Option<String>,
    /// Build identifier.
    pub build: Option<String>,
}

impl From<WireEnvoyInfo> for Info {
    #[inline]
    fn from(info: WireEnvoyInfo) -> Self {
        Self {
            serial: info.device.sn,
            part_number: info.device.pn,
            software_version: info.device.software,
            api_version: info.device.apiver,
            web_tokens: info.web_tokens,
            packages: info
                .package
                .into_iter()
                .map(|package| Package {
                    name: package.name,
                    part_number: package.pn,
                    version: package.version,
                    build: package.build,
                })
                .collect(),
        }
    }
}

// MARK: Home

/// The gateway's status summary, from [`System::home`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Home {
    /// When the running software was built, in seconds since the epoch.
    pub software_build_epoch: Option<u64>,
    /// Whether the gateway is set up to configure microinverters only.
    pub is_nonvoy: Option<bool>,
    /// Size of the internal database in bytes.
    pub db_size: Option<u64>,
    /// How full the internal database is, as the gateway formats it (`"  1.63"`).
    pub db_percent_full: Option<String>,
    /// Configured time zone, such as `Europe/London`.
    pub timezone: Option<String>,
    /// Gateway's local date, as the gateway formats it.
    pub current_date: Option<String>,
    /// Gateway's local time, as the gateway formats it.
    pub current_time: Option<String>,
    /// Network connectivity.
    pub network: Option<NetworkSummary>,
    /// Kind of tariff configured, such as `single_rate`.
    pub tariff: Option<String>,
    /// Communication with the gateway's devices.
    pub comm: Option<CommSummary>,
    /// Current alerts.
    #[serde(default)]
    pub alerts: Vec<Value>,
    /// Firmware update status, such as `satisfied`.
    pub update_status: Option<String>,
    /// Wireless radios.
    #[serde(default)]
    pub wireless_connection: Vec<WirelessConnection>,
    /// IQ System Controller (Enpower) status.
    pub enpower: Option<Enpower>,
}

/// Network connectivity in a [`Home`] summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct NetworkSummary {
    /// Whether the gateway can reach the web.
    pub web_comm: Option<bool>,
    /// Whether the gateway has ever reported to the Enphase cloud.
    pub ever_reported_to_enlighten: Option<bool>,
    /// Last report to the Enphase cloud, in seconds since the epoch.
    pub last_enlighten_report_time: Option<u64>,
    /// Interface used to reach the Enphase cloud, such as `wlan0`.
    pub primary_interface: Option<String>,
    /// Network interfaces.
    #[serde(default)]
    pub interfaces: Vec<NetworkInterface>,
}

/// A network interface in a [`NetworkSummary`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct NetworkInterface {
    /// Interface type, such as `ethernet` or `wifi`.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// Interface name, such as `eth0`.
    pub interface: Option<String>,
    /// MAC address.
    pub mac: Option<String>,
    /// Whether the address comes from DHCP.
    pub dhcp: Option<bool>,
    /// IP address.
    pub ip: Option<String>,
    /// Current signal strength.
    pub signal_strength: Option<u32>,
    /// Highest signal strength the interface reports.
    pub signal_strength_max: Option<u32>,
    /// Whether the link is up.
    pub carrier: Option<bool>,
    /// Whether the gateway supports this kind of interface.
    pub supported: Option<bool>,
    /// Whether the hardware is present.
    pub present: Option<bool>,
    /// Whether the interface is configured.
    pub configured: Option<bool>,
    /// Interface status, such as `connected`.
    pub status: Option<String>,
}

/// Device communication in a [`Home`] summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CommSummary {
    /// Devices communicating, in total.
    pub num: Option<u32>,
    /// Overall signal level.
    pub level: Option<u32>,
    /// Microinverters (PCU).
    pub pcu: Option<CommStatus>,
    /// AC batteries (ACB).
    pub acb: Option<CommStatus>,
    /// IQ Relays (NSRB).
    pub nsrb: Option<CommStatus>,
    /// Electrical sub-panels (ESUB).
    pub esub: Option<CommStatus>,
    /// IQ Batteries (Encharge).
    #[serde(default)]
    pub encharge: Vec<CommStatus>,
}

/// Communication with one kind of device, in a [`CommSummary`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CommStatus {
    /// Devices of this kind communicating.
    pub num: Option<u32>,
    /// Signal level.
    pub level: Option<u32>,
    /// 2.4 GHz signal level (IQ Batteries only).
    pub level_24g: Option<u32>,
    /// Sub-GHz signal level (IQ Batteries only).
    pub level_subg: Option<u32>,
}

/// A wireless radio in a [`Home`] summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WirelessConnection {
    /// Current signal strength.
    pub signal_strength: Option<u32>,
    /// Highest signal strength the radio reports.
    pub signal_strength_max: Option<u32>,
    /// Radio type, such as `zigbee` or `subghz`.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// Whether the radio is connected.
    pub connected: Option<bool>,
}

/// IQ System Controller (Enpower) status in a [`Home`] summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Enpower {
    /// Whether the controller is connected.
    pub connected: Option<bool>,
    /// Grid relay state, such as `closed`.
    pub grid_status: Option<String>,
}

// MARK: Inventory

/// `device_status` flag set on a device switched off by command.
const FORCED_OFF_FLAG: &str = "envoy.cond_flags.pcu_ctrl.pwrgenoffbycmd";

/// What [`System::inventory`] asks the gateway to include.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct InventoryQuery {
    /// Ask for the extended `device_status` flags (`deep=1`).
    pub deep: bool,
    /// Include deleted devices (`deleted=1`).
    pub deleted: bool,
}

impl InventoryQuery {
    /// A query for the default inventory: no deleted devices, no extended
    /// flags.
    #[inline]
    #[must_use = "constructing an `InventoryQuery` has no effect unless it is used"]
    pub const fn new() -> Self {
        Self {
            deep: false,
            deleted: false,
        }
    }

    /// Set whether to ask for the extended `device_status` flags.
    #[inline]
    #[must_use = "returns the updated query; the original is consumed"]
    pub const fn with_deep(mut self, deep: bool) -> Self {
        self.deep = deep;
        self
    }

    /// Set whether to include deleted devices.
    #[inline]
    #[must_use = "returns the updated query; the original is consumed"]
    pub const fn with_deleted(mut self, deleted: bool) -> Self {
        self.deleted = deleted;
        self
    }
}

/// A group of devices of one type in the gateway's inventory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InventorySection {
    /// Device type, such as `"PCU"` for inverters.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// Devices of this type.
    #[serde(default)]
    pub devices: Vec<InventoryDevice>,
}

/// A device in an [`InventorySection`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InventoryDevice {
    /// Serial number.
    pub serial_num: Option<String>,
    /// Part number.
    pub part_num: Option<String>,
    /// When the device was installed, in seconds since the epoch, as text.
    pub installed: Option<String>,
    /// Status codes, such as `envoy.global.ok`.
    #[serde(default)]
    pub device_status: Vec<String>,
    /// When the device last reported, in seconds since the epoch, as text.
    pub last_rpt_date: Option<String>,
    /// Administrative state: 1 discovered, 2 verified, 3 deleted.
    pub admin_state: Option<u8>,
    /// Numeric device type.
    pub dev_type: Option<u32>,
    /// When the device was added to the gateway, in seconds since the epoch, as text.
    pub created_date: Option<String>,
    /// When the firmware image was loaded, in seconds since the epoch, as text.
    pub img_load_date: Option<String>,
    /// Firmware part number running on the device.
    pub img_pnum_running: Option<String>,
    /// Undocumented part number the gateway reports as `ptpn`.
    pub ptpn: Option<String>,
    /// Channel Enphase id.
    pub chaneid: Option<u32>,
    /// Control flags.
    #[serde(default)]
    pub device_control: Vec<DeviceControl>,
    /// Whether the device is producing.
    pub producing: Option<bool>,
    /// Whether the device is communicating with the gateway.
    pub communicating: Option<bool>,
    /// Whether the device is provisioned.
    pub provisioned: Option<bool>,
    /// Whether the device is operating.
    pub operating: Option<bool>,
}

impl InventoryDevice {
    /// Whether the device was switched off by command.
    ///
    /// True when `device_status` holds
    /// `envoy.cond_flags.pcu_ctrl.pwrgenoffbycmd`. Prefer this to the
    /// power-state read, which can lag the power-line network.
    #[inline]
    #[must_use = "returns whether the device was switched off without side effects"]
    pub fn is_forced_off(&self) -> bool {
        self.device_status
            .iter()
            .any(|flag| flag == FORCED_OFF_FLAG)
    }
}

/// Control flags on an [`InventoryDevice`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DeviceControl {
    /// Whether a ground-fault (GFI) error is set.
    pub gficlearset: Option<bool>,
}

// MARK: Firmware

/// Automatic firmware update settings, from [`System::firmware_config`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FirmwareConfig {
    /// Whether automatic updates are enabled.
    #[serde(default, deserialize_with = "flag")]
    pub auto_update_enable: Option<bool>,
    /// Whether automatic updates are paused for the next 8 hours.
    #[serde(default, deserialize_with = "flag")]
    pub auto_update_8_hrs_disable: Option<bool>,
}

/// [`FirmwareConfig`] as sent: a list of one, or bare.
#[derive(Deserialize)]
#[serde(untagged)]
enum WireFirmwareConfig {
    /// A list of one, as the gateway sends.
    Many(Vec<FirmwareConfig>),
    /// A bare object.
    One(FirmwareConfig),
}

/// A boolean sent as a JSON boolean or as the text `"true"` or `"false"`.
fn flag<'de, D>(deserializer: D) -> core::result::Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flag {
        /// A JSON boolean.
        Bool(bool),
        /// Text, which must be `"true"` or `"false"`.
        Text(String),
    }

    match Option::<Flag>::deserialize(deserializer)? {
        None => Ok(None),
        Some(Flag::Bool(value)) => Ok(Some(value)),
        Some(Flag::Text(text)) => match text.as_str() {
            "true" => Ok(Some(true)),
            "false" => Ok(Some(false)),
            other => Err(serde::de::Error::invalid_value(
                serde::de::Unexpected::Str(other),
                &"\"true\" or \"false\"",
            )),
        },
    }
}

/// Firmware update state, from [`System::firmware_state`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FirmwareState {
    /// Site update synchronisation details.
    #[serde(rename = "SiteSync")]
    pub site_sync: Option<SiteSync>,
    /// Pending updates; the gateway's shape for these is undocumented.
    #[serde(default)]
    pub updates: Vec<Value>,
}

/// Site update synchronisation details in a [`FirmwareState`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SiteSync {
    /// Current upgrade status code.
    #[serde(rename = "Current_Status")]
    pub current_status: Option<i64>,
    /// Current upgrade status as text.
    #[serde(rename = "Current_Status_str")]
    pub current_status_str: Option<String>,
    /// Previous upgrade status code.
    #[serde(rename = "Last_Status")]
    pub last_status: Option<i64>,
    /// Previous upgrade status as text.
    #[serde(rename = "Last_Status_str")]
    pub last_status_str: Option<String>,
    /// Update type code.
    #[serde(rename = "Type")]
    pub kind: Option<i64>,
    /// Update type as text.
    #[serde(rename = "Type_str")]
    pub kind_str: Option<String>,
    /// Estimated time left in the upgrade, such as `00::00::00`.
    #[serde(rename = "Estimated Time Left")]
    pub estimated_time_left: Option<String>,
    /// How long the upgrades have been running, such as `00::00::00`.
    #[serde(rename = "Total Duration")]
    pub total_duration: Option<String>,
    /// Version of the running energy system software image.
    #[serde(rename = "Current essimg version")]
    pub current_essimg_version: Option<String>,
    /// Why an upgrade failed, if it did.
    #[serde(rename = "Failure Reason")]
    pub failure_reason: Option<String>,
    /// Zigbee dongle update status code.
    #[serde(rename = "Zigbee Dongle")]
    pub zigbee_dongle: Option<i64>,
    /// Zigbee dongle update status as text.
    #[serde(rename = "Zigbee Status_str")]
    pub zigbee_status_str: Option<String>,
    /// Firmware version of the Zigbee dongle.
    #[serde(rename = "Zigbee Firmware")]
    pub zigbee_firmware: Option<String>,
    /// Whether automatic updates are enabled.
    #[serde(default, deserialize_with = "flag")]
    pub auto_update_enable: Option<bool>,
    /// Whether automatic updates are paused for the next 8 hours.
    #[serde(default, deserialize_with = "flag")]
    pub auto_update_8_hrs_disable: Option<bool>,
    /// Progress of the update, such as `0.00`.
    #[serde(rename = "Progress")]
    pub progress: Option<String>,
}

// MARK: Tables

/// A table the gateway serves to its own datatables pages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DataTable {
    /// Records before filtering.
    #[serde(rename = "iTotalRecords")]
    pub total_records: Option<u64>,
    /// Records after filtering.
    #[serde(rename = "iTotalDisplayRecords")]
    pub display_records: Option<u64>,
    /// Rows of cells, in the gateway's column order.
    #[serde(rename = "aaData", default)]
    pub rows: Vec<Vec<Value>>,
}

/// The event log, from [`System::events`].
///
/// Columns: event id, description, serial number, device type, time.
pub type EventTable = DataTable;

/// The device inventory table, from [`System::inventory_table`].
///
/// Columns: part number, install date, serial number, status, firmware,
/// and further hardware and firmware fields.
pub type InventoryTable = DataTable;

/// The device conditions and controls table, from [`System::dcc_table`].
///
/// Columns: selection checkbox, serial number link, part number, control,
/// status, time. The first two hold HTML.
pub type DccTable = DataTable;

// MARK: Cloud reporting

crate::open_enum::open_enum! {
    /// How much data the gateway reports to the Enphase cloud.
    pub enum Bandwidth {
        /// Standard reporting: 5-minute intervals.
        High = "high",
        /// Low-bandwidth reporting: 15-minute intervals.
        Low = "low",
    }
}

/// Cloud reporting settings, from [`System::cloud_reporting`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CloudReporting {
    /// Reporting bandwidth.
    pub bandwidth: Option<Bandwidth>,
    /// Length of the diagnostic reporting window, in minutes.
    pub diag_duration_mins: Option<u32>,
    /// Time left in the diagnostic reporting window, in seconds.
    pub diag_remaining_secs: Option<u32>,
}

// MARK: Tariff

crate::open_enum::open_enum! {
    /// How a battery is used, in [`StorageSettings`].
    pub enum StorageMode {
        /// Store surplus production and use it on site.
        SelfConsumption = "self-consumption",
        /// Charge and discharge around tariff periods.
        Savings = "savings-mode",
        /// Keep the battery full for outages.
        Backup = "backup",
    }
}

/// Tariff and storage settings, from [`System::tariff`].
///
/// Fields this crate does not know are kept, so a value read from the gateway
/// can be modified and written back without losing them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tariff {
    /// Currency of the rates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    currency: Option<Currency>,
    /// Undocumented `logger` field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    logger: Option<String>,
    /// Battery settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    storage_settings: Option<StorageSettings>,
    /// Single-rate import and export prices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    single_rate: Option<SingleRate>,
    /// Seasonal import rates, as received.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seasons: Option<Vec<Value>>,
    /// Seasonal export rates, as received.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seasons_sell: Option<Vec<Value>>,
    /// Fields this crate does not know.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl Tariff {
    /// Currency of the rates.
    #[inline]
    #[must_use = "returns the currency of the rates without side effects"]
    pub const fn currency(&self) -> Option<&Currency> {
        self.currency.as_ref()
    }

    /// Undocumented `logger` field.
    #[inline]
    #[must_use = "returns the `logger` field without side effects"]
    pub fn logger(&self) -> Option<&str> {
        self.logger.as_deref()
    }

    /// Battery settings.
    #[inline]
    #[must_use = "returns the battery settings without side effects"]
    pub const fn storage_settings(&self) -> Option<&StorageSettings> {
        self.storage_settings.as_ref()
    }

    /// Single-rate import and export prices.
    #[inline]
    #[must_use = "returns the single-rate prices without side effects"]
    pub const fn single_rate(&self) -> Option<&SingleRate> {
        self.single_rate.as_ref()
    }

    /// Seasonal import rates, as received.
    #[inline]
    #[must_use = "returns the seasonal import rates without side effects"]
    pub fn seasons(&self) -> Option<&[Value]> {
        self.seasons.as_deref()
    }

    /// Seasonal export rates, as received.
    #[inline]
    #[must_use = "returns the seasonal export rates without side effects"]
    pub fn seasons_sell(&self) -> Option<&[Value]> {
        self.seasons_sell.as_deref()
    }

    /// Set the currency of the rates.
    #[inline]
    #[must_use = "returns the updated tariff; the original is consumed"]
    pub fn with_currency(mut self, currency: Currency) -> Self {
        self.currency = Some(currency);
        self
    }

    /// Set the `logger` field.
    #[inline]
    #[must_use = "returns the updated tariff; the original is consumed"]
    pub fn with_logger(mut self, logger: impl Into<String>) -> Self {
        self.logger = Some(logger.into());
        self
    }

    /// Set the battery settings.
    #[inline]
    #[must_use = "returns the updated tariff; the original is consumed"]
    pub fn with_storage_settings(mut self, settings: StorageSettings) -> Self {
        self.storage_settings = Some(settings);
        self
    }

    /// Set the single-rate prices.
    #[inline]
    #[must_use = "returns the updated tariff; the original is consumed"]
    pub fn with_single_rate(mut self, rate: SingleRate) -> Self {
        self.single_rate = Some(rate);
        self
    }

    /// Set the seasonal import rates.
    #[inline]
    #[must_use = "returns the updated tariff; the original is consumed"]
    pub fn with_seasons(mut self, seasons: Vec<Value>) -> Self {
        self.seasons = Some(seasons);
        self
    }

    /// Set the seasonal export rates.
    #[inline]
    #[must_use = "returns the updated tariff; the original is consumed"]
    pub fn with_seasons_sell(mut self, seasons: Vec<Value>) -> Self {
        self.seasons_sell = Some(seasons);
        self
    }
}

/// Currency of a [`Tariff`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Currency {
    /// ISO 4217 code, such as `GBP`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    /// Fields this crate does not know.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl Currency {
    /// The ISO 4217 code, such as `GBP`.
    #[inline]
    #[must_use = "returns the ISO 4217 code without side effects"]
    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }

    /// Set the ISO 4217 code.
    #[inline]
    #[must_use = "returns the updated currency; the original is consumed"]
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }
}

/// Battery settings in a [`Tariff`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StorageSettings {
    /// How the battery is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mode: Option<StorageMode>,
    /// Undocumented refinement of `mode`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operation_mode_sub_type: Option<String>,
    /// State of charge kept for backup, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reserved_soc: Option<f64>,
    /// State of charge deemed very low, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    very_low_soc: Option<u8>,
    /// Whether the battery may charge from the grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    charge_from_grid: Option<bool>,
    /// Fields this crate does not know.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl StorageSettings {
    /// How the battery is used.
    #[inline]
    #[must_use = "returns the battery mode without side effects"]
    pub const fn mode(&self) -> Option<&StorageMode> {
        self.mode.as_ref()
    }

    /// Undocumented refinement of [`StorageSettings::mode`].
    #[inline]
    #[must_use = "returns the mode refinement without side effects"]
    pub fn operation_mode_sub_type(&self) -> Option<&str> {
        self.operation_mode_sub_type.as_deref()
    }

    /// State of charge kept for backup, in percent.
    #[inline]
    #[must_use = "returns the backup state of charge without side effects"]
    pub const fn reserved_soc(&self) -> Option<f64> {
        self.reserved_soc
    }

    /// State of charge deemed very low, in percent.
    #[inline]
    #[must_use = "returns the very low state of charge without side effects"]
    pub const fn very_low_soc(&self) -> Option<u8> {
        self.very_low_soc
    }

    /// Whether the battery may charge from the grid.
    #[inline]
    #[must_use = "returns whether grid charging is allowed without side effects"]
    pub const fn charge_from_grid(&self) -> Option<bool> {
        self.charge_from_grid
    }

    /// Set how the battery is used.
    #[inline]
    #[must_use = "returns the updated settings; the original is consumed"]
    pub fn with_mode(mut self, mode: StorageMode) -> Self {
        self.mode = Some(mode);
        self
    }

    /// Set the refinement of the mode.
    #[inline]
    #[must_use = "returns the updated settings; the original is consumed"]
    pub fn with_operation_mode_sub_type(mut self, sub_type: impl Into<String>) -> Self {
        self.operation_mode_sub_type = Some(sub_type.into());
        self
    }

    /// Set the state of charge kept for backup, in percent.
    #[inline]
    #[must_use = "returns the updated settings; the original is consumed"]
    pub const fn with_reserved_soc(mut self, soc: f64) -> Self {
        self.reserved_soc = Some(soc);
        self
    }

    /// Set the state of charge deemed very low, in percent.
    #[inline]
    #[must_use = "returns the updated settings; the original is consumed"]
    pub const fn with_very_low_soc(mut self, soc: u8) -> Self {
        self.very_low_soc = Some(soc);
        self
    }

    /// Set whether the battery may charge from the grid.
    #[inline]
    #[must_use = "returns the updated settings; the original is consumed"]
    pub const fn with_charge_from_grid(mut self, allowed: bool) -> Self {
        self.charge_from_grid = Some(allowed);
        self
    }
}

/// Single-rate prices in a [`Tariff`], per kWh in its currency.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SingleRate {
    /// Import price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rate: Option<f64>,
    /// Export price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sell: Option<f64>,
    /// Fields this crate does not know.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl SingleRate {
    /// Import price per kWh.
    #[inline]
    #[must_use = "returns the import price without side effects"]
    pub const fn rate(&self) -> Option<f64> {
        self.rate
    }

    /// Export price per kWh.
    #[inline]
    #[must_use = "returns the export price without side effects"]
    pub const fn sell(&self) -> Option<f64> {
        self.sell
    }

    /// Set the import price per kWh.
    #[inline]
    #[must_use = "returns the updated rate; the original is consumed"]
    pub const fn with_rate(mut self, price: f64) -> Self {
        self.rate = Some(price);
        self
    }

    /// Set the export price per kWh.
    #[inline]
    #[must_use = "returns the updated rate; the original is consumed"]
    pub const fn with_sell(mut self, price: f64) -> Self {
        self.sell = Some(price);
        self
    }
}

// MARK: Wire

/// The `<envoy_info>` document.
#[derive(Deserialize)]
struct WireEnvoyInfo {
    /// The `<device>` element.
    #[serde(default)]
    device: WireDevice,
    /// The `<web-tokens>` element.
    #[serde(rename = "web-tokens")]
    web_tokens: Option<bool>,
    /// The `<package>` elements.
    #[serde(default)]
    package: Vec<WirePackage>,
}

/// The `<device>` element.
#[derive(Default, Deserialize)]
struct WireDevice {
    /// Serial number.
    sn: Option<String>,
    /// Part number.
    pn: Option<String>,
    /// Firmware version.
    software: Option<String>,
    /// API version.
    apiver: Option<u32>,
}

/// A `<package>` element.
#[derive(Deserialize)]
struct WirePackage {
    /// The `name` attribute.
    #[serde(rename = "@name")]
    name: Option<String>,
    /// Part number.
    pn: Option<String>,
    /// Version.
    version: Option<String>,
    /// Build.
    build: Option<String>,
}

/// The `{"reportsettings": …}` envelope.
#[derive(Deserialize)]
struct WireReportSettings {
    /// The settings proper.
    reportsettings: CloudReporting,
}

/// The `{"tariff": …}` envelope, read and written.
#[derive(Deserialize, Serialize)]
struct WireTariffEnvelope<T> {
    /// The tariff proper.
    tariff: T,
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use reqwest::StatusCode;
    use rstest::rstest;
    use serde_json::{Value, json};
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::auth::test_support::fixture;
    use crate::envoy::test_support::{fixture_response, mount_get, test_envoy};
    use crate::system::{InventoryDevice, InventoryQuery, System};

    /// Serve `fixture_name` at `GET path` and return a `System` accessor for it.
    async fn serve(server: &MockServer, path_str: &str, fixture_name: &str) -> System {
        mount_get(server, path_str, fixture_response("envoy", fixture_name)).await;
        test_envoy(server).system()
    }

    /// Snapshot what `$call` decodes from `$fixture` served at `$path`.
    macro_rules! snapshot_test {
        ($name:ident, $path:literal, $fixture:literal, $call:ident) => {
            #[tokio::test]
            async fn $name() {
                let server = MockServer::start().await;
                let system = serve(&server, $path, $fixture).await;
                let decoded = system.$call().await.expect("fixture decodes");
                insta::assert_debug_snapshot!(decoded);
            }
        };
    }

    snapshot_test!(info_decodes, "/info", "info", info);
    snapshot_test!(home_decodes, "/home.json", "home", home);
    #[tokio::test]
    async fn inventory_decodes() {
        let server = MockServer::start().await;
        let system = serve(&server, "/inventory.json", "inventory").await;
        let decoded = system
            .inventory(&InventoryQuery::default())
            .await
            .expect("fixture decodes");
        insta::assert_debug_snapshot!(decoded);
    }

    snapshot_test!(
        firmware_config_decodes,
        "/ivp/firmware_manager/config",
        "firmware-config",
        firmware_config
    );
    snapshot_test!(
        firmware_state_decodes,
        "/ivp/firmware_manager/state",
        "firmware-state",
        firmware_state
    );

    #[rstest]
    #[case::list(json!([{"auto_update_enable": "true", "auto_update_8_hrs_disable": "false"}]), Some((Some(true), Some(false))))]
    #[case::bare(json!({"auto_update_enable": "false"}), Some((Some(false), None)))]
    #[case::json_bools(json!({"auto_update_enable": true, "auto_update_8_hrs_disable": false}), Some((Some(true), Some(false))))]
    #[case::empty_list(json!([]), None)]
    #[case::bad_text(json!([{"auto_update_enable": "yes"}]), None)]
    #[tokio::test]
    async fn firmware_config_shapes(
        #[case] body: Value,
        #[case] expected: Option<(Option<bool>, Option<bool>)>,
    ) {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/firmware_manager/config",
            ResponseTemplate::new(200).set_body_json(body),
        )
        .await;

        let decoded = test_envoy(&server).system().firmware_config().await;

        let flags = decoded
            .ok()
            .map(|config| (config.auto_update_enable, config.auto_update_8_hrs_disable));
        assert_eq!(flags, expected);
    }

    #[rstest]
    #[case::default(InventoryQuery::default(), None)]
    #[case::deep(InventoryQuery::new().with_deep(true), Some("deep=1"))]
    #[case::deleted(InventoryQuery::new().with_deleted(true), Some("deleted=1"))]
    #[case::both(
        InventoryQuery::new().with_deep(true).with_deleted(true),
        Some("deep=1&deleted=1")
    )]
    #[tokio::test]
    async fn inventory_query(#[case] query: InventoryQuery, #[case] expected: Option<&str>) {
        let server = MockServer::start().await;
        let system = serve(&server, "/inventory.json", "inventory").await;

        system.inventory(&query).await.expect("inventory decodes");

        let requests = server.received_requests().await.expect("recording is on");
        let sent: Vec<_> = requests.iter().map(|request| request.url.query()).collect();
        assert_eq!(sent, [expected]);
    }

    #[rstest]
    #[case::present(&["envoy.global.ok", "envoy.cond_flags.pcu_ctrl.pwrgenoffbycmd"], true)]
    #[case::absent(&["envoy.global.ok"], false)]
    #[case::empty(&[], false)]
    fn is_forced_off(#[case] status: &[&str], #[case] expected: bool) {
        let device = InventoryDevice {
            device_status: status.iter().map(|&flag| flag.to_owned()).collect(),
            ..InventoryDevice::default()
        };
        assert_eq!(device.is_forced_off(), expected);
    }

    snapshot_test!(
        events_decode,
        "/datatab/event_dt.rb",
        "datatab-events",
        events
    );
    snapshot_test!(
        inventory_table_decodes,
        "/datatab/inventory_dt",
        "datatab-inventory",
        inventory_table
    );
    snapshot_test!(
        dcc_table_decodes,
        "/datatab/admin_dcc_display_dt",
        "datatab-dcc",
        dcc_table
    );
    snapshot_test!(
        cloud_reporting_decodes,
        "/ivp/peb/reportsettings",
        "peb-reportsettings",
        cloud_reporting
    );
    snapshot_test!(tariff_decodes, "/admin/lib/tariff.json", "tariff", tariff);

    #[tokio::test]
    async fn set_tariff_keeps_unknown_fields() {
        let server = MockServer::start().await;
        let (_status, body) = fixture("envoy", "tariff");
        let mut tariff = serde_json::from_str::<Value>(&body)
            .expect("fixture is JSON")
            .get("tariff")
            .cloned()
            .expect("fixture has a tariff");
        for pointer in ["", "/currency", "/storage_settings", "/single_rate"] {
            tariff
                .pointer_mut(pointer)
                .and_then(Value::as_object_mut)
                .expect("fixture has the object")
                .insert("future_setting".to_owned(), json!(7_u8));
        }
        let envelope = json!({ "tariff": tariff });
        mount_get(
            &server,
            "/admin/lib/tariff.json",
            ResponseTemplate::new(200).set_body_json(&envelope),
        )
        .await;
        Mock::given(method("PUT"))
            .and(path("/admin/lib/tariff.json"))
            .and(body_json(envelope))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let system = test_envoy(&server).system();

        let current = system.tariff().await.expect("tariff decodes");
        system
            .set_tariff(&current)
            .await
            .expect("tariff is accepted");
    }

    #[rstest]
    #[case::unauthorized(StatusCode::UNAUTHORIZED)]
    #[case::forbidden(StatusCode::FORBIDDEN)]
    #[tokio::test]
    async fn installer_read_maps_auth_errors(#[case] status: StatusCode) {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/datatab/event_dt.rb",
            ResponseTemplate::new(status),
        )
        .await;

        let error = test_envoy(&server)
            .system()
            .events()
            .await
            .expect_err("gateway refuses the request");

        assert_eq!((error.status(), error.is_auth()), (Some(status), true));
    }
}
