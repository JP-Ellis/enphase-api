//! Grid profiles: listing, details, selecting, uploading and per-inverter
//! phase and status.

use alloc::collections::BTreeMap;

use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::envoy::{Body, Envoy, PathSpec, RequestSpec};
use crate::error::{Error, Result};

/// Path of the profile index.
const INDEX_PATH: &str = "/installer/agf/index.json";
/// Path that selects a profile.
const SELECT_PATH: &str = "/installer/agf/set_profile.json";
/// Path that uploads a profile package.
const UPLOAD_PATH: &str = "/installer/agf/upload_profile_package";
/// File name sent with an uploaded package.
const UPLOAD_FILE_NAME: &str = "grid_profile.json";

// MARK: Accessor

/// Grid profile endpoints, created by [`Envoy::grid_profile`].
#[derive(Clone, Debug)]
#[must_use = "dropping `GridProfile` sends nothing; call an endpoint method on it"]
pub struct GridProfile {
    /// Gateway the requests go to.
    envoy: Envoy,
}

impl GridProfile {
    /// Create an accessor that sends its requests through `envoy`.
    pub(crate) const fn new(envoy: Envoy) -> Self {
        Self { envoy }
    }

    /// List the available profiles and the one in use (`GET /installer/agf/index.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status, [`Error::Decode`]
    /// if the body is not a profile index, and a transport or authentication
    /// error if the request cannot be made.
    #[inline]
    pub async fn list(&self) -> Result<ProfileIndex> {
        self.envoy
            .execute_json(RequestSpec::new(Method::GET, PathSpec::Raw(INDEX_PATH)))
            .await
    }

    /// Select a profile (`PUT /installer/agf/set_profile.json`).
    ///
    /// # Arguments
    ///
    /// * `profile` - Profile id in `name:version` form, from [`Profile::profile_id`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Rejected`] if the gateway answers without accepting
    /// the profile, [`Error::Status`] for a non-success status, and a
    /// transport or authentication error if the request cannot be made.
    #[inline]
    pub async fn select(&self, profile: &str) -> Result<()> {
        let spec = RequestSpec {
            body: Body::form_json(&SelectProfile {
                selected_profile: profile,
            })?,
            ..RequestSpec::new(Method::PUT, PathSpec::Raw(SELECT_PATH))
        };
        let reply: Reply = self.envoy.execute_json(spec).await?;
        reply.require(SELECT_PATH, |message| message.contains("accepted"))
    }

