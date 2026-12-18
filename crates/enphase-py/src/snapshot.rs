//! Read every control in one pass, keeping each field's failure.

use enphase_api::Error;

use crate::controls::{Controls, ExportLimitState, GridProfiles};
use crate::error::{ErrorKind, FieldError};

// MARK: Models

/// Every control read from the gateway, each with its own outcome.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Snapshot {
    /// Whether the whole panel array is on.
    pub panels_on: Result<bool, FieldError>,
    /// The export limit.
    pub export_limit: Result<ExportLimitState, FieldError>,
    /// The PV production limit as a percentage.
    pub pv_limit_percent: Result<u8, FieldError>,
    /// The selected and available grid profiles.
    pub grid_profiles: Result<GridProfiles, FieldError>,
}

/// Why no usable snapshot could be taken.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[expect(
    clippy::module_name_repetitions,
    reason = "the name is part of the planned API"
)]
pub enum SnapshotError {
    /// Every read was refused for credentials.
    Authentication(String),
    /// Every read failed to reach the gateway.
    Unreachable(String),
}

// MARK: Helpers

/// Convert a read's outcome into a field outcome.
fn field<T>(outcome: Result<T, Error>) -> Result<T, FieldError> {
    outcome.map_err(|error| FieldError::from(&error))
}

/// The error of a field, if it failed.
fn error_of<T>(outcome: &Result<T, FieldError>) -> Option<&FieldError> {
    outcome.as_ref().err()
}

/// Rewrite an authentication failure to a permission failure.
fn to_permission<T>(outcome: &mut Result<T, FieldError>) {
    if let Err(error) = outcome
        && error.kind == ErrorKind::Authentication
    {
        error.kind = ErrorKind::Permission;
    }
}

// MARK: Snapshot

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the snapshot lives beside its own models"
)]
impl Controls {
    /// Read every control concurrently.
    ///
    /// # Returns
    ///
    /// The four fields with their own outcomes. When some field succeeded the
    /// token is valid, so a field refused for credentials reports
    /// [`ErrorKind::Permission`].
    ///
    /// # Errors
    ///
    /// Returns [`SnapshotError::Unreachable`] when every field failed to
    /// connect, and [`SnapshotError::Authentication`] when no field succeeded
    /// and at least one was refused for credentials.
    #[inline]
    pub async fn snapshot(&self) -> Result<Snapshot, SnapshotError> {
        let (panels_on, export_limit, pv_limit_percent, grid_profiles) = tokio::join!(
            self.panels_on(),
            self.export_limit(),
            self.pv_limit_percent(),
            self.grid_profiles(),
        );
        let mut snapshot = Snapshot {
            panels_on: field(panels_on),
            export_limit: field(export_limit),
            pv_limit_percent: field(pv_limit_percent),
            grid_profiles: field(grid_profiles),
        };

        let errors: Vec<&FieldError> = [
            error_of(&snapshot.panels_on),
            error_of(&snapshot.export_limit),
            error_of(&snapshot.pv_limit_percent),
            error_of(&snapshot.grid_profiles),
        ]
        .into_iter()
        .flatten()
        .collect();

        if let [first, ..] = errors.as_slice()
            && errors.len() == 4
        {
            if errors.iter().all(|e| e.kind == ErrorKind::Connection) {
                return Err(SnapshotError::Unreachable(first.message.clone()));
            }
            if let Some(auth) = errors.iter().find(|e| e.kind == ErrorKind::Authentication) {
                return Err(SnapshotError::Authentication(auth.message.clone()));
            }
        } else {
            to_permission(&mut snapshot.panels_on);
            to_permission(&mut snapshot.export_limit);
            to_permission(&mut snapshot.pv_limit_percent);
            to_permission(&mut snapshot.grid_profiles);
        }
        Ok(snapshot)
    }
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use wiremock::{MockServer, ResponseTemplate};

    use crate::error::ErrorKind;
    use crate::snapshot::SnapshotError;
    use crate::test_support::{controls_for, fixture_response, mount_get, unreachable_controls};

    const MOD: &str = "/ivp/mod";
    const DPEL: &str = "/ivp/ss/dpel";
    const PV: &str = "/ivp/sc/pvlimit";
    const AGF: &str = "/installer/agf/index.json";

    fn kind<T>(outcome: &Result<T, crate::error::FieldError>) -> Option<ErrorKind> {
        outcome.as_ref().err().map(|error| error.kind)
    }

    #[tokio::test]
    async fn snapshot_owner_token_marks_permission_fields() {
        let server = MockServer::start().await;
        mount_get(&server, MOD, ResponseTemplate::new(401)).await;
        mount_get(&server, DPEL, ResponseTemplate::new(401)).await;
        mount_get(&server, AGF, ResponseTemplate::new(403)).await;
        mount_get(&server, PV, fixture_response("pvlimit")).await;

        let snapshot = controls_for(&server)
            .snapshot()
            .await
            .expect("one field succeeded");

        assert_eq!(
            [
                kind(&snapshot.panels_on),
                kind(&snapshot.export_limit),
                kind(&snapshot.grid_profiles)
            ],
            [Some(ErrorKind::Permission); 3]
        );
        assert_eq!(kind(&snapshot.pv_limit_percent), None);
    }

    #[tokio::test]
    async fn snapshot_all_auth_is_authentication() {
        let server = MockServer::start().await;
        for route in [MOD, DPEL, PV, AGF] {
            mount_get(&server, route, ResponseTemplate::new(401)).await;
        }

        let result = controls_for(&server).snapshot().await;

        assert!(
            matches!(result, Err(SnapshotError::Authentication(_))),
            "unexpected result: {result:?}"
        );
    }

    #[tokio::test]
    async fn snapshot_all_transport_is_unreachable() {
        let result = unreachable_controls().snapshot().await;

        assert!(
            matches!(result, Err(SnapshotError::Unreachable(_))),
            "unexpected result: {result:?}"
        );
    }

    #[tokio::test]
    async fn snapshot_partial_failure_keeps_other_fields() {
        let server = MockServer::start().await;
        mount_get(
            &server,
            MOD,
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"devlist": []})),
        )
        .await;
        mount_get(&server, DPEL, ResponseTemplate::new(500)).await;
        mount_get(&server, PV, fixture_response("pvlimit")).await;
        mount_get(&server, AGF, fixture_response("agf-index")).await;

        let snapshot = controls_for(&server)
            .snapshot()
            .await
            .expect("most fields succeeded");

        assert_eq!(kind(&snapshot.export_limit), Some(ErrorKind::Other));
        assert_eq!(kind(&snapshot.panels_on), None);
        assert_eq!(kind(&snapshot.pv_limit_percent), None);
        assert_eq!(kind(&snapshot.grid_profiles), None);
    }
}
