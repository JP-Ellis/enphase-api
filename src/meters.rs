//! Meters, current transformers (CTs), meter reports and live data.

use alloc::collections::BTreeMap;

use futures_util::stream::{self, BoxStream, Stream, StreamExt as _};
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::envoy::{Body, Envoy, PathSpec, RequestSpec};
use crate::error::{Error, Result};
use crate::types::{MeasurementType, MeterEid};

/// Path of the server-sent meter stream.
const STREAM_PATH: &str = "/stream/meter";
/// Path of the live-data stream switch.
const LIVE_STREAM_PATH: &str = "/ivp/livedata/stream";

// MARK: Accessor

/// Meter endpoints, created by [`Envoy::meters`].
#[derive(Clone, Debug)]
#[must_use = "dropping `Meters` sends nothing; call an endpoint method on it"]
pub struct Meters {
    /// Gateway the requests go to.
    envoy: Envoy,
}

impl Meters {
    /// Create an accessor that sends its requests through `envoy`.
    pub(crate) const fn new(envoy: Envoy) -> Self {
        Self { envoy }
    }

    /// Fetch `path` with a `GET` and decode the JSON response.
    async fn get_raw<T>(&self, path: &str) -> Result<T>
    where
        T: DeserializeOwned,
    {
        self.envoy
            .execute_json(RequestSpec::new(Method::GET, PathSpec::Raw(path)))
            .await
    }

    /// Fetch `prefix/{eid}` with a `GET` and decode the JSON response.
    async fn get_eid<T>(&self, prefix: &'static str, eid: MeterEid) -> Result<T>
    where
        T: DeserializeOwned,
    {
        let segment = eid.to_string();
        let segments = [segment.as_str()];
        self.envoy
            .execute_json(RequestSpec::new(
                Method::GET,
                PathSpec::Segments(prefix, &segments),
            ))
            .await
    }

    /// List the meters (`GET /ivp/meters`).
    ///
    /// # Returns
    ///
    /// Each meter's configuration and metering status.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`](crate::Error::Status) for a non-success
    /// status, [`Error::Decode`](crate::Error::Decode) if the body is not the
    /// expected shape, and a transport or authentication error if the
    /// request cannot be made.
    #[inline]
    pub async fn list(&self) -> Result<Vec<Meter>> {
        self.get_raw("/ivp/meters").await
    }

    /// Read one meter's configuration (`GET /ivp/meters/{eid}`).
    ///
    /// # Arguments
    ///
    /// * `eid` - The meter, as listed by [`Meters::list`].
    ///
    /// # Returns
    ///
    /// The meter's configuration and metering status.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn get(&self, eid: MeterEid) -> Result<Meter> {
        self.get_eid("/ivp/meters", eid).await
    }