    /// Upload a profile package (`POST /installer/agf/upload_profile_package`).
    ///
    /// # Arguments
    ///
    /// * `package` - Contents of the package, sent as multipart field `file`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Rejected`] if the gateway answers without reporting
    /// success, [`Error::Status`] for a non-success status, and a transport or
    /// authentication error if the request cannot be made.
    #[inline]
    pub async fn upload(&self, package: Vec<u8>) -> Result<()> {
        let spec = RequestSpec {
            body: Body::Multipart(package, UPLOAD_FILE_NAME),
            ..RequestSpec::new(Method::POST, PathSpec::Raw(UPLOAD_PATH))
        };
        let reply: Reply = self.envoy.execute_json(spec).await?;
        reply.require(UPLOAD_PATH, |message| message == "success")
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

    /// Read a profile's settings (`GET /installer/agf/details.json`, AGF
    /// profile details).
    ///
    /// # Arguments
    ///
    /// * `query` - Which profile and language; the default is the selected
    ///   profile in English.
    ///
    /// # Returns
    ///
    /// The profile's parameter groups, or an `error` message for an unknown
    /// profile.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status, [`Error::Decode`]
    /// if the body is not the expected shape, and a transport or
    /// authentication error if the request cannot be made.
    #[inline]
    pub async fn details(&self, query: &DetailsQuery) -> Result<ProfileDetails> {
        let mut pairs = Vec::new();
        if let Some(profile) = &query.profile {
            pairs.push(("selected_profile", profile.as_str()));
        }
        if let Some(language) = &query.language {
            pairs.push(("language", language.as_str()));
        }
        let spec = RequestSpec {
            query: &pairs,
            ..RequestSpec::new(Method::GET, PathSpec::Raw("/installer/agf/details.json"))
        };
        self.envoy.execute_json(spec).await
    }

    /// Read which phase each inverter is on (`GET /installer/agf/inverters_phase.rb`).
    ///
    /// # Returns
    ///
    /// Inverter serial numbers grouped by phase.
    ///
    /// # Errors
    ///
    /// As [`GridProfile::details`].
    #[inline]
    pub async fn inverter_phases(&self) -> Result<Vec<InverterPhases>> {
        self.get_raw("/installer/agf/inverters_phase.rb").await
    }

    /// Read each inverter's profile status (`GET /installer/agf/inverters_status.json`).
    ///
    /// # Returns
    ///
    /// One [`InverterStatus`] per inverter.
    ///
    /// # Errors
    ///
    /// As [`GridProfile::details`].
    #[inline]
    pub async fn inverter_status(&self) -> Result<Vec<InverterStatus>> {
        self.get_raw("/installer/agf/inverters_status.json").await
    }

    /// Read a profile definition (`GET /ivp/grest/profile/{name}/{version}`).
    ///
    /// # Arguments
    ///
    /// * `name` - Profile name, such as `G99-1-6:2020 UK`. It is
    ///   percent-encoded as one path segment.
    /// * `version` - Profile version, such as `1.2.10`.
    ///
    /// # Returns
    ///
    /// The definition as received; its fields are undocumented.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] without sending anything if `name` or
    /// `version` is `.` or `..`, and otherwise as [`GridProfile::details`].
    #[inline]
    pub async fn profile(&self, name: &str, version: &str) -> Result<ProfileDefinition> {
        let segments = [name, version];
        self.envoy
            .execute_json(RequestSpec::new(
                Method::GET,
                PathSpec::Segments("/ivp/grest/profile", &segments),
            ))
            .await
    }
}

// MARK: Models

/// The profiles on the gateway, from [`GridProfile::list`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ProfileIndex {
    /// Name of the profile in use.
    pub selected_profile: Option<String>,
    /// Id of the profile in use: `name:version` on older firmware, a UUID
    /// on newer.
    pub selected_profile_id: Option<String>,
    /// Checksum of the last profile package.
    pub last_package_profile_md5sum: Option<String>,
    /// Whether the gateway chose the profile itself.
    pub profile_auto_selected: Option<bool>,
    /// Master model version.
    pub mm_version: Option<String>,
    /// Base template version.
    pub bt_version: Option<String>,
    /// Whether a profile migration is running.
    pub migration_in_progress: Option<bool>,
    /// Profiles that can be selected.
    #[serde(default)]
    pub profiles: Vec<Profile>,
    /// Profiles grouped by country code.
    #[serde(default)]
    pub profile_groups: BTreeMap<String, Vec<Profile>>,
}

/// One selectable profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Profile {
    /// Id in `name:version` form, such as `AUS_A:1.2`.
    pub profile_id: Option<String>,
    /// Unique id.
    pub uuid: Option<String>,
    /// Name without the version.
    pub profile_name: Option<String>,
    /// Version.
    pub profile_version: Option<String>,
    /// Description.
    pub profile_description: Option<String>,
    /// Versions the gateway must meet to use the profile.
    pub policy: Option<ProfilePolicy>,
    /// Gateway region that may use the profile, such as `europe`.
    pub envoy_type: Option<String>,
    /// Country codes the profile applies to.
    #[serde(default)]
    pub countries: Vec<String>,
    /// States the profile applies to, as received.
    #[serde(default)]
    pub states: Vec<Value>,
    /// Whether the profile is unpacked on the gateway.
    pub unpacked: Option<bool>,
    /// Where the profile came from, such as `enlighten`.
    #[serde(default)]
    pub profile_source: Vec<String>,
    /// Undocumented `dynamic` flag.
    pub dynamic: Option<bool>,
    /// Master model version.
    pub mm_version: Option<String>,
    /// Base template version.
    pub bt_version: Option<String>,
}

/// Version requirements of a [`Profile`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ProfilePolicy {
    /// Lowest base template version.
    pub min_base_template_version: Option<String>,
    /// Lowest master model version.
    pub min_master_model_version: Option<String>,
    /// Lowest gateway firmware version.
    pub min_envoy_version: Option<String>,
    /// Highest gateway firmware version; empty for none.
    pub max_envoy_version: Option<String>,
    /// Whether to apply despite a model version mismatch.
    pub model_mismatch: Option<bool>,
    /// Whether to apply despite a logical device mismatch.
    pub logical_device_mismatch: Option<bool>,
    /// Whether to apply despite an attribute mismatch.
    pub attribute_mismatch: Option<bool>,
    /// Whether to update opaque data when only the id differs.
    pub id_mismatch: Option<bool>,
}

