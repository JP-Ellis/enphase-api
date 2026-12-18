//! Helpers shared by the unit tests.

use std::path::Path;

use enphase_api::Envoy;
use serde_json::Value;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::controls::Controls;

/// Build a response from the status and body of a `fixtures/envoy` capture.
pub fn fixture_response(name: &str) -> ResponseTemplate {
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

/// Build [`Controls`] over an Envoy that talks to `server`.
pub fn controls_for(server: &MockServer) -> Controls {
    let url = server.uri().parse().expect("mock server URI is a URL");
    let envoy = Envoy::builder()
        .base_url(url)
        .build()
        .expect("Envoy builds");
    Controls::new(envoy)
}

/// Answer `GET route` with `response`.
pub async fn mount_get(server: &MockServer, route: &str, response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(response)
        .mount(server)
        .await;
}

/// Build [`Controls`] over an Envoy whose address refuses connections.
pub fn unreachable_controls() -> Controls {
    let url = "http://127.0.0.1:1".parse().expect("the address is a URL");
    let envoy = Envoy::builder()
        .base_url(url)
        .build()
        .expect("Envoy builds");
    Controls::new(envoy)
}
