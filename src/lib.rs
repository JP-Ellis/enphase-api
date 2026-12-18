//! # Rust client for Enphase/Envoy systems.
//!
//! This crate talks to an Enphase IQ Gateway (Envoy) over its local HTTPS API.
//! An [`Envoy`] handle owns the connection and the session; its accessors group
//! the endpoints by area:
//!
//! - [`Envoy::system`]: gateway-wide data such as the device inventory.
//! - [`Envoy::inverters`]: microinverter listing and power control.
//! - [`Envoy::limits`]: the grid export limit.
//! - [`Envoy::grid_profile`]: listing, selecting and uploading grid profiles.
//!
//! Firmware 7 and later requires a token. The [`auth`] module provides two
//! [`TokenProvider`](auth::TokenProvider)s that fetch one from the Enphase
//! cloud, [`Enlighten`](auth::Enlighten) and
//! [`EntrezForm`](auth::EntrezForm), and a
//! [`FileTokenStore`](auth::FileTokenStore) that keeps it between runs. A
//! [`Token`] is itself a provider for a token obtained elsewhere.
//!
//! # Example
//!
//! ```no_run
//! use enphase_api::Envoy;
//! use enphase_api::auth::Enlighten;
//! use enphase_api::limits::ExportLimit;
//! use enphase_api::types::PowerState;
//!
//! # async fn run() -> enphase_api::Result<()> {
//! let envoy = Envoy::builder()
//!     .host("envoy.local")
//!     .token_provider(Enlighten::new(
//!         "your-email@example.com",
//!         "your-password",
//!         "your-envoy-serial",
//!     ))
//!     .build()?;
//!
//! for inverter in envoy.inverters().list().await? {
//!     envoy
//!         .inverters()
//!         .set_power(inverter.eid(), PowerState::Off)
//!         .await?;
//! }
//!
//! envoy
//!     .limits()
//!     .set_export_limit(&ExportLimit::export(3500.0))
//!     .await?;
//! # Ok(())
//! # }
//! ```

#![expect(clippy::pub_use, reason = "Root API exports for convenience")]

extern crate alloc;

pub mod auth;
mod envoy;
mod error;
pub mod grid_profile;
pub mod inverters;
pub mod limits;
pub mod meters;
mod open_enum;
pub mod system;
pub mod telemetry;
pub mod types;

pub use auth::Token;
pub use envoy::{Envoy, EnvoyBuilder};
pub use error::{Error, Result};
pub use reqwest;

// MARK: Tests

#[cfg(test)]
mod tests {
    use core::fmt::Debug;

    use pretty_assertions::assert_eq;
    use rstest::rstest;
    use serde::de::DeserializeOwned;

    /// Assert that `{}` decodes to `T::default()`.
    fn parses_empty_object<T>()
    where
        T: DeserializeOwned + Default + PartialEq + Debug,
    {
        let decoded: T = serde_json::from_str("{}").expect("an empty object decodes");
        assert_eq!(decoded, T::default());
    }

