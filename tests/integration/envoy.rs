//! Integration tests for the Envoy client.
//!
//! These tests require valid Enphase credentials and network access to both
//! the Enphase cloud and an Envoy device. They are ignored unless run with
//! `--ignored`.

use enphase_api::Envoy;
use enphase_api::auth::Enlighten;
use enphase_api::limits::ExportLimit;
use enphase_api::types::PowerState;

use crate::{gateway_serial, var};

/// Build an authenticated handle from the environment.
async fn envoy() -> Result<Envoy, Box<dyn core::error::Error>> {
    let provider = Enlighten::new(
        var("ENPHASE_USERNAME")?,
        var("ENPHASE_PASSWORD")?,
        gateway_serial().await?,
    );
    Ok(Envoy::builder()
        .host(&var("ENPHASE_GATEWAY_HOST")?)
        .token_provider(provider)
        .build()?)
}

#[tokio::test]
#[ignore = "Requires local Envoy device and Enphase credentials"]
async fn list_inverters_and_read_power() -> Result<(), Box<dyn core::error::Error>> {
    let envoy = envoy().await?;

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
    let envoy = envoy().await?;

    envoy.inverters().set_all_power(PowerState::On).await?;
    println!("All power is {:?}", envoy.inverters().all_power().await?);

    Ok(())
}

#[tokio::test]
#[ignore = "Requires local Envoy device and Enphase credentials"]
async fn set_zero_export_and_read_back() -> Result<(), Box<dyn core::error::Error>> {
    let envoy = envoy().await?;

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
    let index = envoy().await?.grid_profile().list().await?;

    println!("Active profile: {:?}", index.selected_profile_id);
    println!("Available profiles: {}", index.profiles.len());
    Ok(())
}

#[tokio::test]
#[ignore = "Requires local Envoy device and Enphase credentials"]
async fn read_inventory() -> Result<(), Box<dyn core::error::Error>> {
    let sections = envoy()
        .await?
        .system()
        .inventory(&enphase_api::system::InventoryQuery::default())
        .await?;

    for section in &sections {
        println!("{:?}: {} devices", section.kind, section.devices.len());
    }
    Ok(())
}

#[tokio::test]
#[ignore = "Requires local Envoy device, Enphase credentials, and ENPHASE_PROFILE_PACKAGE"]
async fn upload_and_select_grid_profile() -> Result<(), Box<dyn core::error::Error>> {
    // Without a package there is nothing to upload.
    let Ok(package_path) = std::env::var("ENPHASE_PROFILE_PACKAGE") else {
        println!("ENPHASE_PROFILE_PACKAGE not set; skipping");
        return Ok(());
    };
    let envoy = envoy().await?;

    // On 8.x only one profile persists, so upload immediately before selecting.
    envoy
        .grid_profile()
        .upload(std::fs::read(&package_path)?)
        .await?;
    println!("Uploaded grid profile package from {package_path}");

    if let Ok(profile_id) = std::env::var("ENPHASE_PROFILE_ID") {
        envoy.grid_profile().select(&profile_id).await?;
        println!("Selected grid profile {profile_id}");
    }

    Ok(())
}
