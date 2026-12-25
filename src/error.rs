//! # Error types for the Enphase API client

use core::error::Error as StdError;
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::{Method, StatusCode};

/// Errors that can occur when using the Enphase API client.
#[expect(
    clippy::error_impl_error,
    reason = "`Error` is the crate's public error name"
)]
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The HTTP request could not be sent or the response could not be read.
    #[error("HTTP transport failed: {0}")]
    Transport(#[from] reqwest::Error),

    /// The device answered with a non-success HTTP status.
    #[error("{method} {path} returned {status}")]
    Status {
        /// Method of the failed request.
        method: Method,
        /// Path of the failed request.
        path: String,
        /// Status the device returned.
        status: StatusCode,
    },

    /// The response body could not be decoded into the expected type.
    #[error("could not decode response from {path}")]
    Decode {
        /// Path of the request whose response failed to decode.
        path: String,
        /// Underlying decoding error.
        #[source]
        source: Box<dyn StdError + Send + Sync>,
    },

    /// The device answered with a success status, but the body says it refused
    /// the request.
    #[error("{path} was rejected: {message}")]
    Rejected {
        /// Path of the rejected request.
        path: String,
        /// Message the device gave.
        message: String,
    },

    /// Obtaining a token or session failed.
    #[error("authentication failed: {0}")]
    Auth(AuthError),

    /// The token has expired and cannot be refreshed.
    #[error("token expired at {} (unix time)", unix_seconds(expired_at))]
    TokenExpired {
        /// Instant the token stopped being valid.
        expired_at: SystemTime,
    },

    /// A string could not be parsed as a token.
    #[error("invalid token: {0}")]
    InvalidToken(String),

    /// A value supplied by the caller is not acceptable.
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// An I/O error, such as from a token store.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Reasons obtaining a token or session can fail.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AuthError {
    /// Enlighten refused the username and password.
    #[error("login rejected with {status}")]
    LoginRejected {
        /// Status returned by the login endpoint.
        status: StatusCode,
    },

    /// The login response carried no session identifier.
    #[error("login response had no session id")]
    MissingSessionId,

    /// The token endpoint refused to issue a token.
    #[error("token request rejected with {status}")]
    TokenRequestRejected {
        /// Status returned by the token endpoint.
        status: StatusCode,
    },

    /// The token endpoint answered with a body that holds no token.
    #[error("token response was malformed")]
    MalformedTokenResponse,
}

impl Error {
    /// HTTP status of the failed request, when the error came from one.
    #[expect(
        clippy::rest_pattern_accessible_field,
        reason = "conflicts with unneeded_field_pattern"
    )]
    #[inline]
    #[must_use = "returns the HTTP status without side effects"]
    pub const fn status(&self) -> Option<StatusCode> {
        match *self {
            Self::Status { status, .. } => Some(status),
            Self::Transport(_)
            | Self::Decode { .. }
            | Self::Rejected { .. }
            | Self::Auth(_)
            | Self::TokenExpired { .. }
            | Self::InvalidToken(_)
            | Self::InvalidInput(_)
            | Self::Io(_) => None,
        }
    }

    /// Whether the error means the caller's credentials were refused.
    ///
    /// True for HTTP 401 and 403, [`Error::Auth`], [`Error::TokenExpired`] and
    /// [`Error::InvalidToken`].
    #[expect(
        clippy::rest_pattern_accessible_field,
        reason = "conflicts with unneeded_field_pattern"
    )]
    #[inline]
    #[must_use = "only reports whether credentials were refused"]
    pub fn is_auth(&self) -> bool {
        match self {
            Self::Status { status, .. } => {
                *status == StatusCode::UNAUTHORIZED || *status == StatusCode::FORBIDDEN
            }
            Self::Auth(_) | Self::TokenExpired { .. } | Self::InvalidToken(_) => true,
            Self::Transport(_)
            | Self::Decode { .. }
            | Self::Rejected { .. }
            | Self::InvalidInput(_)
            | Self::Io(_) => false,
        }
    }
}

impl From<AuthError> for Error {
    #[inline]
    fn from(error: AuthError) -> Self {
        Self::Auth(error)
    }
}

/// Whole seconds from the Unix epoch to `time`, or 0 for an earlier time.
fn unix_seconds(time: &SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Result type for Enphase API operations.
pub type Result<T> = core::result::Result<T, Error>;

/// Deserialize `body` as `T`, attributing a failure to `path`.
///
/// # Errors
///
/// Returns [`Error::Decode`] when `body` is not valid JSON for `T`.
pub(crate) fn decode<T>(path: &str, body: &str) -> Result<T>
where
    T: serde::de::DeserializeOwned,
{
    serde_json::from_str(body).map_err(|source| Error::Decode {
        path: path.to_owned(),
        source: Box::new(source),
    })
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use rstest::rstest;

    use super::*;

    fn status(code: StatusCode) -> Error {
        Error::Status {
            method: Method::GET,
            path: "/x".to_owned(),
            status: code,
        }
    }

    #[rstest]
    #[case::unauthorized(status(StatusCode::UNAUTHORIZED), Some(401), true)]
    #[case::not_found(status(StatusCode::NOT_FOUND), Some(404), false)]
    #[case::forbidden(status(StatusCode::FORBIDDEN), Some(403), true)]
    #[case::auth(Error::Auth(AuthError::MissingSessionId), None, true)]
    #[case::invalid_input(Error::InvalidInput("x".to_owned()), None, false)]
    fn error_status_and_is_auth(
        #[case] error: Error,
        #[case] code: Option<u16>,
        #[case] is_auth: bool,
    ) {
        assert_eq!(error.status().map(|status| status.as_u16()), code);
        assert_eq!(error.is_auth(), is_auth);
    }

    #[test]
    fn token_expired_displays_unix_seconds() {
        let error = Error::TokenExpired {
            expired_at: UNIX_EPOCH + core::time::Duration::from_secs(1_234_567_890),
        };
        assert_eq!(error.to_string(), "token expired at 1234567890 (unix time)");
    }

    #[test]
    fn error_is_send_sync_static() {
        fn assert_bounds<T>()
        where
            T: Send + Sync + 'static,
        {
        }
        assert_bounds::<Error>();
    }

    #[test]
    fn decode_wraps_serde_error() {
        let error = decode::<u32>("/p", "nope").expect_err("invalid JSON must fail");
        assert_eq!(error.to_string(), "could not decode response from /p");
        assert!(core::error::Error::source(&error).is_some());
    }
}
