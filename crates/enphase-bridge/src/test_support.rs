//! Helpers for unit tests that talk to a mocked gateway.

use enphase_api::Envoy;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Every `(path, fixture)` pair a full read of the gateway touches.
const FIXTURE_SET: &[(&str, &str)] = &[
    ("/info", "info"),
    ("/ivp/mod", "mod-devlist"),
    ("/ivp/mod/1090519312/mode/power", "get-power"),
    ("/ivp/mod/603980032/mode/power", "get-power"),
    ("/ivp/ss/dpel", "dpel-get"),
    ("/ivp/sc/pvlimit", "pvlimit"),
    ("/installer/agf/index.json", "agf-index"),
    ("/production.json", "production-json"),
    ("/api/v1/production/inverters", "v1-production-inverters"),
    ("/ivp/meters", "meters-list"),
    ("/ivp/meters/readings", "meters-readings"),
];

/// Load `fixtures/envoy/<name>.json` as a mock response.
///
/// # Arguments
///
/// * `name` - Fixture file name without the extension.
///
/// # Returns
///
/// A response carrying the fixture's status code and body.
///
/// # Panics
///
/// Panics when the fixture is missing, is not JSON, or lacks a `status_code`
/// or `body`.
pub(crate) fn fixture_response(name: &str) -> ResponseTemplate {
    let file = format!(
        "{}/../../fixtures/envoy/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let content = std::fs::read_to_string(&file).expect("fixture file is readable");
    let value: serde_json::Value = serde_json::from_str(&content).expect("fixture is JSON");
    let status = value
        .get("status_code")
        .and_then(serde_json::Value::as_u64)
        .and_then(|code| u16::try_from(code).ok())
        .expect("fixture has a status_code");
    let body = value
        .get("body")
        .and_then(serde_json::Value::as_str)
        .expect("fixture has a body");
    ResponseTemplate::new(status).set_body_string(body)
}

/// Answer `GET path` with `response`.
///
/// # Arguments
///
/// * `server` - Mock server to mount on.
/// * `path_str` - Request path to match.
/// * `response` - Response to give.
pub(crate) async fn mount_get(server: &MockServer, path_str: &str, response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(path_str))
        .respond_with(response)
        .mount(server)
        .await;
}

/// Mount the fixtures a full read of the gateway needs.
///
/// # Arguments
///
/// * `server` - Mock server to mount on.
pub(crate) async fn mount_fixture_set(server: &MockServer) {
    for &(path_str, name) in FIXTURE_SET {
        mount_get(server, path_str, fixture_response(name)).await;
    }
}

/// Build an unauthenticated [`Envoy`] pointed at `server`.
///
/// # Arguments
///
/// * `server` - Mock server to talk to.
///
/// # Returns
///
/// The client.
///
/// # Panics
///
/// Panics when the server URI does not parse or the client does not build.
pub(crate) fn envoy_for(server: &MockServer) -> Envoy {
    let url = server.uri().parse().expect("mock server URI is a URL");
    Envoy::builder()
        .base_url(url)
        .build()
        .expect("test Envoy builds")
}