// MARK: Details

/// Which profile and language [`GridProfile::details`] reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[must_use = "dropping a `DetailsQuery` discards its profile and language choice"]
pub struct DetailsQuery {
    /// Profile id; the selected profile when unset.
    profile: Option<String>,
    /// Language code; English when unset.
    language: Option<String>,
}

impl DetailsQuery {
    /// Read the profile `profile_id`, in `name:version` form.
    #[inline]
    pub fn with_profile(mut self, profile_id: &str) -> Self {
        self.profile = Some(profile_id.to_owned());
        self
    }

    /// Read labels in `language`, such as `fr`.
    #[inline]
    pub fn with_language(mut self, language: &str) -> Self {
        self.language = Some(language.to_owned());
        self
    }
}

/// A profile's settings, from [`GridProfile::details`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "WireProfileDetails")]
#[non_exhaustive]
pub struct ProfileDetails {
    /// Profile id.
    pub profile_id: Option<String>,
    /// Why the gateway could not read the profile.
    pub error: Option<String>,
    /// Settings keyed by language code, such as `en`.
    #[serde(flatten)]
    pub languages: BTreeMap<String, DetailsLanguage>,
}

/// [`ProfileDetails`] as sent, before non-object keys are dropped.
#[derive(Deserialize)]
struct WireProfileDetails {
    /// Profile id.
    profile_id: Option<String>,
    /// Why the gateway could not read the profile.
    error: Option<String>,
    /// Every other top-level key.
    #[serde(flatten)]
    rest: BTreeMap<String, serde_json::Value>,
}

impl TryFrom<WireProfileDetails> for ProfileDetails {
    type Error = serde_json::Error;

    /// Keep the object-valued keys as languages; a firmware's scalar
    /// metadata keys are not languages.
    #[inline]
    fn try_from(wire: WireProfileDetails) -> core::result::Result<Self, Self::Error> {
        let languages = wire
            .rest
            .into_iter()
            .filter(|(_key, value)| value.is_object())
            .map(|(key, value)| Ok((key, serde_json::from_value(value)?)))
            .collect::<core::result::Result<_, Self::Error>>()?;
        Ok(Self {
            profile_id: wire.profile_id,
            error: wire.error,
            languages,
        })
    }
}

/// A profile's settings in one language, in [`ProfileDetails`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DetailsLanguage {
    /// Parameter groups keyed by name, such as `voltage_limits`.
    #[serde(default)]
    pub groups: BTreeMap<String, ParameterGroup>,
}

/// A group of parameters in a [`DetailsLanguage`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ParameterGroup {
    /// Group name in the requested language.
    pub label: Option<String>,
    /// Parameters keyed by name.
    #[serde(default)]
    pub parameters: BTreeMap<String, Parameter>,
}

/// One setting in a [`ParameterGroup`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Parameter {
    /// Name in the requested language.
    pub label: Option<String>,
    /// Parameter type, such as `agf`.
    pub parameter_type: Option<String>,
    /// Value as the gateway displays it.
    pub display_value: Option<String>,
    /// Units, such as `V`.
    pub units: Option<String>,
    /// Table the value is shown under.
    pub table: Option<String>,
    /// Row label in that table.
    pub row: Option<String>,
    /// Column label in that table.
    pub column: Option<String>,
}

// MARK: Inverters

/// Inverter serial numbers by phase, from [`GridProfile::inverter_phases`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InverterPhases {
    /// Phase A (L1).
    #[serde(rename = "ph-a", default)]
    pub ph_a: Vec<String>,
    /// Phase B (L2).
    #[serde(rename = "ph-b", default)]
    pub ph_b: Vec<String>,
    /// Phase C (L3).
    #[serde(rename = "ph-c", default)]
    pub ph_c: Vec<String>,
    /// Not assigned to a phase.
    #[serde(rename = "ph-unk", default)]
    pub ph_unk: Vec<String>,
}

