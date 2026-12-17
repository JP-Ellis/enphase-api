//! Integration tests for the Envoy client.
//!
//! These tests require valid Enphase credentials and network access to both
//! the Enphase cloud and an Envoy device. They are ignored unless run with
//! `--ignored`.

use enphase_api::Envoy;
use enphase_api::auth::Enlighten;
use enphase_api::limits::ExportLimit;
use enphase_api::types::PowerState;

/// Read a required environment variable.
fn var(name: &str) -> Result<String, Box<dyn core::error::Error>> {
    Ok(std::env::var(name)?)
}

/// Build an authenticated handle from the environment.
fn envoy() -> Result<Envoy, Box<dyn core::error::Error>> {
    let provider = Enlighten::new(
        var("ENTREZ_USERNAME")?,
        var("ENTREZ_PASSWORD")?,
        var("ENVOY_SERIAL_NUMBER")?,
    );
    Ok(Envoy::builder()
        .host(&var("ENVOY_HOST")?)
        .token_provider(provider)
        .build()?)
}

#[tokio::test]
#[ignore = "Requires local Envoy device and Enphase credentials"]
async fn list_inverters_and_read_power() -> Result<(), Box<dyn core::error::Error>> {
    let envoy = envoy()?;

    let inverters = envoy.inverters().list().await?;
    println!("Found {} inverters", inverters.len());
    for inverter in &inverters {
        let state = envoy.inverters().power(inverter.eid()).await?;
        println!("{} is {state:?}", inverter.serial());
    }

    Ok(())
}

#[tokio::test]
#[ignore = "Requires local Envoy device and Enphase credentials"]
async fn set_all_power_on() -> Result<(), Box<dyn core::error::Error>> {
    let envoy = envoy()?;

    envoy.inverters().set_all_power(PowerState::On).await?;
    println!("All power is {:?}", envoy.inverters().all_power().await?);

    Ok(())
}

#[tokio::test]
#[ignore = "Requires local Envoy device and Enphase credentials"]
async fn set_zero_export_and_read_back() -> Result<(), Box<dyn core::error::Error>> {
    let envoy = envoy()?;

    envoy
        .limits()
        .set_export_limit(&ExportLimit::export(0.0))
        .await?;
    println!("Export limit: {:?}", envoy.limits().export_limit().await?);

    Ok(())
}

#[tokio::test]
#[ignore = "Requires local Envoy device and Enphase credentials"]
async fn list_grid_profiles() -> Result<(), Box<dyn core::error::Error>> {
    let index = envoy()?.grid_profile().list().await?;

    println!("Active profile: {}", index.selected_profile_id);
    println!("Available profiles: {}", index.profiles.len());
    Ok(())
}

#[tokio::test]
#[ignore = "Requires local Envoy device and Enphase credentials"]
async fn read_inventory() -> Result<(), Box<dyn core::error::Error>> {
    let sections = envoy()?.system().inventory().await?;

    for section in &sections {
        println!("{}: {} devices", section.kind, section.devices.len());
    }
    Ok(())
}

#[tokio::test]
#[ignore = "Requires local Envoy device, Enphase credentials, and ENVOY_PROFILE_PACKAGE"]
async fn upload_and_select_grid_profile() -> Result<(), Box<dyn core::error::Error>> {
    // Without a package there is nothing to upload.
    let Ok(package_path) = std::env::var("ENVOY_PROFILE_PACKAGE") else {
        println!("ENVOY_PROFILE_PACKAGE not set; skipping");
        return Ok(());
    };
    let envoy = envoy()?;

    // On 8.x only one profile persists, so upload immediately before selecting.
    envoy
        .grid_profile()
        .upload(std::fs::read(&package_path)?)
        .await?;
    println!("Uploaded grid profile package from {package_path}");

    if let Ok(profile_id) = std::env::var("ENVOY_PROFILE_ID") {
        envoy.grid_profile().select(&profile_id).await?;
        println!("Selected grid profile {profile_id}");
    }

    Ok(())
}
