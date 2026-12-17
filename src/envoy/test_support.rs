//! Helpers for tests that talk to an [`Envoy`] backed by a mock server.

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::auth::TokenProvider;
use crate::auth::test_support::fixture;
use crate::envoy::{Envoy, EnvoyBuilder};

/// Session id the mocked `/auth/check_jwt` hands out.
pub(crate) const SESSION_ID: &str = "abc";

/// Build a `wiremock` response from a fixture's status code and body.
pub(crate) fn fixture_response(category: &str, name: &str) -> ResponseTemplate {
    let (status, body) = fixture(category, name);
    ResponseTemplate::new(status).set_body_string(body)
}

/// Start a builder pointed at `server`.
pub(crate) fn test_builder(server: &MockServer) -> EnvoyBuilder {
    let url = server.uri().parse().expect("mock server URI is a URL");
    Envoy::builder().base_url(url)
}

/// Build an unauthenticated `Envoy` pointed at `server`.
pub(crate) fn test_envoy(server: &MockServer) -> Envoy {
    test_builder(server).build().expect("test Envoy builds")
}

/// Build an `Envoy` pointed at `server` that authenticates with `provider`.
///
/// Mounts [`mount_check_jwt`] on `server`.
pub(crate) async fn test_envoy_with(
    server: &MockServer,
    provider: impl TokenProvider + 'static,
) -> Envoy {
    mount_check_jwt(server).await;
    test_builder(server)
        .token_provider(provider)
        .build()
        .expect("test Envoy builds")
}

/// Mount a `/auth/check_jwt` that accepts any token and sets [`SESSION_ID`].
pub(crate) async fn mount_check_jwt(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/auth/check_jwt"))
        .respond_with(
            fixture_response("envoy", "authenticate-valid").insert_header(
                "set-cookie",
                format!("sessionId={SESSION_ID}; Secure; HttpOnly; path=/").as_str(),
            ),
        )
        .mount(server)
        .await;
}

/// Mount `response` for `GET path`.
pub(crate) async fn mount_get(server: &MockServer, path_str: &str, response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(path_str))
        .respond_with(response)
        .mount(server)
        .await;
}
