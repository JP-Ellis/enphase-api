//! Gateway-wide information: the device inventory.

use reqwest::Method;
use serde::{Deserialize, Serialize};

use crate::envoy::{Envoy, PathSpec, RequestSpec};
use crate::error::Result;

// MARK: Accessor

/// Gateway-wide endpoints, created by [`Envoy::system`].
#[derive(Clone, Debug)]
#[must_use]
pub struct System {
    /// Gateway the requests go to.
    envoy: Envoy,
}

impl System {
    /// Create an accessor that sends its requests through `envoy`.
    pub(crate) const fn new(envoy: Envoy) -> Self {
        Self { envoy }
    }

    /// List the gateway's devices, grouped by type (`GET /inventory.json`).
    ///
    /// # Returns
    ///
    /// One [`InventorySection`] per device type, in the order the gateway
    /// reports them. Inverters are in the section whose `kind` is `"PCU"`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Status`](crate::Error::Status) for a non-success
    /// status, [`Error::Decode`](crate::Error::Decode) if the body is not an
    /// inventory, and a transport or authentication error if the request
    /// cannot be made.
    #[inline]
    pub async fn inventory(&self) -> Result<Vec<InventorySection>> {
        self.envoy
            .execute_json(RequestSpec::new(
                Method::GET,
                PathSpec::Raw("/inventory.json"),
            ))
            .await
    }
}

// MARK: Models

/// A group of devices of one type in the gateway's inventory.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InventorySection {
    /// Device type, such as `"PCU"` for inverters.
    #[serde(rename = "type")]
    pub kind: String,
    /// Devices of this type.
    pub devices: Vec<InventoryDevice>,
}

/// A device in an [`InventorySection`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InventoryDevice {
    /// Serial number.
    pub serial_num: String,
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use wiremock::MockServer;

    use crate::envoy::test_support::{fixture_response, mount_get, test_envoy};

    #[tokio::test]
    async fn inventory_lists_sections_with_devices() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            "/inventory.json",
            fixture_response("envoy", "inventory"),
        )
        .await;

        let sections = test_envoy(&server)
            .system()
            .inventory()
            .await
            .expect("inventory decodes");

        let summary: Vec<_> = sections
            .iter()
            .map(|section| {
                (
                    section.kind.as_str(),
                    section
                        .devices
                        .iter()
                        .map(|device| device.serial_num.as_str())
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("PCU", vec!["482412345678", "482412345679"]),
                ("NSRB", vec!["123456789012"]),
            ]
        );
    }
}
