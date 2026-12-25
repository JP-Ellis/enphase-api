//! Production and energy totals.

use alloc::collections::BTreeMap;

use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::envoy::{Envoy, PathSpec, RequestSpec};
use crate::error::{Error, Result};
use crate::types::MeasurementType;

/// Path of the per-device readings.
const DEVICE_DATA_PATH: &str = "/ivp/pdm/device_data";

// MARK: Accessor

/// Production and energy endpoints, created by [`Envoy::telemetry`].
#[derive(Clone, Debug)]
#[must_use = "dropping `Telemetry` sends nothing; call an endpoint method on it"]
pub struct Telemetry {
    /// Gateway the requests go to.
    envoy: Envoy,
}

impl Telemetry {
    /// Create an accessor that sends its requests through `envoy`.
    pub(crate) const fn new(envoy: Envoy) -> Self {
        Self { envoy }
    }

    /// Fetch `path` with a `GET` and decode the JSON response.
    async fn get<T>(&self, path: &str) -> Result<T>
    where
        T: DeserializeOwned,
    {
        self.envoy
            .execute_json(RequestSpec::new(Method::GET, PathSpec::Raw(path)))
            .await
    }

    /// Read production, consumption and storage totals
    /// (`GET /production.json?details=1`).
    ///
    /// # Returns
    ///
    /// One [`Source`] per inverter group, integrated meter (EIM) or battery,
    /// with per-phase lines where the gateway has them.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`](crate::Error::Status) for a non-success
    /// status, [`Error::Decode`](crate::Error::Decode) if the body is not a
    /// production report, and a transport or authentication error if the
    /// request cannot be made.
    #[inline]
    pub async fn production(&self) -> Result<Production> {
        let spec = RequestSpec {
            query: &[("details", "1")],
            ..RequestSpec::new(Method::GET, PathSpec::Raw("/production.json"))
        };
        self.envoy.execute_json(spec).await
    }

    /// Read solar production energy (`GET /api/v1/production`).
    ///
    /// # Returns
    ///
    /// Energy today, over seven days and over the system's lifetime, and the
    /// present power.
    ///
    /// # Errors
    ///
    /// As [`Telemetry::production`].
    #[inline]
    pub async fn production_v1(&self) -> Result<ProductionV1> {
        self.get("/api/v1/production").await
    }

    /// Read each microinverter's last report (`GET /api/v1/production/inverters`).
    ///
    /// # Returns
    ///
    /// One [`InverterOutput`] per microinverter. The gateway updates these
    /// about every five minutes.
    ///
    /// # Errors
    ///
    /// As [`Telemetry::production`].
    #[inline]
    pub async fn inverter_output(&self) -> Result<Vec<InverterOutput>> {
        self.get("/api/v1/production/inverters").await
    }

    /// Read energy by source (`GET /ivp/pdm/energy`, the PDM energy report).
    ///
    /// Works without a production meter, unlike [`Telemetry::production_v1`].
    ///
    /// # Returns
    ///
    /// Energy and power from microinverters, revenue-grade meters and the
    /// integrated meters.
    ///
    /// # Errors
    ///
    /// As [`Telemetry::production`].
    #[inline]
    pub async fn energy(&self) -> Result<Energy> {
        self.get("/ivp/pdm/energy").await
    }

    /// Read per-device readings (`GET /ivp/pdm/device_data`, PDM device data).
    ///
    /// # Returns
    ///
    /// Readings keyed by the device's id as the gateway reports it. The
    /// response's top-level counters are left out.
    ///
    /// # Errors
    ///
    /// As [`Telemetry::production`].
    #[inline]
    pub async fn device_data(&self) -> Result<BTreeMap<String, DeviceData>> {
        let entries: BTreeMap<String, Value> = self.get(DEVICE_DATA_PATH).await?;
        entries
            .into_iter()
            .filter(|(_key, value)| value.is_object())
            .map(|(key, value)| {
                serde_json::from_value(value)
                    .map(|device| (key, device))
                    .map_err(|source| Error::Decode {
                        path: DEVICE_DATA_PATH.to_owned(),
                        source: Box::new(source),
                    })
            })
            .collect()
    }
}

