use alloc::sync::Arc;
use core::future::Future;
use core::pin::Pin;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use pretty_assertions::assert_eq;
use reqwest::{Method, StatusCode, Url};
use rstest::rstest;
use serde_json::json;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::test_support::{
    fixture_response, mount_check_jwt, mount_get, test_builder, test_envoy, test_envoy_with,
};
use super::*;
use crate::auth::test_support::jwt;
use crate::auth::{AuthError, Token, TokenProvider, TokenStore};
use crate::error::{Error, Result};
use crate::grid_profile::GridProfile;
use crate::inverters::Inverters;
use crate::limits::{ExportLimit, Limits};
use crate::system::System;
use crate::types::{DeviceEid, PowerState};

/// Lifetime of a token that is not near expiry.
const LONG: Duration = Duration::from_hours(24);

/// A token expiring `ttl` from now, made distinct by `jti`.
fn token(ttl: Duration, jti: &str) -> Token {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock is after the epoch")
        .as_secs();
    let claims =
        json!({"exp": now.saturating_add(ttl.as_secs()), "enphaseUser": "owner", "jti": jti});
    Token::parse(&jwt(&claims)).expect("valid token")
}

fn bearer(token: &Token) -> String {
    format!("Bearer {}", token.as_str())
}

/// Hands out `tokens` in order, repeating the last, and counts fetches.
#[derive(Debug, Clone)]
struct CountingProvider {
    tokens: Arc<[Token]>,
    fetches: Arc<AtomicUsize>,
}

impl CountingProvider {
    fn new(tokens: &[Token]) -> Self {
        Self {
            tokens: tokens.into(),
            fetches: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn fetches(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }
}

impl TokenProvider for CountingProvider {
    fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<Token>> + Send + '_>> {
        let n = self.fetches.fetch_add(1, Ordering::SeqCst);
        let token = self
            .tokens
            .get(n)
            .or_else(|| self.tokens.last())
            .cloned()
            .expect("provider has tokens");
        Box::pin(async move { Ok(token) })
    }
}

/// A store that always holds the same token.
#[derive(Debug)]
struct FixedStore(Token);

impl TokenStore for FixedStore {
    fn load(&self) -> Result<Option<Token>> {
        Ok(Some(self.0.clone()))
    }

    fn save(&self, _token: &Token) -> Result<()> {
        Ok(())
    }
}

async fn requests_to(server: &MockServer, target: &str) -> Vec<wiremock::Request> {
    server
        .received_requests()
        .await
        .expect("request recording is on")
        .into_iter()
        .filter(|request| request.url.path() == target)
        .collect()
}

/// Bearer tokens presented to `/auth/check_jwt`, in order.
async fn checked_tokens(server: &MockServer) -> Vec<String> {
    requests_to(server, "/auth/check_jwt")
        .await
        .iter()
        .filter_map(|request| {
            request
                .headers
                .get("authorization")?
                .to_str()
                .ok()
                .map(str::to_owned)
        })
        .collect()
}

/// Accept `token` at `/auth/check_jwt` once, then refuse it, as after a
/// revocation.
async fn revoke_after_first_check(server: &MockServer, token: &Token) {
    Mock::given(method("GET"))
        .and(path("/auth/check_jwt"))
        .and(header("authorization", bearer(token).as_str()))
        .respond_with(fixture_response("envoy", "authenticate-valid"))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/auth/check_jwt"))
        .and(header("authorization", bearer(token).as_str()))
        .respond_with(fixture_response("envoy", "authenticate-invalid"))
        .with_priority(2)
        .mount(server)
        .await;
}

/// Hands out one token, then fails every later fetch, as when the cloud is
/// unreachable.
#[derive(Debug, Clone)]
struct OnceProvider {
    token: Token,
    fetches: Arc<AtomicUsize>,
}

impl TokenProvider for OnceProvider {
    fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<Token>> + Send + '_>> {
        let result = if self.fetches.fetch_add(1, Ordering::SeqCst) == 0 {
            Ok(self.token.clone())
        } else {
            Err(AuthError::TokenRequestRejected {
                status: StatusCode::SERVICE_UNAVAILABLE,
            }
            .into())
        };
        Box::pin(async move { result })
    }
}

