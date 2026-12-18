//! Integration tests for the Enphase API client.

#![cfg(test)]

mod entrez;
mod envoy;

/// Read a required environment variable.
fn var(name: &str) -> Result<String, Box<dyn core::error::Error>> {
    Ok(std::env::var(name)?)
}

/// The gateway serial: `ENPHASE_GATEWAY_SERIAL`, or else the one the gateway
/// at `ENPHASE_GATEWAY_HOST` reports.
async fn gateway_serial() -> Result<String, Box<dyn core::error::Error>> {
    if let Ok(serial) = std::env::var("ENPHASE_GATEWAY_SERIAL") {
        return Ok(serial);
    }
    let gateway = enphase_api::Envoy::builder()
        .host(&var("ENPHASE_GATEWAY_HOST")?)
        .build()?;
    Ok(gateway
        .system()
        .info()
        .await?
        .serial
        .ok_or("the gateway's /info reports no serial")?)
}
