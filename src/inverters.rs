//! Microinverters: listing, power control, status and device scans.

use alloc::collections::BTreeMap;

use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::envoy::{Body, Envoy, PathSpec, RequestSpec};
use crate::error::{Error, Result};
use crate::types::{DeviceEid, PowerState};

/// Path of the module list.
const DEVICE_LIST: &str = "/ivp/mod";

// MARK: Accessor

/// Inverter endpoints, created by [`Envoy::inverters`].
#[derive(Clone, Debug)]
#[must_use = "dropping `Inverters` sends nothing; call an endpoint method on it"]
pub struct Inverters {
    /// Gateway the requests go to.
    envoy: Envoy,
}

impl Inverters {
    /// Create an accessor that sends its requests through `envoy`.
    pub(crate) const fn new(envoy: Envoy) -> Self {
        Self { envoy }
    }

    /// List the microinverters (`GET /ivp/mod`, keeping `devtype == "pcu"`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`](crate::Error::Status) for a non-success
    /// status, [`Error::Decode`](crate::Error::Decode) if the body is not a
    /// device list, and a transport or authentication error if the request
    /// cannot be made.
    #[inline]
    pub async fn list(&self) -> Result<Vec<Inverter>> {
        let devices: DeviceList = self.get_raw(DEVICE_LIST).await?;
        Ok(devices
            .devlist
            .into_iter()
            .map(|entry| entry.id)
            .filter(|id| id.devtype.as_deref() == Some("pcu"))
            .filter_map(|id| {
                Some(Inverter {
                    serial: id.serialnum?,
                    eid: DeviceEid::from(id.ctrl_eid?),
                })
            })
            .collect())
    }

    /// Read whether the device `eid` is switched on (`GET /ivp/mod/{eid}/mode/power`).
    ///
    /// Firmware D8.3.5528 answers 401 to an owner token; this needs an installer token.
    ///
    /// # Arguments
    ///
    /// * `eid` - Device to read, from [`Inverter::eid`].
    ///
    /// # Returns
    ///
    /// [`PowerState::Off`] when the gateway reports `powerForcedOff`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`](crate::Error::Status) for a non-success
    /// status, [`Error::Decode`](crate::Error::Decode) if the body is not a
    /// power status, and a transport or authentication error if the request
    /// cannot be made.
    #[inline]
    pub async fn power(&self, eid: DeviceEid) -> Result<PowerState> {
        let eid_text = eid.to_string();
        let status: PowerStatus = self
            .envoy
            .execute_json(RequestSpec::new(
                Method::GET,
                PathSpec::Segments("/ivp/mod", &[&eid_text, "mode", "power"]),
            ))
            .await?;
        Ok(if status.power_forced_off {
            PowerState::Off
        } else {
            PowerState::On
        })
    }

    /// Switch the device `eid` on or off (`PUT /ivp/mod/{eid}/mode/power`).
    ///
    /// Firmware D8.3.5528 answers 401 to an owner token; this needs an installer token.
    ///
    /// # Arguments
    ///
    /// * `eid` - Device to switch, from [`Inverter::eid`].
    /// * `state` - Desired state.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`](crate::Error::InvalidInput) if the body
    /// cannot be built, [`Error::Status`](crate::Error::Status) for a
    /// non-success status, and a transport or authentication error if the
    /// request cannot be made.
    #[inline]
    pub async fn set_power(&self, eid: DeviceEid, state: PowerState) -> Result<()> {
        let eid_text = eid.to_string();
        let payload = PowerPayload {
            length: 1,
            arr: [match state {
                PowerState::On => 0,
                PowerState::Off => 1,
            }],
        };
        let segments = [eid_text.as_str(), "mode", "power"];
        let spec = RequestSpec {
            body: Body::form_json(&payload)?,
            ..RequestSpec::new(Method::PUT, PathSpec::Segments("/ivp/mod", &segments))
        };
        self.envoy.execute(spec).await.map(drop)
    }

