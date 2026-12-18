//! Python bindings for the Enphase Envoy API client.

pub mod controls;
pub mod error;
pub mod snapshot;
#[cfg(test)]
mod test_support;

use pyo3::prelude::*;

/// The native half of the `enphase_control` package.
#[pymodule(name = "_native")]
fn native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