    /// Read every meter's present values (`GET /ivp/meters/readings`).
    ///
    /// # Returns
    ///
    /// One [`Reading`] per meter, with one channel per phase.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn readings(&self) -> Result<Vec<Reading>> {
        self.get_raw("/ivp/meters/readings").await
    }

    /// Read one meter's present values (`GET /ivp/meters/readings/{eid}`).
    ///
    /// # Arguments
    ///
    /// * `eid` - The meter, as listed by [`Meters::list`].
    ///
    /// # Returns
    ///
    /// The meter's [`Reading`], with one channel per phase. Firmware D8
    /// sends it as a list of one; earlier firmware sends it bare.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`], and [`Error::Decode`] for an empty list.
    #[inline]
    pub async fn reading(&self, eid: MeterEid) -> Result<Reading> {
        match self.get_eid("/ivp/meters/readings", eid).await? {
            WireReading::One(reading) => Ok(*reading),
            WireReading::Many(readings) => {
                readings.into_iter().next().ok_or_else(|| Error::Decode {
                    path: format!("/ivp/meters/readings/{eid}"),
                    source: "the gateway sent no reading".into(),
                })
            }
        }
    }

    /// Read every meter's current transformer (CT) settings
    /// (`GET /ivp/meters/cts`).
    ///
    /// # Returns
    ///
    /// One [`Ct`] per meter, in meter id order.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn cts(&self) -> Result<Vec<Ct>> {
        let by_eid: BTreeMap<MeterEid, Ct> = self.get_raw("/ivp/meters/cts").await?;
        Ok(by_eid
            .into_iter()
            .map(|(eid, ct)| Ct {
                eid: Some(eid),
                ..ct
            })
            .collect())
    }

    /// Read one meter's current transformer (CT) settings
    /// (`GET /ivp/meters/cts/{eid}`).
    ///
    /// # Arguments
    ///
    /// * `eid` - The meter, as listed by [`Meters::list`].
    ///
    /// # Returns
    ///
    /// The meter's [`Ct`], with `eid` set to `eid`.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn ct(&self, eid: MeterEid) -> Result<Ct> {
        let ct: Ct = self.get_eid("/ivp/meters/cts", eid).await?;
        Ok(Ct {
            eid: Some(eid),
            ..ct
        })
    }

    /// Read whether a meter's current transformer (CT) is reversed
    /// (`GET /ivp/meters/ctreversal/{eid}`).
    ///
    /// Firmware D8.3.5528 answers 404.
    ///
    /// # Arguments
    ///
    /// * `eid` - The meter, as listed by [`Meters::list`].
    ///
    /// # Returns
    ///
    /// The body as received; its fields are undocumented.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn ct_reversal(&self, eid: MeterEid) -> Result<CtReversal> {
        self.get_eid("/ivp/meters/ctreversal", eid).await
    }

    /// Read the storage current transformer (CT) settings
    /// (`GET /ivp/meters/storage_setting`).
    ///
    /// # Returns
    ///
    /// The settings, or an `err` message on a gateway without a storage CT.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn storage_ct(&self) -> Result<StorageCt> {
        self.get_raw("/ivp/meters/storage_setting").await
    }

    /// Read every meter report (`GET /ivp/meters/reports/`).
    ///
    /// # Returns
    ///
    /// One [`Report`] per measurement type.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn reports(&self) -> Result<Vec<Report>> {
        self.get_raw("/ivp/meters/reports/").await
    }

    /// Read the consumption meter reports (`GET /ivp/meters/reports/consumption`).
    ///
    /// # Returns
    ///
    /// The total- and net-consumption [`Report`]s.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn consumption_report(&self) -> Result<Vec<Report>> {
        self.get_raw("/ivp/meters/reports/consumption").await
    }

    /// Read the production meter report (`GET /ivp/meters/reports/production`).
    ///
    /// # Returns
    ///
    /// The production [`Report`].
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn production_report(&self) -> Result<Report> {
        self.get_raw("/ivp/meters/reports/production").await
    }

    /// Read the grid connection point (`GET /ivp/meters/gridReading`).
    ///
    /// # Returns
    ///
    /// Per-phase voltage, current, frequency and power. Negative power is
    /// export.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn grid_reading(&self) -> Result<Vec<GridReading>> {
        self.get_raw("/ivp/meters/gridReading").await
    }

    /// Read the live-data service status (`GET /ivp/livedata/status`).
    ///
    /// # Returns
    ///
    /// Connection state, aggregate meter power and diagnostic counters.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn live_status(&self) -> Result<LiveStatus> {
        self.get_raw("/ivp/livedata/status").await
    }

    /// Read whether live data is being streamed (`GET /ivp/livedata/stream`).
    ///
    /// Firmware D8.3.5528 answers 405; read [`Meters::live_status`] there.
    ///
    /// # Returns
    ///
    /// The stream state.
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn live_stream(&self) -> Result<LiveStream> {
        self.get_raw(LIVE_STREAM_PATH).await
    }

    /// Start streaming live data (`POST /ivp/livedata/stream`).
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn enable_live_stream(&self) -> Result<()> {
        self.set_live_stream(1).await
    }

    /// Stop streaming live data (`POST /ivp/livedata/stream`).
    ///
    /// # Errors
    ///
    /// As [`Meters::list`].
    #[inline]
    pub async fn disable_live_stream(&self) -> Result<()> {
        self.set_live_stream(0).await
    }

    /// Stream live meter values (`GET /stream/meter`, server-sent events).
    ///
    /// The gateway sends a frame about once a second while the connection
    /// stays open. The endpoint needs the `prov` role or higher.
    ///
    /// # Returns
    ///
    /// A stream of [`StreamFrame`]s. A frame that does not decode yields one
    /// [`Error::Decode`] and the stream continues. A transport failure, a
    /// close part-way through an event, or an event over 1 MiB yields one
    /// error and ends the stream. A clean close ends it with no error.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status (401 or 403 when
    /// the token's role is too low), [`Error::Decode`] when the response is
    /// `text/html`, such as a login or error page, and a transport or
    /// authentication error if the request cannot be made. Any other content
    /// type, or none, is read as an event stream.
    #[inline]
    pub async fn stream(&self) -> Result<impl Stream<Item = Result<StreamFrame>> + Send + 'static> {
        let response = self
            .envoy
            .execute_response(RequestSpec::new(Method::GET, PathSpec::Raw(STREAM_PATH)))
            .await?;
        if let Some(kind) = response.headers().get(reqwest::header::CONTENT_TYPE) {
            let essence = kind
                .to_str()
                .unwrap_or_default()
                .split(';')
                .next()
                .unwrap_or_default()
                .trim();
            if essence.eq_ignore_ascii_case("text/html") {
                return Err(stream_error(
                    "expected an event stream, got an HTML page".to_owned(),
                ));
            }
        }
        let state = FrameReader {
            bytes: response
                .bytes_stream()
                .map(|chunk| chunk.map(|bytes| bytes.to_vec()))
                .boxed(),
            buffer: Vec::new(),
            scanned: 0,
            after_cr: false,
            done: false,
        };
        Ok(stream::unfold(state, FrameReader::next_frame))
    }

    /// Send `{"enable": enable}` to the live-data stream switch.
    async fn set_live_stream(&self, enable: u8) -> Result<()> {
        let spec = RequestSpec {
            body: Body::json(&serde_json::json!({ "enable": enable }))?,
            ..RequestSpec::new(Method::POST, PathSpec::Raw(LIVE_STREAM_PATH))
        };
        self.envoy.execute(spec).await.map(drop)
    }
}