    /// Find the gateway's own record in the module list (`GET /ivp/mod`,
    /// the `dev_eid` of the `emu` entry).
    ///
    /// Passing this identifier to [`Inverters::power`] and
    /// [`Inverters::set_power`] reads and switches production for the whole
    /// system. That switch overrides each inverter's own state without
    /// changing it.
    ///
    /// # Returns
    ///
    /// The identifier that controls every inverter at once.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`](crate::Error::Status) for a non-success
    /// status, [`Error::Decode`](crate::Error::Decode) if the body is not a
    /// device list or lists no gateway, and a transport or authentication
    /// error if the request cannot be made.
    #[inline]
    pub async fn gateway_eid(&self) -> Result<DeviceEid> {
        let devices: DeviceList = self.get_raw(DEVICE_LIST).await?;
        devices
            .devlist
            .into_iter()
            .map(|entry| entry.id)
            .find(|id| id.devtype.as_deref() == Some("emu"))
            .and_then(|id| id.dev_eid)
            .map(DeviceEid::from)
            .ok_or_else(|| Error::Decode {
                path: DEVICE_LIST.to_owned(),
                source: "the device list has no gateway (emu) entry".into(),
            })
    }

    /// Read whether the whole system is allowed to produce.
    ///
    /// Looks up [`Inverters::gateway_eid`] on every call. Firmware D8.3.5528
    /// answers 401 to an owner token; this needs an installer token.
    ///
    /// # Returns
    ///
    /// [`PowerState::Off`] when production is forced off system-wide.
    ///
    /// # Errors
    ///
    /// As [`Inverters::gateway_eid`] and [`Inverters::power`].
    #[inline]
    pub async fn all_power(&self) -> Result<PowerState> {
        self.power(self.gateway_eid().await?).await
    }

    /// Allow or stop production for the whole system.
    ///
    /// Looks up [`Inverters::gateway_eid`] on every call. Firmware D8.3.5528
    /// answers 401 to an owner token; this needs an installer token.
    ///
    /// # Arguments
    ///
    /// * `state` - Desired state.
    ///
    /// # Errors
    ///
    /// As [`Inverters::gateway_eid`] and [`Inverters::set_power`].
    #[inline]
    pub async fn set_all_power(&self, state: PowerState) -> Result<()> {
        self.set_power(self.gateway_eid().await?, state).await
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

    /// Read device counters and per-device status (`GET /ivp/peb/devstatus`).
    ///
    /// # Returns
    ///
    /// Counts of expected, discovered and communicating devices, and a
    /// status table per device type.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`](crate::Error::Status) for a non-success
    /// status, [`Error::Decode`](crate::Error::Decode) if the body is not the
    /// expected shape, and a transport or authentication error if the
    /// request cannot be made.
    #[inline]
    pub async fn status(&self) -> Result<DeviceStatus> {
        self.get_raw("/ivp/peb/devstatus").await
    }

    /// Read the state of the device discovery scan (`GET /ivp/peb/newscan`).
    ///
    /// # Returns
    ///
    /// Whether a scan is running and what it has found.
    ///
    /// # Errors
    ///
    /// As [`Inverters::status`].
    #[inline]
    pub async fn scan_status(&self) -> Result<ScanStatus> {
        self.get_raw::<ScanEnvelope>("/ivp/peb/newscan")
            .await
            .map(|envelope| envelope.new_device_scan)
    }

    /// Read each microinverter's power-line communication level
    /// (`GET /installer/pcu_comm_check`).
    ///
    /// The gateway takes several seconds to answer while it polls the
    /// inverters.
    ///
    /// # Returns
    ///
    /// The communication level (0 to 5) keyed by serial number.
    ///
    /// # Errors
    ///
    /// As [`Inverters::status`].
    #[inline]
    pub async fn comm_check(&self) -> Result<BTreeMap<String, u32>> {
        self.get_raw("/installer/pcu_comm_check").await
    }
}

// MARK: Models

/// A microinverter, as listed by [`Inverters::list`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Inverter {
    /// Serial number.
    serial: String,
    /// Identifier used to control the inverter.
    eid: DeviceEid,
}

impl Inverter {
    /// The inverter's serial number.
    #[inline]
    #[must_use = "returns the serial number without side effects"]
    pub fn serial(&self) -> &str {
        &self.serial
    }

    /// The identifier to pass to [`Inverters::power`] and [`Inverters::set_power`].
    #[inline]
    #[must_use = "returns the inverter's identifier without side effects"]
    pub const fn eid(&self) -> DeviceEid {
        self.eid
    }
}