// MARK: Production

/// Totals from [`Telemetry::production`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Production {
    /// Production sources.
    #[serde(default)]
    pub production: Vec<Source>,
    /// Consumption meters.
    #[serde(default)]
    pub consumption: Vec<Source>,
    /// Storage.
    #[serde(default)]
    pub storage: Vec<Source>,
}

crate::open_enum::open_enum! {
    /// What a [`Source`] reports on.
    pub enum SourceType {
        /// Microinverters.
        Inverters = "inverters",
        /// The gateway's integrated meter (EIM).
        Eim = "eim",
        /// AC batteries (ACB).
        Acb = "acb",
        /// Revenue-grade meters (RGM).
        Rgms = "rgms",
        /// Power meter units (PMU).
        Pmus = "pmus",
    }
}

crate::open_enum::open_enum! {
    /// State of an AC battery [`Source`].
    pub enum BatteryState {
        /// Charging.
        Charging = "charging",
        /// Supplying power.
        Discharging = "discharging",
        /// Full.
        Full = "full",
        /// Neither charging nor discharging.
        Idle = "idle",
    }
}

/// One entry in a [`Production`] report.
///
/// Meter fields are present only for integrated-meter (`eim`) entries.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Source {
    /// What this entry reports on.
    #[serde(rename = "type")]
    pub kind: Option<SourceType>,
    /// Devices of this kind that are active.
    #[serde(rename = "activeCount")]
    pub active_count: Option<u32>,
    /// When the reading was taken, in seconds since the epoch.
    #[serde(rename = "readingTime")]
    pub reading_time: Option<u64>,
    /// What an integrated meter measures.
    #[serde(rename = "measurementType")]
    pub measurement_type: Option<MeasurementType>,
    /// Battery state (AC batteries only).
    pub state: Option<BatteryState>,
    /// Undocumented energy figure on AC batteries.
    #[serde(rename = "whNow")]
    pub wh_now: Option<f64>,
    /// Measurements across all phases.
    #[serde(flatten)]
    pub totals: Measurements,
    /// Per-phase measurements.
    #[serde(default)]
    pub lines: Vec<Measurements>,
}

/// Power and energy measurements, for a [`Source`] or one of its phases.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Measurements {
    /// Present active power in W.
    #[serde(rename = "wNow")]
    pub w_now: Option<f64>,
    /// Lifetime energy in Wh.
    #[serde(rename = "whLifetime")]
    pub wh_lifetime: Option<f64>,
    /// Lifetime leading reactive energy in varh.
    #[serde(rename = "varhLeadLifetime")]
    pub varh_lead_lifetime: Option<f64>,
    /// Lifetime lagging reactive energy in varh.
    #[serde(rename = "varhLagLifetime")]
    pub varh_lag_lifetime: Option<f64>,
    /// Lifetime apparent energy in volt-ampere hours.
    #[serde(rename = "vahLifetime")]
    pub vah_lifetime: Option<f64>,
    /// RMS current in A.
    #[serde(rename = "rmsCurrent")]
    pub rms_current: Option<f64>,
    /// RMS voltage in V.
    #[serde(rename = "rmsVoltage")]
    pub rms_voltage: Option<f64>,
    /// Reactive power in var.
    #[serde(rename = "reactPwr")]
    pub react_pwr: Option<f64>,
    /// Apparent power in VA.
    #[serde(rename = "apprntPwr")]
    pub apprnt_pwr: Option<f64>,
    /// Power factor.
    #[serde(rename = "pwrFactor")]
    pub pwr_factor: Option<f64>,
    /// Energy today in Wh.
    #[serde(rename = "whToday")]
    pub wh_today: Option<f64>,
    /// Energy over the last seven days in Wh.
    #[serde(rename = "whLastSevenDays")]
    pub wh_last_seven_days: Option<f64>,
    /// Apparent energy today in volt-ampere hours.
    #[serde(rename = "vahToday")]
    pub vah_today: Option<f64>,
    /// Leading reactive energy today in varh.
    #[serde(rename = "varhLeadToday")]
    pub varh_lead_today: Option<f64>,
    /// Lagging reactive energy today in varh.
    #[serde(rename = "varhLagToday")]
    pub varh_lag_today: Option<f64>,
}

