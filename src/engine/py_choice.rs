//! PyO3 bindings for choice utility functions.

use pyo3::prelude::*;
use pyo3::types::PyModule;

use crate::engine::choice;

/// Map an integer value to its zigzag complexity index.
#[pyfunction]
#[pyo3(signature = (value, *, shrink_towards))]
fn zigzag_index(value: i128, shrink_towards: i128) -> u128 {
    choice::zigzag_index(value, shrink_towards)
}

/// Map a zigzag complexity index back to an integer value.
#[pyfunction]
#[pyo3(signature = (index, *, shrink_towards))]
fn zigzag_value(index: u128, shrink_towards: i128) -> i128 {
    choice::zigzag_value(index, shrink_towards)
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(zigzag_index, m)?)?;
    m.add_function(wrap_pyfunction!(zigzag_value, m)?)?;
    Ok(())
}