// MARK: Meters

crate::open_enum::open_enum! {
    /// Whether a [`Meter`] is in use.
    pub enum MeterState {
        /// Not in use.
        Disabled = "disabled",
        /// In use.
        Enabled = "enabled",
    }
}

crate::open_enum::open_enum! {
    /// How many lines a [`Meter`] can monitor.
    pub enum PhaseMode {
        /// One line.
        Single = "single",
        /// Two (split-phase) lines.
        Split = "split",
        /// Three lines.
        Three = "three",
    }
}

crate::open_enum::open_enum! {
    /// Whether a [`Meter`] is metering correctly.
    pub enum MeteringStatus {
        /// Metering normally.
        Normal = "normal",
        /// Not metering.
        NotMetering = "not-metering",
        /// Spurious readings; see the meter's status flags.
        CheckWiring = "check-wiring",
    }
}

crate::open_enum::open_enum! {
    /// Why a [`Meter`] reports `check-wiring`.
    pub enum StatusFlag {
        /// Production is unbalanced across phases.
        ProductionImbalance = "production-imbalance",
        /// Production is going backwards.
        NegativeProduction = "negative-production",
        /// Power is present on a phase configured as unused.
        PowerOnUnusedPhase = "power-on-unused-phase",
        /// Total consumption is negative.
        NegativeTotalConsumption = "negative-total-consumption",
    }
}

/// A meter's configuration, from [`Meters::list`] or [`Meters::get`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Meter {
    /// Meter id.
    pub eid: Option<MeterEid>,
    /// Whether the meter is in use.
    pub state: Option<MeterState>,
    /// What the meter measures.
    #[serde(rename = "measurementType")]
    pub measurement_type: Option<MeasurementType>,
    /// How many lines the hardware can monitor.
    #[serde(rename = "phaseMode")]
    pub phase_mode: Option<PhaseMode>,
    /// How many lines it is monitoring.
    #[serde(rename = "phaseCount")]
    pub phase_count: Option<u8>,
    /// Whether it is metering correctly.
    #[serde(rename = "meteringStatus")]
    pub metering_status: Option<MeteringStatus>,
    /// Reasons for a `check-wiring` status.
    #[serde(rename = "statusFlags", default)]
    pub status_flags: Vec<StatusFlag>,
}

// MARK: Readings

/// A meter's present values, from [`Meters::readings`] or [`Meters::reading`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Reading {
    /// Meter id.
    pub eid: Option<MeterEid>,
    /// When the reading was taken, in seconds since the epoch.
    pub timestamp: Option<u64>,
    /// Values across all channels.
    #[serde(flatten)]
    pub values: ReadingValues,
    /// One channel per phase.
    #[serde(default)]
    pub channels: Vec<ReadingChannel>,
}

/// A single meter's reading as sent: bare, or as a list of one.
#[derive(Deserialize)]
#[serde(untagged)]
enum WireReading {
    /// A list, as firmware D8 sends.
    Many(Vec<Reading>),
    /// A bare reading.
    One(Box<Reading>),
}

/// One channel (phase) of a [`Reading`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReadingChannel {
    /// Channel id.
    pub eid: Option<u64>,
    /// When the channel was read, in seconds since the epoch; firmware D8
    /// sends a float.
    pub timestamp: Option<f64>,
    /// Values on this channel.
    #[serde(flatten)]
    pub values: ReadingValues,
}