// MARK: Energy

/// Energy and power over three windows, as in [`ProductionV1`] and [`Energy`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EnergyTotals {
    /// Energy today in Wh.
    #[serde(rename = "wattHoursToday")]
    pub watt_hours_today: Option<u64>,
    /// Energy over the last seven days in Wh.
    #[serde(rename = "wattHoursSevenDays")]
    pub watt_hours_seven_days: Option<u64>,
    /// Lifetime energy in Wh.
    #[serde(rename = "wattHoursLifetime")]
    pub watt_hours_lifetime: Option<u64>,
    /// Present active power in W.
    #[serde(rename = "wattsNow")]
    pub watts_now: Option<i64>,
}

/// Solar production, from [`Telemetry::production_v1`].
pub type ProductionV1 = EnergyTotals;

/// Energy by source, from [`Telemetry::energy`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Energy {
    /// Production by source.
    pub production: Option<EnergyProduction>,
    /// Consumption by source.
    pub consumption: Option<EnergyConsumption>,
}

/// Production sources in an [`Energy`] report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EnergyProduction {
    /// Microinverters (PCU).
    pub pcu: Option<EnergyTotals>,
    /// Revenue-grade meter (RGM).
    pub rgm: Option<EnergyTotals>,
    /// Integrated production meter (EIM).
    pub eim: Option<EnergyTotals>,
}

/// Consumption sources in an [`Energy`] report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EnergyConsumption {
    /// Integrated consumption meter (EIM).
    pub eim: Option<EnergyTotals>,
}

// MARK: Inverters

/// A microinverter's last report, from [`Telemetry::inverter_output`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InverterOutput {
    /// Serial number.
    #[serde(rename = "serialNumber")]
    pub serial_number: Option<String>,
    /// When the inverter last reported, in seconds since the epoch.
    #[serde(rename = "lastReportDate")]
    pub last_report_date: Option<u64>,
    /// Numeric device type.
    #[serde(rename = "devType")]
    pub dev_type: Option<u32>,
    /// Power at the last report in W.
    #[serde(rename = "lastReportWatts")]
    pub last_report_watts: Option<i64>,
    /// Highest power ever reported in W.
    #[serde(rename = "maxReportWatts")]
    pub max_report_watts: Option<i64>,
}

// MARK: Device data

/// A device's readings, from [`Telemetry::device_data`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DeviceData {
    /// Device kind, such as `pcu` for a microinverter or `eim` for a meter.
    #[serde(rename = "devName")]
    pub dev_name: Option<String>,
    /// Serial number.
    pub sn: Option<String>,
    /// Whether the device is active.
    pub active: Option<bool>,
    /// Whether the device has stopped reporting.
    #[serde(rename = "modGone")]
    pub mod_gone: Option<bool>,
    /// Readings per channel.
    #[serde(default)]
    pub channels: Vec<Channel>,
}

/// One channel of a [`DeviceData`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Channel {
    /// Channel id.
    #[serde(rename = "chanEid")]
    pub chan_eid: Option<u64>,
    /// When the channel was created, in seconds since the epoch.
    pub created: Option<u64>,
    /// Energy over recent days.
    #[serde(rename = "wattHours")]
    pub watt_hours: Option<WattHours>,
    /// Power now and at peak.
    pub watts: Option<Watts>,
    /// The most recent reading. Microinverter keys only; meters report
    /// other keys, which are left out.
    #[serde(rename = "lastReading")]
    pub last_reading: Option<LastReading>,
    /// Lifetime totals.
    pub lifetime: Option<Lifetime>,
}

/// Energy over recent days in a [`Channel`], in Wh.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WattHours {
    /// Today.
    pub today: Option<i64>,
    /// Yesterday.
    pub yesterday: Option<i64>,
    /// Over the last week.
    pub week: Option<i64>,
}

