//! PyO3 bindings for junkdrawer utility functions.

use pyo3::prelude::*;
use pyo3::types::PyModule;

use crate::engine::junkdrawer;

/// Number of bytes required to represent an n-bit number.
#[pyfunction]
fn bits_to_bytes(n: usize) -> usize {
    junkdrawer::bits_to_bytes(n)
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(bits_to_bytes, m)?)?;
    Ok(())
}
