//! Integration tests for token acquisition.
//!
//! These tests require valid Enphase credentials and network access to the
//! Enphase cloud. They are ignored unless run with `--ignored`.

use enphase_api::auth::{Enlighten, EntrezForm, TokenProvider as _};

use crate::{gateway_serial, var};

#[tokio::test]
#[ignore = "Requires Enphase credentials"]
async fn enlighten_fetches_token() -> Result<(), Box<dyn core::error::Error>> {
    let provider = Enlighten::new(
        var("ENPHASE_USERNAME")?,
        var("ENPHASE_PASSWORD")?,
        gateway_serial().await?,
    );

    let token = provider.fetch().await?;

    println!("Fetched a token expiring at {:?}", token.expires_at());
    Ok(())
}

#[tokio::test]
#[ignore = "Requires Enphase credentials"]
async fn entrez_form_fetches_token() -> Result<(), Box<dyn core::error::Error>> {
    let provider = EntrezForm::new(
        var("ENPHASE_USERNAME")?,
        var("ENPHASE_PASSWORD")?,
        var("ENPHASE_SITE_NAME")?,
        gateway_serial().await?,
    );

    let token = provider.fetch().await?;

    println!("Fetched a token expiring at {:?}", token.expires_at());
    Ok(())
}
