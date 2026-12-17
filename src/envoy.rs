//! The [`Envoy`] handle and the request layer every endpoint goes through.

mod builder;
#[cfg(test)]
pub(crate) mod test_support;

use alloc::sync::Arc;
use core::fmt;
use core::time::Duration;

use reqwest::header::{CONTENT_TYPE, COOKIE, HeaderMap, HeaderValue, SET_COOKIE};
use reqwest::multipart::{Form, Part};
use reqwest::{Client, Method, Response, StatusCode, Url};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;
use tracing::{debug, warn};

pub use builder::EnvoyBuilder;

use crate::auth::{Token, TokenProvider, TokenStore};
use crate::error::{Error, Result, decode};

/// Path of the endpoint that turns a JWT into a session.
const CHECK_JWT_PATH: &str = "/auth/check_jwt";
/// Method used for [`CHECK_JWT_PATH`].
const CHECK_JWT_METHOD: Method = Method::GET;
/// Name of the session cookie set by [`CHECK_JWT_PATH`].
const SESSION_COOKIE: &str = "sessionId";

// MARK: Envoy

/// A handle to one Envoy gateway.
///
/// Cloning is cheap: clones share the HTTP client and the session. The handle
/// and every future it returns are `Send + Sync + 'static`, so they can be
/// moved into [`tokio::spawn`].
///
/// With a [`TokenProvider`], every request carries a token and a session
/// cookie. A token is replaced before it expires and, after a 401, replaced
/// and the request retried once.
///
/// # Example
///
/// ```no_run
/// use enphase_api::Envoy;
///
/// # async fn run() -> enphase_api::Result<()> {
/// let envoy = Envoy::new("envoy.local")?;
/// let info = envoy.get_text("/info.xml").await?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct Envoy {
    /// State shared between clones.
    inner: Arc<Inner>,
}

/// State shared by every clone of an [`Envoy`].
struct Inner {
    /// Client that sends every request.
    client: Client,
    /// URL that request paths are resolved against.
    base_url: Url,
    /// Token handling, when a provider is configured.
    auth: Option<Auth>,
}

impl fmt::Debug for Inner {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Inner")
            .field("base_url", &self.base_url.as_str())
            .field("authenticated", &self.auth.is_some())
            .finish_non_exhaustive()
    }
}

/// Where tokens come from and the session currently in use.
struct Auth {
    /// Source of new tokens.
    provider: Box<dyn TokenProvider>,
    /// Storage tried before the provider.
    store: Option<Box<dyn TokenStore>>,
    /// Time before expiry at which a token is replaced.
    margin: Duration,
    /// Current token and session.
    slot: Mutex<Slot>,
}

/// The token and session shared by every request.
#[derive(Default)]
struct Slot {
    /// Token in use.
    token: Option<Token>,
    /// Session id from the last successful `/auth/check_jwt`.
    session: Option<String>,
    /// Incremented each time the token is replaced.
    generation: u64,
}

/// Credentials copied out of the [`Slot`] for one request.
struct Credentials {
    /// Token to send as a bearer token.
    token: Token,
    /// Session id to send as a cookie.
    session: Option<String>,
    /// Generation of the slot these were copied from.
    generation: u64,
}

impl Envoy {
    /// Create an unauthenticated handle for the gateway at `https://{host}`.
    ///
    /// Use [`Envoy::builder`] to configure authentication or the HTTP client.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if `host` does not form a valid URL.
    #[inline]
    pub fn new(host: &str) -> Result<Self> {
        Self::builder().host(host).build()
    }

    /// Start configuring a handle.
    #[inline]
    pub fn builder() -> EnvoyBuilder {
        EnvoyBuilder::default()
    }

    /// `GET path` and decode the JSON response.
    ///
    /// `path` is used as given, so the caller is responsible for encoding it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status,
    /// [`Error::Decode`] if the body is not a `T`, and [`Error::Transport`] or
    /// an authentication error if the request cannot be made.
    #[inline]
    pub async fn get_json<T>(&self, path: &str) -> Result<T>
    where
        T: DeserializeOwned,
    {
        self.execute_json(RequestSpec::new(Method::GET, PathSpec::Raw(path)))
            .await
    }

