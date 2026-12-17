//! Microinverters: listing and power control.

use reqwest::Method;
use serde::{Deserialize, Serialize};

use crate::envoy::{Body, Envoy, PathSpec, RequestSpec};
use crate::error::Result;
use crate::types::{DeviceEid, PowerState};

/// Record that switches every inverter at once.
const GATEWAY_EID: u32 = 603_980_032;

// MARK: Accessor

/// Inverter endpoints, created by [`Envoy::inverters`].
#[derive(Clone, Debug)]
#[must_use]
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
        let devices: DeviceList = self
            .envoy
            .execute_json(RequestSpec::new(Method::GET, PathSpec::Raw("/ivp/mod")))
            .await?;
        Ok(devices
            .devlist
            .into_iter()
            .map(|entry| entry.id)
            .filter(|id| id.devtype == "pcu")
            .map(|id| Inverter {
                serial: id.serialnum,
                eid: DeviceEid::from(id.ctrl_eid),
            })
            .collect())
    }

    /// Read whether the device `eid` is switched on (`GET /ivp/mod/{eid}/mode/power`).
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

    /// Read the power state of the gateway record that controls every inverter.
    ///
    /// # Errors
    ///
    /// As [`Inverters::power`].
    #[inline]
    pub async fn all_power(&self) -> Result<PowerState> {
        self.power(DeviceEid::from(GATEWAY_EID)).await
    }

    /// Switch every inverter on or off.
    ///
    /// # Arguments
    ///
    /// * `state` - Desired state.
    ///
    /// # Errors
    ///
    /// As [`Inverters::set_power`].
    #[inline]
    pub async fn set_all_power(&self, state: PowerState) -> Result<()> {
        self.set_power(DeviceEid::from(GATEWAY_EID), state).await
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
    #[must_use]
    pub fn serial(&self) -> &str {
        &self.serial
    }

    /// The identifier to pass to [`Inverters::power`] and [`Inverters::set_power`].
    #[inline]
    #[must_use]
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
    devtype: String,
    /// Serial number.
    serialnum: String,
    /// Control identifier.
    ctrl_eid: u32,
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
            ("482212345678", DeviceEid::from(553_648_384))
        );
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
}
