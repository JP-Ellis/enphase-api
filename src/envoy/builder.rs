//! Configuration for an [`Envoy`] handle.

use alloc::sync::Arc;
use core::time::Duration;

use reqwest::{Client, Url};
use tokio::sync::{Mutex, Semaphore};

use crate::auth::{TokenProvider, TokenStore};
use crate::envoy::{Auth, Envoy, Inner, Slot};
use crate::error::{Error, Result};

/// Default time before expiry at which a token is replaced.
const DEFAULT_REFRESH_MARGIN: Duration = Duration::from_mins(5);

/// Where the gateway is reached.
#[derive(Debug)]
enum Target {
    /// A host name or address, reached over HTTPS.
    Host(String),
    /// A complete base URL.
    Url(Url),
}

/// Builds an [`Envoy`] handle.
///
/// Create one with [`Envoy::builder`]. A host or base URL is required;
/// everything else is optional.
///
/// # Example
///
/// ```no_run
/// use enphase_api::Envoy;
/// use enphase_api::auth::{Enlighten, FileTokenStore};
///
/// # fn run() -> enphase_api::Result<()> {
/// let envoy = Envoy::builder()
///     .host("envoy.local")
///     .token_provider(Enlighten::new("user@example.com", "password", "121212121212"))
///     .token_store(FileTokenStore::new("envoy-token.jwt"))
///     .build()?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
#[must_use = "an `EnvoyBuilder` creates no `Envoy` until `build` is called"]
pub struct EnvoyBuilder {
    /// Where the gateway is reached.
    target: Option<Target>,
    /// HTTP client supplied by the caller.
    client: Option<Client>,
    /// Source of tokens.
    provider: Option<Box<dyn TokenProvider>>,
    /// Persistent token storage.
    store: Option<Box<dyn TokenStore>>,
    /// Time before expiry at which a token is replaced.
    refresh_margin: Duration,
    /// Most HTTP exchanges in flight at once.
    max_concurrent_requests: usize,
}

impl Default for EnvoyBuilder {
    #[inline]
    fn default() -> Self {
        Self {
            target: None,
            client: None,
            provider: None,
            store: None,
            refresh_margin: DEFAULT_REFRESH_MARGIN,
            max_concurrent_requests: 1,
        }
    }
}

impl EnvoyBuilder {
    /// Reach the gateway at `https://{host}`.
    ///
    /// `host` may carry a port, such as `envoy.local:8443`. Replaces any
    /// earlier [`base_url`](Self::base_url).
    #[inline]
    pub fn host(mut self, host: &str) -> Self {
        self.target = Some(Target::Host(host.to_owned()));
        self
    }

    /// Reach the gateway at `url`, with any scheme.
    ///
    /// The URL must have no userinfo and no path other than `/`.
    ///
    /// Replaces any earlier [`host`](Self::host).
    #[inline]
    pub fn base_url(mut self, url: Url) -> Self {
        self.target = Some(Target::Url(url));
        self
    }

    /// Send requests with `client`.
    ///
    /// The gateway presents a self-signed certificate, so the client must
    /// accept it, for example with
    /// [`danger_accept_invalid_certs`](reqwest::ClientBuilder::danger_accept_invalid_certs).
    /// The session cookie is tracked by [`Envoy`] itself, so the client needs
    /// no cookie store.
    #[inline]
    pub fn http_client(mut self, client: Client) -> Self {
        self.client = Some(client);
        self
    }

    /// Obtain tokens from `provider`.
    ///
    /// Without a provider, requests carry no credentials.
    #[inline]
    pub fn token_provider(mut self, provider: impl TokenProvider + 'static) -> Self {
        self.provider = Some(Box::new(provider));
        self
    }

    /// Persist tokens in `store` and try it before the provider.
    ///
    /// Requires a [`token_provider`](Self::token_provider).
    #[inline]
    pub fn token_store(mut self, store: impl TokenStore + 'static) -> Self {
        self.store = Some(Box::new(store));
        self
    }

    /// Replace a token once it expires within `margin`. Defaults to 5 minutes.
    #[inline]
    pub const fn refresh_margin(mut self, margin: Duration) -> Self {
        self.refresh_margin = margin;
        self
    }

