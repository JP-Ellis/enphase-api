//! Grid export limiting, PV limits and site power settings.

use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::envoy::{Body, Envoy, PathSpec, RequestSpec};
use crate::error::{Error, Result};
use crate::types::Percent;

/// Path of the dynamic power export limit (DPEL) settings.
const DPEL_PATH: &str = "/ivp/ss/dpel";
/// Path of the PV production limit.
const PV_LIMIT_PATH: &str = "/ivp/sc/pvlimit";
/// Slew rate in watts per second used by [`ExportLimit::export`] and [`ExportLimit::production`].
const DEFAULT_SLEW_RATE: f64 = 100.0;

// MARK: Accessor

/// Limit endpoints, created by [`Envoy::limits`].
#[derive(Clone, Debug)]
#[must_use = "dropping `Limits` sends nothing; call an endpoint method on it"]
pub struct Limits {
    /// Gateway the requests go to.
    envoy: Envoy,
}

impl Limits {
    /// Create an accessor that sends its requests through `envoy`.
    pub(crate) const fn new(envoy: Envoy) -> Self {
        Self { envoy }
    }

    /// Read the export limit (`GET /ivp/ss/dpel`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`](crate::Error::Status) for a non-success
    /// status, [`Error::Decode`](crate::Error::Decode) if the body is not an
    /// export limit, and a transport or authentication error if the request
    /// cannot be made.
    #[inline]
    pub async fn export_limit(&self) -> Result<ExportLimit> {
        self.envoy
            .execute_json(RequestSpec::new(Method::GET, PathSpec::Raw(DPEL_PATH)))
            .await
    }

    /// Write the export limit (`POST /ivp/ss/dpel`).
    ///
    /// Needs an installer token and consumption CTs. The gateway applies the
    /// change after about a minute.
    ///
    /// # Arguments
    ///
    /// * `limit` - Settings to apply, typically from [`ExportLimit::export`] or
    ///   a value read with [`Limits::export_limit`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] without sending anything if the limit
    /// is not a finite, non-negative number of watts or the body cannot be
    /// built, [`Error::Status`](crate::Error::Status) for a non-success
    /// status, and a transport or authentication error if the request
    /// cannot be made.
    #[inline]
    pub async fn set_export_limit(&self, limit: &ExportLimit) -> Result<()> {
        if let Some(watts) = limit.limit_w()
            && !(watts.is_finite() && watts >= 0.0_f64)
        {
            return Err(Error::InvalidInput(format!(
                "export limit must be a finite, non-negative number of watts, got {watts}"
            )));
        }
        let spec = RequestSpec {
            body: Body::json(limit)?,
            ..RequestSpec::new(Method::POST, PathSpec::Raw(DPEL_PATH))
        };
        self.envoy.execute(spec).await.map(drop)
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

    /// Read the PV production limit (`GET /ivp/sc/pvlimit`).
    ///
    /// # Returns
    ///
    /// Whether the limit is on and its percentage of rated output.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`](crate::Error::Status) for a non-success
    /// status, [`Error::Decode`](crate::Error::Decode) if the body is not the
    /// expected shape, and a transport or authentication error if the
    /// request cannot be made.
    #[inline]
    pub async fn pv_limit(&self) -> Result<PvLimit> {
        self.get_raw(PV_LIMIT_PATH).await
    }

    /// Write the PV production limit (`POST /ivp/sc/pvlimit`).
    ///
    /// # Arguments
    ///
    /// * `limit` - Settings to apply, from [`PvLimit::new`] or a value read
    ///   with [`Limits::pv_limit`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`](crate::Error::InvalidInput) if the body
    /// cannot be built, [`Error::Status`](crate::Error::Status) for a
    /// non-success status, and a transport or authentication error if the
    /// request cannot be made.
    #[inline]
    pub async fn set_pv_limit(&self, limit: &PvLimit) -> Result<()> {
        let spec = RequestSpec {
            body: Body::json(limit)?,
            ..RequestSpec::new(Method::POST, PathSpec::Raw(PV_LIMIT_PATH))
        };
        self.envoy.execute(spec).await.map(drop)
    }

    /// Read the secondary control status (`GET /ivp/sc/status`).
    ///
    /// # Returns
    ///
    /// The body as received; its fields are undocumented.
    ///
    /// # Errors
    ///
    /// As [`Limits::pv_limit`].
    #[inline]
    pub async fn secondary_control(&self) -> Result<SecondaryControl> {
        self.get_raw("/ivp/sc/status").await
    }

    /// Read whether a power export limit is defined
    /// (`GET /ivp/ss/pel_settings`, the PEL settings).
    ///
    /// # Returns
    ///
    /// The PEL flag.
    ///
    /// # Errors
    ///
    /// As [`Limits::pv_limit`].
    #[inline]
    pub async fn power_export_limits(&self) -> Result<PowerExportFlag> {
        self.get_raw("/ivp/ss/pel_settings").await
    }

    /// Read the power control system settings
    /// (`GET /ivp/ss/pcs_settings`, the PCS settings).
    ///
    /// # Returns
    ///
    /// Breaker ratings, oversubscription options and the export current
    /// limit.
    ///
    /// # Errors
    ///
    /// As [`Limits::pv_limit`].
    #[inline]
    pub async fn power_control(&self) -> Result<PowerControl> {
        self.get_raw("/ivp/ss/pcs_settings").await
    }

    /// Read the distributed energy resource types
    /// (`GET /ivp/ss/der_settings`, the DER settings).
    ///
    /// # Returns
    ///
    /// The two DER slots.
    ///
    /// # Errors
    ///
    /// As [`Limits::pv_limit`].
    #[inline]
    pub async fn distributed_energy(&self) -> Result<DistributedEnergy> {
        self.get_raw::<DerEnvelope>("/ivp/ss/der_settings")
            .await
            .map(|envelope| envelope.der)
    }
}

// MARK: Models

/// What an enabled [`ExportLimit`] caps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LimitMode {
    /// Power fed back to the grid.
    Export,
    /// Total inverter production.
    Production,
}

