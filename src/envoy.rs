//! The [`Envoy`] handle and the request layer every endpoint goes through.

mod builder;
#[cfg(test)]
pub(crate) mod test_support;

use alloc::sync::Arc;
use core::fmt;
use core::time::Duration;

use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use reqwest::header::{CONTENT_TYPE, COOKIE, HeaderMap, HeaderValue, SET_COOKIE};
use reqwest::multipart::{Form, Part};
use reqwest::{Client, Method, Response, StatusCode, Url};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::{Mutex, Semaphore, SemaphorePermit};
use tokio::time::Instant;
use tracing::{debug, warn};

pub use builder::EnvoyBuilder;

use crate::auth::{Token, TokenProvider, TokenStore};
use crate::error::{Error, Result, decode};
use crate::grid_profile::GridProfile;
use crate::inverters::Inverters;
use crate::limits::Limits;
use crate::meters::Meters;
use crate::system::System;
use crate::telemetry::Telemetry;

/// Path of the endpoint that turns a JWT into a session.
const CHECK_JWT_PATH: &str = "/auth/check_jwt";
/// Method used for [`CHECK_JWT_PATH`].
const CHECK_JWT_METHOD: Method = Method::GET;
/// Name of the session cookie set by [`CHECK_JWT_PATH`].
const SESSION_COOKIE: &str = "sessionId";
/// Bytes percent-encoded in a [`PathSpec::Segments`] segment.
///
/// The WHATWG path-segment set used by [`Url::path_segments_mut`], plus `\`,
/// which special URLs treat as a separator, and `:`, which the gateway
/// encodes in the profile paths it reports.
const SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'/')
    .add(b'%')
    .add(b'\\')
    .add(b':');
/// Wait after a failed early refresh before the provider is asked again.
const REFRESH_BACKOFF: Duration = Duration::from_secs(60);

// MARK: Envoy

