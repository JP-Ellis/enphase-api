//! Commands the bridge accepts.
//!
//! [`parse`] turns a command-topic payload into a [`Command`] and [`apply`]
//! sends it to the gateway.

use core::future::Future;

use anyhow::{Context as _, anyhow};
use enphase_api::limits::LimitMode;
use enphase_api::types::{Percent, PowerState};

use crate::entity::{EntityKey, InverterKey, SiteKey};
use crate::read::{Gateway, Source, number};

/// Attempts for each inverter inside a [`Command::Panels`] command.
const PER_INVERTER_ATTEMPTS: u32 = 2;

/// A control change requested over MQTT.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Switch every microinverter on or off.
    Panels(bool),
    /// Turn the export limit on or off.
    ExportLimitEnabled(bool),
    /// Set the export limit in watts.
    ExportLimit(f64),
    /// Turn the PV limit on or off.
    PvLimitEnabled(bool),
    /// Set the PV limit.
    PvLimit(Percent),
    /// Select a grid profile by id.
    GridProfile(String),
    /// Switch one microinverter on or off.
    InverterPower {
        /// Microinverter serial number.
        serial: String,
        /// Whether the inverter should be on.
        on: bool,
    },
}

/// What a parse needs to know about the gateway.
#[derive(Debug, Clone, Copy)]
pub struct CommandContext<'ctx> {
    /// Largest accepted export limit in watts.
    pub export_limit_max: f64,
    /// Every available grid profile, when known.
    pub grid_profiles: Option<&'ctx [String]>,
    /// Serial numbers of the known microinverters.
    pub inverter_serials: &'ctx [String],
}

/// Parse a switch payload.
///
/// # Arguments
///
/// * `text` - Payload text.
///
/// # Returns
///
/// The state, or `None` when `text` is not `ON`, `OFF`, `TRUE`, `FALSE`, `1`
/// or `0` in any case.
fn parse_switch(text: &str) -> Option<bool> {
    match text.to_ascii_uppercase().as_str() {
        "ON" | "TRUE" | "1" => Some(true),
        "OFF" | "FALSE" | "0" => Some(false),
        _ => None,
    }
}

/// Parse a switch payload or describe why it is invalid.
///
/// # Arguments
///
/// * `text` - Trimmed payload text.
///
/// # Returns
///
/// The state.
///
/// # Errors
///
/// Returns a log message when `text` is not a switch value.
fn switch(text: &str) -> Result<bool, String> {
    parse_switch(text).ok_or_else(|| format!("{text:?} is not a switch value (ON or OFF)"))
}

/// Parse a command for `key`.
///
/// # Arguments
///
/// * `key` - Entity the command topic belongs to.
/// * `payload` - Raw payload bytes.
/// * `ctx` - What the gateway offers.
///
/// # Returns
///
/// The command to apply.
///
/// # Errors
///
/// Returns a log message when the entity takes no commands, the payload is
/// malformed or out of range, the profile is not offered, or the serial is
/// unknown.
#[expect(
    clippy::rest_pattern_accessible_field,
    reason = "the remaining fields play no part"
)]
pub fn parse(key: &EntityKey, payload: &[u8], ctx: &CommandContext<'_>) -> Result<Command, String> {
    let text = core::str::from_utf8(payload)
        .map_err(|_error| "the payload is not UTF-8".to_owned())?
        .trim();
    match *key {
        EntityKey::Site(SiteKey::Panels) => switch(text).map(Command::Panels),
        EntityKey::Site(SiteKey::ExportLimitEnabled) => {
            switch(text).map(Command::ExportLimitEnabled)
        }
        EntityKey::Site(SiteKey::PvLimitEnabled) => switch(text).map(Command::PvLimitEnabled),
        EntityKey::Site(SiteKey::ExportLimit) => {
            let watts: f64 = text
                .parse()
                .map_err(|_error| format!("{text:?} is not a number of watts"))?;
            if watts.is_finite() && (0.0..=ctx.export_limit_max).contains(&watts) {
                Ok(Command::ExportLimit(watts))
            } else {
                Err(format!(
                    "export limit {text:?} is outside 0..={} W",
                    ctx.export_limit_max
                ))
            }
        }
        EntityKey::Site(SiteKey::PvLimit) => text
            .parse::<u8>()
            .map_err(|_error| format!("{text:?} is not a whole percentage"))
            .and_then(|value| Percent::new(value).map_err(|error| error.to_string()))
            .map(Command::PvLimit),
        EntityKey::Site(SiteKey::GridProfile) => {
            if text.is_empty() {
                return Err("the grid profile is empty".to_owned());
            }
            match ctx.grid_profiles {
                Some(profiles) if !profiles.iter().any(|profile| profile == text) => Err(format!(
                    "grid profile {text:?} is not offered by the gateway"
                )),
                Some(_) | None => Ok(Command::GridProfile(text.to_owned())),
            }
        }
        EntityKey::Inverter {
            ref serial,
            key: InverterKey::Power,
        } => {
            if !ctx.inverter_serials.contains(serial) {
                return Err(format!("unknown microinverter {serial:?}"));
            }
            switch(text).map(|on| Command::InverterPower {
                serial: serial.clone(),
                on,
            })
        }
        EntityKey::Site(_) | EntityKey::Inverter { .. } => {
            Err(format!("{} takes no commands", key.path()))
        }
    }
}

