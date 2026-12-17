//! # Rust client for Enphase/Envoy systems.

#![expect(clippy::pub_use, reason = "Root API exports for convenience")]

extern crate alloc;

#[cfg(any())]
mod client;
mod error;
#[cfg(any())]
pub mod models;
mod open_enum;
pub mod types;

pub use error::{AuthError, Error, Result};
pub use reqwest;
