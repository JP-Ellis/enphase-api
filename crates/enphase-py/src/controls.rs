//! A facade over [`enphase_api::Envoy`] for the controls Home Assistant drives.

use core::future::Future;

use enphase_api::limits::LimitMode;
use enphase_api::types::{Percent, PowerState};
use enphase_api::{Envoy, Error, Result};
use tracing::warn;

/// Attempts made per inverter when switching the array.
const INVERTER_ATTEMPTS: u32 = 2;
/// Model reported for every gateway.
const MODEL: &str = "IQ Gateway";

// MARK: Models

/// The export limit (DPEL) read back from the gateway.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ExportLimitState {
    /// Whether an export limit is in force.
    pub enabled: bool,
    /// The configured limit in watts, if the gateway reported one.
    pub limit_w: Option<f64>,
}

/// The grid profiles read back from the gateway.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct GridProfiles {
    /// The `profile_id` of the profile in use.
    pub selected: Option<String>,
    /// The `profile_id` of every selectable profile.
    pub available: Vec<String>,
}

/// The gateway's identity.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeviceInfo {
    /// Gateway serial number.
    pub serial: String,
    /// Gateway firmware version.
    pub firmware: String,
    /// Gateway model, with the part number when known.
    pub model: String,
}

// MARK: Helpers

/// Decide whether the whole array counts as "on".
///
/// # Arguments
///
/// * `states` - The per-inverter on/off states.
///
/// # Returns
///
/// `true` iff `states` is non-empty and all `true`.
fn quorum_on(states: &[bool]) -> bool {
    !states.is_empty() && states.iter().all(|&state| state)
}

/// Run an async operation, retrying it up to `attempts` times.
///
/// A zero `attempts` still runs the operation once.
///
/// # Arguments
///
/// * `attempts` - The maximum number of attempts (treated as at least 1).
/// * `operation` - The operation to run.
///
/// # Returns
///
/// The first success, or the error from the final attempt.
///
/// # Errors
///
/// Returns the last attempt's error when every attempt fails.
async fn retry<T, F, Fut>(attempts: u32, operation: F) -> Result<T>
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut outcome = operation().await;
    for _ in 1..attempts {
        if outcome.is_ok() {
            break;
        }
        outcome = operation().await;
    }
    outcome
}

// MARK: Controls

/// The controls Home Assistant drives, over a self-authenticating [`Envoy`].
#[derive(Debug, Clone)]
pub struct Controls {
    /// The Envoy client every operation goes through.
    envoy: Envoy,
}

impl Controls {
    /// Wrap an [`Envoy`].
    ///
    /// # Arguments
    ///
    /// * `envoy` - A self-authenticating Envoy client.
    ///
    /// # Returns
    ///
    /// The new facade.
    #[inline]
    #[must_use]
    pub const fn new(envoy: Envoy) -> Self {
        Self { envoy }
    }

    /// Read whether the whole panel array is on.
    ///
    /// # Returns
    ///
    /// `true` only when at least one inverter exists and every inverter is on.
    ///
    /// # Errors
    ///
    /// Returns the error from listing the inverters or reading any inverter's
    /// power state.
    #[inline]
    pub async fn panels_on(&self) -> Result<bool> {
        let inverters = self.envoy.inverters();
        let list = inverters.list().await?;
        let mut states = Vec::with_capacity(list.len());
        for inverter in list {
            states.push(inverters.power(inverter.eid()).await? == PowerState::On);
        }
        Ok(quorum_on(&states))
    }