/// The dynamic power export limit (DPEL) settings.
///
/// Wraps the `dynamic_pel_settings` envelope the gateway reads and writes.
/// Fields this crate does not know are kept, so a value read from the gateway
/// can be modified and written back without losing them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportLimit {
    /// The settings proper.
    dynamic_pel_settings: Settings,
    /// Settings file name.
    #[serde(default = "default_filename")]
    filename: String,
    /// Settings file version.
    #[serde(default = "default_version")]
    version: String,
    /// Envelope fields this crate does not know.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

/// The `dynamic_pel_settings` object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Settings {
    /// Whether limiting is on.
    #[serde(default)]
    enable: bool,
    /// Whether the limit caps export (`true`) or production (`false`).
    #[serde(default)]
    export_limit: bool,
    /// The limit in watts.
    #[serde(
        rename = "limit_value_W",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    limit_value_w: Option<f64>,
    /// Ramp rate in watts per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slew_rate: Option<f64>,
    /// Whether the limit follows the meters.
    #[serde(default)]
    enable_dynamic_limiting: bool,
    /// Settings this crate does not know.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

/// Settings file name for a constructed [`ExportLimit`].
fn default_filename() -> String {
    "site_settings".to_owned()
}

/// Settings file version for a constructed [`ExportLimit`].
fn default_version() -> String {
    "00.00.01".to_owned()
}

impl ExportLimit {
    /// An enabled limit of `limit_w` watts on power exported to the grid.
    ///
    /// `0.0` keeps all production on site.
    #[inline]
    #[must_use = "constructing an `ExportLimit` does not write it to the gateway"]
    pub fn export(limit_w: f64) -> Self {
        Self::new(limit_w, true)
    }

    /// An enabled limit of `limit_w` watts on total production.
    #[inline]
    #[must_use = "constructing an `ExportLimit` does not write it to the gateway"]
    pub fn production(limit_w: f64) -> Self {
        Self::new(limit_w, false)
    }

    /// An enabled limit with the default slew rate and no dynamic limiting.
    fn new(limit_w: f64, export: bool) -> Self {
        Self {
            dynamic_pel_settings: Settings {
                enable: true,
                export_limit: export,
                limit_value_w: Some(limit_w),
                slew_rate: Some(DEFAULT_SLEW_RATE),
                enable_dynamic_limiting: false,
                extra: Map::new(),
            },
            filename: default_filename(),
            version: default_version(),
            extra: Map::new(),
        }
    }

