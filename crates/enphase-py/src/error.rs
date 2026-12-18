//! Classification of [`enphase_api::Error`] into the kinds Python callers see.

use enphase_api::Error;
use enphase_api::auth::AuthError;

/// The HTTP status code for a refused role.
const FORBIDDEN: u16 = 403;

// MARK: Models

/// How a failure is surfaced to Python.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[expect(
    clippy::module_name_repetitions,
    reason = "the name is part of the planned API"
)]
pub enum ErrorKind {
    /// The credentials were refused or have expired.
    Authentication,
    /// The credentials are valid but the account's role is refused.
    Permission,
    /// The gateway could not be reached.
    Connection,
    /// The caller supplied an unacceptable value.
    InvalidInput,
    /// The gateway answered but refused the request.
    Rejected,
    /// Any other failure.
    Other,
}

/// A failure of one field, ready to cross into Python.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[expect(
    clippy::module_name_repetitions,
    reason = "the name is part of the planned API"
)]
pub struct FieldError {
    /// How the failure is classified.
    pub kind: ErrorKind,
    /// The failure's message.
    pub message: String,
}

impl From<&Error> for FieldError {
    #[inline]
    fn from(error: &Error) -> Self {
        Self {
            kind: classify(error),
            message: error.to_string(),
        }
    }
}

// MARK: Classification

/// Classify an error.
///
/// # Arguments
///
/// * `error` - The error to classify.
///
/// # Returns
///
/// [`ErrorKind::Permission`] for HTTP 403. [`ErrorKind::Authentication`] for
/// the other credential failures, including HTTP 401.
/// [`ErrorKind::Connection`] for a transport failure and for an Enlighten
/// login or token request answered with a server error, since new credentials
/// cannot help during a cloud outage. [`ErrorKind::InvalidInput`]
/// for bad caller input and [`ErrorKind::Rejected`] for a refusal in the
/// response body. Everything else is [`ErrorKind::Other`].
#[expect(
    clippy::rest_pattern_accessible_field,
    reason = "conflicts with unneeded_field_pattern"
)]
#[inline]
#[must_use]
pub fn classify(error: &Error) -> ErrorKind {
    if matches!(error, Error::Transport(_)) || is_enlighten_outage(error) {
        ErrorKind::Connection
    } else if matches!(error, Error::InvalidInput(_)) {
        ErrorKind::InvalidInput
    } else if matches!(error, Error::Rejected { .. }) {
        ErrorKind::Rejected
    } else if error
        .status()
        .is_some_and(|status| status.as_u16() == FORBIDDEN)
    {
        ErrorKind::Permission
    } else if error.is_auth() {
        ErrorKind::Authentication
    } else {
        ErrorKind::Other
    }
}

/// Whether Enlighten answered a login or token request with a server error.
///
/// # Arguments
///
/// * `error` - The error to inspect.
///
/// # Returns
///
/// True for an [`AuthError::LoginRejected`] or
/// [`AuthError::TokenRequestRejected`] carrying a 5xx status.
fn is_enlighten_outage(error: &Error) -> bool {
    matches!(
        error,
        Error::Auth(
            AuthError::LoginRejected { status } | AuthError::TokenRequestRejected { status },
        ) if status.is_server_error()
    )
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use core::time::Duration;
    use std::time::SystemTime;

    use enphase_api::Error;
    use enphase_api::auth::AuthError;
    use enphase_api::reqwest::StatusCode;
    use pretty_assertions::assert_eq;
    use rstest::rstest;
    use wiremock::{MockServer, ResponseTemplate};

    use crate::error::{ErrorKind, classify};
    use crate::test_support::{controls_for, mount_get, unreachable_controls};

    /// The error from reading a limit that the gateway answers with `status`.
    async fn status_error(status: u16) -> Error {
        let server = MockServer::start().await;
        mount_get(&server, "/ivp/sc/pvlimit", ResponseTemplate::new(status)).await;
        controls_for(&server)
            .pv_limit_percent()
            .await
            .expect_err("the gateway answers with an error status")
    }

    #[rstest]
    #[case::unauthorized(401, ErrorKind::Authentication)]
    #[case::forbidden(403, ErrorKind::Permission)]
    #[case::not_found(404, ErrorKind::Other)]
    #[tokio::test]
    async fn classify_maps_status(#[case] status: u16, #[case] expected: ErrorKind) {
        assert_eq!(classify(&status_error(status).await), expected);
    }

    #[rstest]
    #[case::invalid_input(Error::InvalidInput("bad".to_owned()), ErrorKind::InvalidInput)]
    #[case::rejected(
        Error::Rejected { path: "/p".to_owned(), message: "no".to_owned() },
        ErrorKind::Rejected
    )]
    #[case::token_expired(
        Error::TokenExpired { expired_at: SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(1)).expect("in range") },
        ErrorKind::Authentication
    )]
    #[case::invalid_token(Error::InvalidToken("x".to_owned()), ErrorKind::Authentication)]
    #[case::token_request_server_error(
        Error::Auth(AuthError::TokenRequestRejected { status: StatusCode::SERVICE_UNAVAILABLE }),
        ErrorKind::Connection
    )]
    #[case::login_server_error(
        Error::Auth(AuthError::LoginRejected { status: StatusCode::BAD_GATEWAY }),
        ErrorKind::Connection
    )]
    #[case::login_unauthorized(
        Error::Auth(AuthError::LoginRejected { status: StatusCode::UNAUTHORIZED }),
        ErrorKind::Authentication
    )]
    fn classify_maps_errors(#[case] error: Error, #[case] expected: ErrorKind) {
        assert_eq!(classify(&error), expected);
    }

    #[tokio::test]
    async fn classify_maps_transport_to_connection() {
        let error = unreachable_controls()
            .pv_limit_percent()
            .await
            .expect_err("the address refuses connections");

        assert_eq!(classify(&error), ErrorKind::Connection);
    }
}