/// Values in a [`Reading`] or [`ReadingChannel`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReadingValues {
    /// Active energy delivered in Wh.
    #[serde(rename = "actEnergyDlvd")]
    pub act_energy_dlvd: Option<f64>,
    /// Active energy received in Wh.
    #[serde(rename = "actEnergyRcvd")]
    pub act_energy_rcvd: Option<f64>,
    /// Apparent energy in volt-ampere hours.
    #[serde(rename = "apparentEnergy")]
    pub apparent_energy: Option<f64>,
    /// Lagging reactive energy in varh.
    #[serde(rename = "reactEnergyLagg")]
    pub react_energy_lagg: Option<f64>,
    /// Leading reactive energy in varh.
    #[serde(rename = "reactEnergyLead")]
    pub react_energy_lead: Option<f64>,
    /// Instantaneous demand in W.
    #[serde(rename = "instantaneousDemand")]
    pub instantaneous_demand: Option<f64>,
    /// Active power in W.
    #[serde(rename = "activePower")]
    pub active_power: Option<f64>,
    /// Apparent power in VA.
    #[serde(rename = "apparentPower")]
    pub apparent_power: Option<f64>,
    /// Reactive power in var.
    #[serde(rename = "reactivePower")]
    pub reactive_power: Option<f64>,
    /// Power factor.
    #[serde(rename = "pwrFactor")]
    pub pwr_factor: Option<f64>,
    /// Voltage in V.
    pub voltage: Option<f64>,
    /// Current in A.
    pub current: Option<f64>,
    /// Frequency in Hz.
    pub freq: Option<f64>,
}

// MARK: CTs

/// A meter's current transformer (CT) settings, from [`Meters::cts`] or
/// [`Meters::ct`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Ct {
    /// Meter the CT belongs to. Taken from the request or the response's
    /// key, never from the body.
    #[serde(skip_deserializing)]
    pub eid: Option<MeterEid>,
    /// How the CT is attached.
    #[serde(rename = "attachType")]
    pub attach_type: Option<String>,
    /// Primary current in A.
    #[serde(rename = "primaryAmps")]
    pub primary_amps: Option<f64>,
    /// Secondary current in A.
    #[serde(rename = "secondaryAmps")]
    pub secondary_amps: Option<f64>,
    /// Burden resistor in ohms.
    #[serde(rename = "resistorOhms")]
    pub resistor_ohms: Option<f64>,
    /// Turns ratio.
    pub turns: Option<u32>,
}

/// A meter's CT reversal state, from [`Meters::ct_reversal`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CtReversal {
    /// The body as received; its fields are undocumented.
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

/// Storage CT settings, from [`Meters::storage_ct`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StorageCt {
    /// Error message, such as `404 - Not Found` without a storage CT.
    pub err: Option<String>,
    /// Other fields as received; they are undocumented.
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

// MARK: Reports

/// A meter report, from [`Meters::reports`] and related methods.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Report {
    /// When the report was generated, in seconds since the epoch.
    #[serde(rename = "createdAt")]
    pub created_at: Option<u64>,
    /// What the report measures.
    #[serde(rename = "reportType")]
    pub report_type: Option<MeasurementType>,
    /// Values across all phases.
    pub cumulative: Option<ReportValues>,
    /// Values per phase.
    #[serde(default)]
    pub lines: Vec<ReportValues>,
}

/// Values in a [`Report`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReportValues {
    /// Present power in W.
    #[serde(rename = "currW")]
    pub curr_w: Option<f64>,
    /// Active power in W.
    #[serde(rename = "actPower")]
    pub act_power: Option<f64>,
    /// Apparent power in VA.
    #[serde(rename = "apprntPwr")]
    pub apprnt_pwr: Option<f64>,
    /// Reactive power in var.
    #[serde(rename = "reactPwr")]
    pub react_pwr: Option<f64>,
    /// Cumulative energy delivered in Wh.
    #[serde(rename = "whDlvdCum")]
    pub wh_dlvd_cum: Option<f64>,
    /// Cumulative energy received in Wh.
    #[serde(rename = "whRcvdCum")]
    pub wh_rcvd_cum: Option<f64>,
    /// Cumulative lagging reactive energy in varh.
    #[serde(rename = "varhLagCum")]
    pub varh_lag_cum: Option<f64>,
    /// Cumulative leading reactive energy in varh.
    #[serde(rename = "varhLeadCum")]
    pub varh_lead_cum: Option<f64>,
    /// Cumulative apparent energy in volt-ampere hours.
    #[serde(rename = "vahCum")]
    pub vah_cum: Option<f64>,
    /// RMS voltage in V.
    #[serde(rename = "rmsVoltage")]
    pub rms_voltage: Option<f64>,
    /// RMS current in A.
    #[serde(rename = "rmsCurrent")]
    pub rms_current: Option<f64>,
    /// Power factor.
    #[serde(rename = "pwrFactor")]
    pub pwr_factor: Option<f64>,
    /// Frequency in Hz.
    #[serde(rename = "freqHz")]
    pub freq_hz: Option<f64>,
}

