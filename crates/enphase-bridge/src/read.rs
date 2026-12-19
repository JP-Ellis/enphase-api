//! Reading the gateway.
//!
//! Each [`Source`] is a group of entities served by one or more gateway calls.
//! [`read`] runs the requested sources and maps every entity to a
//! [`Reading`], so one failing call leaves the other sources intact.

use alloc::collections::BTreeMap;

use enphase_api::Envoy;
use enphase_api::inverters::Inverter;
use enphase_api::limits::LimitMode;
use enphase_api::reqwest::StatusCode;
use enphase_api::telemetry::{Measurements, Source as TelemetrySource, SourceType};
use enphase_api::types::{DeviceEid, MeasurementType, MeterEid, PowerState};

use tracing::warn;

use crate::entity::{EntityKey, InverterKey, SiteKey};

/// What the bridge enumerated at startup.
#[derive(Debug, Clone)]
pub struct Gateway {
    /// Client for the gateway.
    pub envoy: Envoy,
    /// Microinverters, fixed for the life of the process.
    ///
    /// Empty when the gateway refused the inverter list; see
    /// [`Gateway::inverter_list_denied`].
    pub inverters: Vec<Inverter>,
    /// Set when the gateway answered 401 or 403 to the inverter list (an owner
    /// token on an installer-only endpoint).
    pub inverter_list_denied: Option<ReadError>,
    /// The gateway's own record, which switches production for the whole
    /// system, or why `production` cannot be read.
    pub production_switch: Result<DeviceEid, ReadError>,
    /// The net-consumption meter, if the gateway has one.
    pub net_meter: Option<MeterEid>,
}

/// Identity of the gateway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayInfo {
    /// Gateway serial number.
    pub serial: String,
    /// Firmware version.
    pub firmware: String,
    /// Part number, when reported.
    pub part_number: Option<String>,
}

/// A group of entities read by one or more gateway calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `export_limit_enabled` and `export_limit`.
    ExportLimit,
    /// `pv_limit_enabled` and `pv_limit`.
    PvLimit,
    /// `grid_profile` and the profile list.
    GridProfile,
    /// `production` and every `inverter/<serial>/power`.
    InverterPower,
    /// Production, consumption and grid power and energy.
    Production,
    /// Every `inverter/<serial>/output`.
    InverterOutput,
    /// `grid_import_energy` and `grid_export_energy`.
    GridMeter,
}

/// Every source.
pub const ALL_SOURCES: &[Source] = &[
    Source::ExportLimit,
    Source::PvLimit,
    Source::GridProfile,
    Source::InverterPower,
    Source::Production,
    Source::InverterOutput,
    Source::GridMeter,
];

/// Why an entity could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReadError {
    /// No response: counts toward the entity's failure threshold.
    Unreachable(String),
    /// Credentials refused: entity offline now.
    Denied(String),
    /// The gateway lacks the hardware: entity offline, value unknown.
    Unsupported,
    /// Anything else: counts toward the entity's failure threshold only.
    Failed(String),
}

/// A payload (`None` publishes as unknown) or why it could not be read.
pub type Reading = Result<Option<String>, ReadError>;

/// The result of reading some sources.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Readings {
    /// One reading per entity of the requested sources.
    pub values: BTreeMap<EntityKey, Reading>,
    /// Every available grid profile, when the profile list was read.
    pub grid_profiles: Option<Vec<String>>,
    /// Whether the gateway answered: `None` when no request reached the
    /// network, `Some(false)` when every request got no response, and
    /// `Some(true)` when at least one got an HTTP response.
    pub responded: Option<bool>,
}

/// Read the gateway's identity.
///
/// # Arguments
///
/// * `envoy` - Client for the gateway.
///
/// # Returns
///
/// The serial, firmware and part number.
///
/// # Errors
///
/// Returns an error when `/info` cannot be read or has no serial.
#[inline]
pub async fn gateway_info(envoy: &Envoy) -> anyhow::Result<GatewayInfo> {
    let info = envoy.system().info().await?;
    let serial = info
        .serial
        .ok_or_else(|| anyhow::anyhow!("/info did not report a serial number"))?;
    Ok(GatewayInfo {
        serial,
        firmware: info
            .software_version
            .unwrap_or_else(|| "unknown".to_owned()),
        part_number: info.part_number,
    })
}

