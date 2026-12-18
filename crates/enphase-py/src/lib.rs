//! Python bindings for the Enphase Envoy API client.

extern crate alloc;

pub mod binding;
pub mod controls;
pub mod error;
pub mod snapshot;
#[cfg(test)]
mod test_support;
pub mod token_file;

use pyo3::prelude::*;

/// The native half of the `enphase_control` package.
#[pymodule(name = "_native")]
fn native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("__version__", env!("CARGO_PKG_VERSION"))?;
    binding::register(module)
}
