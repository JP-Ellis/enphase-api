//! # Rust client for Enphase/Envoy systems.

#![expect(clippy::pub_use, reason = "Root API exports for convenience")]

extern crate alloc;

pub mod auth;
mod envoy;
mod error;
pub mod grid_profile;
pub mod inverters;
pub mod limits;
mod open_enum;
pub mod system;
pub mod types;

pub use auth::Token;
pub use envoy::{Envoy, EnvoyBuilder};
pub use error::{AuthError, Error, Result};
pub use reqwest;
