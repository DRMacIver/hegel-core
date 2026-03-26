//! PyO3 module registration for exposing Rust types to the embedded Python interpreter.
//!
//! This module creates a `hegel_core_rs` Python module that contains
//! Rust implementations of Hypothesis internals. During the transition,
//! Python code can import from this module instead of the vendored Python versions.

use pyo3::prelude::*;

use crate::engine::{py_database, py_floats, py_intervalsets, py_utils};
use crate::protocol::py_protocol;

/// Create and register the hegel_core_rs module in the Python interpreter.
///
/// This must be called before any Python code that imports from hegel_core_rs.
pub fn register_module(py: Python<'_>) -> PyResult<()> {
    let module = PyModule::new(py, "hegel_core_rs")?;

    // Register database classes
    py_database::register(&module)?;

    // Register IntervalSet
    py_intervalsets::register(&module)?;

    // Register float lex functions
    py_floats::register(&module)?;

    // Register utility functions
    py_utils::register(&module)?;

    // Protocol classes registered but not used in server path yet
    // due to GIL deadlock with reader thread.
    // py_protocol::register(&module)?;

    // Add the module to sys.modules so Python can import it
    let sys = py.import("sys")?;
    let modules = sys.getattr("modules")?;
    modules.set_item("hegel_core_rs", &module)?;

    Ok(())
}
