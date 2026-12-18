//! A token provider that reads the token from a file.

use core::future::Future;
use core::pin::Pin;
use std::path::PathBuf;

use enphase_api::Result;
use enphase_api::auth::{Token, TokenProvider};

// MARK: Provider

/// A [`TokenProvider`] that reads the token from a file on every fetch.
///
/// Another process can replace the token by rewriting the file.
#[derive(Debug, Clone)]
pub struct TokenFile {
    /// Location of the token file.
    path: PathBuf,
}

impl TokenFile {
    /// Create a provider reading the file at `path`.
    ///
    /// # Arguments
    ///
    /// * `path` - The file holding the JWT.
    ///
    /// # Returns
    ///
    /// The new provider. The file is not read until the first fetch.
    #[inline]
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Read and parse the token, expired or not.
    ///
    /// # Returns
    ///
    /// The token in the file, ignoring surrounding whitespace.
    ///
    /// # Errors
    ///
    /// Returns [`enphase_api::Error::Io`] when the file cannot be read and
    /// [`enphase_api::Error::InvalidToken`] when it holds no JWT.
    #[inline]
    pub fn parse(&self) -> Result<Token> {
        Token::parse(std::fs::read_to_string(&self.path)?.trim())
    }

    /// Read and parse an unexpired token.
    ///
    /// # Returns
    ///
    /// The token in the file.
    ///
    /// # Errors
    ///
    /// As [`TokenFile::parse`], plus [`enphase_api::Error::TokenExpired`]
    /// when the token has expired.
    async fn read(&self) -> Result<Token> {
        self.parse()?.fetch().await
    }
}

impl TokenProvider for TokenFile {
    #[inline]
    fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<Token>> + Send + '_>> {
        Box::pin(self.read())
    }
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use core::time::Duration;
    use std::path::PathBuf;
    use std::time::UNIX_EPOCH;

    use enphase_api::Error;
    use enphase_api::auth::{TokenProvider as _, TokenRole};
    use pretty_assertions::assert_eq;
    use rstest::rstest;

    use crate::token_file::TokenFile;

    /// An owner token expiring in 2100.
    const OWNER: &str = "eyJhbGciOiAiRVMyNTYiLCAidHlwIjogIkpXVCJ9.eyJleHAiOiA0MTAyNDQ0ODAwLCAiZW5waGFzZVVzZXIiOiAib3duZXIifQ.c2lnbmF0dXJl";
    /// An installer token expiring in 2100.
    const INSTALLER: &str = "eyJhbGciOiAiRVMyNTYiLCAidHlwIjogIkpXVCJ9.eyJleHAiOiA0MTAyNDQ0ODAwLCAiZW5waGFzZVVzZXIiOiAiaW5zdGFsbGVyIn0.c2lnbmF0dXJl";
    /// An owner token that expired in 1970.
    const EXPIRED: &str = "eyJhbGciOiAiRVMyNTYiLCAidHlwIjogIkpXVCJ9.eyJleHAiOiAxLCAiZW5waGFzZVVzZXIiOiAib3duZXIifQ.c2lnbmF0dXJl";

    /// A path unique to this process and `name`, removed before use.
    fn scratch(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("enphase-py-{}-{name}.jwt", std::process::id()));
        drop(std::fs::remove_file(&path));
        path
    }

    #[tokio::test]
    async fn token_file_rereads_on_each_fetch() {
        let path = scratch("reread");
        let provider = TokenFile::new(&path);

        std::fs::write(&path, format!("{OWNER}\n")).expect("token A is written");
        let first = provider.fetch().await.expect("token A is read");
        std::fs::write(&path, INSTALLER).expect("token B is written");
        let second = provider.fetch().await.expect("token B is read");
        drop(std::fs::remove_file(&path));

        assert_eq!(
            [first.role(), second.role()],
            [&TokenRole::Owner, &TokenRole::Installer]
        );
    }

    #[rstest]
    #[case::missing(None)]
    #[case::expired(Some(EXPIRED))]
    #[tokio::test]
    async fn token_file_fetch_fails(#[case] contents: Option<&str>) {
        let path = scratch(if contents.is_some() {
            "expired"
        } else {
            "missing"
        });
        if let Some(jwt) = contents {
            std::fs::write(&path, jwt).expect("token is written");
        }

        let error = TokenFile::new(&path)
            .fetch()
            .await
            .expect_err("no usable token");
        drop(std::fs::remove_file(&path));

        match contents {
            None => assert!(matches!(error, Error::Io(_)), "{error:?}"),
            Some(_) => assert!(
                matches!(
                    error,
                    Error::TokenExpired { expired_at }
                        if expired_at.duration_since(UNIX_EPOCH).ok() == Some(Duration::from_secs(1))
                ),
                "{error:?}"
            ),
        }
    }
}
