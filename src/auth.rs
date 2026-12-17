//! Obtaining, holding and persisting Envoy tokens.

mod store;
mod token;

use core::fmt::Debug;
use core::future::Future;
use core::pin::Pin;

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
