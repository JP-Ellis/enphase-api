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
    /// The four fields with their own outcomes. Unless every field was refused
    /// for credentials, a field refused for credentials reports
    /// [`ErrorKind::Permission`].
    ///
    /// # Errors
    ///
    /// Returns [`SnapshotError::Unreachable`] when every field failed to
    /// connect, and [`SnapshotError::Authentication`] when every field was
    /// refused for credentials.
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
            if errors.iter().all(|e| e.kind == ErrorKind::Authentication) {
                return Err(SnapshotError::Authentication(first.message.clone()));
            }
        }
        to_permission(&mut snapshot.panels_on);
        to_permission(&mut snapshot.export_limit);
        to_permission(&mut snapshot.pv_limit_percent);
        to_permission(&mut snapshot.grid_profiles);
        Ok(snapshot)
    }
}

// MARK: Tests

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use rstest::rstest;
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

    /// An empty inverter list, so reading the panels needs no further request.
    fn no_inverters() -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(serde_json::json!({"devlist": []}))
    }

    fn status(code: u16) -> ResponseTemplate {
        ResponseTemplate::new(code)
    }

    const PERMISSION: Option<ErrorKind> = Some(ErrorKind::Permission);

    /// `responses` answer the panels, export limit, PV limit and grid profile
    /// reads; `expected` is each field's error kind, in the same order.
    #[rstest]
    #[case::owner_token(
        [status(401), status(401), fixture_response("pvlimit"), status(403)],
        [PERMISSION, PERMISSION, None, PERMISSION]
    )]
    #[case::owner_token_with_pv_failure(
        [status(401), status(401), status(500), status(403)],
        [PERMISSION, PERMISSION, Some(ErrorKind::Other), PERMISSION]
    )]
    #[case::all_forbidden([status(403), status(403), status(403), status(403)], [PERMISSION; 4])]
    #[case::one_field_fails(
        [no_inverters(), status(500), fixture_response("pvlimit"), fixture_response("agf-index")],
        [None, Some(ErrorKind::Other), None, None]
    )]
    #[tokio::test]
    async fn snapshot_keeps_each_field_outcome(
        #[case] responses: [ResponseTemplate; 4],
        #[case] expected: [Option<ErrorKind>; 4],
    ) {
        let server = MockServer::start().await;
        for (route, response) in [MOD, DPEL, PV, AGF].into_iter().zip(responses) {
            mount_get(&server, route, response).await;
        }

        let snapshot = controls_for(&server)
            .snapshot()
            .await
            .expect("not every field was refused for credentials");

        assert_eq!(
            [
                kind(&snapshot.panels_on),
                kind(&snapshot.export_limit),
                kind(&snapshot.pv_limit_percent),
                kind(&snapshot.grid_profiles),
            ],
            expected
        );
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
}
