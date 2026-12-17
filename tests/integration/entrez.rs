//! Integration tests for token acquisition.
//!
//! These tests require valid Enphase credentials and network access to the
//! Enphase cloud. They are ignored unless run with `--ignored`.

use enphase_api::auth::{Enlighten, EntrezForm, TokenProvider as _};

/// Read a required environment variable.
fn var(name: &str) -> Result<String, Box<dyn core::error::Error>> {
    Ok(std::env::var(name)?)
}

#[tokio::test]
#[ignore = "Requires Enphase credentials"]
async fn enlighten_fetches_token() -> Result<(), Box<dyn core::error::Error>> {
    let provider = Enlighten::new(
        var("ENTREZ_USERNAME")?,
        var("ENTREZ_PASSWORD")?,
        var("ENVOY_SERIAL_NUMBER")?,
    );

    let token = provider.fetch().await?;

    println!("Fetched a token expiring at {:?}", token.expires_at());
    Ok(())
}

#[tokio::test]
#[ignore = "Requires Enphase credentials"]
async fn entrez_form_fetches_token() -> Result<(), Box<dyn core::error::Error>> {
    let provider = EntrezForm::new(
        var("ENTREZ_USERNAME")?,
        var("ENTREZ_PASSWORD")?,
        var("ENVOY_NAME")?,
        var("ENVOY_SERIAL_NUMBER")?,
    );

    let token = provider.fetch().await?;

    println!("Fetched a token expiring at {:?}", token.expires_at());
    Ok(())
}
