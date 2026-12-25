//! Token provider using the Entrez web form flow.

use core::fmt;
use core::future::Future;
use core::pin::Pin;

use reqwest::{Client, Url};
use tracing::debug;

use super::{AuthError, Token, TokenProvider, default_client, endpoint};
use crate::error::Result;

/// Default base URL of the Entrez service.
const DEFAULT_ENTREZ_URL: &str = "https://entrez.enphaseenergy.com";

/// Fetches Envoy tokens by driving the Entrez web form.
///
/// This is the only provider that can mint tokens for uncommissioned
/// gateways; see [`EntrezForm::commissioned`].
///
/// # Example
///
/// ```no_run
/// use enphase_api::auth::{EntrezForm, TokenProvider as _};
///
/// # async fn run() -> enphase_api::Result<()> {
/// let provider = EntrezForm::new("user@example.com", "password", "My Site", "121212121212");
/// let token = provider.fetch().await?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct EntrezForm {
    /// Enlighten account username.
    username: String,
    /// Enlighten account password.
    password: String,
    /// Name of the site the Envoy belongs to.
    site_name: String,
    /// Serial number of the Envoy the token is for.
    serial: String,
    /// Whether the gateway is commissioned.
    commissioned: bool,
    /// Base URL of the Entrez service.
    url: Url,
    /// HTTP client; it must keep cookies between the login and token requests.
    client: Client,
}

impl EntrezForm {
    /// Create a provider for the Envoy with `serial` at `site_name`, using the
    /// Enphase cloud.
    ///
    /// # Panics
    ///
    /// Panics if the built-in default URL fails to parse, which cannot happen.
    #[expect(
        clippy::expect_used,
        reason = "the default URL is a constant that parses"
    )]
    #[inline]
    #[must_use = "constructing an `EntrezForm` has no effect unless it is used"]
    pub fn new(
        username: impl Into<String>,
        password: impl Into<String>,
        site_name: impl Into<String>,
        serial: impl Into<String>,
    ) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
            site_name: site_name.into(),
            serial: serial.into(),
            commissioned: true,
            url: Url::parse(DEFAULT_ENTREZ_URL).expect("default Entrez URL"),
            client: default_client(),
        }
    }

    /// Set whether the gateway is commissioned. Defaults to `true`.
    #[inline]
    #[must_use = "returns the updated provider; the original is consumed"]
    pub const fn commissioned(mut self, commissioned: bool) -> Self {
        self.commissioned = commissioned;
        self
    }

    /// Use a different base URL for the Entrez service.
    #[inline]
    #[must_use = "returns the updated provider; the original is consumed"]
    pub fn with_url(mut self, url: Url) -> Self {
        self.url = url;
        self
    }

    /// Use a custom HTTP client. It must have a cookie store enabled.
    #[inline]
    #[must_use = "returns the updated provider; the original is consumed"]
    pub fn with_http_client(mut self, client: Client) -> Self {
        self.client = client;
        self
    }

    /// Log in, keeping the session cookie in the client.
    async fn login(&self) -> Result<()> {
        let url = endpoint(&self.url, "/login")?;
        debug!("POST {url}");
        let response = self
            .client
            .post(url)
            .form(&[
                ("username", self.username.as_str()),
                ("password", self.password.as_str()),
                ("authFlow", "entrezSession"),
            ])
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(AuthError::LoginRejected { status }.into());
        }
        Ok(())
    }

    /// Submit the token form and read the token from the result page.
    async fn generate_token(&self) -> Result<Token> {
        let url = endpoint(&self.url, "/entrez_tokens")?;
        debug!("POST {url}");
        let site = self.site_name.to_lowercase().replace(' ', "+");
        let response = self
            .client
            .post(url)
            .form(&[
                (
                    "uncommissioned",
                    if self.commissioned { "false" } else { "true" },
                ),
                ("Site", site.as_str()),
                ("serialNum", self.serial.as_str()),
            ])
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(AuthError::TokenRequestRejected { status }.into());
        }
        let page = response.text().await?;
        extract_token(&page).ok_or_else(|| AuthError::MalformedTokenResponse.into())
    }

    /// Log in and generate a token.
    async fn fetch_token(&self) -> Result<Token> {
        self.login().await?;
        self.generate_token().await
    }
}

/// Parse the token out of the `JWTToken` textarea of the Entrez result page.
fn extract_token(page: &str) -> Option<Token> {
    let (_, after_id) = page.split_once(r#"id="JWTToken""#)?;
    let (_, after_tag) = after_id.split_once('>')?;
    let (text, _) = after_tag.split_once("</textarea>")?;
    Token::parse(text.trim()).ok()
}

impl fmt::Debug for EntrezForm {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntrezForm")
            .field("username", &self.username)
            .field("site_name", &self.site_name)
            .field("serial", &self.serial)
            .field("commissioned", &self.commissioned)
            .finish_non_exhaustive()
    }
}

