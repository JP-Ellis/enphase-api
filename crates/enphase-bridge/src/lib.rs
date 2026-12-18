//! Enphase ↔ MQTT bridge library.
//!
//! A thin bridge that exposes an Enphase gateway's controls as Home Assistant
//! entities over MQTT discovery. The crate holds no pricing or decision logic:
//! Home Assistant owns those and drives the bridge through MQTT command topics.
//!
//! The modules split into pure data/transform helpers (topic layout, HA
//! discovery config building, and the command/state payload codec), the
//! device-facing control seam, and the async MQTT run loop. The binary is a
//! thin shim over this library.

#![expect(clippy::pub_use, reason = "Root API re-exports for convenience")]

extern crate alloc;

mod cache;
mod command;
mod controls;
mod discovery;
mod dispatch;
mod entity;
mod payload;
mod reachability;
mod read;
mod state;
mod store;
#[cfg(test)]
mod test_support;
mod topics;

pub mod bridge;
pub mod cli;
pub mod logging;
pub mod version;

pub use cache::{Entity, PublishMessage, StateCache};
pub use controls::{EnphaseControls, EnvoyControls, ExportLimit, GridProfiles, quorum_on, retry};
pub use discovery::{DiscoveryMessage, discovery_configs, zero_export_discovery_clear};
pub use dispatch::handle_command;
pub use payload::{Command, parse_command};
pub use reachability::{Reachability, classify};
pub use state::{apply_command, poll_once};
pub use topics::BridgeTopics;
