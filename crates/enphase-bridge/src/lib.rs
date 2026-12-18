//! Enphase ↔ MQTT bridge library.
//!
//! The bridge polls one Enphase gateway and publishes every entity on its own
//! retained MQTT topic, one value per topic. Controls accept commands on
//! `<prefix>/<entity>/set`. In Home Assistant mode the bridge also publishes MQTT
//! discovery configs; in generic mode it publishes only the topic tree. The
//! crate holds no pricing or decision logic: whoever consumes the topics owns
//! those.
//!
//! One entity table drives the topic tree, the state store, command routing and
//! discovery. [`bridge`] holds the run loop; the binary is a thin shim over it.

#![expect(
    clippy::pub_use,
    reason = "Root API re-exports for the integration tests"
)]

extern crate alloc;

mod command;
#[cfg(test)]
#[path = "../build/describe.rs"]
mod describe;
mod discovery;
mod entity;
mod read;
mod store;
#[cfg(test)]
mod test_support;
mod topics;

pub mod bridge;
pub mod cli;
pub mod logging;
pub mod version;

pub use read::{ALL_SOURCES, ReadError, enumerate, gateway_info, read};