#[test]
fn handles_are_send_sync() {
    fn assert_traits<T>()
    where
        T: Send + Sync + Clone + 'static,
    {
    }
    fn assert_send<T>()
    where
        T: Send,
    {
    }
    assert_traits::<Envoy>();
    assert_traits::<System>();
    assert_traits::<crate::telemetry::Telemetry>();
    assert_traits::<Inverters>();
    assert_traits::<Limits>();
    assert_traits::<crate::meters::Meters>();
    assert_traits::<GridProfile>();
    assert_send::<EnvoyBuilder>();
}

#[test]
fn futures_are_send() {
    fn assert_send<F>(_: F)
    where
        F: Send,
    {
    }
    let envoy = Envoy::new("envoy.local").expect("valid host");
    let tok = token(LONG, "a");
    assert_send(envoy.get_json::<serde_json::Value>("/x"));
    assert_send(envoy.get_text("/x"));
    assert_send(envoy.send_json::<_, serde_json::Value>(Method::PUT, "/x", &()));
    assert_send(envoy.send_text(Method::PUT, "/x", &()));
    assert_send(envoy.check_token(&tok));
    let eid = DeviceEid::from(1);
    assert_send(envoy.system().info());
    assert_send(envoy.system().home());
    assert_send(
        envoy
            .system()
            .inventory(&crate::system::InventoryQuery::default()),
    );
    assert_send(envoy.system().events());
    assert_send(envoy.system().inventory_table());
    assert_send(envoy.system().dcc_table());
    assert_send(envoy.system().cloud_reporting());
    assert_send(envoy.system().tariff());
    assert_send(envoy.system().firmware_config());
    assert_send(envoy.system().firmware_state());
    assert_send(envoy.system().set_tariff(&crate::system::Tariff::default()));
    assert_send(envoy.telemetry().production());
    assert_send(envoy.telemetry().production_v1());
    assert_send(envoy.telemetry().inverter_output());
    assert_send(envoy.telemetry().energy());
    assert_send(envoy.telemetry().device_data());
    let meter = crate::types::MeterEid::from(1);
    assert_send(envoy.meters().list());
    assert_send(envoy.meters().get(meter));
    assert_send(envoy.meters().readings());
    assert_send(envoy.meters().reading(meter));
    assert_send(envoy.meters().cts());
    assert_send(envoy.meters().ct(meter));
    assert_send(envoy.meters().ct_reversal(meter));
    assert_send(envoy.meters().storage_ct());
    assert_send(envoy.meters().reports());
    assert_send(envoy.meters().consumption_report());
    assert_send(envoy.meters().production_report());
    assert_send(envoy.meters().grid_reading());
    assert_send(envoy.meters().live_status());
    assert_send(envoy.meters().live_stream());
    assert_send(envoy.meters().enable_live_stream());
    assert_send(envoy.meters().disable_live_stream());
    assert_send(envoy.meters().stream());
    assert_send(envoy.inverters().list());
    assert_send(envoy.inverters().power(eid));
    assert_send(envoy.inverters().set_power(eid, PowerState::Off));
    assert_send(envoy.inverters().all_power());
    assert_send(envoy.inverters().set_all_power(PowerState::Off));
    assert_send(envoy.inverters().status());
    assert_send(envoy.inverters().scan_status());
    assert_send(envoy.inverters().comm_check());
    assert_send(envoy.limits().pv_limit());
    let pv = crate::limits::PvLimit::new(false, crate::types::Percent::new(0).expect("valid"));
    assert_send(envoy.limits().set_pv_limit(&pv));
    assert_send(envoy.limits().secondary_control());
    assert_send(envoy.limits().power_export_limits());
    assert_send(envoy.limits().power_control());
    assert_send(envoy.limits().distributed_energy());
    assert_send(envoy.limits().export_limit());
    assert_send(envoy.limits().set_export_limit(&ExportLimit::export(0.0)));
    assert_send(envoy.grid_profile().list());
    assert_send(
        envoy
            .grid_profile()
            .details(&crate::grid_profile::DetailsQuery::default()),
    );
    assert_send(envoy.grid_profile().inverter_phases());
    assert_send(envoy.grid_profile().inverter_status());
    assert_send(envoy.grid_profile().profile("p", "1"));
    assert_send(envoy.grid_profile().select("p"));
    assert_send(envoy.grid_profile().upload(Vec::new()));
}

