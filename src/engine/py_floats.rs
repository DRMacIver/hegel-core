//! PyO3 bindings for float lex encoding functions.
//!
//! Exposes float_to_lex and lex_to_float with the same interface as
//! hegel_hypothesis.internal.conjecture.floats.

use pyo3::prelude::*;
use pyo3::types::PyModule;

use crate::engine::floats;

/// Convert a non-negative float to its lex encoding.
#[pyfunction]
fn float_to_lex(f: f64) -> u64 {
    floats::float_to_lex(f)
}

/// Convert a lex-encoded u64 to a float.
#[pyfunction]
fn lex_to_float(i: u64) -> f64 {
    floats::lex_to_float(i)
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(float_to_lex, m)?)?;
    m.add_function(wrap_pyfunction!(lex_to_float, m)?)?;
    Ok(())
}
