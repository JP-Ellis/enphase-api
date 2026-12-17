//! # Rust client for Enphase/Envoy systems.

#![expect(clippy::pub_use, reason = "Root API exports for convenience")]

extern crate alloc;

pub mod auth;
#[cfg(any())]
mod client;
mod envoy;
mod error;
#[cfg(any())]
pub mod models;
mod open_enum;
pub mod types;

pub use auth::Token;
pub use envoy::{Envoy, EnvoyBuilder};
pub use error::{AuthError, Error, Result};
pub use reqwest;
