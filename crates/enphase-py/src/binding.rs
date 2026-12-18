//! The Python classes and exceptions of `enphase_control._native`.

use alloc::collections::BTreeMap;

use enphase_api::Envoy;
use enphase_api::auth::{Enlighten, FileTokenStore, Token};
use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use pyo3_async_runtimes::tokio::future_into_py;

use crate::controls::{Controls, DeviceInfo};
use crate::error::{ErrorKind, FieldError, classify};
use crate::snapshot::{Snapshot, SnapshotError};
use crate::token_file::TokenFile;

// MARK: Exceptions

create_exception!(
    enphase_control._native,
    EnphaseError,
    PyException,
    "Base class of every error raised by `enphase_control`."
);
create_exception!(
    enphase_control._native,
    AuthenticationError,
    EnphaseError,
    "The credentials were refused or have expired."
);
create_exception!(
    enphase_control._native,
    PermissionError,
    EnphaseError,
    "The credentials are valid but their role may not do this."
);
create_exception!(
    enphase_control._native,
    ConnectionError,
    EnphaseError,
    "The gateway could not be reached."
);
create_exception!(
    enphase_control._native,
    InvalidInputError,
    EnphaseError,
    "An argument was out of range or malformed."
);
create_exception!(
    enphase_control._native,
    DeviceRejectedError,
    EnphaseError,
    "The gateway answered but refused the request."
);

/// Build the exception for a classified failure.
///
/// # Arguments
///
/// * `kind` - How the failure is classified.
/// * `message` - The exception's message.
///
/// # Returns
///
/// The exception of the class matching `kind`.
fn exception(kind: ErrorKind, message: String) -> PyErr {
    match kind {
        ErrorKind::Authentication => AuthenticationError::new_err(message),
        ErrorKind::Permission => PermissionError::new_err(message),
        ErrorKind::Connection => ConnectionError::new_err(message),
        ErrorKind::InvalidInput => InvalidInputError::new_err(message),
        ErrorKind::Rejected => DeviceRejectedError::new_err(message),
        ErrorKind::Other => EnphaseError::new_err(message),
    }
}

/// Convert a core error into its Python exception.
///
/// # Arguments
///
/// * `error` - The error to convert.
///
/// # Returns
///
/// The exception chosen by [`classify`].
#[expect(
    clippy::needless_pass_by_value,
    reason = "taking the error by value lets it be passed to `map_err` directly"
)]
fn to_py_err(error: enphase_api::Error) -> PyErr {
    exception(classify(&error), error.to_string())
}

/// Build an [`InvalidInputError`].
///
/// # Arguments
///
/// * `message` - The exception's message.
///
/// # Returns
///
/// The exception.
fn invalid_input(message: impl Into<String>) -> PyErr {
    InvalidInputError::new_err(message.into())
}

// MARK: Auth

/// Where a [`PyAuth`] obtains tokens.
#[derive(Debug, Clone)]
enum Source {
    /// The Enphase cloud, with account credentials.
    Enlighten(Enlighten),
    /// One fixed token.
    Token(Token),
    /// A file read on every fetch.
    File(TokenFile),
}

/// How a [`PyController`] authenticates to the gateway.
#[pyclass(frozen, name = "Auth", module = "enphase_control._native")]
#[derive(Debug)]
pub struct PyAuth {
    /// The token source.
    source: Source,
}

#[pymethods]
impl PyAuth {
    /// Fetch tokens from the Enphase cloud.
    ///
    /// # Arguments
    ///
    /// * `username` - The Enlighten account's username.
    /// * `password` - The Enlighten account's password.
    /// * `serial` - The gateway's serial number.
    ///
    /// # Returns
    ///
    /// The authentication. Nothing is fetched until the gateway is used.
    #[staticmethod]
    fn enlighten(username: String, password: String, serial: String) -> Self {
        Self {
            source: Source::Enlighten(Enlighten::new(username, password, serial)),
        }
    }

