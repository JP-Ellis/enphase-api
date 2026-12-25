//! The Envoy JWT and the claims this crate reads from it.

use core::fmt;
use core::future::Future;
use core::pin::Pin;
use core::str::FromStr;
use core::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;

use super::TokenProvider;
use crate::error::{Error, Result};
use crate::open_enum::open_enum;

/// The `aud` value of a token minted for an uncommissioned device.
const UNCOMMISSIONED: &str = "un-commissioned";

open_enum! {
    /// The role a token grants, from its `enphaseUser` claim.
    pub enum TokenRole {
        /// The system owner.
        Owner = "owner",
        /// An installer.
        Installer = "installer",
    }
}

/// The claims this crate reads from the JWT payload.
#[derive(Deserialize)]
struct Claims {
    /// Expiry, in seconds since the unix epoch.
    exp: u64,
    /// Role of the token holder.
    #[serde(rename = "enphaseUser")]
    enphase_user: TokenRole,
    /// Serial number the token was minted for.
    aud: Option<String>,
}

/// An Envoy JWT together with its parsed claims.
///
/// The signature is not verified; the Envoy does that.
#[derive(Clone)]
pub struct Token {
    /// The JWT as issued.
    raw: String,
    /// Role of the token holder.
    role: TokenRole,
    /// Serial number the token was minted for, if commissioned.
    serial: Option<String>,
    /// Instant the token stops being valid.
    expires_at: SystemTime,
}

impl Token {
    /// Parse a JWT.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidToken`] if the string is not a JWT whose
    /// payload carries `exp` and `enphaseUser`.
    #[inline]
    pub fn parse(jwt: &str) -> Result<Self> {
        let trimmed = jwt.trim();
        let mut segments = trimmed.split('.');
        let (Some(_header), Some(payload), Some(_signature), None) = (
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
        ) else {
            return Err(Error::InvalidToken(
                "expected three dot-separated segments".to_owned(),
            ));
        };
        let bytes = URL_SAFE_NO_PAD
            .decode(payload.trim_end_matches('='))
            .map_err(|err| Error::InvalidToken(format!("payload is not base64: {err}")))?;
        let claims: Claims = serde_json::from_slice(&bytes)
            .map_err(|err| Error::InvalidToken(format!("payload claims are invalid: {err}")))?;
        let expires_at = UNIX_EPOCH
            .checked_add(Duration::from_secs(claims.exp))
            .ok_or_else(|| Error::InvalidToken("exp is out of range".to_owned()))?;
        Ok(Self {
            raw: trimmed.to_owned(),
            role: claims.enphase_user,
            serial: claims.aud.filter(|aud| aud != UNCOMMISSIONED),
            expires_at,
        })
    }

    /// The JWT as issued.
    #[inline]
    #[must_use = "returns the raw JWT without side effects"]
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// The role the token grants.
    #[inline]
    #[must_use = "returns the token's role without side effects"]
    pub const fn role(&self) -> &TokenRole {
        &self.role
    }

    /// The serial number the token was minted for.
    ///
    /// `None` for a token minted for an uncommissioned device.
    #[inline]
    #[must_use = "returns the serial number without side effects"]
    pub fn serial(&self) -> Option<&str> {
        self.serial.as_deref()
    }

    /// The instant the token stops being valid.
    #[inline]
    #[must_use = "returns the expiry instant without side effects"]
    pub const fn expires_at(&self) -> SystemTime {
        self.expires_at
    }

    /// Whether the token has already expired.
    #[inline]
    #[must_use = "only reports expiry; an expired token is not replaced"]
    pub fn is_expired(&self) -> bool {
        self.expires_at <= SystemTime::now()
    }

    /// Whether the token expires within `margin` from now.
    #[inline]
    #[must_use = "only reports whether expiry is near; the token is not refreshed"]
    pub fn expires_within(&self, margin: Duration) -> bool {
        SystemTime::now()
            .checked_add(margin)
            .is_none_or(|deadline| self.expires_at <= deadline)
    }
}

impl FromStr for Token {
    type Err = Error;

