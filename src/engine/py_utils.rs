//! PyO3 bindings for engine utility functions.
//!
//! Exposes calc_label_from_name and combine_labels with the same interface as
//! hegel_hypothesis.internal.conjecture.utils.

use pyo3::prelude::*;
use pyo3::types::PyModule;

use crate::engine::utils;

/// Calculate a 64-bit label from a string name, using SHA-384.
#[pyfunction]
fn calc_label_from_name(name: &str) -> u64 {
    utils::calc_label_from_name(name)
}

/// Combine multiple labels into one by shifting and XORing.
#[pyfunction]
#[pyo3(signature = (*labels))]
fn combine_labels(labels: Vec<u64>) -> u64 {
    let mask: u64 = u64::MAX;
    let mut label: u64 = 0;
    for l in labels {
        label = (label << 1) & mask;
        label ^= l;
    }
    label
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(calc_label_from_name, m)?)?;
    m.add_function(wrap_pyfunction!(combine_labels, m)?)?;
    Ok(())
}