    #[rstest]
    #[case::system_info(parses_empty_object::<crate::system::Info>)]
    #[case::system_package(parses_empty_object::<crate::system::Package>)]
    #[case::system_inventory_section(parses_empty_object::<crate::system::InventorySection>)]
    #[case::system_inventory_device(parses_empty_object::<crate::system::InventoryDevice>)]
    #[case::grid_profile_index(parses_empty_object::<crate::grid_profile::ProfileIndex>)]
    #[case::grid_profile_profile(parses_empty_object::<crate::grid_profile::Profile>)]
    #[case::system_home(parses_empty_object::<crate::system::Home>)]
    #[case::system_network_summary(parses_empty_object::<crate::system::NetworkSummary>)]
    #[case::system_network_interface(parses_empty_object::<crate::system::NetworkInterface>)]
    #[case::system_comm_summary(parses_empty_object::<crate::system::CommSummary>)]
    #[case::system_comm_status(parses_empty_object::<crate::system::CommStatus>)]
    #[case::system_wireless_connection(parses_empty_object::<crate::system::WirelessConnection>)]
    #[case::system_enpower(parses_empty_object::<crate::system::Enpower>)]
    #[case::system_device_control(parses_empty_object::<crate::system::DeviceControl>)]
    #[case::system_data_table(parses_empty_object::<crate::system::DataTable>)]
    #[case::system_cloud_reporting(parses_empty_object::<crate::system::CloudReporting>)]
    #[case::system_firmware_config(parses_empty_object::<crate::system::FirmwareConfig>)]
    #[case::system_firmware_state(parses_empty_object::<crate::system::FirmwareState>)]
    #[case::system_site_sync(parses_empty_object::<crate::system::SiteSync>)]
    #[case::system_tariff(parses_empty_object::<crate::system::Tariff>)]
    #[case::system_currency(parses_empty_object::<crate::system::Currency>)]
    #[case::system_storage_settings(parses_empty_object::<crate::system::StorageSettings>)]
    #[case::system_single_rate(parses_empty_object::<crate::system::SingleRate>)]
    #[case::telemetry_production(parses_empty_object::<crate::telemetry::Production>)]
    #[case::telemetry_source(parses_empty_object::<crate::telemetry::Source>)]
    #[case::telemetry_measurements(parses_empty_object::<crate::telemetry::Measurements>)]
    #[case::telemetry_energy_totals(parses_empty_object::<crate::telemetry::EnergyTotals>)]
    #[case::telemetry_energy(parses_empty_object::<crate::telemetry::Energy>)]
    #[case::telemetry_energy_production(parses_empty_object::<crate::telemetry::EnergyProduction>)]
    #[case::telemetry_energy_consumption(parses_empty_object::<crate::telemetry::EnergyConsumption>)]
    #[case::telemetry_inverter_output(parses_empty_object::<crate::telemetry::InverterOutput>)]
    #[case::telemetry_device_data(parses_empty_object::<crate::telemetry::DeviceData>)]
    #[case::telemetry_channel(parses_empty_object::<crate::telemetry::Channel>)]
    #[case::telemetry_watt_hours(parses_empty_object::<crate::telemetry::WattHours>)]
    #[case::telemetry_watts(parses_empty_object::<crate::telemetry::Watts>)]
    #[case::telemetry_last_reading(parses_empty_object::<crate::telemetry::LastReading>)]
    #[case::telemetry_lifetime(parses_empty_object::<crate::telemetry::Lifetime>)]
    #[case::meters_meter(parses_empty_object::<crate::meters::Meter>)]
    #[case::meters_reading(parses_empty_object::<crate::meters::Reading>)]
    #[case::meters_reading_channel(parses_empty_object::<crate::meters::ReadingChannel>)]
    #[case::meters_reading_values(parses_empty_object::<crate::meters::ReadingValues>)]
    #[case::meters_ct(parses_empty_object::<crate::meters::Ct>)]
    #[case::meters_ct_reversal(parses_empty_object::<crate::meters::CtReversal>)]
    #[case::meters_storage_ct(parses_empty_object::<crate::meters::StorageCt>)]
    #[case::meters_report(parses_empty_object::<crate::meters::Report>)]
    #[case::meters_report_values(parses_empty_object::<crate::meters::ReportValues>)]
    #[case::meters_grid_reading(parses_empty_object::<crate::meters::GridReading>)]
    #[case::meters_grid_channel(parses_empty_object::<crate::meters::GridChannel>)]
    #[case::meters_live_status(parses_empty_object::<crate::meters::LiveStatus>)]
    #[case::meters_live_connection(parses_empty_object::<crate::meters::LiveConnection>)]
    #[case::meters_live_values(parses_empty_object::<crate::meters::LiveValues>)]
    #[case::meters_live_power(parses_empty_object::<crate::meters::LivePower>)]
    #[case::meters_live_tasks(parses_empty_object::<crate::meters::LiveTasks>)]
    #[case::meters_live_stream(parses_empty_object::<crate::meters::LiveStream>)]
    #[case::meters_stream_frame(parses_empty_object::<crate::meters::StreamFrame>)]
    #[case::meters_phases(parses_empty_object::<crate::meters::Phases>)]
    #[case::meters_phase_sample(parses_empty_object::<crate::meters::PhaseSample>)]
    #[case::inverters_device_status(parses_empty_object::<crate::inverters::DeviceStatus>)]
    #[case::inverters_status_counters(parses_empty_object::<crate::inverters::StatusCounters>)]
    #[case::inverters_device_counters(parses_empty_object::<crate::inverters::DeviceCounters>)]
    #[case::inverters_status_table(parses_empty_object::<crate::inverters::StatusTable>)]
    #[case::inverters_scan_status(parses_empty_object::<crate::inverters::ScanStatus>)]
    #[case::inverters_scan_result(parses_empty_object::<crate::inverters::ScanResult>)]
    #[case::limits_secondary_control(parses_empty_object::<crate::limits::SecondaryControl>)]
    #[case::limits_power_export_flag(parses_empty_object::<crate::limits::PowerExportFlag>)]
    #[case::limits_power_control(parses_empty_object::<crate::limits::PowerControl>)]
    #[case::limits_pcs_offering(parses_empty_object::<crate::limits::PcsOffering>)]
    #[case::limits_distributed_energy(parses_empty_object::<crate::limits::DistributedEnergy>)]
    #[case::grid_profile_profile_policy(parses_empty_object::<crate::grid_profile::ProfilePolicy>)]
    #[case::grid_profile_profile_details(parses_empty_object::<crate::grid_profile::ProfileDetails>)]
    #[case::grid_profile_details_language(parses_empty_object::<crate::grid_profile::DetailsLanguage>)]
    #[case::grid_profile_parameter_group(parses_empty_object::<crate::grid_profile::ParameterGroup>)]
    #[case::grid_profile_parameter(parses_empty_object::<crate::grid_profile::Parameter>)]
    #[case::grid_profile_inverter_phases(parses_empty_object::<crate::grid_profile::InverterPhases>)]
    #[case::grid_profile_inverter_status(parses_empty_object::<crate::grid_profile::InverterStatus>)]
    #[case::grid_profile_profile_definition(parses_empty_object::<crate::grid_profile::ProfileDefinition>)]
    fn parses_minimal_body(#[case] check: fn()) {
        check();
    }
}
