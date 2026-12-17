//! Grid profiles: listing, selecting and uploading.

use reqwest::Method;
use serde::{Deserialize, Serialize};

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
#[must_use]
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
}

// MARK: Models

/// The profiles on the gateway, from [`GridProfile::list`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ProfileIndex {
    /// Name of the profile in use.
    pub selected_profile: String,
    /// Id of the profile in use, in `name:version` form.
    pub selected_profile_id: String,
    /// Profiles that can be selected.
    pub profiles: Vec<Profile>,
}

/// One selectable profile.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Profile {
    /// Id in `name:version` form, such as `AUS_A:1.2`.
    pub profile_id: String,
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
    use wiremock::matchers::{body_string, body_string_contains, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::envoy::test_support::{fixture_response, mount_get, test_envoy};
    use crate::error::Error;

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
            .map(|p| p.profile_id.as_str())
            .collect();
        assert_eq!(
            (index.selected_profile_id.as_str(), ids),
            ("AUS_A:1.2", vec!["AUS_A:1.2", "AUS_B:1.2"])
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
}