/// An inverter's profile status, from [`GridProfile::inverter_status`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InverterStatus {
    /// Serial number.
    pub serial_num: Option<String>,
    /// Device type, such as `PCU`.
    pub device_type: Option<String>,
    /// Record type, such as `AGF`.
    pub device_record_type: Option<String>,
    /// Administrative state: 1 discovered, 2 verified, 3 deleted.
    pub admin_state: Option<u8>,
    /// Assigned phase, such as `ph-a`.
    pub ph_ind: Option<String>,
    /// Phase the gateway detected, such as `ph-a`.
    pub gcpa_ph_ind: Option<String>,
    /// Phase set by hand, such as `ph-unk`.
    pub man_ph_ind: Option<String>,
    /// Status code.
    pub status: Option<i64>,
    /// Status of each grid function, as the gateway formats it.
    pub message: Option<String>,
}

/// A profile definition, from [`GridProfile::profile`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ProfileDefinition {
    /// The body as received; its fields are undocumented.
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

/// Body of `PUT /installer/agf/set_profile.json`.
#[derive(Serialize)]
struct SelectProfile<'a> {
    /// Profile id to select.
    selected_profile: &'a str,
}

/// The `{"message": ...}` reply that select and upload give.
#[derive(Deserialize)]
struct Reply {
    /// What the gateway says happened.
    message: String,
}

impl Reply {
    /// Succeed if `accepted` approves the message, otherwise report a rejection by `path`.
    fn require(self, path: &str, accepted: impl FnOnce(&str) -> bool) -> Result<()> {
        if accepted(&self.message) {
            Ok(())
        } else {
            Err(Error::Rejected {
                path: path.to_owned(),
                message: self.message,
            })
        }
    }
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use reqwest::StatusCode;
    use rstest::rstest;
    use serde_json::json;
    use wiremock::matchers::{body_string, body_string_contains, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::envoy::test_support::{fixture_response, mount_get, test_envoy};
    use crate::error::Error;
    use crate::grid_profile::DetailsQuery;

    const SET_PROFILE: &str = "/installer/agf/set_profile.json";
    const UPLOAD: &str = "/installer/agf/upload_profile_package";

    #[tokio::test]
    async fn list_parses_index() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/installer/agf/index.json",
            fixture_response("envoy", "agf-index"),
        )
        .await;

        let index = test_envoy(&server)
            .grid_profile()
            .list()
            .await
            .expect("list decodes");