/// Power in a [`Channel`], in W.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Watts {
    /// Present output.
    pub now: Option<i64>,
    /// Present draw.
    #[serde(rename = "nowUsed")]
    pub now_used: Option<i64>,
    /// Highest output seen.
    pub max: Option<i64>,
}

/// A microinverter's most recent reading in a [`Channel`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LastReading {
    /// Id of the reporting channel.
    pub eid: Option<u64>,
    /// End of the reading interval, in seconds since the epoch.
    #[serde(rename = "endDate")]
    pub end_date: Option<u64>,
    /// Length of the reading interval in seconds.
    pub duration: Option<u64>,
    /// Energy produced over the interval in J.
    #[serde(rename = "joulesProduced")]
    pub joules_produced: Option<i64>,
    /// Energy used over the interval in J.
    #[serde(rename = "joulesUsed")]
    pub joules_used: Option<i64>,
    /// AC voltage in mV.
    #[serde(rename = "acVoltageINmV")]
    pub ac_voltage_mv: Option<i64>,
    /// AC current in mA.
    #[serde(rename = "acCurrentInmA")]
    pub ac_current_ma: Option<i64>,
    /// AC frequency in mHz.
    #[serde(rename = "acFrequencyINmHz")]
    pub ac_frequency_mhz: Option<i64>,
    /// DC voltage in mV.
    #[serde(rename = "dcVoltageINmV")]
    pub dc_voltage_mv: Option<i64>,
    /// DC current in mA.
    #[serde(rename = "dcCurrentINmA")]
    pub dc_current_ma: Option<i64>,
    /// Channel temperature in °C.
    #[serde(rename = "channelTemp")]
    pub channel_temp: Option<i64>,
    /// Seconds with power-conversion errors.
    #[serde(rename = "pwrConvErrSecs")]
    pub pwr_conv_err_secs: Option<i64>,
    /// Most cycles in a power-conversion error.
    #[serde(rename = "pwrConvMaxErrCycles")]
    pub pwr_conv_max_err_cycles: Option<i64>,
    /// Received signal strength.
    pub rssi: Option<i64>,
    /// Inverter-side signal strength.
    pub issi: Option<i64>,
}

/// Lifetime totals in a [`Channel`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Lifetime {
    /// When counting started, in seconds since the epoch.
    #[serde(rename = "createdTime")]
    pub created_time: Option<u64>,
    /// Seconds counted.
    pub duration: Option<u64>,
    /// Energy produced in J.
    #[serde(rename = "joulesProduced")]
    pub joules_produced: Option<i64>,
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer};

    use crate::envoy::test_support::{fixture_response, mount_get, test_envoy};

    /// Snapshot what `$call` decodes from `$fixture` served at `$path`.
    macro_rules! snapshot_test {
        ($name:ident, $path:literal, $fixture:literal, $call:ident) => {
            #[tokio::test]
            async fn $name() {
                let server = MockServer::start().await;
                mount_get(&server, $path, fixture_response("envoy", $fixture)).await;
                let decoded = test_envoy(&server)
                    .telemetry()
                    .$call()
                    .await
                    .expect("fixture decodes");
                insta::assert_debug_snapshot!(decoded);
            }
        };
    }

    snapshot_test!(
        production_decodes,
        "/production.json",
        "production-json",
        production
    );
    snapshot_test!(
        production_v1_decodes,
        "/api/v1/production",
        "v1-production",
        production_v1
    );
    snapshot_test!(
        inverter_output_decodes,
        "/api/v1/production/inverters",
        "v1-production-inverters",
        inverter_output
    );
    snapshot_test!(energy_decodes, "/ivp/pdm/energy", "pdm-energy", energy);
    snapshot_test!(
        device_data_decodes,
        "/ivp/pdm/device_data",
        "pdm-device-data",
        device_data
    );

    #[tokio::test]
    async fn production_sends_details_query() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/production.json"))
            .and(query_param("details", "1"))
            .respond_with(fixture_response("envoy", "production-json"))
            .expect(1)
            .mount(&server)
            .await;

        test_envoy(&server)
            .telemetry()
            .production()
            .await
            .expect("request carries details=1");
    }
}
