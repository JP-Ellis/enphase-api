//! Live-gateway check for the bridge's read path.
//!
//! Needs a reachable gateway and the `ENPHASE_*` settings the bridge itself
//! reads, so it is ignored by default.

#![cfg(test)]

use enphase_bridge::bridge::build_envoy;
use enphase_bridge::cli::Args;
use enphase_bridge::{ALL_SOURCES, ReadError, enumerate, gateway_info, read};

/// Every source answers: no reading is `Unreachable`.
#[tokio::test]
#[ignore = "requires a live gateway and ENPHASE_* credentials"]
async fn reads_every_source_from_a_live_gateway() {
    let args = Args::try_parse_validated_from(["enphase-bridge"])
        .expect("ENPHASE_* settings are complete");
    let envoy = build_envoy(&args).await.expect("the Envoy builds");
    gateway_info(&envoy).await.expect("/info reports a serial");
    let gateway = enumerate(envoy).await.expect("the gateway enumerates");

    let readings = Box::pin(read(&gateway, ALL_SOURCES)).await;

    let unreachable: Vec<_> = readings
        .values
        .iter()
        .filter(|(_, reading)| matches!(reading, Err(ReadError::Unreachable(_))))
        .collect();
    assert!(unreachable.is_empty(), "unreachable: {unreachable:?}");
}