/// A handle to one Envoy gateway.
///
/// Cloning is cheap: clones share the HTTP client and the session. The handle
/// and every future it returns are `Send + Sync + 'static`, so they can be
/// moved into [`tokio::spawn`].
///
/// With a [`TokenProvider`], every request carries a token and a session
/// cookie. A token is replaced before it expires; while the provider cannot
/// supply one, the current token is kept until it expires. After a 401 the
/// current token opens a new session, or is replaced if the gateway refuses
/// it, and the request is retried once.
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
    /// One permit per HTTP exchange allowed in flight at once.
    exchanges: Semaphore,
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
    /// No early refresh is attempted before this instant.
    retry_after: Option<Instant>,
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
    /// Returns [`Error::InvalidInput`] if `host` does not form a valid URL,
    /// and [`Error::Transport`] if the default HTTP client cannot be built.
    #[inline]
    pub fn new(host: &str) -> Result<Self> {
        Self::builder().host(host).build()
    }

    /// Start configuring a handle.
    #[inline]
    pub fn builder() -> EnvoyBuilder {
        EnvoyBuilder::default()
    }

    /// Access gateway-wide endpoints.
    #[inline]
    pub fn system(&self) -> System {
        System::new(self.clone())
    }

    /// Access production and energy endpoints.
    #[inline]
    pub fn telemetry(&self) -> Telemetry {
        Telemetry::new(self.clone())
    }

    /// Access meter, CT and live-data endpoints.
    #[inline]
    pub fn meters(&self) -> Meters {
        Meters::new(self.clone())
    }

    /// Access inverter endpoints.
    #[inline]
    pub fn inverters(&self) -> Inverters {
        Inverters::new(self.clone())
    }

    /// Access limit endpoints.
    #[inline]
    pub fn limits(&self) -> Limits {
        Limits::new(self.clone())
    }

    /// Access grid profile endpoints.
    #[inline]
    pub fn grid_profile(&self) -> GridProfile {
        GridProfile::new(self.clone())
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

    /// Send `spec` and return the successful response unread, for bodies
    /// that are consumed as a stream.
    ///
    /// The exchange permit is released once the headers arrive, so an open
    /// stream does not hold back other requests.
    ///
    /// # Errors
    ///
    /// As [`Envoy::execute`].
    pub(crate) async fn execute_response(&self, spec: RequestSpec<'_>) -> Result<Response> {
        self.inner
            .respond(&spec)
            .await
            .map(|(_path, response, _permit)| response)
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
    /// A static prefix followed by segments, each percent-encoded. Empty,
    /// `.` and `..` segments are rejected.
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
                if segments
                    .iter()
                    .any(|segment| matches!(*segment, "" | "." | ".."))
                {
                    return Err(invalid(&"path segment cannot be empty, `.` or `..`"));
                }
                let mut url = base.join(prefix).map_err(|e| invalid(&e))?;
                let mut encoded = url.path().trim_end_matches('/').to_owned();
                for segment in segments {
                    encoded.push('/');
                    encoded.extend(utf8_percent_encode(segment, SEGMENT));
                }
                url.set_path(&encoded);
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
    /// JSON sent as `application/x-www-form-urlencoded; charset=UTF-8`, as some
    /// endpoints expect.
    FormJson(Vec<u8>),
    /// A multipart upload with the bytes in field `file` under the given file name.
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

    /// Serialize `value` as a [`Body::FormJson`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if `value` cannot be serialized.
    pub(crate) fn form_json<B>(value: &B) -> Result<Self>
    where
        B: Serialize + ?Sized,
    {
        serde_json::to_vec(value)
            .map(Self::FormJson)
            .map_err(|e| Error::InvalidInput(format!("could not serialize request body: {e}")))
    }
}

// MARK: Session

impl Inner {
    /// Send `spec`, refreshing once on 401, and return the URL path and body.
    ///
    /// The exchange permit is held until the body is read.
    async fn execute(&self, spec: &RequestSpec<'_>) -> Result<(String, String)> {
        let (path, response, permit) = self.respond(spec).await?;
        let body = response.text().await?;
        drop(permit);
        Ok((path, body))
    }

    /// Send `spec`, refreshing once on 401, and return the URL path, the
    /// successful response before its body is read, and the exchange permit
    /// held for it.
    ///
    /// No permit is held while credentials are renewed, since renewal makes
    /// exchanges of its own.
    async fn respond(
        &self,
        spec: &RequestSpec<'_>,
    ) -> Result<(String, Response, SemaphorePermit<'_>)> {
        let mut url = spec.path.resolve(&self.base_url)?;
        if !spec.query.is_empty() {
            url.query_pairs_mut().extend_pairs(spec.query);
        }
        let credentials = self.credentials(None).await?;
        let mut permit = self.permit().await;
        let mut response = self.send(spec, &url, credentials.as_ref()).await?;
        if response.status() == StatusCode::UNAUTHORIZED
            && let Some(stale) = credentials
        {
            debug!(path = url.path(), "401, refreshing token and retrying");
            drop(response);
            drop(permit);
            let fresh = self.credentials(Some(stale.generation)).await?;
            permit = self.permit().await;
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
        Ok((url.path().to_owned(), response, permit))
    }

    /// Wait for a permit to start one HTTP exchange.
    #[expect(
        clippy::expect_used,
        reason = "the semaphore is never closed, so acquiring cannot fail"
    )]
    async fn permit(&self) -> SemaphorePermit<'_> {
        self.exchanges
            .acquire()
            .await
            .expect("exchange semaphore is never closed")
    }

    /// Copy out the current credentials, renewing them first if needed.
    ///
    /// `stale` is the generation of credentials the gateway refused. If no
    /// other request has renewed them since, the held token opens a new
    /// session, and only a token the gateway refuses is replaced. A token
    /// that expires within the margin is replaced, but kept while unexpired
    /// if no replacement can be had. After a failed replacement, or one that
    /// is itself within the margin, the provider is not asked again for
    /// [`REFRESH_BACKOFF`].
    async fn credentials(&self, stale: Option<u64>) -> Result<Option<Credentials>> {
        let Some(auth) = &self.auth else {
            return Ok(None);
        };
        let mut slot = auth.slot.lock().await;
        if stale == Some(slot.generation) {
            let (token, session) = self.renew_session(auth, slot.token.clone()).await?;
            slot.token = Some(token);
            slot.session = session;
            slot.generation = slot.generation.wrapping_add(1);
        }
        let held_valid = slot.token.as_ref().is_some_and(|held| !held.is_expired());
        let backing_off = held_valid && slot.retry_after.is_some_and(|at| Instant::now() < at);
        if !backing_off
            && slot
                .token
                .as_ref()
                .is_none_or(|token| token.expires_within(auth.margin))
        {
            match self.new_session(auth, false).await {
                Ok((token, session)) => {
                    // A replacement that is itself near expiry would be
                    // replaced again on every request.
                    slot.retry_after = if held_valid && token.expires_within(auth.margin) {
                        Instant::now().checked_add(REFRESH_BACKOFF)
                    } else {
                        None
                    };
                    slot.token = Some(token);
                    slot.session = session;
                    slot.generation = slot.generation.wrapping_add(1);
                }
                Err(err) if held_valid => {
                    warn!(error = %err, "could not replace expiring token, keeping the current one");
                    slot.retry_after = Instant::now().checked_add(REFRESH_BACKOFF);
                }
                Err(err) => return Err(err),
            }
        }
        Ok(slot.token.clone().map(|token| Credentials {
            token,
            session: slot.session.clone(),
            generation: slot.generation,
        }))
    }

    /// Open a new session after the gateway refused the current one.
    ///
    /// A 401 usually means the session lapsed, so an unexpired `held` token
    /// is presented again first. Only if the gateway refuses it is a new
    /// token fetched.
    async fn renew_session(
        &self,
        auth: &Auth,
        held: Option<Token>,
    ) -> Result<(Token, Option<String>)> {
        if let Some(token) = held.filter(|token| !token.is_expired()) {
            match self.check_jwt(&token).await {
                Ok(session) => return Ok((token, session)),
                Err(err) if err.is_auth() => debug!("held token refused, fetching a new one"),
                Err(err) => return Err(err),
            }
        }
        self.new_session(auth, true).await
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
        let _permit = self.permit().await;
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
                .header(
                    CONTENT_TYPE,
                    "application/x-www-form-urlencoded; charset=UTF-8",
                )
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
mod tests;