impl TokenProvider for EntrezForm {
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
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::auth::TokenRole;
    use crate::auth::test_support::fixture;
    use crate::error::Error;

    fn provider(server: &MockServer) -> EntrezForm {
        let url = Url::parse(&server.uri()).expect("mock uri");
        EntrezForm::new("test@example.com", "hunter2", "My Site", "121212121212").with_url(url)
    }

    async fn mount_login(server: &MockServer, status: u16) {
        Mock::given(method("POST"))
            .and(path("/login"))
            .respond_with(ResponseTemplate::new(status))
            .mount(server)
            .await;
    }

    async fn mount_tokens(server: &MockServer, status: u16, body: String) {
        Mock::given(method("POST"))
            .and(path("/entrez_tokens"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn fetch_success() {
        let server = MockServer::start().await;
        let (status, login_body) = fixture("entrez", "login-success");
        Mock::given(method("POST"))
            .and(path("/login"))
            .and(body_string_contains("username=test%40example.com"))
            .and(body_string_contains("password=hunter2"))
            .and(body_string_contains("authFlow=entrezSession"))
            .respond_with(ResponseTemplate::new(status).set_body_string(login_body))
            .expect(1)
            .mount(&server)
            .await;
        let (page_status, page) = fixture("entrez", "generate-token-success");
        Mock::given(method("POST"))
            .and(path("/entrez_tokens"))
            .and(body_string_contains("Site=my%2Bsite"))
            .and(body_string_contains("serialNum=121212121212"))
            .respond_with(ResponseTemplate::new(page_status).set_body_string(page))
            .expect(1)
            .mount(&server)
            .await;

        let token = provider(&server).fetch().await.expect("fetch succeeds");

        assert_eq!(token.role(), &TokenRole::Owner);
        assert_eq!(token.serial(), Some("121212121212"));
    }

    #[rstest]
    #[case::commissioned(true, "uncommissioned=false")]
    #[case::uncommissioned(false, "uncommissioned=true")]
    #[tokio::test]
    async fn fetch_sends_commissioned_flag(#[case] commissioned: bool, #[case] expected: &str) {
        let server = MockServer::start().await;
        mount_login(&server, 200).await;
        let (_, page) = fixture("entrez", "generate-token-success");
        Mock::given(method("POST"))
            .and(path("/entrez_tokens"))
            .and(body_string_contains(expected))
            .respond_with(ResponseTemplate::new(200).set_body_string(page))
            .expect(1)
            .mount(&server)
            .await;

        provider(&server)
            .commissioned(commissioned)
            .fetch()
            .await
            .expect("fetch succeeds");
    }

    #[rstest]
    #[case::login_401(401, 200, String::new(), AuthError::LoginRejected { status: StatusCode::UNAUTHORIZED })]
    #[case::tokens_500(200, 500, String::new(), AuthError::TokenRequestRejected { status: StatusCode::INTERNAL_SERVER_ERROR })]
    #[case::missing_textarea(200, 200, "<html><body>Error</body></html>".to_owned(), AuthError::MalformedTokenResponse)]
    #[case::unparsable_jwt(200, 200, r#"<textarea id="JWTToken">not-a-jwt</textarea>"#.to_owned(), AuthError::MalformedTokenResponse)]
    #[tokio::test]
    async fn fetch_rejects(
        #[case] login_status: u16,
        #[case] tokens_status: u16,
        #[case] page: String,
        #[case] expected: AuthError,
    ) {
        let server = MockServer::start().await;
        mount_login(&server, login_status).await;
        mount_tokens(&server, tokens_status, page).await;

        let error = provider(&server).fetch().await.expect_err("fetch fails");

        assert!(
            matches!(error, Error::Auth(ref e) if *e == expected),
            "got {error:?}"
        );
    }

    #[tokio::test]
    async fn fetch_transport_error() {
        let url = Url::parse("http://localhost:1").expect("url");
        let error = EntrezForm::new("u", "p", "s", "1")
            .with_url(url)
            .fetch()
            .await
            .expect_err("fetch fails");

        assert!(matches!(error, Error::Transport(_)), "got {error:?}");
    }

    #[test]
    fn debug_redacts_password() {
        let debug = format!(
            "{:?}",
            EntrezForm::new("user@example.com", "hunter2", "My Site", "121212121212")
        );

        assert!(debug.contains("user@example.com"));
        assert!(debug.contains("121212121212"));
        assert!(!debug.contains("hunter2"));
    }
}