/// Run `operation` up to `attempts` times (at least once).
///
/// # Arguments
///
/// * `attempts` - Maximum number of attempts.
/// * `operation` - The operation to run.
///
/// # Returns
///
/// The first success.
///
/// # Errors
///
/// Returns the last attempt's error when every attempt fails.
async fn with_retries<F, Fut>(attempts: u32, operation: F) -> anyhow::Result<()>
where
    F: Fn() -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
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

/// The power state a switch payload asks for.
///
/// # Arguments
///
/// * `on` - Whether the device should be on.
///
/// # Returns
///
/// The matching state.
const fn power_state(on: bool) -> PowerState {
    if on { PowerState::On } else { PowerState::Off }
}

/// Apply `command` to the gateway, retrying the whole command.
///
/// # Arguments
///
/// * `gateway` - The gateway to write to.
/// * `command` - What to change.
/// * `attempts` - Maximum attempts (at least once).
///
/// # Returns
///
/// `Ok` once the gateway accepted every write.
///
/// # Errors
///
/// Returns the last attempt's error, including a refusal to enable a limit
/// the gateway holds no value for and a `Panels` command with no inverters.
pub async fn apply(gateway: &Gateway, command: &Command, attempts: u32) -> anyhow::Result<()> {
    with_retries(attempts, || apply_once(gateway, command)).await
}

/// Apply `command` once.
///
/// # Arguments
///
/// * `gateway` - The gateway to write to.
/// * `command` - What to change.
///
/// # Returns
///
/// `Ok` once the gateway accepted every write.
///
/// # Errors
///
/// Returns the first failing write, or an error when there is nothing to write.
async fn apply_once(gateway: &Gateway, command: &Command) -> anyhow::Result<()> {
    let envoy = &gateway.envoy;
    match *command {
        Command::Panels(on) => {
            if gateway.inverters.is_empty() {
                return Err(match gateway.inverter_list_denied {
                    Some(ref denied) => anyhow!("no inverters to switch: {denied:?}"),
                    None => anyhow!("no inverters to switch"),
                });
            }
            let mut first_error = None;
            for inverter in &gateway.inverters {
                let outcome = with_retries(PER_INVERTER_ATTEMPTS, || async {
                    envoy
                        .inverters()
                        .set_power(inverter.eid(), power_state(on))
                        .await
                        .map_err(anyhow::Error::from)
                })
                .await;
                if let Err(error) = outcome {
                    first_error.get_or_insert(error);
                }
            }
            first_error.map_or(Ok(()), Err)
        }
        Command::InverterPower { ref serial, on } => {
            let inverter = gateway
                .inverters
                .iter()
                .find(|inverter| inverter.serial() == serial)
                .with_context(|| format!("unknown microinverter {serial:?}"))?;
            envoy
                .inverters()
                .set_power(inverter.eid(), power_state(on))
                .await?;
            Ok(())
        }
        Command::ExportLimitEnabled(enable) => {
            let current = envoy.limits().export_limit().await?;
            let next = if enable {
                if current.limit_w().is_none() {
                    return Err(anyhow!(
                        "the gateway holds no export limit value; set export_limit first"
                    ));
                }
                current.with_mode(LimitMode::Export).enabled()
            } else {
                current.disabled()
            };
            envoy.limits().set_export_limit(&next).await?;
            Ok(())
        }
        Command::ExportLimit(watts) => {
            let current = envoy.limits().export_limit().await?;
            envoy
                .limits()
                .set_export_limit(&current.with_limit_w(watts))
                .await?;
            Ok(())
        }
        Command::PvLimitEnabled(enable) => {
            let current = envoy.limits().pv_limit().await?;
            envoy
                .limits()
                .set_pv_limit(&current.with_enabled(enable))
                .await?;
            Ok(())
        }
        Command::PvLimit(pct) => {
            let current = envoy.limits().pv_limit().await?;
            envoy.limits().set_pv_limit(&current.with_pct(pct)).await?;
            Ok(())
        }
        Command::GridProfile(ref id) => {
            envoy.grid_profile().select(id).await?;
            Ok(())
        }
    }
}