    /// `GET path` and return the response body.
    ///
    /// `path` is used as given, so the caller is responsible for encoding it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status, and
    /// [`Error::Transport`] or an authentication error if the request cannot
    /// be made.
    #[inline]
    pub async fn get_text(&self, path: &str) -> Result<String> {
        self.execute(RequestSpec::new(Method::GET, PathSpec::Raw(path)))
            .await
    }

    /// Send `body` as JSON with `method` to `path` and decode the JSON response.
    ///
    /// `path` is used as given, so the caller is responsible for encoding it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if `body` cannot be serialized,
    /// [`Error::Status`] for a non-success status, [`Error::Decode`] if the
    /// response is not a `T`, and [`Error::Transport`] or an authentication
    /// error if the request cannot be made.
    #[inline]
    pub async fn send_json<B, T>(&self, method: Method, path: &str, body: &B) -> Result<T>
    where
        B: Serialize + ?Sized,
        T: DeserializeOwned,
    {
        let spec = RequestSpec {
            body: Body::json(body)?,
            ..RequestSpec::new(method, PathSpec::Raw(path))
        };
        self.execute_json(spec).await
    }

    /// Send `body` as JSON with `method` to `path` and return the response body.
    ///
    /// `path` is used as given, so the caller is responsible for encoding it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if `body` cannot be serialized,
    /// [`Error::Status`] for a non-success status, and [`Error::Transport`]
    /// or an authentication error if the request cannot be made.
    #[inline]
    pub async fn send_text<B>(&self, method: Method, path: &str, body: &B) -> Result<String>
    where
        B: Serialize + ?Sized,
    {
        let spec = RequestSpec {
            body: Body::json(body)?,
            ..RequestSpec::new(method, PathSpec::Raw(path))
        };
        self.execute(spec).await
    }

    /// Check `token` against `/auth/check_jwt` without using or storing it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] if the gateway refuses the token, and
    /// [`Error::Transport`] if the request cannot be made.
    #[inline]
    pub async fn check_token(&self, token: &Token) -> Result<()> {
        self.inner.check_jwt(token).await.map(drop)
    }

    /// Send `spec` and return the response body.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`] for a non-success status after at most one
    /// retry on 401, and any error from building the URL, obtaining a token
    /// or sending the request.
    pub(crate) async fn execute(&self, spec: RequestSpec<'_>) -> Result<String> {
        self.inner.execute(&spec).await.map(|(_path, body)| body)
    }

    /// Send `spec` and decode the JSON response.
    ///
    /// # Errors
    ///
    /// As [`Envoy::execute`], plus [`Error::Decode`] if the body is not a `T`.
    pub(crate) async fn execute_json<T>(&self, spec: RequestSpec<'_>) -> Result<T>
    where
        T: DeserializeOwned,
    {
        let (path, body) = self.inner.execute(&spec).await?;
        decode(&path, &body)
    }
}

// MARK: Requests

/// A request to send through [`Envoy::execute`].
#[expect(
    clippy::field_scoped_visibility_modifiers,
    reason = "endpoint modules build specs with struct literals"
)]
pub(crate) struct RequestSpec<'a> {
    /// HTTP method.
    pub(crate) method: Method,
    /// Path to request.
    pub(crate) path: PathSpec<'a>,
    /// Query parameters appended to the URL.
    pub(crate) query: &'a [(&'a str, &'a str)],
    /// Request body.
    pub(crate) body: Body,
}

impl<'a> RequestSpec<'a> {
    /// A request with no query and no body.
    pub(crate) const fn new(method: Method, path: PathSpec<'a>) -> Self {
        Self {
            method,
            path,
            query: &[],
            body: Body::None,
        }
    }
}