    /// Set the ramp rate in watts per second. Defaults to `100.0`.
    #[inline]
    #[must_use = "returns the updated limit; the original is consumed"]
    pub const fn with_slew_rate(mut self, slew_rate: f64) -> Self {
        self.dynamic_pel_settings.slew_rate = Some(slew_rate);
        self
    }

    /// Set whether the limit follows the meters. Defaults to `false`.
    #[inline]
    #[must_use = "returns the updated limit; the original is consumed"]
    pub const fn with_dynamic_limiting(mut self, enabled: bool) -> Self {
        self.dynamic_pel_settings.enable_dynamic_limiting = enabled;
        self
    }

    /// Set the limit in watts, keeping every other setting.
    #[inline]
    #[must_use = "returns the updated limit; the original is consumed"]
    pub const fn with_limit_w(mut self, limit_w: f64) -> Self {
        self.dynamic_pel_settings.limit_value_w = Some(limit_w);
        self
    }

    /// Set what the limit caps, keeping every other setting.
    #[inline]
    #[must_use = "returns the updated limit; the original is consumed"]
    pub const fn with_mode(mut self, mode: LimitMode) -> Self {
        self.dynamic_pel_settings.export_limit = matches!(mode, LimitMode::Export);
        self
    }

    /// Turn the limit on, keeping its value and slew rate.
    #[inline]
    #[must_use = "returns the updated limit; the original is consumed"]
    pub const fn enabled(mut self) -> Self {
        self.dynamic_pel_settings.enable = true;
        self
    }

    /// Turn the limit off, keeping its value and slew rate.
    #[inline]
    #[must_use = "returns the updated limit; the original is consumed"]
    pub const fn disabled(mut self) -> Self {
        self.dynamic_pel_settings.enable = false;
        self
    }

    /// Whether the limit is in force.
    #[inline]
    #[must_use = "returns whether the limit is on without side effects"]
    pub const fn is_enabled(&self) -> bool {
        self.dynamic_pel_settings.enable
    }

    /// What the limit caps.
    #[inline]
    #[must_use = "returns what the limit caps without side effects"]
    pub const fn mode(&self) -> LimitMode {
        if self.dynamic_pel_settings.export_limit {
            LimitMode::Export
        } else {
            LimitMode::Production
        }
    }

    /// The limit in watts, if the gateway reported one.
    #[inline]
    #[must_use = "returns the limit in watts without side effects"]
    pub const fn limit_w(&self) -> Option<f64> {
        self.dynamic_pel_settings.limit_value_w
    }

    /// The ramp rate in watts per second, if the gateway reported one.
    #[inline]
    #[must_use = "returns the ramp rate without side effects"]
    pub const fn slew_rate(&self) -> Option<f64> {
        self.dynamic_pel_settings.slew_rate
    }
}

// MARK: PV limit

/// The PV production limit, from [`Limits::pv_limit`].
///
/// Fields this crate does not know are kept, so a value read from the gateway
/// can be modified and written back without losing them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PvLimit {
    /// Whether the limit is in force.
    #[serde(default)]
    enable: bool,
    /// Limit as a percentage of rated output.
    #[serde(rename = "pv_limit_pct")]
    pct: Percent,
    /// Fields this crate does not know.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl PvLimit {
    /// A PV limit of `pct` percent of rated output, on or off.
    #[inline]
    #[must_use = "constructing a `PvLimit` does not write it to the gateway"]
    pub fn new(enabled: bool, pct: Percent) -> Self {
        Self {
            enable: enabled,
            pct,
            extra: Map::new(),
        }
    }

    /// Whether the limit is in force.
    #[inline]
    #[must_use = "returns whether the limit is on without side effects"]
    pub const fn is_enabled(&self) -> bool {
        self.enable
    }

    /// The limit as a percentage of rated output.
    #[inline]
    #[must_use = "returns the limit percentage without side effects"]
    pub const fn pct(&self) -> Percent {
        self.pct
    }

    /// Turn the limit on or off, keeping every other setting.
    #[inline]
    #[must_use = "returns the updated limit; the original is consumed"]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enable = enabled;
        self
    }

    /// Set the limit as a percentage of rated output, keeping every other
    /// setting.
    #[inline]
    #[must_use = "returns the updated limit; the original is consumed"]
    pub const fn with_pct(mut self, pct: Percent) -> Self {
        self.pct = pct;
        self
    }
}

