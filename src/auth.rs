//! Obtaining, holding and persisting Envoy tokens.

mod enlighten;
mod entrez_form;
mod store;
mod token;

use core::fmt::Debug;
use core::future::Future;
use core::pin::Pin;

pub use enlighten::Enlighten;
pub use entrez_form::EntrezForm;
pub use store::FileTokenStore;
pub use token::{Token, TokenRole};

#[expect(
    clippy::module_name_repetitions,
    reason = "`AuthError` is part of the auth API surface"
)]
pub use crate::error::AuthError;
use crate::error::Result;

#[cfg(test)]
pub(crate) use token::test_support;

/// A source of tokens, such as the Enphase cloud or a secret store.
pub trait TokenProvider: Send + Sync + Debug {
    /// Fetch a token.
    ///
    /// # Errors
    ///
    /// Returns an error if no valid token can be produced.
    fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<Token>> + Send + '_>>;
}

/// Persistent storage for a token between runs.
pub trait TokenStore: Send + Sync + Debug {
    /// Load the stored token.
    ///
    /// Returns `Ok(None)` when nothing usable is stored.
    ///
    /// # Errors
    ///
    /// Returns an error if the store cannot be read.
    fn load(&self) -> Result<Option<Token>>;

    /// Store a token, replacing any previous one.
    ///
    /// # Errors
    ///
    /// Returns an error if the token cannot be written.
    fn save(&self, token: &Token) -> Result<()>;
}

/// Build the HTTP client providers use by default: cookie jar and 30 s timeout.
#[expect(
    clippy::expect_used,
    reason = "a client with only a cookie store, user agent and timeout always builds"
)]
fn default_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("enphase-api/", env!("CARGO_PKG_VERSION")))
        .cookie_store(true)
        .timeout(core::time::Duration::from_secs(30))
        .build()
        .expect("default HTTP client builds")
}

/// Join an absolute `path` onto `base`.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] if the result is not a valid URL.
fn endpoint(base: &reqwest::Url, path: &str) -> Result<reqwest::Url> {
    base.join(path)
        .map_err(|e| crate::error::Error::InvalidInput(format!("invalid endpoint URL: {e}")))
}