/// List the microinverters and find the system production switch and the
/// net-consumption meter.
///
/// A 401 or 403 on the inverter list is logged and recorded in
/// `Gateway::inverter_list_denied` with no inverters. A 401 or 403 on the
/// production switch, or a device list without one, is logged and recorded in
/// `Gateway::production_switch`. A 401 or 403 on the meter list is logged and
/// leaves `net_meter` unset. Every other error propagates.
///
/// # Arguments
///
/// * `envoy` - Client for the gateway.
///
/// # Returns
///
/// The gateway with its inverters, production switch and net meter.
///
/// # Errors
///
/// Returns an error when a lookup fails for any reason other than a 401 or
/// 403 status, including token-provider failures.
#[inline]
pub async fn enumerate(envoy: Envoy) -> anyhow::Result<Gateway> {
    let (inverters, inverter_list_denied) = match envoy.inverters().list().await {
        Ok(inverters) => (inverters, None),
        Err(error) if is_denied_status(&error) => {
            warn!(%error, "the gateway refused the inverter list; inverters will be unavailable");
            (Vec::new(), Some(classify(&error)))
        }
        Err(error) => return Err(error.into()),
    };
    let production_switch = production_switch(&envoy).await?;
    let meters = match envoy.meters().list().await {
        Ok(meters) => meters,
        Err(error) if is_denied_status(&error) => {
            warn!(%error, "the gateway refused the meter list; grid energy will be unavailable");
            Vec::new()
        }
        Err(error) => return Err(error.into()),
    };
    let net_meter = meters
        .iter()
        .find(|meter| meter.measurement_type == Some(MeasurementType::NetConsumption))
        .and_then(|meter| meter.eid);
    Ok(Gateway {
        envoy,
        inverters,
        inverter_list_denied,
        production_switch,
        net_meter,
    })
}

/// Find the gateway record that switches production for the whole system.
///
/// # Arguments
///
/// * `envoy` - Client for the gateway.
///
/// # Returns
///
/// The record, [`ReadError::Denied`] after a 401 or 403, or
/// [`ReadError::Unsupported`] when the device list holds no gateway record.
///
/// # Errors
///
/// Returns every other lookup failure, including token-provider failures.
#[expect(
    clippy::rest_pattern_accessible_field,
    reason = "conflicts with unneeded_field_pattern"
)]
async fn production_switch(envoy: &Envoy) -> anyhow::Result<Result<DeviceEid, ReadError>> {
    match envoy.inverters().gateway_eid().await {
        Ok(eid) => Ok(Ok(eid)),
        Err(error) if is_denied_status(&error) => {
            warn!(%error, "the gateway refused the device list; production will be unavailable");
            Ok(Err(classify(&error)))
        }
        Err(error @ enphase_api::Error::Decode { .. }) => {
            warn!(%error, "the gateway lists no production switch; production will be unavailable");
            Ok(Err(ReadError::Unsupported))
        }
        Err(error) => Err(error.into()),
    }
}

/// Whether `error` is an HTTP 401 or 403 from the gateway.
///
/// # Arguments
///
/// * `error` - Error from a gateway call.
///
/// # Returns
///
/// `true` for a refused request, `false` for token-provider and other errors.
#[expect(
    clippy::rest_pattern_accessible_field,
    reason = "conflicts with unneeded_field_pattern"
)]
fn is_denied_status(error: &enphase_api::Error) -> bool {
    matches!(
        *error,
        enphase_api::Error::Status { status, .. }
            if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN
    )
}

/// Read `sources` and map each to its entities' readings.
///
/// # Arguments
///
/// * `gateway` - The enumerated gateway.
/// * `sources` - Sources to read.
///
/// # Returns
///
/// A reading for every entity of every requested source, and whether the
/// gateway responded to any request.
#[inline]
pub async fn read(gateway: &Gateway, sources: &[Source]) -> Readings {
    let wants = |source: Source| sources.contains(&source);
    let parts = tokio::join!(
        gated(
            wants(Source::ExportLimit),
            read_export_limit(&gateway.envoy)
        ),
        gated(wants(Source::PvLimit), read_pv_limit(&gateway.envoy)),
        gated(
            wants(Source::GridProfile),
            read_grid_profile(&gateway.envoy)
        ),
        gated(wants(Source::InverterPower), read_inverter_power(gateway)),
        gated(wants(Source::Production), read_production(&gateway.envoy)),
        gated(wants(Source::InverterOutput), read_inverter_output(gateway)),
        gated(wants(Source::GridMeter), read_grid_meter(gateway)),
    );
    let mut readings = Readings::default();
    for part in [
        parts.0, parts.1, parts.2, parts.3, parts.4, parts.5, parts.6,
    ] {
        readings.values.extend(part.values);
        readings.note(part.responded);
        if part.grid_profiles.is_some() {
            readings.grid_profiles = part.grid_profiles;
        }
    }
    readings
}