/// The path of a [`RequestSpec`].
pub(crate) enum PathSpec<'a> {
    /// A path used exactly as given.
    Raw(&'a str),
    /// A static prefix followed by segments, each percent-encoded.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first used by endpoint accessors")
    )]
    Segments(&'static str, &'a [&'a str]),
}

impl PathSpec<'_> {
    /// Resolve this path against `base`.
    ///
    /// Rejects a path that leaves the base origin, such as `//other.host/x`,
    /// so credentials are only ever sent to the gateway.
    fn resolve(&self, base: &Url) -> Result<Url> {
        let invalid =
            |e: &dyn fmt::Display| Error::InvalidInput(format!("invalid request path: {e}"));
        let url = match *self {
            Self::Raw(path) => base.join(path).map_err(|e| invalid(&e))?,
            Self::Segments(prefix, segments) => {
                let mut url = base.join(prefix).map_err(|e| invalid(&e))?;
                url.path_segments_mut()
                    .map_err(|()| invalid(&"base URL cannot have a path"))?
                    .pop_if_empty()
                    .extend(segments);
                url
            }
        };
        if url.origin() == base.origin() {
            Ok(url)
        } else {
            Err(invalid(&"path must stay on the gateway's origin"))
        }
    }
}

/// The body of a [`RequestSpec`].
///
/// Holds bytes so a retried request can rebuild it.
pub(crate) enum Body {
    /// No body.
    None,
    /// JSON sent as `application/json`.
    Json(Vec<u8>),
    /// JSON sent as `application/x-www-form-urlencoded`, as some endpoints expect.
    #[expect(dead_code, reason = "first used by grid_profile")]
    FormJson(Vec<u8>),
    /// A multipart upload with the bytes in field `file` under the given file name.
    #[expect(dead_code, reason = "first used by grid_profile")]
    Multipart(Vec<u8>, &'static str),
}

impl Body {
    /// Serialize `value` as a [`Body::Json`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if `value` cannot be serialized.
    pub(crate) fn json<B>(value: &B) -> Result<Self>
    where
        B: Serialize + ?Sized,
    {
        serde_json::to_vec(value)
            .map(Self::Json)
            .map_err(|e| Error::InvalidInput(format!("could not serialize request body: {e}")))
    }
}

// MARK: Session

impl Inner {
    /// Send `spec`, refreshing once on 401, and return the URL path and body.
    async fn execute(&self, spec: &RequestSpec<'_>) -> Result<(String, String)> {
        let mut url = spec.path.resolve(&self.base_url)?;
        if !spec.query.is_empty() {
            url.query_pairs_mut().extend_pairs(spec.query);
        }
        let credentials = self.credentials(None).await?;
        let mut response = self.send(spec, &url, credentials.as_ref()).await?;
        if response.status() == StatusCode::UNAUTHORIZED
            && let Some(stale) = credentials
        {
            debug!(path = url.path(), "401, refreshing token and retrying");
            let fresh = self.credentials(Some(stale.generation)).await?;
            response = self.send(spec, &url, fresh.as_ref()).await?;
        }
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Status {
                method: spec.method.clone(),
                path: url.path().to_owned(),
                status,
            });
        }
        Ok((url.path().to_owned(), response.text().await?))
    }

    /// Copy out the current credentials, replacing the token first if needed.
    ///
    /// `stale` is the generation of credentials the gateway refused. If no
    /// other request has replaced them since, a new token is fetched.
    async fn credentials(&self, stale: Option<u64>) -> Result<Option<Credentials>> {
        let Some(auth) = &self.auth else {
            return Ok(None);
        };
        let mut slot = auth.slot.lock().await;
        let forced = stale == Some(slot.generation);
        let expiring = slot
            .token
            .as_ref()
            .is_none_or(|token| token.expires_within(auth.margin));
        if forced || expiring {
            let (token, session) = self.new_session(auth, forced).await?;
            slot.token = Some(token);
            slot.session = session;
            slot.generation = slot.generation.wrapping_add(1);
        }
        Ok(slot.token.clone().map(|token| Credentials {
            token,
            session: slot.session.clone(),
            generation: slot.generation,
        }))
    }

    /// Obtain a token and open a session with it.
    ///
    /// Unless `forced`, a stored token is tried first; one the gateway
    /// refuses falls through to the provider.
    async fn new_session(&self, auth: &Auth, forced: bool) -> Result<(Token, Option<String>)> {
        if !forced && let Some(token) = auth.load() {
            match self.check_jwt(&token).await {
                Ok(session) => return Ok((token, session)),
                Err(err) if err.is_auth() => debug!("stored token refused, fetching a new one"),
                Err(err) => return Err(err),
            }
        }
        let token = auth.provider.fetch().await?;
        let session = self.check_jwt(&token).await?;
        if let Some(store) = &auth.store
            && let Err(err) = store.save(&token)
        {
            warn!(error = %err, "could not save token");
        }
        Ok((token, session))
    }

    /// Present `token` to `/auth/check_jwt` and return the session id it sets.
    ///
    /// Some firmware authenticates by bearer token alone and sets no cookie.
    async fn check_jwt(&self, token: &Token) -> Result<Option<String>> {
        let url = self
            .base_url
            .join(CHECK_JWT_PATH)
            .map_err(|e| Error::InvalidInput(format!("invalid base URL: {e}")))?;
        let response = self
            .client
            .request(CHECK_JWT_METHOD, url)
            .bearer_auth(token.as_str())
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Status {
                method: CHECK_JWT_METHOD,
                path: CHECK_JWT_PATH.to_owned(),
                status,
            });
        }
        Ok(session_id(response.headers()))
    }

    /// Send one attempt of `spec` to `url` with `creds`.
    async fn send(
        &self,
        spec: &RequestSpec<'_>,
        url: &Url,
        creds: Option<&Credentials>,
    ) -> Result<Response> {
        let mut request = self.client.request(spec.method.clone(), url.clone());
        if let Some(credentials) = creds {
            request = request.bearer_auth(credentials.token.as_str());
            if let Some(session) = &credentials.session {
                let mut cookie = HeaderValue::try_from(format!("{SESSION_COOKIE}={session}"))
                    .map_err(|_err| {
                        Error::InvalidInput("session id is not a valid header".to_owned())
                    })?;
                cookie.set_sensitive(true);
                request = request.header(COOKIE, cookie);
            }
        }
        request = match &spec.body {
            Body::None => request,
            Body::Json(bytes) => request
                .header(CONTENT_TYPE, "application/json")
                .body(bytes.clone()),
            Body::FormJson(bytes) => request
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(bytes.clone()),
            Body::Multipart(bytes, file_name) => request.multipart(
                Form::new().part("file", Part::bytes(bytes.clone()).file_name(*file_name)),
            ),
        };
        Ok(request.send().await?)
    }
}

