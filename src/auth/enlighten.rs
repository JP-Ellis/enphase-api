//! Token provider using the Enlighten JSON login flow.

use core::fmt;
use core::future::Future;
use core::pin::Pin;

use reqwest::{Client, Url};
use serde::Deserialize;
use tracing::debug;

use super::{AuthError, Token, TokenProvider, default_client, endpoint};
use crate::error::Result;

/// Default base URL of the Enlighten login service.
const DEFAULT_ENLIGHTEN_URL: &str = "https://enlighten.enphaseenergy.com";
/// Default base URL of the Entrez token service.
const DEFAULT_ENTREZ_URL: &str = "https://entrez.enphaseenergy.com";

/// Fetches Envoy tokens by logging in to Enlighten, then asking Entrez for a
/// token with the resulting session.
///
/// This mints tokens for commissioned gateways. Use
/// [`EntrezForm`](super::EntrezForm) for uncommissioned ones.
///
/// # Example
///
/// ```no_run
/// use enphase_api::auth::{Enlighten, TokenProvider as _};
///
/// # async fn run() -> enphase_api::Result<()> {
/// let provider = Enlighten::new("user@example.com", "password", "121212121212");
/// let token = provider.fetch().await?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Enlighten {
    /// Enlighten account username.
    username: String,
    /// Enlighten account password.
    password: String,
    /// Serial number of the Envoy the token is for.
    serial: String,
    /// Base URL of the Enlighten login service.
    login_base: Url,
    /// Base URL of the Entrez token service.
    token_base: Url,
    /// HTTP client used for both requests.
    client: Client,
}

/// Login response fields this provider reads.
#[derive(Deserialize)]
struct LoginResponse {
    /// Session identifier to present to the token endpoint.
    #[serde(default)]
    session_id: Option<String>,
}

impl Enlighten {
    /// Create a provider for the Envoy with `serial`, using the Enphase cloud.
    ///
    /// # Panics
    ///
    /// Panics if the built-in default URLs fail to parse, which cannot happen.
    #[expect(
        clippy::expect_used,
        reason = "the default URLs are constants that parse"
    )]
    #[inline]
    #[must_use = "constructing an `Enlighten` has no effect unless it is used"]
    pub fn new(
        username: impl Into<String>,
        password: impl Into<String>,
        serial: impl Into<String>,
    ) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
            serial: serial.into(),
            login_base: Url::parse(DEFAULT_ENLIGHTEN_URL).expect("default Enlighten URL"),
            token_base: Url::parse(DEFAULT_ENTREZ_URL).expect("default Entrez URL"),
            client: default_client(),
        }
    }

    /// Use different base URLs for the Enlighten and Entrez services.
    #[inline]
    #[must_use = "returns the updated provider; the original is consumed"]
    pub fn with_urls(mut self, enlighten: Url, entrez: Url) -> Self {
        self.login_base = enlighten;
        self.token_base = entrez;
        self
    }

    /// Use a custom HTTP client.
    #[inline]
    #[must_use = "returns the updated provider; the original is consumed"]
    pub fn with_http_client(mut self, client: Client) -> Self {
        self.client = client;
        self
    }

    /// Log in and return the session identifier.
    async fn login(&self) -> Result<String> {
        let url = endpoint(&self.login_base, "/login/login.json")?;
        debug!("POST {url}");
        let response = self
            .client
            .post(url)
            .form(&[
                ("user[email]", self.username.as_str()),
                ("user[password]", self.password.as_str()),
            ])
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(AuthError::LoginRejected { status }.into());
        }
        let body = response.bytes().await?;
        let session_id = serde_json::from_slice::<LoginResponse>(&body)
            .ok()
            .and_then(|login| login.session_id)
            .filter(|id| !id.is_empty())
            .ok_or(AuthError::MissingSessionId)?;
        Ok(session_id)
    }

    /// Exchange a session identifier for a token.
    async fn request_token(&self, session_id: &str) -> Result<Token> {
        let url = endpoint(&self.token_base, "/tokens")?;
        debug!("POST {url}");
        let response = self
            .client
            .post(url)
            .json(&serde_json::json!({
                "session_id": session_id,
                "serial_num": self.serial,
                "username": self.username,
            }))
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(AuthError::TokenRequestRejected { status }.into());
        }
        let body = response.text().await?;
        Token::parse(body.trim()).map_err(|_e| AuthError::MalformedTokenResponse.into())
    }

    /// Log in and request a token.
    async fn fetch_token(&self) -> Result<Token> {
        let session_id = self.login().await?;
        self.request_token(&session_id).await
    }
}

impl fmt::Debug for Enlighten {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Enlighten")
            .field("username", &self.username)
            .field("serial", &self.serial)
            .finish_non_exhaustive()
    }
}

impl TokenProvider for Enlighten {
    #[inline]
    fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<Token>> + Send + '_>> {
        Box::pin(self.fetch_token())
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use reqwest::StatusCode;
    use rstest::rstest;
    use wiremock::matchers::{body_json, body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};

