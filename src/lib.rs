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