/// Response of `GET /ivp/mod`.
#[derive(Deserialize)]
struct DeviceList {
    /// Every module the gateway controls.
    devlist: Vec<DeviceEntry>,
}

/// One entry of [`DeviceList`].
#[derive(Deserialize)]
struct DeviceEntry {
    /// Identity of the module.
    id: DeviceId,
}

/// Identity of a module in [`DeviceList`].
#[derive(Deserialize)]
struct DeviceId {
    /// Module type, such as `pcu` for an inverter.
    devtype: Option<String>,
    /// Serial number.
    serialnum: Option<String>,
    /// Device identifier; the power endpoint takes this for the gateway.
    dev_eid: Option<u32>,
    /// Control identifier; the power endpoint takes this for an inverter.
    ctrl_eid: Option<u32>,
}

/// Response of `GET /ivp/mod/{eid}/mode/power`.
#[derive(Deserialize)]
struct PowerStatus {
    /// Whether the device is switched off.
    #[serde(rename = "powerForcedOff")]
    power_forced_off: bool,
}

/// Body of `PUT /ivp/mod/{eid}/mode/power`; a field order the gateway expects.
#[derive(Serialize)]
struct PowerPayload {
    /// Number of entries in `arr`.
    length: u8,
    /// `1` forces the device off, `0` releases it.
    arr: [u8; 1],
}

/// Device counters and status tables, from [`Inverters::status`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DeviceStatus {
    /// Counters by device type.
    pub counters: Option<StatusCounters>,
    /// Microinverter (PCU) status.
    pub pcu: Option<StatusTable>,
    /// AC battery (ACB) status.
    pub acb: Option<StatusTable>,
    /// IQ Relay (NSRB) status.
    pub nsrb: Option<StatusTable>,
}

/// Counters by device type in a [`DeviceStatus`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StatusCounters {
    /// Microinverters (PCU).
    pub pcu: Option<DeviceCounters>,
    /// AC batteries (ACB).
    pub acb: Option<DeviceCounters>,
    /// IQ Relays (NSRB).
    pub nsrb: Option<DeviceCounters>,
    /// Programmable logic devices (PLD).
    pub pld: Option<DeviceCounters>,
    /// Electrical sub-panels (ESUB).
    pub esub: Option<DeviceCounters>,
}

/// Counts for one device type in [`StatusCounters`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DeviceCounters {
    /// Devices expected.
    pub expected: Option<u32>,
    /// Devices found by a scan.
    pub discovered: Option<u32>,
    /// Controllers in total.
    #[serde(rename = "ctrlsTotal")]
    pub ctrls_total: Option<u32>,
    /// Controllers no longer reporting.
    #[serde(rename = "ctrlsGone")]
    pub ctrls_gone: Option<u32>,
    /// Controllers communicating.
    #[serde(rename = "ctrlsCommunicating")]
    pub ctrls_communicating: Option<u32>,
    /// Channels in total.
    #[serde(rename = "chansTotal")]
    pub chans_total: Option<u32>,
    /// Channels heard from recently.
    #[serde(rename = "chansRecent")]
    pub chans_recent: Option<u32>,
    /// Channels producing.
    #[serde(rename = "chansProducing")]
    pub chans_producing: Option<u32>,
}

/// A status table in a [`DeviceStatus`]: column names and one row per device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StatusTable {
    /// Column names, such as `serialNumber` and `acPowerINmW`.
    #[serde(default)]
    pub fields: Vec<String>,
    /// One row per device, in the order of `fields`.
    #[serde(default)]
    pub values: Vec<Vec<Value>>,
}

/// The `{"newDeviceScan": …}` envelope.
#[derive(Deserialize)]
struct ScanEnvelope {
    /// The scan state proper.
    #[serde(rename = "newDeviceScan")]
    new_device_scan: ScanStatus,
}