// MARK: Site settings

/// Secondary control status, from [`Limits::secondary_control`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SecondaryControl {
    /// The body as received; its fields are undocumented.
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

/// Power export limit (PEL) flag, from [`Limits::power_export_limits`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PowerExportFlag {
    /// Whether a power export limit is defined.
    #[serde(rename = "PEL")]
    pub pel: Option<bool>,
}

/// Power control system (PCS) settings, from [`Limits::power_control`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PowerControl {
    /// Oversubscription options.
    #[serde(rename = "pcsOffering")]
    pub pcs_offering: Option<PcsOffering>,
    /// Main service breaker rating in A.
    #[serde(rename = "mainCircuitBreaker")]
    pub main_circuit_breaker: Option<f64>,
    /// Main panel busbar rating in A.
    #[serde(rename = "mainPanelBusbar")]
    pub main_panel_busbar: Option<f64>,
    /// Main panel DER breaker rating in A.
    #[serde(rename = "mainPanelDERBreaker")]
    pub main_panel_der_breaker: Option<f64>,
    /// PV breaker rating in A.
    #[serde(rename = "pvBreaker")]
    pub pv_breaker: Option<f64>,
    /// IQ Battery breaker rating in A.
    #[serde(rename = "enchargeBreaker")]
    pub encharge_breaker: Option<f64>,
    /// Where the consumption meter sits.
    #[serde(rename = "consumptionMeterLocation")]
    pub consumption_meter_location: Option<String>,
    /// Undocumented `override` flag.
    #[serde(rename = "override")]
    pub override_: Option<bool>,
    /// Export current limit in A.
    pub max_back_feed: Option<f64>,
}

/// Oversubscription options in [`PowerControl`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PcsOffering {
    /// PV oversubscription.
    #[serde(rename = "PVOversubscription")]
    pub pv_oversubscription: Option<bool>,
    /// IQ Battery oversubscription.
    #[serde(rename = "EnchargeOversubscription")]
    pub encharge_oversubscription: Option<bool>,
    /// Main panel upgrade avoidance.
    #[serde(rename = "MPUAvoidance")]
    pub mpu_avoidance: Option<bool>,
}

crate::open_enum::open_enum! {
    /// A distributed energy resource (DER) type in [`DistributedEnergy`].
    pub enum DerType {
        /// IQ Battery (Encharge).
        Encharge = "DER_TYPE_ENCHARGE",
        /// IQ8 PV microinverters.
        PvIq8 = "DER_TYPE_PV_IQ8",
        /// Not set.
        Unset = "DER_TYPE_NONE",
    }
}

/// Distributed energy resource (DER) slots, from [`Limits::distributed_energy`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DistributedEnergy {
    /// First DER slot.
    pub der1: Option<DerType>,
    /// Second DER slot.
    pub der2: Option<DerType>,
}

/// The `{"der": …}` envelope.
#[derive(Deserialize)]
struct DerEnvelope {
    /// The DER settings proper.
    der: DistributedEnergy,
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use reqwest::StatusCode;
    use rstest::rstest;
    use serde_json::{Value, json};
    use wiremock::matchers::{body_json, body_string, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::{ExportLimit, LimitMode};
    use crate::envoy::test_support::{fixture_response, mount_get, test_envoy};

    async fn mount_post(server: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/ivp/ss/dpel"))
            .respond_with(fixture_response("envoy", "dpel-set"))
            .mount(server)
            .await;
    }

    async fn posted_body(server: &MockServer) -> Value {
        let requests = server.received_requests().await.expect("recording is on");
        let post = requests
            .iter()
            .find(|request| request.method == wiremock::http::Method::POST)
            .expect("a POST was sent");
        serde_json::from_slice(&post.body).expect("body is JSON")
    }

    #[tokio::test]
    async fn export_limit_reads_fixture() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/ss/dpel",
            fixture_response("envoy", "dpel-get"),
        )
        .await;

        let limit = test_envoy(&server)
            .limits()
            .export_limit()
            .await
            .expect("export_limit decodes");