    #[inline]
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl PartialEq for Token {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl Eq for Token {}

impl fmt::Debug for Token {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Token")
            .field("role", &self.role)
            .field("serial", &self.serial)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl TokenProvider for Token {
    #[inline]
    fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<Token>> + Send + '_>> {
        Box::pin(async move {
            if self.is_expired() {
                Err(Error::TokenExpired {
                    expired_at: self.expires_at,
                })
            } else {
                Ok(self.clone())
            }
        })
    }
}

/// Helpers for building JWTs in tests.
#[cfg(test)]
pub(crate) mod test_support {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    /// Build an unsigned-looking JWT whose payload is `claims`.
    pub(crate) fn jwt(claims: &serde_json::Value) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
        format!("{header}.{payload}.sig")
    }

    /// Load `fixtures/<category>/<name>.json`, returning its status code and body.
    pub(crate) fn fixture(category: &str, name: &str) -> (u16, String) {
        let path = format!("fixtures/{category}/{name}.json");
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("failed to read fixture {path}"));
        let value: serde_json::Value = serde_json::from_str(&content).expect("fixture is JSON");
        let status = value
            .get("status_code")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .expect("fixture has a status_code");
        let body = value
            .get("body")
            .and_then(serde_json::Value::as_str)
            .expect("fixture has a body")
            .to_owned();
        (status, body)
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use rstest::rstest;
    use serde_json::json;

    use super::test_support::jwt;
    use super::*;

    #[rstest]
    #[case::owner(json!({"exp": 4_102_444_800_u64, "enphaseUser": "owner", "aud": "1212"}), TokenRole::Owner, Some("1212"))]
    #[case::installer(json!({"exp": 4_102_444_800_u64, "enphaseUser": "installer", "aud": "1212"}), TokenRole::Installer, Some("1212"))]
    #[case::support(json!({"exp": 4_102_444_800_u64, "enphaseUser": "support", "aud": "1212"}), TokenRole::Other("support".to_owned()), Some("1212"))]
    #[case::uncommissioned(json!({"exp": 4_102_444_800_u64, "enphaseUser": "owner", "aud": "un-commissioned"}), TokenRole::Owner, None)]
    fn parse_extracts_claims(
        #[case] claims: serde_json::Value,
        #[case] role: TokenRole,
        #[case] serial: Option<&str>,
    ) {
        let token = Token::parse(&jwt(&claims)).expect("valid token");
        assert_eq!(token.role(), &role);
        assert_eq!(token.serial(), serial);
        assert_eq!(
            token
                .expires_at()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|since| since.as_secs()),
            Some(4_102_444_800)
        );
    }

    #[rstest]
    #[case::two_segments("aaa.bbb".to_owned())]
    #[case::bad_base64("aaa.!!!.sig".to_owned())]
    #[case::missing_exp(jwt(&json!({"enphaseUser": "owner"})))]
    fn parse_rejects(#[case] input: String) {
        assert!(matches!(Token::parse(&input), Err(Error::InvalidToken(_))));
    }

    #[test]
    fn debug_omits_jwt() {
        let raw = jwt(&json!({"exp": 4_102_444_800_u64, "enphaseUser": "owner", "aud": "1212"}));
        let token = Token::parse(&raw).expect("valid token");
        let debug = format!("{token:?}");
        assert!(!debug.contains(&raw), "{debug}");
        assert!(!debug.contains("sig"), "{debug}");
        assert!(debug.contains("Owner") && debug.contains("1212"), "{debug}");
    }

    #[tokio::test]
    async fn static_provider_expired() {
        let token = Token::parse(&jwt(&json!({"exp": 1_u64, "enphaseUser": "owner"})))
            .expect("valid token");
        let err = token.fetch().await.expect_err("token is expired");
        assert!(
            matches!(err, Error::TokenExpired { expired_at } if expired_at == token.expires_at()),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn static_provider_valid() {
        let token = Token::parse(&jwt(
            &json!({"exp": 4_102_444_800_u64, "enphaseUser": "owner"}),
        ))
        .expect("valid token");
        assert_eq!(token.fetch().await.expect("token is valid"), token);
    }
}