/// State of the device discovery scan, from [`Inverters::scan_status`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub struct ScanStatus {
    /// Whether a scan is running.
    pub active: Option<bool>,
    /// Whether the scan is suspended.
    pub is_suspended: Option<bool>,
    /// Undocumented `controlled` flag.
    pub controlled: Option<bool>,
    /// Whether the scan has finished.
    pub scan_is_done: Option<bool>,
    /// Whether the scan runs at high priority.
    pub in_exclusive_mode: Option<bool>,
    /// Scan length in minutes.
    pub duration_in_minutes: Option<u32>,
    /// Minutes left in the scan.
    pub remaining_minutes: Option<u32>,
    /// Minutes the scan may run at high priority.
    pub exclusive_minutes: Option<u32>,
    /// High-priority minutes left.
    pub rem_minutes_exclusive: Option<u32>,
    /// Whether scanning is inhibited.
    pub inhibit_device_scan: Option<bool>,
    /// Undocumented requested opportunity modulus.
    pub rqst_opportunity_modulus: Option<u32>,
    /// Undocumented current opportunity modulus.
    pub curr_opportunity_modulus: Option<u32>,
    /// Devices asked to be discovered.
    pub devices_to_be_discovered: Option<u32>,
    /// Devices discovered in total.
    pub tot_devices_discovered: Option<u32>,
    /// Devices discovered so far in this scan.
    pub curr_devices_discovered: Option<u32>,
    /// Average new devices found per minute.
    pub avg_rate_of_new_devices_discovered_per_min: Option<u32>,
    /// Average new devices found per poll.
    pub avg_num_of_new_devices_discovered_per_poll: Option<u32>,
    /// Microinverter (PCU) results.
    pub pcu: Option<ScanResult>,
    /// AC battery (ACB) results.
    pub acb: Option<ScanResult>,
    /// IQ Relay (NSRB) results.
    pub nsrb: Option<ScanResult>,
    /// Electrical sub-panel (ESUB) results.
    pub esub: Option<ScanResult>,
    /// Programmable logic device (PLD) results.
    pub pld: Option<ScanResult>,
    /// Minutes until the next cycle.
    pub mins_until_next_cycle: Option<u32>,
    /// Undocumented `xdom-disabled-scan` flag.
    pub xdom_disabled_scan: Option<bool>,
    /// Polling period in seconds.
    pub polling_period_secs: Option<u32>,
    /// Whether polling is off.
    pub polling_is_off: Option<bool>,
    /// Whether the scan forgets known devices.
    pub forget_all_scan: Option<bool>,
}