    /// Turn the whole panel array on or off.
    ///
    /// Every inverter is attempted, each up to twice, so one flaky inverter
    /// does not leave the rest untouched.
    ///
    /// # Arguments
    ///
    /// * `on` - `true` to turn the panels on, `false` to turn them off.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] when the gateway lists no inverters, the
    /// first persistent failure of any inverter, or the error from listing.
    #[inline]
    pub async fn set_panels(&self, on: bool) -> Result<()> {
        let state = if on { PowerState::On } else { PowerState::Off };
        let inverters = self.envoy.inverters();
        let list = inverters.list().await?;
        if list.is_empty() {
            return Err(Error::InvalidInput("no inverters found".to_owned()));
        }

        let mut first_error: Option<Error> = None;
        for inverter in list {
            let outcome = retry(INVERTER_ATTEMPTS, || {
                inverters.set_power(inverter.eid(), state)
            })
            .await;
            if let Err(err) = outcome {
                warn!("failed to set inverter {}: {err}", inverter.serial());
                first_error.get_or_insert(err);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Read the export limit.
    ///
    /// # Returns
    ///
    /// Whether an export limit is in force, and its value in watts.
    ///
    /// # Errors
    ///
    /// Returns the error from reading the limit.
    #[inline]
    pub async fn export_limit(&self) -> Result<ExportLimitState> {
        let limit = self.envoy.limits().export_limit().await?;
        Ok(ExportLimitState {
            enabled: limit.is_enabled() && limit.mode() == LimitMode::Export,
            limit_w: limit.limit_w(),
        })
    }

    /// Enable an export limit, keeping the gateway's other settings.
    ///
    /// # Arguments
    ///
    /// * `watts` - The export limit in watts.
    ///
    /// # Errors
    ///
    /// Returns the error from reading or writing the limit, or
    /// [`Error::InvalidInput`] when `watts` is not a finite, non-negative
    /// number.
    #[inline]
    pub async fn set_export_limit(&self, watts: f64) -> Result<()> {
        let limits = self.envoy.limits();
        let current = limits.export_limit().await?;
        let updated = current
            .with_limit_w(watts)
            .with_mode(LimitMode::Export)
            .enabled();
        limits.set_export_limit(&updated).await
    }

    /// Read the PV production limit.
    ///
    /// # Returns
    ///
    /// The limit as a percentage of rated output, or 100 when the limit is
    /// disabled.
    ///
    /// # Errors
    ///
    /// Returns the error from reading the limit.
    #[inline]
    pub async fn pv_limit_percent(&self) -> Result<u8> {
        let limit = self.envoy.limits().pv_limit().await?;
        Ok(if limit.is_enabled() {
            limit.pct().get()
        } else {
            100
        })
    }

    /// Enable a PV production limit, keeping the gateway's other settings.
    ///
    /// # Arguments
    ///
    /// * `percent` - The limit as a percentage of rated output, 0 to 100.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] when `percent` is over 100, or the
    /// error from reading or writing the limit.
    #[inline]
    pub async fn set_pv_limit(&self, percent: u8) -> Result<()> {
        let pct = Percent::new(percent)?;
        let limits = self.envoy.limits();
        let current = limits.pv_limit().await?;
        limits
            .set_pv_limit(&current.with_enabled(true).with_pct(pct))
            .await
    }

    /// Read the selected and available grid profiles.
    ///
    /// # Returns
    ///
    /// The `profile_id` of each profile. The selected id is the `profile_id`
    /// of the profile whose `profile_id` or `uuid` matches the gateway's
    /// selection, or the raw selection when none matches.
    ///
    /// # Errors
    ///
    /// Returns the error from reading the profile index.
    #[inline]
    pub async fn grid_profiles(&self) -> Result<GridProfiles> {
        let index = self.envoy.grid_profile().list().await?;
        let selected = index.selected_profile_id.map(|raw| {
            index
                .profiles
                .iter()
                .find(|profile| {
                    profile.profile_id.as_deref() == Some(raw.as_str())
                        || profile.uuid.as_deref() == Some(raw.as_str())
                })
                .and_then(|profile| profile.profile_id.clone())
                .unwrap_or(raw)
        });
        let available = index
            .profiles
            .iter()
            .filter_map(|profile| profile.profile_id.clone())
            .collect();
        Ok(GridProfiles {
            selected,
            available,
        })
    }

    /// Select a grid profile.
    ///
    /// # Arguments
    ///
    /// * `profile` - The `profile_id` to select.
    ///
    /// # Errors
    ///
    /// Returns the error from selecting the profile.
    #[inline]
    pub async fn select_grid_profile(&self, profile: &str) -> Result<()> {
        self.envoy.grid_profile().select(profile).await
    }

    /// Read the gateway's identity.
    ///
    /// # Returns
    ///
    /// The serial number, firmware version and model. The model is
    /// `IQ Gateway`, followed by the part number in parentheses when known.
    ///
    /// # Errors
    ///
    /// Returns the error from reading `/info`, or [`Error::Decode`] when the
    /// gateway reports no serial number.
    #[inline]
    pub async fn device_info(&self) -> Result<DeviceInfo> {
        let info = self.envoy.system().info().await?;
        let serial = info.serial.ok_or_else(|| Error::Decode {
            path: "/info".to_owned(),
            source: "the gateway reported no serial number".into(),
        })?;
        let model = match info.part_number {
            Some(part_number) => format!("{MODEL} ({part_number})"),
            None => MODEL.to_owned(),
        };
        Ok(DeviceInfo {
            serial,
            firmware: info.software_version.unwrap_or_default(),
            model,
        })
    }
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use std::path::Path;

    use enphase_api::{Envoy, Error};
    use pretty_assertions::assert_eq;
    use rstest::rstest;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::controls::{Controls, DeviceInfo, ExportLimitState, GridProfiles};

    /// Build a response from the status and body of a `fixtures/envoy` capture.
    fn fixture_response(name: &str) -> ResponseTemplate {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/envoy")
            .join(format!("{name}.json"));
        let text = std::fs::read_to_string(&file).expect("fixture file is readable");
        let capture: Value = serde_json::from_str(&text).expect("fixture is JSON");
        let status = capture
            .get("status_code")
            .and_then(Value::as_u64)
            .expect("fixture has a status");
        let body = capture
            .get("body")
            .and_then(Value::as_str)
            .expect("fixture has a body");
        ResponseTemplate::new(u16::try_from(status).expect("status fits u16")).set_body_string(body)
    }

    fn controls_for(server: &MockServer) -> Controls {
        let url = server.uri().parse().expect("mock server URI is a URL");
        let envoy = Envoy::builder()
            .base_url(url)
            .build()
            .expect("Envoy builds");
        Controls::new(envoy)
    }

    async fn mount_get(server: &MockServer, route: &str, response: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(response)
            .mount(server)
            .await;
    }

    async fn mount_two_inverters(server: &MockServer) {
        mount_get(
            server,
            "/ivp/mod",
            ResponseTemplate::new(200).set_body_json(json!({
                "devlist": [
                    {"id": {"devtype": "pcu", "serialnum": "111", "ctrl_eid": 100_u32}},
                    {"id": {"devtype": "pcu", "serialnum": "222", "ctrl_eid": 300_u32}},
                ]
            })),
        )
        .await;
    }

    fn forced_off(flag: bool) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({"powerForcedOff": flag}))
    }

    fn field<'a>(value: &'a Value, pointer: &str) -> &'a Value {
        value.pointer(pointer).expect("field is present")
    }

    async fn posted_body(server: &MockServer) -> Value {
        let requests = server.received_requests().await.expect("recording is on");
        let post = requests
            .iter()
            .find(|request| request.method == wiremock::http::Method::POST)
            .expect("a POST was sent");
        serde_json::from_slice(&post.body).expect("body is JSON")
    }

    #[rstest]
    #[case::all_on(false, true)]
    #[case::one_off(true, false)]
    #[tokio::test]
    async fn panels_on_requires_every_inverter_on(
        #[case] second_off: bool,
        #[case] expected: bool,
    ) {
        let server = MockServer::start().await;
        mount_two_inverters(&server).await;
        mount_get(&server, "/ivp/mod/100/mode/power", forced_off(false)).await;
        mount_get(&server, "/ivp/mod/300/mode/power", forced_off(second_off)).await;

        let on = controls_for(&server)
            .panels_on()
            .await
            .expect("state reads");

        assert_eq!(on, expected);
    }

    #[tokio::test]
    async fn panels_state_with_no_inverters_is_off() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/mod",
            ResponseTemplate::new(200).set_body_json(json!({"devlist": []})),
        )
        .await;
        let controls = controls_for(&server);

        assert!(!controls.panels_on().await.expect("state reads"));
        let err = controls
            .set_panels(true)
            .await
            .expect_err("nothing to switch");
        assert!(
            matches!(&err, Error::InvalidInput(message) if message == "no inverters found"),
            "unexpected error: {err:?}"
        );
    }

    #[tokio::test]
    async fn set_panels_retries_a_flaky_inverter() {
        let server = MockServer::start().await;
        mount_two_inverters(&server).await;
        Mock::given(method("PUT"))
            .and(path("/ivp/mod/100/mode/power"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/ivp/mod/300/mode/power"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/ivp/mod/300/mode/power"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;

        controls_for(&server)
            .set_panels(false)
            .await
            .expect("the retry heals the inverter");
    }

    #[tokio::test]
    async fn set_export_limit_keeps_slew_rate() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/ss/dpel",
            ResponseTemplate::new(200).set_body_json(json!({
                "dynamic_pel_settings": {
                    "enable": false,
                    "export_limit": false,
                    "limit_value_W": 0.0_f64,
                    "slew_rate": 900_i32,
                },
                "filename": "site_settings",
                "version": "00.00.01",
            })),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/ivp/ss/dpel"))
            .respond_with(fixture_response("dpel-set"))
            .mount(&server)
            .await;

        controls_for(&server)
            .set_export_limit(1500.0)
            .await
            .expect("limit is written");

        let body = posted_body(&server).await;
        assert_eq!(
            [
                field(&body, "/dynamic_pel_settings/limit_value_W"),
                field(&body, "/dynamic_pel_settings/enable"),
                field(&body, "/dynamic_pel_settings/export_limit"),
                field(&body, "/dynamic_pel_settings/slew_rate"),
            ],
            [
                &json!(1500.0_f64),
                &json!(true),
                &json!(true),
                &json!(900.0_f64)
            ]
        );
    }

    #[tokio::test]
    async fn export_limit_reports_state() {
        let server = MockServer::start().await;
        mount_get(&server, "/ivp/ss/dpel", fixture_response("dpel-get")).await;

        let state = controls_for(&server)
            .export_limit()
            .await
            .expect("limit reads");

        assert_eq!(
            state,
            ExportLimitState {
                enabled: false,
                limit_w: None
            }
        );
    }

    #[tokio::test]
    async fn pv_limit_percent_disabled_is_100() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/sc/pvlimit",
            ResponseTemplate::new(200)
                .set_body_json(json!({"enable": false, "pv_limit_pct": 40_i32})),
        )
        .await;

        let percent = controls_for(&server)
            .pv_limit_percent()
            .await
            .expect("limit reads");

        assert_eq!(percent, 100);
    }

    #[tokio::test]
    async fn set_pv_limit_enables_the_limit() {
        let server = MockServer::start().await;
        mount_get(&server, "/ivp/sc/pvlimit", fixture_response("pvlimit")).await;
        Mock::given(method("POST"))
            .and(path("/ivp/sc/pvlimit"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;

        controls_for(&server)
            .set_pv_limit(40)
            .await
            .expect("limit is written");

        let body = posted_body(&server).await;
        assert_eq!(
            (field(&body, "/enable"), field(&body, "/pv_limit_pct")),
            (&json!(true), &json!(40_i32))
        );
    }

    #[tokio::test]
    async fn grid_profiles_maps_uuid_selection() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/installer/agf/index.json",
            fixture_response("agf-index-full"),
        )
        .await;

        let profiles = controls_for(&server)
            .grid_profiles()
            .await
            .expect("profiles read");

        assert_eq!(profiles.selected.as_deref(), Some("G99-1-6:2020 UK:1.2.10"));
        assert!(
            profiles
                .available
                .iter()
                .any(|id| id == "G99-1-6:2020 UK:1.2.10")
        );
    }

    #[tokio::test]
    async fn grid_profiles_keeps_a_profile_id_selection() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/installer/agf/index.json",
            fixture_response("agf-index"),
        )
        .await;

        let profiles = controls_for(&server)
            .grid_profiles()
            .await
            .expect("profiles read");

        assert_eq!(
            profiles,
            GridProfiles {
                selected: Some("AUS_A:1.2".to_owned()),
                available: vec!["AUS_A:1.2".to_owned(), "AUS_B:1.2".to_owned()],
            }
        );
    }

    #[tokio::test]
    async fn device_info_from_info_xml() {
        let server = MockServer::start().await;
        mount_get(&server, "/info", fixture_response("info")).await;

        let info = controls_for(&server)
            .device_info()
            .await
            .expect("info reads");

        assert_eq!(
            info,
            DeviceInfo {
                serial: "121212121212".to_owned(),
                firmware: "D8.3.5528".to_owned(),
                model: "IQ Gateway (800-00654-r08)".to_owned(),
            }
        );
    }

    #[tokio::test]
    async fn device_info_without_a_serial_is_a_decode_error() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/info",
            ResponseTemplate::new(200).set_body_string(
                "<envoy_info><device><software>D8</software></device></envoy_info>",
            ),
        )
        .await;

        let err = controls_for(&server)
            .device_info()
            .await
            .expect_err("serial is required");

        assert_eq!(err.to_string(), "could not decode response from /info");
    }
}