#[rstest]
#[case::forbidden(StatusCode::FORBIDDEN)]
#[case::not_found(StatusCode::NOT_FOUND)]
#[case::server_error(StatusCode::INTERNAL_SERVER_ERROR)]
#[tokio::test]
async fn status_maps_to_error(#[case] status: StatusCode) {
    let server = MockServer::start().await;
    mount_get(&server, "/x", ResponseTemplate::new(status)).await;

    let result = test_envoy(&server).get_text("/x").await;

    let Err(Error::Status {
        method: got_method,
        path: got_path,
        status: got_status,
    }) = result
    else {
        panic!("expected Error::Status, got {result:?}");
    };
    assert_eq!(
        (got_method, got_path.as_str(), got_status),
        (Method::GET, "/x", status)
    );
}

#[tokio::test]
async fn session_cookie_reused() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .and(header("cookie", "sessionId=abc"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .expect(2)
        .mount(&server)
        .await;
    let envoy = test_envoy_with(&server, CountingProvider::new(&[token(LONG, "a")])).await;

    envoy.get_text("/x").await.expect("first request succeeds");
    envoy.get_text("/x").await.expect("second request succeeds");

    assert_eq!(requests_to(&server, "/auth/check_jwt").await.len(), 1);
}

#[tokio::test]
async fn refreshes_near_expiry() {
    let server = MockServer::start().await;
    mount_get(&server, "/x", ResponseTemplate::new(200)).await;
    let provider =
        CountingProvider::new(&[token(Duration::from_secs(60), "short"), token(LONG, "long")]);
    let envoy = test_envoy_with(&server, provider.clone()).await;

    envoy.get_text("/x").await.expect("first request succeeds");
    envoy.get_text("/x").await.expect("second request succeeds");

    assert_eq!(provider.fetches(), 2);
}

/// Answer `GET /x` with 401 for `stale` and 200 for `fresh`.
async fn mount_401_then_ok(server: &MockServer, stale: &Token, fresh: &Token, delay: Duration) {
    Mock::given(method("GET"))
        .and(path("/x"))
        .and(header("authorization", bearer(stale).as_str()))
        .respond_with(ResponseTemplate::new(401).set_delay(delay))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .and(header("authorization", bearer(fresh).as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(server)
        .await;
}

#[tokio::test]
async fn retry_once_on_401() {
    let server = MockServer::start().await;
    let (stale, fresh) = (token(LONG, "stale"), token(LONG, "fresh"));
    mount_401_then_ok(&server, &stale, &fresh, Duration::ZERO).await;
    revoke_after_first_check(&server, &stale).await;
    let provider = CountingProvider::new(&[stale, fresh]);
    let envoy = test_envoy_with(&server, provider.clone()).await;

    let body = envoy.get_text("/x").await.expect("retry succeeds");

    assert_eq!((body.as_str(), provider.fetches()), ("ok", 2));
}

#[tokio::test]
async fn second_401_is_returned() {
    let server = MockServer::start().await;
    mount_get(&server, "/x", ResponseTemplate::new(401)).await;
    let provider = CountingProvider::new(&[token(LONG, "a"), token(LONG, "b")]);
    let envoy = test_envoy_with(&server, provider.clone()).await;

    let result = envoy.get_text("/x").await;

    assert_eq!(
        result.expect_err("401 persists").status(),
        Some(StatusCode::UNAUTHORIZED)
    );
    assert_eq!(
        (provider.fetches(), requests_to(&server, "/x").await.len()),
        (1, 2)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_401_refreshes_once() {
    let server = MockServer::start().await;
    let (stale, fresh) = (token(LONG, "stale"), token(LONG, "fresh"));
    // The delay keeps both requests in flight with the stale token
    // before either sees its 401.
    mount_401_then_ok(&server, &stale, &fresh, Duration::from_millis(200)).await;
    revoke_after_first_check(&server, &stale).await;
    let provider = CountingProvider::new(&[stale, fresh]);
    let envoy = test_envoy_with(&server, provider.clone()).await;

    let first = tokio::spawn({
        let handle = envoy.clone();
        async move { handle.get_text("/x").await }
    });
    let second = tokio::spawn(async move { envoy.get_text("/x").await });
    let results = (
        first.await.expect("task completes"),
        second.await.expect("task completes"),
    );

    assert!(results.0.is_ok() && results.1.is_ok(), "{results:?}");
    assert_eq!(
        (provider.fetches(), requests_to(&server, "/x").await.len()),
        (2, 4)
    );
}

#[tokio::test]
async fn session_expiry_reuses_held_token() {
    let server = MockServer::start().await;
    let held = token(LONG, "held");
    Mock::given(method("GET"))
        .and(path("/auth/check_jwt"))
        .respond_with(
            fixture_response("envoy", "authenticate-valid")
                .insert_header("set-cookie", "sessionId=old; path=/"),
        )
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/auth/check_jwt"))
        .respond_with(
            fixture_response("envoy", "authenticate-valid")
                .insert_header("set-cookie", "sessionId=new; path=/"),
        )
        .mount(&server)
        .await;
    for (session, status) in [("old", 401), ("new", 200)] {
        Mock::given(method("GET"))
            .and(path("/x"))
            .and(header("cookie", format!("sessionId={session}").as_str()))
            .respond_with(ResponseTemplate::new(status).set_body_string("ok"))
            .mount(&server)
            .await;
    }
    let provider = CountingProvider::new(core::slice::from_ref(&held));
    let envoy = test_builder(&server)
        .token_provider(provider.clone())
        .build()
        .expect("Envoy builds");

    let body = envoy.get_text("/x").await.expect("retry succeeds");

    assert_eq!(
        (
            body.as_str(),
            provider.fetches(),
            checked_tokens(&server).await
        ),
        ("ok", 1, vec![bearer(&held), bearer(&held)])
    );
}

#[tokio::test]
async fn refused_stored_token_falls_through_to_provider() {
    let server = MockServer::start().await;
    let (stored, fresh) = (token(LONG, "stored"), token(LONG, "fresh"));
    mount_check_jwt(&server).await;
    revoke_after_first_check(&server, &stored).await;
    mount_401_then_ok(&server, &stored, &fresh, Duration::ZERO).await;
    let provider = CountingProvider::new(core::slice::from_ref(&fresh));
    let envoy = test_builder(&server)
        .token_provider(provider.clone())
        .token_store(FixedStore(stored.clone()))
        .build()
        .expect("Envoy builds");

    let body = envoy.get_text("/x").await.expect("retry succeeds");

    assert_eq!(
        (
            body.as_str(),
            provider.fetches(),
            checked_tokens(&server).await
        ),
        (
            "ok",
            1,
            vec![bearer(&stored), bearer(&stored), bearer(&fresh)]
        )
    );
}

#[tokio::test]
async fn failed_refresh_keeps_old_credentials() {
    let server = MockServer::start().await;
    mount_get(&server, "/x", ResponseTemplate::new(200)).await;
    let short = token(Duration::from_secs(60), "short");
    let provider = OnceProvider {
        token: short.clone(),
        fetches: Arc::new(AtomicUsize::new(0)),
    };
    let envoy = test_envoy_with(&server, provider.clone()).await;

    envoy.get_text("/x").await.expect("first request succeeds");
    envoy
        .get_text("/x")
        .await
        .expect("second request keeps the held token");

    let sent: Vec<_> = requests_to(&server, "/x")
        .await
        .iter()
        .filter_map(|request| {
            request
                .headers
                .get("authorization")?
                .to_str()
                .ok()
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(
        (provider.fetches.load(Ordering::SeqCst), sent),
        (2, vec![bearer(&short), bearer(&short)])
    );
}

#[tokio::test]
async fn store_used_before_provider() {
    let server = MockServer::start().await;
    mount_check_jwt(&server).await;
    mount_get(&server, "/x", ResponseTemplate::new(200)).await;
    let provider = CountingProvider::new(&[token(LONG, "fetched")]);
    let envoy = test_builder(&server)
        .token_provider(provider.clone())
        .token_store(FixedStore(token(LONG, "stored")))
        .build()
        .expect("Envoy builds");

    envoy.get_text("/x").await.expect("request succeeds");

    assert_eq!(provider.fetches(), 0);
}

#[test]
fn builder_requires_host() {
    let result = Envoy::builder().build();
    assert!(matches!(result, Err(Error::InvalidInput(_))), "{result:?}");
}

fn url(text: &str) -> Url {
    text.parse().expect("valid URL")
}

#[rstest]
#[case::host_with_userinfo(Envoy::builder().host("user:hunter2@envoy.local"))]
#[case::host_with_password_only(Envoy::builder().host(":hunter2@envoy.local"))]
#[case::base_url_with_userinfo(Envoy::builder().base_url(url("http://user:hunter2@envoy.local/")))]
#[case::base_url_with_path(Envoy::builder().base_url(url("http://envoy.local/hunter2/")))]
#[case::base_url_cannot_be_a_base(Envoy::builder().base_url(url("data:hunter2")))]
fn builder_rejects_target_without_echoing_it(#[case] builder: EnvoyBuilder) {
    let result = builder.build();

    let Err(Error::InvalidInput(message)) = result else {
        panic!("expected Error::InvalidInput, got {result:?}");
    };
    assert!(
        !message.contains("hunter2") && !message.contains("envoy.local"),
        "{message}"
    );
}

#[tokio::test]
async fn escape_hatch_encodes_nothing() {
    let server = MockServer::start().await;
    mount_get(
        &server,
        "/ivp/meters/readings",
        ResponseTemplate::new(200).set_body_string("[]"),
    )
    .await;

    let value: serde_json::Value = test_envoy(&server)
        .get_json("/ivp/meters/readings")
        .await
        .expect("request succeeds");

    assert_eq!(value, json!([]));
}

#[rstest]
#[case::scheme_relative("//evil.example/x")]
#[case::absolute("https://evil.example/x")]
#[tokio::test]
async fn escape_hatch_rejects_other_origins(#[case] target: &str) {
    let server = MockServer::start().await;
    let provider = CountingProvider::new(&[token(LONG, "a")]);
    let envoy = test_envoy_with(&server, provider.clone()).await;

    let result = envoy.get_text(target).await;

    assert!(matches!(result, Err(Error::InvalidInput(_))), "{result:?}");
    assert_eq!(provider.fetches(), 0);
}

#[rstest]
#[case::space_and_slash("a b/c", "/ivp/x/a%20b%2Fc")]
#[case::colon("G99-1-6:2020", "/ivp/x/G99-1-6%3A2020")]
#[tokio::test]
async fn segments_are_percent_encoded(#[case] segment: &str, #[case] encoded: &str) {
    let server = MockServer::start().await;
    mount_get(&server, encoded, ResponseTemplate::new(200)).await;
    let segments = [segment];
    let spec = RequestSpec::new(Method::GET, PathSpec::Segments("/ivp/x", &segments));

    test_envoy(&server)
        .execute(spec)
        .await
        .expect("request reaches the encoded path");
}

#[rstest]
#[case::dot(&["."])]
#[case::dot_dot(&[".."])]
#[case::trailing_dot_dot(&["a", ".."])]
#[case::empty(&[""])]
#[case::trailing_empty(&["a", ""])]
#[tokio::test]
async fn unsafe_segments_are_rejected(#[case] segments: &[&str]) {
    let server = MockServer::start().await;
    let provider = CountingProvider::new(&[token(LONG, "a")]);
    let envoy = test_envoy_with(&server, provider.clone()).await;
    let spec = RequestSpec::new(Method::GET, PathSpec::Segments("/ivp/x", segments));

    let result = envoy.execute(spec).await;

    assert!(matches!(result, Err(Error::InvalidInput(_))), "{result:?}");
    assert_eq!(provider.fetches(), 0);
}

#[tokio::test]
async fn failed_refresh_backs_off() {
    let server = MockServer::start().await;
    mount_get(&server, "/x", ResponseTemplate::new(200)).await;
    let provider = OnceProvider {
        token: token(Duration::from_secs(60), "short"),
        fetches: Arc::new(AtomicUsize::new(0)),
    };
    let envoy = test_envoy_with(&server, provider.clone()).await;

    for _ in 0..3_u8 {
        envoy
            .get_text("/x")
            .await
            .expect("request keeps the held token");
    }

    assert_eq!(provider.fetches.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn short_replacement_backs_off() {
    let server = MockServer::start().await;
    mount_get(&server, "/x", ResponseTemplate::new(200)).await;
    let provider = CountingProvider::new(&[token(Duration::from_secs(60), "short")]);
    let envoy = test_envoy_with(&server, provider.clone()).await;

    for _ in 0..3_u8 {
        envoy.get_text("/x").await.expect("request succeeds");
    }

    assert_eq!(provider.fetches.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn forced_renewal_ignores_back_off() {
    let server = MockServer::start().await;
    let short = token(Duration::from_secs(60), "short");
    for (status, times, priority) in [(200, Some(2), 1), (401, Some(1), 2), (200, None, 3)] {
        let mock = Mock::given(method("GET"))
            .and(path("/x"))
            .respond_with(ResponseTemplate::new(status).set_body_string("ok"))
            .with_priority(priority);
        match times {
            Some(n) => mock.up_to_n_times(n),
            None => mock,
        }
        .mount(&server)
        .await;
    }
    let provider = OnceProvider {
        token: short.clone(),
        fetches: Arc::new(AtomicUsize::new(0)),
    };
    let envoy = test_envoy_with(&server, provider.clone()).await;

    envoy.get_text("/x").await.expect("first request succeeds");
    envoy
        .get_text("/x")
        .await
        .expect("refresh fails, held token kept");
    let body = envoy.get_text("/x").await.expect("401 renews and retries");

    assert_eq!(
        (
            body.as_str(),
            provider.fetches.load(Ordering::SeqCst),
            checked_tokens(&server).await
        ),
        ("ok", 2, vec![bearer(&short), bearer(&short)])
    );
}

#[tokio::test]
async fn check_token_validates_without_storing() {
    let server = MockServer::start().await;
    let (valid, invalid) = (token(LONG, "valid"), token(LONG, "invalid"));
    Mock::given(method("GET"))
        .and(path("/auth/check_jwt"))
        .and(header("authorization", bearer(&invalid).as_str()))
        .respond_with(fixture_response("envoy", "authenticate-invalid"))
        .with_priority(1)
        .mount(&server)
        .await;
    mount_get(&server, "/x", ResponseTemplate::new(200)).await;
    let provider = CountingProvider::new(&[token(LONG, "fetched")]);
    let envoy = test_envoy_with(&server, provider.clone()).await;

    envoy
        .check_token(&valid)
        .await
        .expect("valid token accepted");
    let rejected = envoy.check_token(&invalid).await;
    envoy.get_text("/x").await.expect("request succeeds");

    assert_eq!(
        rejected.expect_err("invalid token refused").status(),
        Some(StatusCode::UNAUTHORIZED)
    );
    assert_eq!(
        checked_tokens(&server).await,
        [
            bearer(&valid),
            bearer(&invalid),
            bearer(&token_of(&provider))
        ]
    );
    assert_eq!(provider.fetches(), 1);
}

fn token_of(provider: &CountingProvider) -> Token {
    provider
        .tokens
        .first()
        .cloned()
        .expect("provider has a token")
}

/// A store whose file cannot be read.
#[derive(Debug)]
struct UnreadableStore;

impl TokenStore for UnreadableStore {
    fn load(&self) -> Result<Option<Token>> {
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into())
    }

    fn save(&self, _token: &Token) -> Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn unreadable_store_falls_back_to_provider() {
    let server = MockServer::start().await;
    mount_get(&server, "/x", ResponseTemplate::new(200)).await;
    let provider = CountingProvider::new(&[token(LONG, "fetched")]);
    mount_check_jwt(&server).await;
    let envoy = test_builder(&server)
        .token_provider(provider.clone())
        .token_store(UnreadableStore)
        .build()
        .expect("Envoy builds");

    envoy.get_text("/x").await.expect("request succeeds");

    assert_eq!(provider.fetches(), 1);
}

#[rstest]
#[case::renewing_held_token(true, 1)]
#[case::opening_with_stored_token(false, 0)]
#[tokio::test]
async fn gateway_failure_during_session_setup_is_returned(
    #[case] held: bool,
    #[case] expected_fetches: usize,
) {
    let server = MockServer::start().await;
    if held {
        Mock::given(method("GET"))
            .and(path("/auth/check_jwt"))
            .respond_with(fixture_response("envoy", "authenticate-valid"))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/auth/check_jwt"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    mount_get(&server, "/x", ResponseTemplate::new(401)).await;
    let provider = CountingProvider::new(&[token(LONG, "fetched")]);
    let base = test_builder(&server).token_provider(provider.clone());
    let envoy = if held {
        base
    } else {
        base.token_store(FixedStore(token(LONG, "stored")))
    }
    .build()
    .expect("Envoy builds");

    let error = envoy.get_text("/x").await.expect_err("session setup fails");

    assert_eq!(
        (error.to_string(), provider.fetches()),
        (
            "GET /auth/check_jwt returned 500 Internal Server Error".to_owned(),
            expected_fetches
        )
    );
}

#[tokio::test]
async fn send_json_sends_body_and_decodes_reply() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/admin/lib/tariff"))
        .and(header("content-type", "application/json"))
        .and(body_json(json!({"tariff": {"currency": "AUD"}})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status": "ok"})))
        .expect(1)
        .mount(&server)
        .await;

    let reply: serde_json::Value = test_envoy(&server)
        .send_json(
            Method::PUT,
            "/admin/lib/tariff",
            &json!({"tariff": {"currency": "AUD"}}),
        )
        .await
        .expect("request succeeds");

    assert_eq!(reply, json!({"status": "ok"}));
}

#[tokio::test]
async fn custom_http_client_is_used() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .and(header("x-client", "custom"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "x-client",
        reqwest::header::HeaderValue::from_static("custom"),
    );
    let client = reqwest::Client::builder()
        .default_headers(headers)
        .build()
        .expect("client builds");

    test_builder(&server)
        .http_client(client)
        .build()
        .expect("Envoy builds")
        .get_text("/x")
        .await
        .expect("request goes through the custom client");
}

#[tokio::test]
async fn debug_omits_credentials() {
    let server = MockServer::start().await;
    mount_get(&server, "/x", ResponseTemplate::new(200)).await;
    let held = token(LONG, "held");
    let envoy = test_envoy_with(&server, CountingProvider::new(core::slice::from_ref(&held))).await;
    envoy.get_text("/x").await.expect("request succeeds");

    let debug = format!("{envoy:?}");

    assert!(!debug.contains(held.as_str()), "{debug}");
    assert!(!debug.contains("sessionId"), "{debug}");
}

/// Delay the mock server adds to each response in the concurrency tests.
const SLOW: Duration = Duration::from_millis(300);

#[rstest]
#[case::default(None, false)]
#[case::two(Some(2), true)]
#[tokio::test]
async fn concurrent_requests_overlap_only_when_allowed(
    #[case] limit: Option<usize>,
    #[case] overlap: bool,
) {
    let server = MockServer::start().await;
    mount_get(&server, "/x", ResponseTemplate::new(200).set_delay(SLOW)).await;
    let builder = test_builder(&server);
    let envoy = match limit {
        Some(n) => builder.max_concurrent_requests(n),
        None => builder,
    }
    .build()
    .expect("test Envoy builds");

    let start = Instant::now();
    let results = tokio::join!(envoy.get_text("/x"), envoy.get_text("/x"));
    let elapsed = start.elapsed();

    assert!(results.0.is_ok() && results.1.is_ok(), "{results:?}");
    assert_eq!(elapsed < SLOW.saturating_mul(2), overlap, "{elapsed:?}");
}

#[test]
fn zero_concurrent_requests_rejected() {
    let result = Envoy::builder()
        .host("envoy.local")
        .max_concurrent_requests(0)
        .build();

    assert!(matches!(result, Err(Error::InvalidInput(_))), "{result:?}");
}

#[test]
fn token_store_requires_provider() {
    let result = Envoy::builder()
        .host("envoy.local")
        .token_store(FixedStore(token(LONG, "stored")))
        .build();

    assert!(matches!(result, Err(Error::InvalidInput(_))), "{result:?}");
}

#[tokio::test]
async fn default_client_keeps_a_slow_stream_open() {
    use futures_util::StreamExt as _;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let idle = Duration::from_millis(300);
    let frame = include_str!("../../fixtures/envoy/stream-meter.txt")
        .split("\n\n")
        .next()
        .expect("fixture has a frame");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listener binds");
    let addr = listener.local_addr().expect("listener has an address");
    let body = format!("{frame}\n\n");
    tokio::spawn(async move {
        let (mut socket, _peer) = listener.accept().await.expect("client connects");
        let mut request = [0_u8; 1024];
        let _read = socket.read(&mut request).await.expect("request arrives");
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        socket.write_all(head.as_bytes()).await.expect("head sent");
        // Five frames 150 ms apart outlast `idle` in total but never go silent for it.
        for _ in 0..5_u8 {
            socket.write_all(body.as_bytes()).await.expect("frame sent");
            tokio::time::sleep(idle / 2).await;
        }
    });
    let url = Url::parse(&format!("http://{addr}")).expect("valid url");
    let envoy = Envoy::builder()
        .base_url(url)
        .http_client(super::builder::default_client(idle).expect("client builds"))
        .build()
        .expect("envoy builds");

    let items: Vec<_> = envoy
        .meters()
        .stream()
        .await
        .expect("stream opens")
        .collect()
        .await;

    assert_eq!(items.len(), 5);
    assert!(items.iter().all(Result::is_ok), "{items:?}");
}

#[tokio::test]
async fn open_stream_leaves_room_for_requests() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listener binds");
    let addr = listener.local_addr().expect("listener has an address");
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _peer)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut request = [0_u8; 1024];
                let Ok(read) = socket.read(&mut request).await else {
                    return;
                };
                let head = String::from_utf8_lossy(request.get(..read).unwrap_or_default());
                if head.starts_with("GET /stream/meter") {
                    let reply = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n";
                    if socket.write_all(reply.as_bytes()).await.is_ok() {
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                } else {
                    let reply = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
                    let _written = socket.write_all(reply.as_bytes()).await;
                }
            });
        }
    });
    let envoy = Envoy::builder()
        .base_url(Url::parse(&format!("http://{addr}")).expect("valid url"))
        .build()
        .expect("envoy builds");

    let _stream = envoy.meters().stream().await.expect("stream opens");
    let body = tokio::time::timeout(Duration::from_secs(5), envoy.get_text("/x"))
        .await
        .expect("request is not blocked by the open stream")
        .expect("request succeeds");

    assert_eq!(body, "ok");
}