/// Classify a core error.
///
/// # Arguments
///
/// * `error` - Error from a gateway call.
///
/// # Returns
///
/// [`ReadError::Denied`] for refused credentials, [`ReadError::Unreachable`]
/// when the request got no response, otherwise [`ReadError::Failed`].
pub fn classify(error: &enphase_api::Error) -> ReadError {
    if error.is_auth() {
        return ReadError::Denied(error.to_string());
    }
    if let enphase_api::Error::Transport(ref transport) = *error
        && (transport.is_connect() || transport.is_timeout() || transport.is_request())
    {
        return ReadError::Unreachable(error.to_string());
    }
    ReadError::Failed(error.to_string())
}

/// Whether a failed call got a response from the gateway.
///
/// # Arguments
///
/// * `error` - Error from a gateway call.
///
/// # Returns
///
/// `Some(true)` for an HTTP response (any status, or a body that failed to
/// decode), `Some(false)` for a request that got no response, and `None` when
/// the call failed before any request, such as a token-provider error.
#[expect(
    clippy::rest_pattern_accessible_field,
    reason = "conflicts with unneeded_field_pattern"
)]
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the core error is non-exhaustive; the rest make no request"
)]
fn responded(error: &enphase_api::Error) -> Option<bool> {
    match *error {
        enphase_api::Error::Status { .. }
        | enphase_api::Error::Decode { .. }
        | enphase_api::Error::Rejected { .. } => Some(true),
        enphase_api::Error::Transport(_) => {
            Some(!matches!(classify(error), ReadError::Unreachable(_)))
        }
        _ => None,
    }
}

// MARK: Formatting