/// The `ON`/`OFF` payload for a switch.
///
/// # Arguments
///
/// * `on` - Whether the switch is on.
///
/// # Returns
///
/// `ON` or `OFF`.
fn on_off(on: bool) -> String {
    if on { "ON" } else { "OFF" }.to_owned()
}

impl Command {
    /// Sources to re-read after applying.
    ///
    /// # Returns
    ///
    /// The sources holding the entities this command changes.
    #[must_use]
    #[expect(
        clippy::rest_pattern_accessible_field,
        reason = "the remaining fields play no part"
    )]
    pub const fn sources(&self) -> &'static [Source] {
        match *self {
            Self::Panels(_) | Self::InverterPower { .. } => &[Source::InverterPower],
            Self::ExportLimitEnabled(_) | Self::ExportLimit(_) => &[Source::ExportLimit],
            Self::PvLimitEnabled(_) | Self::PvLimit(_) => &[Source::PvLimit],
            Self::GridProfile(_) => &[Source::GridProfile],
        }
    }

    /// Values to publish when the read-back fails: the commanded state.
    ///
    /// # Arguments
    ///
    /// * `inverter_serials` - Every known microinverter, for `Panels`.
    ///
    /// # Returns
    ///
    /// The entities this command sets and their payloads.
    #[must_use]
    pub fn optimistic(&self, inverter_serials: &[String]) -> Vec<(EntityKey, String)> {
        let inverter_power = |serial: &String, on: bool| {
            (
                EntityKey::Inverter {
                    serial: serial.clone(),
                    key: InverterKey::Power,
                },
                on_off(on),
            )
        };
        match *self {
            Self::Panels(on) => {
                let mut values = vec![(EntityKey::Site(SiteKey::Panels), on_off(on))];
                values.extend(
                    inverter_serials
                        .iter()
                        .map(|serial| inverter_power(serial, on)),
                );
                values
            }
            Self::InverterPower { ref serial, on } => vec![inverter_power(serial, on)],
            Self::ExportLimitEnabled(on) => {
                vec![(EntityKey::Site(SiteKey::ExportLimitEnabled), on_off(on))]
            }
            Self::ExportLimit(watts) => number(watts)
                .map(|payload| (EntityKey::Site(SiteKey::ExportLimit), payload))
                .into_iter()
                .collect(),
            Self::PvLimitEnabled(on) => {
                vec![(EntityKey::Site(SiteKey::PvLimitEnabled), on_off(on))]
            }
            Self::PvLimit(pct) => {
                vec![(EntityKey::Site(SiteKey::PvLimit), pct.get().to_string())]
            }
            Self::GridProfile(ref id) => vec![(EntityKey::Site(SiteKey::GridProfile), id.clone())],
        }
    }
}

#[cfg(test)]
mod tests {
    use enphase_api::types::Percent;
    use pretty_assertions::assert_eq;
    use rstest::rstest;
    use serde_json::{Value, json};
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::command::{Command, CommandContext, apply, parse};
    use crate::entity::EntityKey;
    use crate::read::enumerate;
    use crate::test_support::{envoy_for, fixture_response, mount_fixture_set, mount_get};