    /// Use one fixed token.
    ///
    /// # Arguments
    ///
    /// * `jwt` - The token.
    ///
    /// # Returns
    ///
    /// The authentication.
    ///
    /// # Errors
    ///
    /// Raises `AuthenticationError` when `jwt` is not a token.
    #[staticmethod]
    fn token(jwt: &str) -> PyResult<Self> {
        Ok(Self {
            source: Source::Token(Token::parse(jwt).map_err(to_py_err)?),
        })
    }

    /// Read the token from a file each time one is needed.
    ///
    /// # Arguments
    ///
    /// * `path` - The file holding the token.
    ///
    /// # Returns
    ///
    /// The authentication. The file is not read until a token is needed.
    #[staticmethod]
    fn token_file(path: String) -> Self {
        Self {
            source: Source::File(TokenFile::new(path)),
        }
    }

    /// The role the token grants.
    ///
    /// A token file is read on a blocking-capable tokio thread, so the
    /// calling event loop never waits on the file system.
    ///
    /// # Returns
    ///
    /// An awaitable resolving to the `enphaseUser` claim, or to `None` for
    /// Enlighten, whose role is only known once a token is fetched.
    ///
    /// # Errors
    ///
    /// The awaitable raises the mapped exception when the token file cannot
    /// be read or holds no token.
    fn role<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let source = self.source.clone();
        future_into_py(py, async move {
            let token = match source {
                Source::Enlighten(_) => return Ok(None),
                Source::Token(token) => token,
                Source::File(file) => tokio::task::spawn_blocking(move || file.parse())
                    .await
                    .map_err(|error| EnphaseError::new_err(error.to_string()))?
                    .map_err(to_py_err)?,
            };
            Ok(Some(token.role().as_str().to_owned()))
        })
    }
}

// MARK: Models

/// Every control read from the gateway.
#[pyclass(frozen, get_all, name = "Snapshot", module = "enphase_control._native")]
#[derive(Debug)]
pub struct PySnapshot {
    /// Whether the whole panel array is on.
    panels_on: Option<bool>,
    /// The export limit in watts; `None` when disabled or unread.
    export_limit_w: Option<f64>,
    /// Whether an export limit is in force.
    export_limit_enabled: Option<bool>,
    /// The PV production limit as a percentage.
    pv_limit_percent: Option<u8>,
    /// The selected grid profile.
    grid_profile: Option<String>,
    /// The selectable grid profiles.
    grid_profiles: Option<Vec<String>>,
    /// The fields refused for this token's role.
    permission_denied: Vec<String>,
    /// The message of every failed field.
    errors: BTreeMap<String, String>,
}

impl PySnapshot {
    /// Record a field's failure.
    ///
    /// # Arguments
    ///
    /// * `name` - The field's name.
    /// * `outcome` - The field's outcome.
    ///
    /// # Returns
    ///
    /// The field's value, if it was read.
    fn record<T>(&mut self, name: &str, outcome: Result<T, FieldError>) -> Option<T> {
        match outcome {
            Ok(value) => Some(value),
            Err(error) => {
                if error.kind == ErrorKind::Permission {
                    self.permission_denied.push(name.to_owned());
                }
                self.errors.insert(name.to_owned(), error.message);
                None
            }
        }
    }
}

impl From<Snapshot> for PySnapshot {
    #[inline]
    fn from(snapshot: Snapshot) -> Self {
        let mut converted = Self {
            panels_on: None,
            export_limit_w: None,
            export_limit_enabled: None,
            pv_limit_percent: None,
            grid_profile: None,
            grid_profiles: None,
            permission_denied: Vec::new(),
            errors: BTreeMap::new(),
        };
        converted.panels_on = converted.record("panels", snapshot.panels_on);
        if let Some(limit) = converted.record("export_limit", snapshot.export_limit) {
            converted.export_limit_enabled = Some(limit.enabled);
            converted.export_limit_w = limit.limit_w.filter(|_| limit.enabled);
        }
        converted.pv_limit_percent = converted.record("pv_limit", snapshot.pv_limit_percent);
        if let Some(profiles) = converted.record("grid_profile", snapshot.grid_profiles) {
            converted.grid_profile = profiles.selected;
            converted.grid_profiles = Some(profiles.available);
        }
        converted
    }
}