// MARK: Grid

/// Readings at the grid connection point, from [`Meters::grid_reading`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct GridReading {
    /// One channel per phase.
    #[serde(default)]
    pub channels: Vec<GridChannel>,
}

/// One phase of a [`GridReading`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct GridChannel {
    /// Phase name, such as `L1`.
    pub phase: Option<String>,
    /// Active power in W; negative is export.
    #[serde(rename = "activePower")]
    pub active_power: Option<f64>,
    /// Reactive power in var.
    #[serde(rename = "reactivePower")]
    pub reactive_power: Option<f64>,
    /// Voltage in V.
    pub voltage: Option<f64>,
    /// Current in A.
    pub current: Option<f64>,
    /// Frequency in Hz.
    pub freq: Option<f64>,
}

// MARK: Live data

/// Live-data service status, from [`Meters::live_status`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LiveStatus {
    /// Connection to the cloud broker.
    pub connection: Option<LiveConnection>,
    /// Aggregate meter values.
    pub meters: Option<LiveValues>,
    /// Last task processed.
    pub tasks: Option<LiveTasks>,
    /// Diagnostic counters, by name.
    #[serde(default)]
    pub counters: BTreeMap<String, u64>,
}

/// Broker connection state in a [`LiveStatus`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LiveConnection {
    /// MQTT broker state, such as `connected`.
    pub mqtt_state: Option<String>,
    /// Provisioning state, such as `configured`.
    pub prov_state: Option<String>,
    /// Authentication state, such as `ok`.
    pub auth_state: Option<String>,
    /// Live stream state, such as `enabled`.
    pub sc_stream: Option<String>,
    /// Debug stream state, such as `disabled`.
    pub sc_debug: Option<String>,
}

/// Aggregate meter values in a [`LiveStatus`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LiveValues {
    /// Last update, in seconds since the epoch.
    pub last_update: Option<u64>,
    /// Storage state of charge in percent.
    pub soc: Option<i64>,
    /// Main relay state.
    pub main_relay_state: Option<i64>,
    /// Generator relay state.
    pub gen_relay_state: Option<i64>,
    /// Backup battery mode.
    pub backup_bat_mode: Option<i64>,
    /// Backup battery state of charge in percent.
    pub backup_soc: Option<i64>,
    /// Solar production.
    pub pv: Option<LivePower>,
    /// Battery storage.
    pub storage: Option<LivePower>,
    /// Grid.
    pub grid: Option<LivePower>,
    /// Load.
    pub load: Option<LivePower>,
    /// Generator.
    pub generator: Option<LivePower>,
}

/// Aggregate power in a [`LiveValues`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LivePower {
    /// Active power in mW.
    pub agg_p_mw: Option<i64>,
    /// Apparent power in mVA.
    pub agg_s_mva: Option<i64>,
}

/// Last task in a [`LiveStatus`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LiveTasks {
    /// Task id.
    pub task_id: Option<u64>,
    /// When it ran, in seconds since the epoch.
    pub timestamp: Option<u64>,
}

/// Live stream state, from [`Meters::live_stream`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LiveStream {
    /// Stream state, such as `enabled`.
    pub sc_stream: Option<String>,
}

// MARK: Stream

/// One frame of [`Meters::stream`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StreamFrame {
    /// Production meter.
    #[serde(default)]
    pub production: Phases,
    /// Net consumption meter.
    #[serde(rename = "net-consumption", default)]
    pub net_consumption: Phases,
    /// Total consumption meter.
    #[serde(rename = "total-consumption", default)]
    pub total_consumption: Phases,
}

/// Per-phase samples of one meter in a [`StreamFrame`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Phases {
    /// Phase A (L1).
    #[serde(rename = "ph-a")]
    pub ph_a: Option<PhaseSample>,
    /// Phase B (L2).
    #[serde(rename = "ph-b")]
    pub ph_b: Option<PhaseSample>,
    /// Phase C (L3).
    #[serde(rename = "ph-c")]
    pub ph_c: Option<PhaseSample>,
}