/// Results for one device type in a [`ScanStatus`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub struct ScanResult {
    /// Devices expected.
    pub expected: Option<u32>,
    /// Devices found.
    pub discovered: Option<u32>,
    /// Devices found by this scan.
    pub this_scan: Option<u32>,
    /// Devices found per minute.
    pub per_min: Option<u32>,
    /// Devices found per poll.
    pub per_poll: Option<u32>,
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use reqwest::StatusCode;
    use rstest::rstest;
    use wiremock::matchers::{body_string, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::envoy::test_support::{fixture_response, mount_get, test_envoy};
    use crate::types::{DeviceEid, PowerState};

    #[tokio::test]
    async fn inverters_list_returns_pcu_eids() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/mod",
            fixture_response("envoy", "mod-devlist"),
        )
        .await;

        let inverters = test_envoy(&server)
            .inverters()
            .list()
            .await
            .expect("list decodes");

        assert_eq!(inverters.len(), 1);
        let inverter = inverters.first().expect("one inverter");
        assert_eq!(
            (inverter.serial(), inverter.eid()),
            ("482212345678", DeviceEid::from(1_090_519_312))
        );
    }

    #[rstest]
    #[case::listed(
        fixture_response("envoy", "mod-devlist"),
        Some(DeviceEid::from(603_980_032))
    )]
    #[case::not_listed(
        ResponseTemplate::new(200).set_body_string(r#"{"devlist":[]}"#),
        None
    )]
    #[tokio::test]
    async fn gateway_eid_is_the_emu_device_eid(
        #[case] response: ResponseTemplate,
        #[case] expected: Option<DeviceEid>,
    ) {
        let server = MockServer::start().await;
        mount_get(&server, "/ivp/mod", response).await;

        let eid = test_envoy(&server).inverters().gateway_eid().await;

        assert_eq!(eid.ok(), expected);
    }

    #[rstest]
    #[case::on(PowerState::On, 0)]
    #[case::off(PowerState::Off, 1)]
    #[tokio::test]
    async fn set_power_sends_forced_off_flag(#[case] state: PowerState, #[case] flag: u8) {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/ivp/mod/553648384/mode/power"))
            .and(header(
                "Content-Type",
                "application/x-www-form-urlencoded; charset=UTF-8",
            ))
            .and(body_string(format!(r#"{{"length":1,"arr":[{flag}]}}"#)))
            .respond_with(fixture_response("envoy", "set-power-on"))
            .expect(1)
            .mount(&server)
            .await;

        test_envoy(&server)
            .inverters()
            .set_power(DeviceEid::from(553_648_384), state)
            .await
            .expect("set_power succeeds");
    }

    #[rstest]
    #[case::on(r#"{"powerForcedOff":false}"#, PowerState::On)]
    #[case::off(r#"{"powerForcedOff":true}"#, PowerState::Off)]
    #[tokio::test]
    async fn power_reads_forced_off(#[case] body: &str, #[case] expected: PowerState) {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/mod/553648384/mode/power",
            ResponseTemplate::new(200).set_body_string(body),
        )
        .await;

        let state = test_envoy(&server)
            .inverters()
            .power(DeviceEid::from(553_648_384))
            .await
            .expect("power decodes");

        assert_eq!(state, expected);
    }

    #[tokio::test]
    async fn all_power_uses_gateway_record() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/mod",
            fixture_response("envoy", "mod-devlist"),
        )
        .await;
        mount_get(
            &server,
            "/ivp/mod/603980032/mode/power",
            fixture_response("envoy", "get-power"),
        )
        .await;
        Mock::given(method("PUT"))
            .and(path("/ivp/mod/603980032/mode/power"))
            .and(body_string(r#"{"length":1,"arr":[1]}"#))
            .respond_with(fixture_response("envoy", "set-power-on"))
            .expect(1)
            .mount(&server)
            .await;
        let inverters = test_envoy(&server).inverters();

        let state = inverters.all_power().await.expect("all_power decodes");
        inverters
            .set_all_power(PowerState::Off)
            .await
            .expect("set_all_power succeeds");

        assert_eq!(state, PowerState::On);
    }

    #[tokio::test]
    async fn power_with_invalid_body_is_decode_error() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/mod/1/mode/power",
            ResponseTemplate::new(200).set_body_string("not json"),
        )
        .await;

        let result = test_envoy(&server)
            .inverters()
            .power(DeviceEid::from(1))
            .await;

        assert_eq!(
            result.expect_err("body is not JSON").to_string(),
            "could not decode response from /ivp/mod/1/mode/power"
        );
    }

    #[tokio::test]
    async fn unauthorized_is_status_error() {
        let server = MockServer::start().await;
        mount_get(&server, "/ivp/mod", ResponseTemplate::new(401)).await;

        let result = test_envoy(&server).inverters().list().await;

        assert_eq!(
            result.expect_err("401 is an error").status(),
            Some(StatusCode::UNAUTHORIZED)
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
                    .inverters()
                    .$call()
                    .await
                    .expect("fixture decodes");
                insta::assert_debug_snapshot!(decoded);
            }
        };
    }

    snapshot_test!(
        status_decodes,
        "/ivp/peb/devstatus",
        "peb-devstatus",
        status
    );
    snapshot_test!(
        scan_status_decodes,
        "/ivp/peb/newscan",
        "peb-newscan",
        scan_status
    );
    snapshot_test!(
        comm_check_decodes,
        "/installer/pcu_comm_check",
        "pcu-comm-check",
        comm_check
    );

    #[tokio::test]
    async fn inverters_list_skips_incomplete_entries() {
        let server = MockServer::start().await;
        let body = serde_json::json!({"devlist": [
            {"id": {"devtype": "pcu", "serialnum": "121212121201", "ctrl_eid": 553_648_384_u32}},
            {"id": {"devtype": "pcu", "serialnum": "121212121202"}},
            {"id": {"devtype": "pcu"}},
        ]});
        mount_get(
            &server,
            "/ivp/mod",
            ResponseTemplate::new(200).set_body_json(body),
        )
        .await;

        let inverters = test_envoy(&server)
            .inverters()
            .list()
            .await
            .expect("incomplete entries are skipped");

        let found: Vec<_> = inverters
            .iter()
            .map(|inverter| (inverter.serial(), inverter.eid()))
            .collect();
        assert_eq!(found, [("121212121201", DeviceEid::from(553_648_384))]);
    }
}