/// The gateway's identity.
#[pyclass(
    frozen,
    get_all,
    name = "DeviceInfo",
    module = "enphase_control._native"
)]
#[derive(Debug)]
pub struct PyDeviceInfo {
    /// Gateway serial number.
    serial: String,
    /// Gateway firmware version.
    firmware: String,
    /// Gateway model.
    model: String,
}

impl From<DeviceInfo> for PyDeviceInfo {
    #[inline]
    fn from(info: DeviceInfo) -> Self {
        Self {
            serial: info.serial,
            firmware: info.firmware,
            model: info.model,
        }
    }
}

// MARK: Controller

/// The controls of one gateway.
#[pyclass(frozen, name = "Controller", module = "enphase_control._native")]
#[derive(Debug)]
pub struct PyController {
    /// The facade every call goes through.
    controls: Controls,
}

/// Build the [`Envoy`] for [`PyController::connect`].
///
/// # Arguments
///
/// * `host` - A host name, or a base URL when it contains `://`.
/// * `source` - Where tokens come from, if anywhere.
/// * `token_path` - A file to persist fetched tokens in.
///
/// # Returns
///
/// The Envoy client.
///
/// # Errors
///
/// Raises `InvalidInputError` when `host` is not a valid URL, or when
/// `token_path` is given without `source`.
fn build_envoy(host: &str, source: Option<Source>, token_path: Option<String>) -> PyResult<Envoy> {
    let mut builder = Envoy::builder();
    builder = if host.contains("://") {
        builder.base_url(
            host.parse()
                .map_err(|error| invalid_input(format!("invalid gateway URL: {error}")))?,
        )
    } else {
        builder.host(host)
    };
    builder = match source {
        None => builder,
        Some(Source::Enlighten(provider)) => builder.token_provider(provider),
        Some(Source::Token(provider)) => builder.token_provider(provider),
        Some(Source::File(provider)) => builder.token_provider(provider),
    };
    if let Some(path) = token_path {
        builder = builder.token_store(FileTokenStore::new(path));
    }
    builder.build().map_err(to_py_err)
}