/// One phase's values in a [`Phases`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PhaseSample {
    /// Active power in W.
    pub p: Option<f64>,
    /// Reactive power in var.
    pub q: Option<f64>,
    /// Apparent power in VA.
    pub s: Option<f64>,
    /// RMS voltage in V.
    pub v: Option<f64>,
    /// RMS current in A.
    pub i: Option<f64>,
    /// Power factor.
    pub pf: Option<f64>,
    /// Frequency in Hz.
    pub f: Option<f64>,
}

/// Largest event the stream buffers before giving up on it.
const MAX_EVENT_BYTES: usize = 1 << 20;

/// Splits a server-sent event body into decoded [`StreamFrame`]s.
///
/// Line endings are normalised to LF as bytes arrive; CRLF and a lone CR
/// both end a line.
struct FrameReader {
    /// Body chunks as they arrive.
    bytes: BoxStream<'static, reqwest::Result<Vec<u8>>>,
    /// Bytes received but not yet part of a complete event.
    buffer: Vec<u8>,
    /// Length of `buffer` already searched for an event boundary.
    scanned: usize,
    /// Whether the last byte received was a CR, so a following LF is dropped.
    after_cr: bool,
    /// Whether the stream has ended or failed.
    done: bool,
}

impl FrameReader {
    /// Produce the next frame, or `None` once the body is exhausted.
    async fn next_frame(mut self) -> Option<(Result<StreamFrame>, Self)> {
        loop {
            if let Some(event) = self.take_event() {
                if let Some(frame) = decode_event(&event) {
                    return Some((frame, self));
                }
                continue;
            }
            if self.done {
                return None;
            }
            if self.buffer.len() > MAX_EVENT_BYTES {
                self.done = true;
                self.buffer = Vec::new();
                let error = stream_error(format!("event exceeds {MAX_EVENT_BYTES} bytes"));
                return Some((Err(error), self));
            }
            match self.bytes.next().await {
                Some(Ok(chunk)) => self.push(&chunk),
                Some(Err(err)) => {
                    self.done = true;
                    return Some((Err(err.into()), self));
                }
                None => {
                    self.done = true;
                    let rest = core::mem::take(&mut self.buffer);
                    let event = String::from_utf8_lossy(&rest);
                    if let Some(frame) = decode_event(&event) {
                        return Some((frame, self));
                    }
                    return None;
                }
            }
        }
    }

    /// Append `chunk` to the buffer with its line endings normalised to LF.
    fn push(&mut self, chunk: &[u8]) {
        for &byte in chunk {
            let after_cr = core::mem::replace(&mut self.after_cr, byte == b'\r');
            match byte {
                b'\r' => self.buffer.push(b'\n'),
                b'\n' if after_cr => {}
                _ => self.buffer.push(byte),
            }
        }
    }

    /// Remove and return the next complete event from the buffer.
    ///
    /// The search resumes where the previous one stopped, one byte back in
    /// case the boundary straddles it.
    fn take_event(&mut self) -> Option<String> {
        let from = self.scanned.saturating_sub(1);
        let tail = self.buffer.get(from..)?;
        let Some(offset) = tail.windows(2).position(|pair| pair == b"\n\n") else {
            self.scanned = self.buffer.len();
            return None;
        };
        let end = from.saturating_add(offset).saturating_add(2);
        let event: Vec<u8> = self.buffer.drain(..end).collect();
        self.scanned = 0;
        Some(String::from_utf8_lossy(&event).into_owned())
    }
}

/// An [`Error::Decode`] for the meter stream.
fn stream_error(message: String) -> Error {
    Error::Decode {
        path: STREAM_PATH.to_owned(),
        source: message.into(),
    }
}