/// Format a number with up to three decimals and no trailing zeros.
///
/// # Arguments
///
/// * `number` - Value to format.
///
/// # Returns
///
/// The payload, or `None` when `number` is not finite.
pub(crate) fn number(number: f64) -> Option<String> {
    if !number.is_finite() {
        return None;
    }
    let fixed = format!("{number:.3}");
    let trimmed = fixed.trim_end_matches('0').trim_end_matches('.');
    Some(if trimmed == "-0" { "0" } else { trimmed }.to_owned())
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

// MARK: Sources

/// Run `read` when `wanted`, otherwise produce nothing.
///
/// # Arguments
///
/// * `wanted` - Whether the source was requested.
/// * `read` - The read to run.
///
/// # Returns
///
/// The readings, or an empty set.
async fn gated(wanted: bool, read: impl Future<Output = Readings>) -> Readings {
    if wanted {
        read.await
    } else {
        Readings::default()
    }
}

impl Readings {
    /// Fold one call's outcome into [`Readings::responded`].
    ///
    /// # Arguments
    ///
    /// * `responded` - Whether the call got a response, or `None` when it made
    ///   no request.
    fn note(&mut self, responded: Option<bool>) {
        self.responded = match (self.responded, responded) {
            (None, outcome) | (outcome, None) => outcome,
            (Some(before), Some(now)) => Some(before || now),
        };
    }

    /// Record a call that the gateway answered successfully.
    fn answered(&mut self) {
        self.note(Some(true));
    }

    /// Record a failed call and classify its error.
    ///
    /// # Arguments
    ///
    /// * `error` - The core error.
    ///
    /// # Returns
    ///
    /// The classified error.
    fn call_failed(&mut self, error: &enphase_api::Error) -> ReadError {
        self.note(responded(error));
        classify(error)
    }

    /// Record the reading for a site entity.
    ///
    /// # Arguments
    ///
    /// * `key` - The entity.
    /// * `reading` - Its reading.
    fn site(&mut self, key: SiteKey, reading: Reading) {
        self.values.insert(EntityKey::Site(key), reading);
    }

    /// Record the failed call and its error for every site entity in `keys`.
    ///
    /// # Arguments
    ///
    /// * `keys` - The entities whose call failed.
    /// * `error` - The core error.
    fn site_failed(&mut self, keys: &[SiteKey], error: &enphase_api::Error) {
        let classified = self.call_failed(error);
        for &key in keys {
            self.site(key, Err(classified.clone()));
        }
    }

    /// Record the reading for a microinverter entity.
    ///
    /// # Arguments
    ///
    /// * `serial` - The microinverter serial.
    /// * `key` - Which of its entities.
    /// * `reading` - Its reading.
    fn inverter(&mut self, serial: &str, key: InverterKey, reading: Reading) {
        self.values.insert(
            EntityKey::Inverter {
                serial: serial.to_owned(),
                key,
            },
            reading,
        );
    }
}

/// Read the export limit.
///
/// # Arguments
///
/// * `envoy` - Client for the gateway.
///
/// # Returns
///
/// `export_limit_enabled` and `export_limit`.
async fn read_export_limit(envoy: &Envoy) -> Readings {
    let mut out = Readings::default();
    match envoy.limits().export_limit().await {
        Ok(limit) => {
            out.answered();
            let enforced = limit.is_enabled() && limit.mode() == LimitMode::Export;
            out.site(SiteKey::ExportLimitEnabled, Ok(Some(on_off(enforced))));
            out.site(SiteKey::ExportLimit, Ok(limit.limit_w().and_then(number)));
        }
        Err(error) => out.site_failed(&[SiteKey::ExportLimitEnabled, SiteKey::ExportLimit], &error),
    }
    out
}

/// Read the PV limit.
///
/// # Arguments
///
/// * `envoy` - Client for the gateway.
///
/// # Returns
///
/// `pv_limit_enabled` and `pv_limit`.
async fn read_pv_limit(envoy: &Envoy) -> Readings {
    let mut out = Readings::default();
    match envoy.limits().pv_limit().await {
        Ok(limit) => {
            out.answered();
            out.site(
                SiteKey::PvLimitEnabled,
                Ok(Some(on_off(limit.is_enabled()))),
            );
            out.site(SiteKey::PvLimit, Ok(Some(limit.pct().get().to_string())));
        }
        Err(error) => out.site_failed(&[SiteKey::PvLimitEnabled, SiteKey::PvLimit], &error),
    }
    out
}

/// Read the grid profile.
///
/// `grid_profile` is published as the selected profile's `profile_id`, the
/// form the options list and the select command use. Gateways name the
/// selection in `selected_profile_id` either by that id or by the profile's
/// `uuid`, so it is matched against both.
///
/// # Arguments
///
/// * `envoy` - Client for the gateway.
///
/// # Returns
///
/// `grid_profile` and the profile list.
async fn read_grid_profile(envoy: &Envoy) -> Readings {
    let mut out = Readings::default();
    match envoy.grid_profile().list().await {
        Ok(index) => {
            out.answered();
            let selected = index.selected_profile_id.as_deref().and_then(|wanted| {
                index
                    .profiles
                    .iter()
                    .find(|profile| {
                        profile.profile_id.as_deref() == Some(wanted)
                            || profile.uuid.as_deref() == Some(wanted)
                    })
                    .and_then(|profile| profile.profile_id.clone())
            });
            out.site(SiteKey::GridProfile, Ok(selected));
            out.grid_profiles = Some(
                index
                    .profiles
                    .into_iter()
                    .filter_map(|profile| profile.profile_id)
                    .collect(),
            );
        }
        Err(error) => out.site_failed(&[SiteKey::GridProfile], &error),
    }
    out
}

/// Read the system production switch and every microinverter's power state.
///
/// After the first request that gets no response, the remaining switches
/// take the same error without a request of their own.
///
/// # Arguments
///
/// * `gateway` - The enumerated gateway.
///
/// # Returns
///
/// `production` and each `inverter/<serial>/power`.
async fn read_inverter_power(gateway: &Gateway) -> Readings {
    let mut out = Readings::default();
    let mut unreachable: Option<ReadError> = None;
    let production = match gateway.production_switch {
        Ok(eid) => match gateway.envoy.inverters().power(eid).await {
            Ok(state) => {
                out.answered();
                Ok(Some(on_off(state == PowerState::On)))
            }
            Err(error) => {
                let classified = out.call_failed(&error);
                if matches!(classified, ReadError::Unreachable(_)) {
                    unreachable = Some(classified.clone());
                }
                Err(classified)
            }
        },
        Err(ref error) => Err(error.clone()),
    };
    out.site(SiteKey::Production, production);
    for inverter in &gateway.inverters {
        if let Some(ref error) = unreachable {
            out.inverter(inverter.serial(), InverterKey::Power, Err(error.clone()));
            continue;
        }
        match gateway.envoy.inverters().power(inverter.eid()).await {
            Ok(state) => {
                out.answered();
                out.inverter(
                    inverter.serial(),
                    InverterKey::Power,
                    Ok(Some(on_off(state == PowerState::On))),
                );
            }
            Err(error) => {
                let classified = out.call_failed(&error);
                if matches!(classified, ReadError::Unreachable(_)) {
                    unreachable = Some(classified.clone());
                }
                out.inverter(inverter.serial(), InverterKey::Power, Err(classified));
            }
        }
    }
    out
}

/// Read production, consumption and grid power and energy.
///
/// # Arguments
///
/// * `envoy` - Client for the gateway.
///
/// # Returns
///
/// The five telemetry entities; one with no matching entry is unsupported.
async fn read_production(envoy: &Envoy) -> Readings {
    let mut out = Readings::default();
    let report = match envoy.telemetry().production().await {
        Ok(report) => {
            out.answered();
            report
        }
        Err(error) => {
            out.site_failed(
                &[
                    SiteKey::ProductionPower,
                    SiteKey::ProductionEnergy,
                    SiteKey::ConsumptionPower,
                    SiteKey::ConsumptionEnergy,
                    SiteKey::GridPower,
                ],
                &error,
            );
            return out;
        }
    };
    let production = report
        .production
        .iter()
        .find(|source| {
            source.kind == Some(SourceType::Eim) && source.active_count.is_some_and(|n| n > 0)
        })
        .or_else(|| {
            report
                .production
                .iter()
                .find(|source| source.kind == Some(SourceType::Inverters))
        });
    let consumption = |kind: MeasurementType| {
        report
            .consumption
            .iter()
            .find(|source| source.measurement_type == Some(kind.clone()))
    };
    let total = consumption(MeasurementType::TotalConsumption);
    let net = consumption(MeasurementType::NetConsumption);
    out.site(SiteKey::ProductionPower, measured(production, |m| m.w_now));
    out.site(
        SiteKey::ProductionEnergy,
        measured(production, |m| m.wh_lifetime),
    );
    out.site(SiteKey::ConsumptionPower, measured(total, |m| m.w_now));
    out.site(
        SiteKey::ConsumptionEnergy,
        measured(total, |m| m.wh_lifetime),
    );
    out.site(SiteKey::GridPower, measured(net, |m| m.w_now));
    out
}

/// Read one figure of a telemetry entry.
///
/// # Arguments
///
/// * `source` - The entry, if the gateway reported one.
/// * `pick` - Selects the figure.
///
/// # Returns
///
/// The payload, or [`ReadError::Unsupported`] without an entry.
fn measured(source: Option<&TelemetrySource>, pick: fn(&Measurements) -> Option<f64>) -> Reading {
    source.map_or(Err(ReadError::Unsupported), |entry| {
        Ok(pick(&entry.totals).and_then(number))
    })
}

/// Read every microinverter's output.
///
/// # Arguments
///
/// * `gateway` - The enumerated gateway.
///
/// # Returns
///
/// Each `inverter/<serial>/output`.
async fn read_inverter_output(gateway: &Gateway) -> Readings {
    let mut out = Readings::default();
    match gateway.envoy.telemetry().inverter_output().await {
        Ok(reported) => {
            out.answered();
            for inverter in &gateway.inverters {
                let reading = reported
                    .iter()
                    .find(|entry| entry.serial_number.as_deref() == Some(inverter.serial()))
                    .map_or_else(
                        || Err(ReadError::Failed("not reported".to_owned())),
                        |entry| Ok(entry.last_report_watts.map(|watts| watts.to_string())),
                    );
                out.inverter(inverter.serial(), InverterKey::Output, reading);
            }
        }
        Err(error) => {
            let classified = out.call_failed(&error);
            for inverter in &gateway.inverters {
                out.inverter(
                    inverter.serial(),
                    InverterKey::Output,
                    Err(classified.clone()),
                );
            }
        }
    }
    out
}

/// Read the net-consumption meter's lifetime energy.
///
/// # Arguments
///
/// * `gateway` - The enumerated gateway.
///
/// # Returns
///
/// `grid_import_energy` and `grid_export_energy`.
async fn read_grid_meter(gateway: &Gateway) -> Readings {
    let mut out = Readings::default();
    let keys = [SiteKey::GridImportEnergy, SiteKey::GridExportEnergy];
    let Some(net_meter) = gateway.net_meter else {
        for key in keys {
            out.site(key, Err(ReadError::Unsupported));
        }
        return out;
    };
    match gateway.envoy.meters().readings().await {
        Ok(readings) => {
            out.answered();
            match readings.iter().find(|entry| entry.eid == Some(net_meter)) {
                Some(entry) => {
                    out.site(
                        SiteKey::GridImportEnergy,
                        Ok(entry.values.act_energy_dlvd.and_then(number)),
                    );
                    out.site(
                        SiteKey::GridExportEnergy,
                        Ok(entry.values.act_energy_rcvd.and_then(number)),
                    );
                }
                None => {
                    for key in keys {
                        out.site(key, Err(ReadError::Failed("not reported".to_owned())));
                    }
                }
            }
        }
        Err(error) => out.site_failed(&keys, &error),
    }
    out
}

#[cfg(test)]
mod tests {
    use core::pin::Pin;
    use std::time::UNIX_EPOCH;

    use enphase_api::auth::TokenProvider;
    use enphase_api::{Envoy, Token};
    use pretty_assertions::assert_eq;
    use rstest::rstest;
    use wiremock::MockServer;
    use wiremock::ResponseTemplate;

    use crate::entity::{EntityKey, InverterKey, SiteKey};
    use crate::read::{
        ALL_SOURCES, Gateway, ReadError, Reading, Source, enumerate, gateway_info, read,
    };
    use crate::test_support::{envoy_for, fixture_response, mount_fixture_set, mount_get};

    /// Shorthand for a site entity key.
    ///
    /// # Arguments
    ///
    /// * `key` - The site entity.
    ///
    /// # Returns
    ///
    /// The entity key.
    fn site(key: SiteKey) -> EntityKey {
        EntityKey::Site(key)
    }

    /// A readable payload.
    ///
    /// # Arguments
    ///
    /// * `payload` - Payload text.
    ///
    /// # Returns
    ///
    /// The successful reading.
    #[expect(clippy::unnecessary_wraps, reason = "builds the expected `Reading`")]
    fn value(payload: &str) -> Reading {
        Ok(Some(payload.to_owned()))
    }

    /// A gateway with no inverters and no net meter.
    ///
    /// # Arguments
    ///
    /// * `envoy` - Client for the gateway.
    ///
    /// # Returns
    ///
    /// The gateway.
    fn bare_gateway(envoy: Envoy) -> Gateway {
        Gateway {
            envoy,
            inverters: Vec::new(),
            inverter_list_denied: None,
            production_switch: Err(ReadError::Unsupported),
            net_meter: None,
        }
    }

    #[tokio::test]
    async fn reads_every_entity_from_fixtures() {
        let server = MockServer::start().await;
        mount_fixture_set(&server).await;
        let envoy = envoy_for(&server);

        let info = gateway_info(&envoy).await.expect("info is readable");
        let gateway = enumerate(envoy).await.expect("gateway enumerates");
        let readings = Box::pin(read(&gateway, ALL_SOURCES)).await;

        assert_eq!(info.serial, "121212121212");
        assert_eq!(info.firmware, "D8.3.5528");
        assert_eq!(info.part_number.as_deref(), Some("800-00654-r08"));
        assert_eq!(
            readings.grid_profiles,
            Some(vec!["AUS_A:1.2".to_owned(), "AUS_B:1.2".to_owned()])
        );

        let serial = "482212345678".to_owned();
        let expected = [
            (site(SiteKey::Production), value("ON")),
            (
                EntityKey::Inverter {
                    serial: serial.clone(),
                    key: InverterKey::Power,
                },
                value("ON"),
            ),
            (
                EntityKey::Inverter {
                    serial,
                    key: InverterKey::Output,
                },
                Err(ReadError::Failed("not reported".to_owned())),
            ),
            (site(SiteKey::ExportLimitEnabled), value("OFF")),
            (site(SiteKey::ExportLimit), Ok(None)),
            (site(SiteKey::PvLimitEnabled), value("OFF")),
            (site(SiteKey::PvLimit), value("100")),
            (site(SiteKey::GridProfile), value("AUS_A:1.2")),
            (site(SiteKey::ProductionPower), value("2297.147")),
            (site(SiteKey::ProductionEnergy), value("23658724.506")),
            (site(SiteKey::ConsumptionPower), value("2286.187")),
            (site(SiteKey::ConsumptionEnergy), value("34810518.045")),
            (site(SiteKey::GridPower), value("-10.96")),
            (site(SiteKey::GridImportEnergy), value("18397276.802")),
            (site(SiteKey::GridExportEnergy), value("7245483.275")),
        ];
        assert_eq!(readings.values.len(), expected.len());
        for (key, reading) in expected {
            assert_eq!(readings.values.get(&key), Some(&reading), "{}", key.path());
        }
    }

    #[tokio::test]
    async fn production_falls_back_to_inverters_without_a_meter() {
        let server = MockServer::start().await;
        let body = r#"{"production":[{"type":"inverters","activeCount":3,"wNow":5312,"whLifetime":18328071}],"consumption":[]}"#;
        mount_get(
            &server,
            "/production.json",
            ResponseTemplate::new(200).set_body_string(body),
        )
        .await;
        let gateway = bare_gateway(envoy_for(&server));

        let readings = Box::pin(read(&gateway, &[Source::Production])).await;

        let get = |key: SiteKey| readings.values.get(&site(key)).cloned();
        assert_eq!(get(SiteKey::ProductionPower), Some(value("5312")));
        assert_eq!(get(SiteKey::ProductionEnergy), Some(value("18328071")));
        assert_eq!(
            get(SiteKey::ConsumptionPower),
            Some(Err(ReadError::Unsupported))
        );
        assert_eq!(get(SiteKey::GridPower), Some(Err(ReadError::Unsupported)));
    }

    #[rstest]
    #[case::selected_by_uuid("65ee7b6d9a14be0071600b51", Some("AUS_A:1.3.9"))]
    #[case::selected_by_profile_id("AUS_A:1.3.9", Some("AUS_A:1.3.9"))]
    #[case::selected_profile_not_listed("0123456789abcdef01234567", None)]
    #[tokio::test]
    async fn grid_profile_is_published_as_a_profile_id(
        #[case] selected_profile_id: &str,
        #[case] expected: Option<&str>,
    ) {
        let server = MockServer::start().await;
        let body = serde_json::json!({
            "selected_profile": "AUS_A:1.3.9",
            "selected_profile_id": selected_profile_id,
            "profiles": [
                {"profile_id": "UK:1.2.10", "uuid": "5f1502420508ca60028f5b74"},
                {"profile_id": "AUS_A:1.3.9", "uuid": "65ee7b6d9a14be0071600b51"},
            ],
        });
        mount_get(
            &server,
            "/installer/agf/index.json",
            ResponseTemplate::new(200).set_body_json(body),
        )
        .await;
        let gateway = bare_gateway(envoy_for(&server));

        let readings = Box::pin(read(&gateway, &[Source::GridProfile])).await;

        assert_eq!(
            readings.values.get(&site(SiteKey::GridProfile)).cloned(),
            Some(Ok(expected.map(str::to_owned)))
        );
        assert_eq!(
            readings.grid_profiles,
            Some(vec!["UK:1.2.10".to_owned(), "AUS_A:1.3.9".to_owned()])
        );
    }

    #[tokio::test]
    async fn grid_meter_is_unsupported_without_a_net_meter() {
        let server = MockServer::start().await;
        let gateway = bare_gateway(envoy_for(&server));

        let readings = Box::pin(read(&gateway, &[Source::GridMeter])).await;

        assert_eq!(
            readings.values.get(&site(SiteKey::GridImportEnergy)),
            Some(&Err(ReadError::Unsupported))
        );
    }

    /// A token provider whose token has expired.
    #[derive(Debug)]
    struct ExpiredToken;

    impl TokenProvider for ExpiredToken {
        /// Fail with an expired token.
        ///
        /// # Returns
        ///
        /// A future that fails.
        ///
        /// # Errors
        ///
        /// Always returns [`enphase_api::Error::TokenExpired`].
        fn fetch(&self) -> Pin<Box<dyn Future<Output = enphase_api::Result<Token>> + Send + '_>> {
            Box::pin(async {
                Err(enphase_api::Error::TokenExpired {
                    expired_at: UNIX_EPOCH,
                })
            })
        }
    }

    /// How the gateway answers in [`classifies_errors`].
    #[derive(Debug)]
    enum Dpel {
        /// Answers `/ivp/ss/dpel` with this status.
        Status(u16),
        /// Nothing listens on the base URL.
        Down,
        /// The token provider fails before any request.
        ExpiredToken,
    }

    #[rstest]
    #[case::forbidden(Dpel::Status(403), |e: &ReadError| matches!(e, ReadError::Denied(_)))]
    #[case::unauthorized(Dpel::Status(401), |e: &ReadError| matches!(e, ReadError::Denied(_)))]
    #[case::server_error(Dpel::Status(500), |e: &ReadError| matches!(e, ReadError::Failed(_)))]
    #[case::down(Dpel::Down, |e: &ReadError| matches!(e, ReadError::Unreachable(_)))]
    #[case::expired_token(Dpel::ExpiredToken, |e: &ReadError| matches!(e, ReadError::Denied(_)))]
    #[tokio::test]
    async fn classifies_errors(#[case] dpel: Dpel, #[case] expected: fn(&ReadError) -> bool) {
        let server = MockServer::start().await;
        let envoy = match dpel {
            Dpel::Status(status) => {
                mount_get(&server, "/ivp/ss/dpel", ResponseTemplate::new(status)).await;
                mount_get(
                    &server,
                    "/production.json",
                    fixture_response("production-json"),
                )
                .await;
                envoy_for(&server)
            }
            Dpel::Down => {
                let url = "http://127.0.0.1:1".parse().expect("URL parses");
                Envoy::builder()
                    .base_url(url)
                    .build()
                    .expect("test Envoy builds")
            }
            Dpel::ExpiredToken => Envoy::builder()
                .base_url(server.uri().parse().expect("mock server URI is a URL"))
                .token_provider(ExpiredToken)
                .build()
                .expect("test Envoy builds"),
        };
        let gateway = bare_gateway(envoy);

        let readings = Box::pin(read(&gateway, &[Source::ExportLimit, Source::Production])).await;

        for key in [SiteKey::ExportLimitEnabled, SiteKey::ExportLimit] {
            let reading = readings.values.get(&site(key));
            assert!(
                matches!(reading, Some(Err(error)) if expected(error)),
                "{key:?} was {reading:?}"
            );
        }
        match dpel {
            Dpel::Status(_) => assert_eq!(
                readings.values.get(&site(SiteKey::ProductionPower)),
                Some(&value("2297.147"))
            ),
            Dpel::ExpiredToken => assert!(matches!(
                readings.values.get(&site(SiteKey::ProductionPower)),
                Some(Err(ReadError::Denied(_)))
            )),
            Dpel::Down => {}
        }
    }

    /// Which endpoint answers with `status` in [`enumerate_tolerates_denial`].
    #[rstest]
    #[case::inverters_forbidden("/ivp/mod", 403, true)]
    #[case::inverters_unauthorized("/ivp/mod", 401, true)]
    #[case::meters_forbidden("/ivp/meters", 403, true)]
    #[case::inverters_server_error("/ivp/mod", 500, false)]
    #[case::meters_server_error("/ivp/meters", 500, false)]
    #[tokio::test]
    async fn enumerate_tolerates_denial(
        #[case] endpoint: &str,
        #[case] status: u16,
        #[case] starts: bool,
    ) {
        let server = MockServer::start().await;
        // The first matching mock wins, so the override goes in before the set.
        mount_get(&server, endpoint, ResponseTemplate::new(status)).await;
        mount_fixture_set(&server).await;
        let envoy = envoy_for(&server);

        let enumerated = enumerate(envoy).await;

        assert_eq!(
            enumerated.is_ok(),
            starts,
            "{:?}",
            enumerated.as_ref().err()
        );
        let Ok(gateway) = enumerated else { return };
        if endpoint == "/ivp/mod" {
            assert_eq!(gateway.inverters.len(), 0);
            let readings = Box::pin(read(&gateway, &[Source::InverterPower])).await;
            assert!(matches!(
                readings.values.get(&site(SiteKey::Production)),
                Some(Err(ReadError::Denied(_)))
            ));
        } else {
            assert_eq!(gateway.net_meter, None);
            assert_eq!(gateway.inverters.len(), 1);
        }
    }
}