        let ids: Vec<_> = index
            .profiles
            .iter()
            .filter_map(|p| p.profile_id.as_deref())
            .collect();
        assert_eq!(
            (index.selected_profile_id.as_deref(), ids),
            (Some("AUS_A:1.2"), vec!["AUS_A:1.2", "AUS_B:1.2"])
        );
    }

    #[rstest]
    #[case::plain("AUS_A:1.2", r#"{"selected_profile":"AUS_A:1.2"}"#)]
    #[case::quote_is_escaped(r#"he"llo"#, r#"{"selected_profile":"he\"llo"}"#)]
    #[tokio::test]
    async fn select_sends_form_encoded_json(#[case] profile: &str, #[case] body: &str) {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(SET_PROFILE))
            .and(header(
                "Content-Type",
                "application/x-www-form-urlencoded; charset=UTF-8",
            ))
            .and(body_string(body))
            .respond_with(fixture_response("envoy", "agf-set-profile"))
            .expect(1)
            .mount(&server)
            .await;

        test_envoy(&server)
            .grid_profile()
            .select(profile)
            .await
            .expect("select succeeds");
    }

    #[tokio::test]
    async fn upload_sends_file_part() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(UPLOAD))
            .and(body_string_contains("name=\"file\""))
            .and(body_string_contains("PROFILE_BYTES"))
            .respond_with(fixture_response("envoy", "agf-upload"))
            .expect(1)
            .mount(&server)
            .await;

        test_envoy(&server)
            .grid_profile()
            .upload(b"PROFILE_BYTES".to_vec())
            .await
            .expect("upload succeeds");
    }

    #[rstest]
    #[case::select("PUT", SET_PROFILE, r#"{"message":"invalid"}"#, "invalid")]
    #[case::upload("POST", UPLOAD, r#"{"message":"failure"}"#, "failure")]
    #[tokio::test]
    async fn device_refusals_map_to_rejected(
        #[case] verb: &str,
        #[case] target: &str,
        #[case] body: &str,
        #[case] message: &str,
    ) {
        let server = MockServer::start().await;
        Mock::given(method(verb))
            .and(path(target))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;
        let profiles = test_envoy(&server).grid_profile();

        let result = if verb == "PUT" {
            profiles.select("AUS_A:1.2").await
        } else {
            profiles.upload(b"x".to_vec()).await
        };

        let Err(Error::Rejected {
            path: got_path,
            message: got_message,
        }) = result
        else {
            panic!("expected Error::Rejected, got {result:?}");
        };
        assert_eq!((got_path.as_str(), got_message.as_str()), (target, message));
    }

    #[tokio::test]
    async fn select_http_error_is_status_error() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(SET_PROFILE))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;

        let result = test_envoy(&server).grid_profile().select("AUS_A:1.2").await;

        assert_eq!(
            result.expect_err("401 is an error").status(),
            Some(StatusCode::UNAUTHORIZED)
        );
    }

    /// Snapshot what `$call` decodes from `$fixture` served at `$path`.
    macro_rules! snapshot_test {
        ($name:ident, $path:literal, $fixture:literal, $call:ident $(, $arg:expr)*) => {
            #[tokio::test]
            async fn $name() {
                let server = MockServer::start().await;
                mount_get(&server, $path, fixture_response("envoy", $fixture)).await;
                let decoded = test_envoy(&server)
                    .grid_profile()
                    .$call($($arg),*)
                    .await
                    .expect("fixture decodes");
                insta::assert_debug_snapshot!(decoded);
            }
        };
    }

    snapshot_test!(
        index_decodes_every_field,
        "/installer/agf/index.json",
        "agf-index-full",
        list
    );
    snapshot_test!(
        details_decode,
        "/installer/agf/details.json",
        "agf-details",
        details,
        &DetailsQuery::default()
    );
    snapshot_test!(
        inverter_phases_decode,
        "/installer/agf/inverters_phase.rb",
        "agf-inverters-phase",
        inverter_phases
    );
    snapshot_test!(
        inverter_status_decodes,
        "/installer/agf/inverters_status.json",
        "agf-inverters-status",
        inverter_status
    );
    snapshot_test!(
        profile_decodes,
        "/ivp/grest/profile/AUS_A/1.2",
        "grest-profile",
        profile,
        "AUS_A",
        "1.2"
    );

    #[rstest]
    #[case::default(DetailsQuery::default(), None)]
    #[case::both(
        DetailsQuery::default().with_profile("G99-1-6:2020 UK:1.2.10").with_language("fr"),
        Some("selected_profile=G99-1-6%3A2020+UK%3A1.2.10&language=fr")
    )]
    #[tokio::test]
    async fn details_query(#[case] query: DetailsQuery, #[case] expected: Option<&str>) {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/installer/agf/details.json",
            fixture_response("envoy", "agf-details"),
        )
        .await;

        test_envoy(&server)
            .grid_profile()
            .details(&query)
            .await
            .expect("details decode");

        let requests = server.received_requests().await.expect("recording is on");
        let sent: Vec<_> = requests.iter().map(|request| request.url.query()).collect();
        assert_eq!(sent, [expected]);
    }

    #[tokio::test]
    async fn details_skip_non_language_keys() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/installer/agf/details.json",
            ResponseTemplate::new(200).set_body_json(json!({
                "profile_id": "IEEE1547",
                "schema_version": 2_u8,
                "en": {"groups": {}},
            })),
        )
        .await;

        let details = test_envoy(&server)
            .grid_profile()
            .details(&DetailsQuery::default())
            .await
            .expect("details decode");

        let languages: Vec<_> = details.languages.keys().collect();
        assert_eq!(languages, ["en"]);
    }

    #[tokio::test]
    async fn profile_encodes_path() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/ivp/grest/profile/G99-1-6%3A2020%20UK/1.2.10",
            fixture_response("envoy", "grest-profile"),
        )
        .await;

        test_envoy(&server)
            .grid_profile()
            .profile("G99-1-6:2020 UK", "1.2.10")
            .await
            .expect("request reaches the encoded path");
    }
}