/// Decode the `data:` lines of one event, or `None` if it has none.
fn decode_event(event: &str) -> Option<Result<StreamFrame>> {
    let data: Vec<&str> = event
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|value| value.strip_prefix(' ').unwrap_or(value))
        .collect();
    if data.is_empty() {
        return None;
    }
    Some(
        serde_json::from_str(&data.join("\n")).map_err(|source| Error::Decode {
            path: STREAM_PATH.to_owned(),
            source: Box::new(source),
        }),
    )
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use rstest::rstest;
    use serde_json::json;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::envoy::test_support::{fixture_response, mount_get, test_envoy};
    use crate::types::{MeasurementType, MeterEid};

    /// Meter id used by the fixtures.
    const EID: u32 = 704_643_328;

    /// Snapshot what `$call` decodes from `$fixture` served at `$path`.
    macro_rules! snapshot_test {
        ($name:ident, $path:literal, $fixture:literal, $call:ident $(, $arg:expr)?) => {
            #[tokio::test]
            async fn $name() {
                let server = MockServer::start().await;
                mount_get(&server, $path, fixture_response("envoy", $fixture)).await;
                let decoded = test_envoy(&server)
                    .meters()
                    .$call($($arg)?)
                    .await
                    .expect("fixture decodes");
                insta::assert_debug_snapshot!(decoded);
            }
        };
    }

    snapshot_test!(list_decodes, "/ivp/meters", "meters-list", list);
    snapshot_test!(
        get_decodes,
        "/ivp/meters/704643328",
        "meters-get",
        get,
        MeterEid::from(EID)
    );
    snapshot_test!(
        readings_decode,
        "/ivp/meters/readings",
        "meters-readings",
        readings
    );
    snapshot_test!(
        reading_decodes,
        "/ivp/meters/readings/704643328",
        "meters-reading",
        reading,
        MeterEid::from(EID)
    );
    snapshot_test!(cts_decode, "/ivp/meters/cts", "meters-cts", cts);
    snapshot_test!(
        ct_decodes,
        "/ivp/meters/cts/704643328",
        "meters-ct",
        ct,
        MeterEid::from(EID)
    );
    snapshot_test!(
        ct_reversal_decodes,
        "/ivp/meters/ctreversal/704643328",
        "meters-ctreversal",
        ct_reversal,
        MeterEid::from(EID)
    );
    snapshot_test!(
        storage_ct_decodes,
        "/ivp/meters/storage_setting",
        "meters-storage-setting",
        storage_ct
    );
    snapshot_test!(
        reports_decode,
        "/ivp/meters/reports/",
        "meters-reports",
        reports
    );
    snapshot_test!(
        consumption_report_decodes,
        "/ivp/meters/reports/consumption",
        "meters-report-consumption",
        consumption_report
    );
    snapshot_test!(
        production_report_decodes,
        "/ivp/meters/reports/production",
        "meters-report-production",
        production_report
    );
    snapshot_test!(
        grid_reading_decodes,
        "/ivp/meters/gridReading",
        "meters-grid-reading",
        grid_reading
    );
    snapshot_test!(
        live_status_decodes,
        "/ivp/livedata/status",
        "meters-live-status",
        live_status
    );
    snapshot_test!(
        live_stream_decodes,
        "/ivp/livedata/stream",
        "meters-live-stream",
        live_stream
    );

    #[rstest]
    #[case::enable(true, json!({"enable": 1_u8}))]
    #[case::disable(false, json!({"enable": 0_u8}))]
    #[tokio::test]
    async fn live_stream_toggle_body(#[case] enable: bool, #[case] body: serde_json::Value) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/ivp/livedata/stream"))
            .and(body_json(body))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"sc_stream":"enabled"}"#))
            .expect(1)
            .mount(&server)
            .await;
        let meters = test_envoy(&server).meters();

        let result = if enable {
            meters.enable_live_stream().await
        } else {
            meters.disable_live_stream().await
        };

        result.expect("gateway accepts the toggle");
    }

    #[test]
    fn measurement_type_other_round_trips() {
        let decoded: MeasurementType =
            serde_json::from_value(json!("backfeed")).expect("any string decodes");
        let encoded = serde_json::to_value(&decoded).expect("encodes");

        assert_eq!(
            (decoded, encoded),
            (
                MeasurementType::Other("backfeed".to_owned()),
                json!("backfeed")
            )
        );
    }

    /// The three frames of the `/stream/meter` fixture.
    const STREAM: &str = include_str!("../fixtures/envoy/stream-meter.txt");

    /// Serve `body` as an event stream at `/stream/meter` and collect what
    /// `stream()` yields, as `"ok"` or the error's message.
    async fn collect_stream(body: String) -> (Vec<String>, Vec<crate::meters::StreamFrame>) {
        use futures_util::StreamExt as _;

        let server = MockServer::start().await;
        mount_get(
            &server,
            "/stream/meter",
            ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"),
        )
        .await;
        let items: Vec<_> = test_envoy(&server)
            .meters()
            .stream()
            .await
            .expect("stream opens")
            .collect()
            .await;
        let mut frames = Vec::new();
        let outcomes = items
            .into_iter()
            .map(|item| match item {
                Ok(frame) => {
                    frames.push(frame);
                    "ok".to_owned()
                }
                Err(error) => error.to_string(),
            })
            .collect();
        (outcomes, frames)
    }

    #[rstest]
    #[case::object(json!({"eid": EID, "timestamp": 1_u8}))]
    #[case::array_of_one(json!([{"eid": EID, "timestamp": 1_u8}]))]
    #[tokio::test]
    async fn reading_accepts_either_shape(#[case] body: serde_json::Value) {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/meters/readings/704643328",
            ResponseTemplate::new(200).set_body_json(body),
        )
        .await;

        let reading = test_envoy(&server)
            .meters()
            .reading(MeterEid::from(EID))
            .await
            .expect("reading decodes");

        assert_eq!(reading.timestamp, Some(1));
    }

    #[tokio::test]
    async fn stream_yields_frames() {
        let (outcomes, frames) = collect_stream(STREAM.to_owned()).await;

        assert_eq!(outcomes, ["ok", "ok", "ok"]);
        insta::assert_debug_snapshot!(frames.first());
    }

    #[tokio::test]
    async fn stream_malformed_frame_continues() {
        let mut frames = STREAM.split("\n\n");
        let body = format!(
            "{}\n\ndata: {{not json\n\n{}\n\n",
            frames.next().expect("fixture has frame 1"),
            frames.nth(1).expect("fixture has frame 3"),
        );

        let (outcomes, _frames) = collect_stream(body).await;

        assert_eq!(
            outcomes,
            ["ok", "could not decode response from /stream/meter", "ok"]
        );
    }

    #[tokio::test]
    async fn stream_frame_missing_a_phase_field_decodes() {
        let body = "data: {\"production\":{\"ph-a\":{\"p\":12.5,\"v\":240.1}}}\n\n".to_owned();

        let (outcomes, frames) = collect_stream(body).await;

        assert_eq!(outcomes, ["ok"]);
        let sample = frames
            .first()
            .and_then(|frame| frame.production.ph_a.clone())
            .expect("phase A decodes");
        assert_eq!(
            (sample.p, sample.v, sample.f),
            (Some(12.5_f64), Some(240.1_f64), None)
        );
    }

    #[tokio::test]
    async fn stream_accepts_lone_cr_line_endings() {
        let body = STREAM.replace('\n', "\r");

        let (outcomes, _frames) = collect_stream(body).await;

        assert_eq!(outcomes, ["ok", "ok", "ok"]);
    }

    #[rstest]
    #[case::html("text/html", false)]
    #[case::html_upper_case_with_charset("Text/HTML; charset=utf-8", false)]
    #[case::event_stream("text/event-stream", true)]
    #[case::plain("text/plain", true)]
    #[tokio::test]
    async fn stream_rejects_only_html(#[case] content_type: &str, #[case] accepted: bool) {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/stream/meter",
            ResponseTemplate::new(200).set_body_raw(STREAM, content_type),
        )
        .await;

        let result = test_envoy(&server).meters().stream().await;

        let error = result.err().map(|error| error.to_string());
        let expected =
            (!accepted).then(|| "could not decode response from /stream/meter".to_owned());
        assert_eq!(error, expected);
    }

    #[tokio::test]
    async fn stream_ends_on_an_event_that_never_finishes() {
        use futures_util::StreamExt as _;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener binds");
        let addr = listener.local_addr().expect("listener has an address");
        tokio::spawn(async move {
            let (mut socket, _peer) = listener.accept().await.expect("client connects");
            let mut request = [0_u8; 1024];
            let _read = socket.read(&mut request).await.expect("request arrives");
            let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\ndata: ";
            if socket.write_all(head.as_bytes()).await.is_err() {
                return;
            }
            // 2 MiB of one event, then the connection stays open.
            let chunk = vec![b'x'; 64 * 1024];
            for _ in 0..32_u8 {
                if socket.write_all(&chunk).await.is_err() {
                    return;
                }
            }
            tokio::time::sleep(core::time::Duration::from_secs(60)).await;
        });
        let envoy = crate::envoy::Envoy::builder()
            .base_url(format!("http://{addr}").parse().expect("valid url"))
            .build()
            .expect("envoy builds");
        let frames = envoy.meters().stream().await.expect("stream opens");

        let items: Vec<_> =
            tokio::time::timeout(core::time::Duration::from_secs(10), frames.collect())
                .await
                .expect("stream ends while the connection is open");

        let outcomes: Vec<_> = items
            .into_iter()
            .map(|item| item.map_or_else(|error| error.to_string(), |_frame| "ok".to_owned()))
            .collect();
        assert_eq!(outcomes, ["could not decode response from /stream/meter"]);
    }

    #[tokio::test]
    async fn stream_truncated_body_errs_then_ends() {
        let cut = STREAM
            .match_indices("\n\n")
            .next()
            .map(|(end, _)| end.saturating_add(40))
            .expect("fixture has a frame break");
        let body = STREAM.get(..cut).expect("cut is on a char boundary");

        let (outcomes, _frames) = collect_stream(body.to_owned()).await;

        assert_eq!(
            outcomes,
            ["ok", "could not decode response from /stream/meter"]
        );
    }
}