        assert_eq!(
            (
                limit.is_enabled(),
                limit.mode(),
                limit.limit_w(),
                limit.slew_rate()
            ),
            (false, LimitMode::Production, None, None)
        );
    }

    #[rstest]
    #[case::zero(0.0_f64, r#"{"dynamic_pel_settings":{"enable":true,"export_limit":true,"limit_value_W":0.0,"slew_rate":100.0,"enable_dynamic_limiting":false},"filename":"site_settings","version":"00.00.01"}"#)]
    #[case::production(5_000.0_f64, r#"{"dynamic_pel_settings":{"enable":true,"export_limit":false,"limit_value_W":5000.0,"slew_rate":100.0,"enable_dynamic_limiting":false},"filename":"site_settings","version":"00.00.01"}"#)]
    #[tokio::test]
    async fn set_export_limit_sends_envelope(#[case] watts: f64, #[case] body: &str) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/ivp/ss/dpel"))
            .and(header("Content-Type", "application/json"))
            .and(body_string(body))
            .respond_with(fixture_response("envoy", "dpel-set"))
            .expect(1)
            .mount(&server)
            .await;
        let limit = if body.contains(r#""export_limit":true"#) {
            ExportLimit::export(watts)
        } else {
            ExportLimit::production(watts)
        };

        test_envoy(&server)
            .limits()
            .set_export_limit(&limit)
            .await
            .expect("set_export_limit succeeds");
    }

    #[tokio::test]
    async fn export_limit_round_trip_keeps_unknown_fields() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/ss/dpel",
            ResponseTemplate::new(200).set_body_json(json!({
                "dynamic_pel_settings": {
                    "enable": true,
                    "export_limit": true,
                    "limit_value_W": 3_500.0_f64,
                    "slew_rate": 900.0_f64,
                    "enable_dynamic_limiting": false,
                    "future_field": 7_i32
                },
                "filename": "site_settings",
                "version": "00.00.01",
                "future_envelope_field": "kept"
            })),
        )
        .await;
        mount_post(&server).await;
        let limits = test_envoy(&server).limits();

        let current = limits.export_limit().await.expect("export_limit decodes");
        limits
            .set_export_limit(&current.disabled())
            .await
            .expect("set_export_limit succeeds");

        let sent = posted_body(&server).await;
        let settings = sent.get("dynamic_pel_settings").expect("envelope");
        assert_eq!(
            (
                settings.get("enable"),
                settings.get("limit_value_W"),
                settings.get("slew_rate"),
                settings.get("future_field"),
                sent.get("future_envelope_field"),
            ),
            (
                Some(&json!(false)),
                Some(&json!(3_500.0_f64)),
                Some(&json!(900.0_f64)),
                Some(&json!(7_i32)),
                Some(&json!("kept")),
            )
        );
    }

    #[rstest]
    #[case::export(true, LimitMode::Export)]
    #[case::production(false, LimitMode::Production)]
    fn export_limit_mode(#[case] export_limit: bool, #[case] expected: LimitMode) {
        let limit: ExportLimit = serde_json::from_value(json!({
            "dynamic_pel_settings": {"enable": true, "export_limit": export_limit}
        }))
        .expect("limit decodes");

        assert_eq!(limit.mode(), expected);
    }

    #[test]
    fn builders_set_slew_rate_and_dynamic_limiting() {
        let limit = ExportLimit::export(1000.0)
            .with_slew_rate(250.0)
            .with_dynamic_limiting(true);
        let value = serde_json::to_value(&limit).expect("serializes");

        let settings = value.get("dynamic_pel_settings").expect("envelope");
        assert_eq!(
            (
                settings.get("slew_rate"),
                settings.get("enable_dynamic_limiting")
            ),
            (Some(&json!(250.0_f64)), Some(&json!(true)))
        );
    }

    #[tokio::test]
    async fn set_export_limit_server_error_is_status_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/ivp/ss/dpel"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let result = test_envoy(&server)
            .limits()
            .set_export_limit(&ExportLimit::export(0.0))
            .await;

        assert_eq!(
            result.expect_err("500 is an error").status(),
            Some(StatusCode::INTERNAL_SERVER_ERROR)
        );
    }

    /// Snapshot what `$call` decodes from `$fixture` served at `$path`.
    macro_rules! snapshot_test {
        ($name:ident, $path:literal, $fixture:literal, $call:ident) => {
            #[tokio::test]
            async fn $name() {
                let server = MockServer::start().await;
                mount_get(&server, $path, fixture_response("envoy", $fixture)).await;
                let decoded = test_envoy(&server)
                    .limits()
                    .$call()
                    .await
                    .expect("fixture decodes");
                insta::assert_debug_snapshot!(decoded);
            }
        };
    }

    snapshot_test!(pv_limit_decodes, "/ivp/sc/pvlimit", "pvlimit", pv_limit);
    snapshot_test!(
        secondary_control_decodes,
        "/ivp/sc/status",
        "sc-status",
        secondary_control
    );
    snapshot_test!(
        power_export_limits_decode,
        "/ivp/ss/pel_settings",
        "pel-settings",
        power_export_limits
    );
    snapshot_test!(
        power_control_decodes,
        "/ivp/ss/pcs_settings",
        "pcs-settings",
        power_control
    );
    snapshot_test!(
        distributed_energy_decodes,
        "/ivp/ss/der_settings",
        "der-settings",
        distributed_energy
    );

    #[tokio::test]
    async fn set_pv_limit_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/ivp/sc/pvlimit"))
            .and(body_json(json!({"enable": true, "pv_limit_pct": 40_u8})))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let pct = crate::types::Percent::new(40).expect("40 is a percentage");

        test_envoy(&server)
            .limits()
            .set_pv_limit(&crate::limits::PvLimit::new(true, pct))
            .await
            .expect("gateway accepts the limit");
    }

    #[tokio::test]
    async fn pv_limit_read_modify_write_keeps_unknown_fields() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/sc/pvlimit",
            ResponseTemplate::new(200).set_body_json(json!({
                "enable": false,
                "pv_limit_pct": 100_u8,
                "future_setting": 7_u8
            })),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/ivp/sc/pvlimit"))
            .and(body_json(json!({
                "enable": true,
                "pv_limit_pct": 40_u8,
                "future_setting": 7_u8
            })))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let limits = test_envoy(&server).limits();
        let pct = crate::types::Percent::new(40).expect("40 is a percentage");

        let read = limits.pv_limit().await.expect("limit decodes");
        limits
            .set_pv_limit(&read.with_enabled(true).with_pct(pct))
            .await
            .expect("gateway accepts the limit");
    }

    #[tokio::test]
    async fn export_limit_read_modify_write_keeps_settings() {
        let server = MockServer::start().await;
        let current = json!({
            "dynamic_pel_settings": {
                "enable": false,
                "export_limit": true,
                "limit_value_W": 0.0_f64,
                "slew_rate": 900.0_f64,
                "enable_dynamic_limiting": true,
                "future_setting": 7_u8
            },
            "filename": "site_settings",
            "version": "00.00.01"
        });
        mount_get(
            &server,
            "/ivp/ss/dpel",
            ResponseTemplate::new(200).set_body_json(current),
        )
        .await;
        mount_post(&server).await;
        let limits = test_envoy(&server).limits();

        let read = limits.export_limit().await.expect("limit decodes");
        limits
            .set_export_limit(&read.with_limit_w(1500.0).enabled())
            .await
            .expect("gateway accepts the limit");

        assert_eq!(
            posted_body(&server)
                .await
                .get("dynamic_pel_settings")
                .cloned(),
            Some(json!({
                "enable": true,
                "export_limit": true,
                "limit_value_W": 1500.0_f64,
                "slew_rate": 900.0_f64,
                "enable_dynamic_limiting": true,
                "future_setting": 7_u8
            }))
        );
    }

    #[rstest]
    #[case::nan(f64::NAN)]
    #[case::infinite(f64::INFINITY)]
    #[case::negative(-1.0_f64)]
    #[tokio::test]
    async fn set_export_limit_rejects_invalid_watts(#[case] watts: f64) {
        let server = MockServer::start().await;
        mount_post(&server).await;

        let result = test_envoy(&server)
            .limits()
            .set_export_limit(&ExportLimit::export(watts))
            .await;

        assert!(
            matches!(result, Err(crate::Error::InvalidInput(_))),
            "{result:?}"
        );
        assert_eq!(
            server
                .received_requests()
                .await
                .expect("recording is on")
                .len(),
            0
        );
    }
}