    use super::*;
    use crate::auth::test_support::fixture;
    use crate::auth::{AuthError, TokenRole};
    use crate::envoy::test_support::fixture_response;
    use crate::error::Error;

    fn provider(server: &MockServer) -> Enlighten {
        let url = reqwest::Url::parse(&server.uri()).expect("mock uri");
        Enlighten::new("user@example.com", "hunter2", "121212121212").with_urls(url.clone(), url)
    }

    async fn mount_login(server: &MockServer, fixture_name: &str) {
        let (status, body) = fixture("enlighten", fixture_name);
        Mock::given(method("POST"))
            .and(path("/login/login.json"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn enlighten_fetch_success() {
        let server = MockServer::start().await;
        let (status, body) = fixture("enlighten", "login-success");
        Mock::given(method("POST"))
            .and(path("/login/login.json"))
            .and(body_string_contains("user%5Bemail%5D=user%40example.com"))
            .and(body_string_contains("user%5Bpassword%5D=hunter2"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .expect(1)
            .mount(&server)
            .await;
        let (token_status, token_body) = fixture("entrez", "tokens-success");
        Mock::given(method("POST"))
            .and(path("/tokens"))
            .and(body_json(serde_json::json!({
                "session_id": "redacted",
                "serial_num": "121212121212",
                "username": "user@example.com",
            })))
            .respond_with(ResponseTemplate::new(token_status).set_body_string(token_body.clone()))
            .expect(1)
            .mount(&server)
            .await;

        let token = provider(&server).fetch().await.expect("fetch succeeds");

        assert_eq!(token.as_str(), token_body.trim());
        assert_eq!(token.role(), &TokenRole::Owner);
    }

    #[rstest]
    #[case::login_401("login-failure", None, AuthError::LoginRejected { status: StatusCode::UNAUTHORIZED })]
    #[case::no_session_id("login-no-session", None, AuthError::MissingSessionId)]
    #[case::tokens_500("login-success", Some(ResponseTemplate::new(500).set_body_string("boom")), AuthError::TokenRequestRejected { status: StatusCode::INTERNAL_SERVER_ERROR })]
    #[case::tokens_html(
        "login-success",
        Some(fixture_response("entrez", "tokens-error-page")),
        AuthError::MalformedTokenResponse
    )]
    #[tokio::test]
    async fn enlighten_fetch_rejects(
        #[case] login: &str,
        #[case] tokens: Option<ResponseTemplate>,
        #[case] expected: AuthError,
    ) {
        let server = MockServer::start().await;
        mount_login(&server, login).await;
        if let Some(response) = tokens {
            Mock::given(method("POST"))
                .and(path("/tokens"))
                .respond_with(response)
                .mount(&server)
                .await;
        }

        let error = provider(&server).fetch().await.expect_err("fetch fails");

        assert!(
            matches!(error, Error::Auth(ref e) if *e == expected),
            "got {error:?}"
        );
    }

    #[tokio::test]
    async fn login_body_cut_short_is_transport_error() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener binds");
        let address = listener.local_addr().expect("listener has an address");
        let server = std::thread::spawn(move || {
            let (mut stream, _peer) = listener.accept().expect("client connects");
            read_request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\n{\"session_id\"")
                .expect("response is written");
        });
        let url = reqwest::Url::parse(&format!("http://{address}")).expect("url");

        let error = Enlighten::new("u", "p", "1")
            .with_urls(url.clone(), url)
            .fetch()
            .await
            .expect_err("fetch fails");

        server.join().expect("server thread finishes");
        assert!(matches!(error, Error::Transport(_)), "got {error:?}");
    }

    /// Read one HTTP request, headers and `content-length` body, from `stream`.
    fn read_request(stream: &mut TcpStream) {
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        loop {
            let read = stream.read(&mut buffer).expect("request is readable");
            request.extend_from_slice(buffer.get(..read).expect("read fits the buffer"));
            let text = String::from_utf8_lossy(&request);
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                if body.len() >= length {
                    return;
                }
            }
            assert!(read > 0, "client closed before sending a full request");
        }
    }

    #[tokio::test]
    async fn enlighten_fetch_transport_error() {
        let url = reqwest::Url::parse("http://localhost:1").expect("url");
        let error = Enlighten::new("u", "p", "1")
            .with_urls(url.clone(), url)
            .fetch()
            .await
            .expect_err("fetch fails");

        assert!(matches!(error, Error::Transport(_)), "got {error:?}");
    }

    #[test]
    fn debug_redacts_password() {
        let debug = format!(
            "{:?}",
            Enlighten::new("user@example.com", "hunter2", "121212121212")
        );

        assert!(debug.contains("user@example.com"));
        assert!(debug.contains("121212121212"));
        assert!(!debug.contains("hunter2"));
    }
}
