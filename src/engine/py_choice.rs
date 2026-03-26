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

/// Compute the index for a collection of the given size with the given alphabet.
#[pyfunction]
#[pyo3(signature = (size, *, alphabet_size))]
fn _size_to_index(size: u64, alphabet_size: u64) -> u128 {
    choice::size_to_index(size, alphabet_size)
}

/// Inverse of _size_to_index: find the collection size for a given index.
#[pyfunction]
fn _index_to_size(index: u128, alphabet_size: u64) -> u64 {
    choice::index_to_size(index, alphabet_size)
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(zigzag_index, m)?)?;
    m.add_function(wrap_pyfunction!(zigzag_value, m)?)?;
    m.add_function(wrap_pyfunction!(_size_to_index, m)?)?;
    m.add_function(wrap_pyfunction!(_index_to_size, m)?)?;
    Ok(())
}