#[pymethods]
impl PyController {
    /// Prepare a controller for the gateway at `host`.
    ///
    /// No request is sent until a method is called.
    ///
    /// # Arguments
    ///
    /// * `host` - A host name reached over HTTPS, or a base URL when it
    ///   contains `://`.
    /// * `auth` - How to authenticate; without it, only `device_info` works.
    /// * `token_path` - A file to persist fetched tokens in.
    ///
    /// # Returns
    ///
    /// An awaitable resolving to the controller.
    ///
    /// # Errors
    ///
    /// The awaitable raises `InvalidInputError` when `host` is malformed or
    /// `token_path` is given without `auth`.
    #[staticmethod]
    #[pyo3(signature = (host, auth = None, token_path = None))]
    fn connect<'py>(
        py: Python<'py>,
        host: String,
        auth: Option<&Bound<'py, PyAuth>>,
        token_path: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let source = auth.map(|bound| bound.get().source.clone());
        future_into_py(py, async move {
            let envoy = build_envoy(&host, source, token_path)?;
            Ok(Self {
                controls: Controls::new(envoy),
            })
        })
    }

    /// Read the gateway's identity.
    ///
    /// # Returns
    ///
    /// An awaitable resolving to a `DeviceInfo`.
    fn device_info<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let controls = self.controls.clone();
        future_into_py(py, async move {
            controls
                .device_info()
                .await
                .map(PyDeviceInfo::from)
                .map_err(to_py_err)
        })
    }

    /// Read every control.
    ///
    /// # Returns
    ///
    /// An awaitable resolving to a `Snapshot`. It raises
    /// `AuthenticationError` when every read was refused for credentials, and
    /// `ConnectionError` when every read failed to reach the gateway.
    fn snapshot<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let controls = self.controls.clone();
        future_into_py(py, async move {
            match controls.snapshot().await {
                Ok(snapshot) => Ok(PySnapshot::from(snapshot)),
                Err(SnapshotError::Authentication(message)) => {
                    Err(AuthenticationError::new_err(message))
                }
                Err(SnapshotError::Unreachable(message)) => Err(ConnectionError::new_err(message)),
            }
        })
    }

    /// Turn the whole panel array on or off.
    ///
    /// # Arguments
    ///
    /// * `on` - `True` to turn the panels on.
    ///
    /// # Returns
    ///
    /// An awaitable resolving to `None`.
    fn set_panels<'py>(&self, py: Python<'py>, on: bool) -> PyResult<Bound<'py, PyAny>> {
        let controls = self.controls.clone();
        future_into_py(py, async move {
            controls.set_panels(on).await.map_err(to_py_err)
        })
    }

    /// Enable an export limit.
    ///
    /// # Arguments
    ///
    /// * `watts` - The limit in watts; finite and non-negative.
    ///
    /// # Returns
    ///
    /// An awaitable resolving to `None`.
    fn set_export_limit<'py>(&self, py: Python<'py>, watts: f64) -> PyResult<Bound<'py, PyAny>> {
        let controls = self.controls.clone();
        future_into_py(py, async move {
            controls.set_export_limit(watts).await.map_err(to_py_err)
        })
    }

    /// Enable a PV production limit.
    ///
    /// # Arguments
    ///
    /// * `percent` - The limit as a percentage of rated output, 0 to 100.
    ///
    /// # Returns
    ///
    /// An awaitable resolving to `None`.
    ///
    /// # Errors
    ///
    /// Raises `InvalidInputError` when `percent` is outside 0 to 100.
    fn set_pv_limit<'py>(&self, py: Python<'py>, percent: i64) -> PyResult<Bound<'py, PyAny>> {
        let pct = u8::try_from(percent)
            .map_err(|_error| invalid_input(format!("percent must be 0 to 100, got {percent}")))?;
        let controls = self.controls.clone();
        future_into_py(py, async move {
            controls.set_pv_limit(pct).await.map_err(to_py_err)
        })
    }

    /// Select a grid profile.
    ///
    /// # Arguments
    ///
    /// * `profile` - The `profile_id` to select.
    ///
    /// # Returns
    ///
    /// An awaitable resolving to `None`.
    fn select_grid_profile<'py>(
        &self,
        py: Python<'py>,
        profile: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let controls = self.controls.clone();
        future_into_py(py, async move {
            controls
                .select_grid_profile(&profile)
                .await
                .map_err(to_py_err)
        })
    }
}

// MARK: Registration

/// Add the classes and exceptions to the native module.
///
/// # Arguments
///
/// * `module` - The `_native` module.
///
/// # Errors
///
/// Returns the error from adding any item.
#[inline]
pub fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.add_class::<PyAuth>()?;
    module.add_class::<PyController>()?;
    module.add_class::<PySnapshot>()?;
    module.add_class::<PyDeviceInfo>()?;
    module.add("EnphaseError", py.get_type::<EnphaseError>())?;
    module.add("AuthenticationError", py.get_type::<AuthenticationError>())?;
    module.add("PermissionError", py.get_type::<PermissionError>())?;
    module.add("ConnectionError", py.get_type::<ConnectionError>())?;
    module.add("InvalidInputError", py.get_type::<InvalidInputError>())?;
    module.add("DeviceRejectedError", py.get_type::<DeviceRejectedError>())?;
    Ok(())
}