    /// Serial of the fixture gateway's only microinverter.
    const SERIAL: &str = "482212345678";

    /// A percentage known to be in range.
    ///
    /// # Arguments
    ///
    /// * `value` - The percentage.
    ///
    /// # Returns
    ///
    /// The percentage.
    ///
    /// # Panics
    ///
    /// Panics when `value` is over 100.
    fn percent(value: u8) -> Percent {
        Percent::new(value).expect("percent is in range")
    }

    #[rstest]
    #[case::panels_on("panels", "on", Some(Command::Panels(true)))]
    #[case::panels_zero("panels", "0", Some(Command::Panels(false)))]
    #[case::panels_trimmed("panels", " True\n", Some(Command::Panels(true)))]
    #[case::panels_maybe("panels", "maybe", None)]
    #[case::export_enabled(
        "export_limit_enabled",
        "OFF",
        Some(Command::ExportLimitEnabled(false))
    )]
    #[case::pv_enabled("pv_limit_enabled", "1", Some(Command::PvLimitEnabled(true)))]
    #[case::export_max("export_limit", "5000", Some(Command::ExportLimit(5000.0)))]
    #[case::export_over("export_limit", "5001", None)]
    #[case::export_negative("export_limit", "-1", None)]
    #[case::export_nan("export_limit", "nan", None)]
    #[case::export_inf("export_limit", "inf", None)]
    #[case::pv_over("pv_limit", "101", None)]
    #[case::pv_fraction("pv_limit", "50.5", None)]
    #[case::pv_ok("pv_limit", "50", Some(Command::PvLimit(percent(50))))]
    #[case::profile_known(
        "grid_profile",
        "AUS_B:1.2",
        Some(Command::GridProfile("AUS_B:1.2".to_owned()))
    )]
    #[case::profile_unknown("grid_profile", "NZ:1.0", None)]
    #[case::profile_blank("grid_profile", "  ", None)]
    #[case::inverter_known(
        "inverter/482212345678/power",
        "OFF",
        Some(Command::InverterPower { serial: SERIAL.to_owned(), on: false })
    )]
    #[case::inverter_unknown("inverter/999/power", "OFF", None)]
    #[case::sensor("production_power", "1", None)]
    fn parses_commands(
        #[case] topic: &str,
        #[case] payload: &str,
        #[case] expected: Option<Command>,
    ) {
        let profiles = ["AUS_A:1.2".to_owned(), "AUS_B:1.2".to_owned()];
        let serials = [SERIAL.to_owned()];
        let ctx = CommandContext {
            export_limit_max: 5000.0,
            grid_profiles: Some(&profiles),
            inverter_serials: &serials,
        };
        let key = EntityKey::from_path(topic).expect("topic names an entity");

        let parsed = parse(&key, payload.as_bytes(), &ctx);

        assert_eq!(parsed.ok(), expected);
    }

    #[test]
    fn unknown_profile_list_accepts_any_profile() {
        let ctx = CommandContext {
            export_limit_max: 5000.0,
            grid_profiles: None,
            inverter_serials: &[],
        };
        let key = EntityKey::from_path("grid_profile").expect("entity exists");

        let parsed = parse(&key, b"NZ:1.0", &ctx);

        assert_eq!(parsed, Ok(Command::GridProfile("NZ:1.0".to_owned())));
    }

    /// Answer one write whose body contains `body` with the `reply` fixture.
    ///
    /// # Arguments
    ///
    /// * `server` - Mock gateway.
    /// * `verb` - HTTP method of the write.
    /// * `route` - Path of the write.
    /// * `reply` - Fixture to answer with.
    /// * `body` - JSON the request body must contain.
    async fn mount_write(server: &MockServer, verb: &str, route: &str, reply: &str, body: Value) {
        Mock::given(method(verb))
            .and(path(route))
            .and(body_partial_json(body))
            .respond_with(fixture_response(reply))
            .expect(1)
            .mount(server)
            .await;
    }

    #[rstest]
    #[case::export_off(
        Command::ExportLimitEnabled(false),
        "POST", "/ivp/ss/dpel", "dpel-set",
        json!({"dynamic_pel_settings": {"enable": false}}),
        None
    )]
    #[case::export_on_with_stored_value(
        Command::ExportLimitEnabled(true),
        "POST", "/ivp/ss/dpel", "dpel-set",
        json!({
            "dynamic_pel_settings": {
                "enable": true,
                "export_limit": true,
                "limit_value_W": 2500.0_f64,
                "enable_dynamic_limiting": false,
            },
            "filename": "site_settings",
            "version": "00.00.01",
        }),
        Some(r#"{"dynamic_pel_settings":{"enable":false,"export_limit":false,"limit_value_W":2500.0},"filename":"site_settings","version":"00.00.01"}"#)
    )]
    #[case::export_limit(
        Command::ExportLimit(3000.0),
        "POST", "/ivp/ss/dpel", "dpel-set",
        json!({"dynamic_pel_settings": {"limit_value_W": 3000.0_f64, "enable": false}}),
        None
    )]
    #[case::pv_limit(
        Command::PvLimit(percent(50)),
        "POST", "/ivp/sc/pvlimit", "dpel-set",
        json!({"pv_limit_pct": 50_u8, "enable": false}),
        None
    )]
    #[case::pv_enabled(
        Command::PvLimitEnabled(true),
        "POST", "/ivp/sc/pvlimit", "dpel-set",
        json!({"pv_limit_pct": 100_u8, "enable": true}),
        None
    )]
    #[case::inverter_off(
        Command::InverterPower { serial: SERIAL.to_owned(), on: false },
        "PUT", "/ivp/mod/553648384/mode/power", "set-power-on",
        json!({"length": 1_u8, "arr": [1_u8]}),
        None
    )]
    #[case::panels_on(
        Command::Panels(true),
        "PUT", "/ivp/mod/553648384/mode/power", "set-power-on",
        json!({"length": 1_u8, "arr": [0_u8]}),
        None
    )]
    #[case::grid_profile(
        Command::GridProfile("AUS_B:1.2".to_owned()),
        "PUT", "/installer/agf/set_profile.json", "agf-set-profile",
        json!({"selected_profile": "AUS_B:1.2"}),
        None
    )]
    #[tokio::test]
    async fn applies_commands(
        #[case] command: Command,
        #[case] verb: &str,
        #[case] route: &str,
        #[case] reply: &str,
        #[case] body: Value,
        #[case] dpel: Option<&str>,
    ) {
        let server = MockServer::start().await;
        mount_write(&server, verb, route, reply, body).await;
        if let Some(stored) = dpel {
            let response = ResponseTemplate::new(200).set_body_string(stored);
            mount_get(&server, "/ivp/ss/dpel", response).await;
        }
        mount_fixture_set(&server).await;
        let gateway = enumerate(envoy_for(&server))
            .await
            .expect("gateway enumerates");

        let applied = apply(&gateway, &command, 1).await;

        assert!(applied.is_ok(), "{applied:?}");
    }

    #[tokio::test]
    async fn enabling_export_limit_without_stored_value_writes_nothing() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/ivp/ss/dpel"))
            .respond_with(fixture_response("dpel-set"))
            .expect(0)
            .mount(&server)
            .await;
        mount_fixture_set(&server).await;
        let gateway = enumerate(envoy_for(&server))
            .await
            .expect("gateway enumerates");

        let applied = apply(&gateway, &Command::ExportLimitEnabled(true), 1).await;

        assert!(applied.is_err());
    }

    #[tokio::test]
    async fn panels_without_an_inverter_list_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ivp/mod"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        mount_fixture_set(&server).await;
        let gateway = enumerate(envoy_for(&server))
            .await
            .expect("gateway enumerates");

        let applied = apply(&gateway, &Command::Panels(true), 1).await;

        assert!(applied.is_err());
    }

    #[tokio::test]
    async fn apply_retries_then_succeeds() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/ivp/sc/pvlimit"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/ivp/sc/pvlimit"))
            .respond_with(fixture_response("dpel-set"))
            .expect(1)
            .mount(&server)
            .await;
        mount_fixture_set(&server).await;
        let gateway = enumerate(envoy_for(&server))
            .await
            .expect("gateway enumerates");

        let applied = apply(&gateway, &Command::PvLimit(percent(50)), 2).await;

        assert!(applied.is_ok(), "{applied:?}");
    }
}