impl Auth {
    /// Load a stored token that does not expire within the refresh margin.
    fn load(&self) -> Option<Token> {
        let store = self.store.as_ref()?;
        match store.load() {
            Ok(stored) => stored.filter(|token| !token.expires_within(self.margin)),
            Err(err) => {
                warn!(error = %err, "could not load stored token");
                None
            }
        }
    }
}

/// Find the session id among the `Set-Cookie` headers.
fn session_id(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|cookie| cookie.split(';').next()?.split_once('='))
        .find(|&(name, _value)| name.trim() == SESSION_COOKIE)
        .map(|(_name, value)| value.trim().to_owned())
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;
    use core::future::Future;
    use core::pin::Pin;
    use core::sync::atomic::{AtomicUsize, Ordering};
    use core::time::Duration;
    use std::time::{SystemTime, UNIX_EPOCH};

    use pretty_assertions::assert_eq;
    use reqwest::{Method, StatusCode};
    use rstest::rstest;
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::test_support::{
        fixture_response, mount_check_jwt, mount_get, test_builder, test_envoy, test_envoy_with,
    };
    use super::*;
    use crate::auth::test_support::jwt;
    use crate::auth::{Token, TokenProvider, TokenStore};
    use crate::error::{Error, Result};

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
            (2, 2)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn concurrent_401_refreshes_once() {
        let server = MockServer::start().await;
        let (stale, fresh) = (token(LONG, "stale"), token(LONG, "fresh"));
        // The delay keeps both requests in flight with the stale token
        // before either sees its 401.
        mount_401_then_ok(&server, &stale, &fresh, Duration::from_millis(200)).await;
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

    #[tokio::test]
    async fn segments_are_percent_encoded() {
        let server = MockServer::start().await;
        mount_get(&server, "/ivp/x/a%20b%2Fc", ResponseTemplate::new(200)).await;
        let spec = RequestSpec::new(Method::GET, PathSpec::Segments("/ivp/x", &["a b/c"]));

        test_envoy(&server)
            .execute(spec)
            .await
            .expect("request reaches the encoded path");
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
        let checked: Vec<_> = requests_to(&server, "/auth/check_jwt")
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
            checked,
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
}