    /// Allow at most `n` HTTP exchanges with the gateway at once. Defaults to 1.
    ///
    /// An exchange lasts from sending the request until its body is read,
    /// and includes the `/auth/check_jwt` exchanges made to open a session.
    /// A [live stream](crate::meters::Meters::stream) counts only until its
    /// response headers arrive. Clones of the [`Envoy`] share the limit.
    ///
    /// The gateway is a small device that can stall or reboot under many
    /// concurrent connections, so raise this with care.
    ///
    /// # Arguments
    ///
    /// * `n` - Most exchanges in flight at once; must be at least 1.
    ///
    /// # Returns
    ///
    /// The builder.
    #[inline]
    pub const fn max_concurrent_requests(mut self, n: usize) -> Self {
        self.max_concurrent_requests = n;
        self
    }

    /// Build the [`Envoy`] handle.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if no host or base URL was given, the
    /// host does not form a valid URL, the base URL carries credentials or a
    /// path other than `/`, or a token store was given without a token
    /// provider, or `max_concurrent_requests` is 0. Returns [`Error::Transport`] if the default HTTP client
    /// cannot be built.
    #[inline]
    pub fn build(self) -> Result<Envoy> {
        let base_url = match self.target {
            None => {
                return Err(Error::InvalidInput(
                    "a host or base URL is required".to_owned(),
                ));
            }
            Some(Target::Host(host)) => host_url(&host)?,
            Some(Target::Url(url)) => url,
        };
        // Messages omit the URL, which may carry a password as userinfo.
        if base_url.cannot_be_a_base() {
            return Err(Error::InvalidInput(
                "base URL cannot be used as a base".to_owned(),
            ));
        }
        if !base_url.username().is_empty() || base_url.password().is_some() {
            return Err(Error::InvalidInput(
                "base URL must not carry credentials".to_owned(),
            ));
        }
        // `Url::join` resolves absolute request paths from the root, so a
        // prefix would be silently dropped.
        if base_url.path() != "/" {
            return Err(Error::InvalidInput("base URL must have no path".to_owned()));
        }
        if self.max_concurrent_requests == 0 {
            return Err(Error::InvalidInput(
                "max_concurrent_requests must be at least 1".to_owned(),
            ));
        }
        if self.store.is_some() && self.provider.is_none() {
            return Err(Error::InvalidInput(
                "a token store requires a token provider".to_owned(),
            ));
        }
        let client = match self.client {
            Some(client) => client,
            None => default_client(IDLE_TIMEOUT)?,
        };
        let auth = self.provider.map(|provider| Auth {
            provider,
            store: self.store,
            margin: self.refresh_margin,
            slot: Mutex::new(Slot::default()),
        });
        Ok(Envoy {
            inner: Arc::new(Inner {
                client,
                base_url,
                auth,
                exchanges: Semaphore::new(self.max_concurrent_requests),
            }),
        })
    }
}

/// Parse `https://{host}`, rejecting anything beyond a host and port.
fn host_url(host: &str) -> Result<Url> {
    // The message omits `host`, which may carry a password as userinfo.
    let invalid =
        || Error::InvalidInput("host must be a host name with an optional port".to_owned());
    let url = Url::parse(&format!("https://{host}")).map_err(|_err| invalid())?;
    let bare = url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    if bare { Ok(url) } else { Err(invalid()) }
}

/// How long the default client waits on a silent connection.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Build the client used when the caller supplies none.
///
/// Accepts the gateway's self-signed certificate and keeps no cookie store.
/// The limits apply to connecting and to each read, so a live stream stays
/// open while the gateway keeps sending.
///
/// # Arguments
///
/// * `idle` - How long to wait on a silent connection.
///
/// # Returns
///
/// The client.
///
/// # Errors
///
/// Returns an error if the TLS backend fails to initialise.
pub(crate) fn default_client(idle: Duration) -> Result<Client> {
    Ok(Client::builder()
        .user_agent(concat!("enphase-api/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(idle)
        .read_timeout(idle)
        .danger_accept_invalid_certs(true)
        .build()?)
}
