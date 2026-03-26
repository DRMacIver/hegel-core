//! PyO3 module registration for exposing Rust types to the embedded Python interpreter.
//!
//! This module creates a `hegel_core_rs` Python module that contains
//! Rust implementations of Hypothesis internals. During the transition,
//! Python code can import from this module instead of the vendored Python versions.

use pyo3::prelude::*;

use crate::engine::{py_choice, py_database, py_floats, py_intervalsets, py_junkdrawer, py_utils};

/// Create and register the hegel_core_rs module in the Python interpreter.
///
/// This must be called before any Python code that imports from hegel_core_rs.
pub fn register_module(py: Python<'_>) -> PyResult<()> {
    let module = PyModule::new(py, "hegel_core_rs")?;

    py_choice::register(&module)?;
    py_database::register(&module)?;
    py_intervalsets::register(&module)?;
    py_floats::register(&module)?;
    py_junkdrawer::register(&module)?;
    py_utils::register(&module)?;

    // Add the module to sys.modules so Python can import it
    let sys = py.import("sys")?;
    let modules = sys.getattr("modules")?;
    modules.set_item("hegel_core_rs", &module)?;

    Ok(())
}
