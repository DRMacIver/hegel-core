//! PyO3 bindings for junkdrawer utility functions.

use pyo3::prelude::*;
use pyo3::types::PyModule;

use crate::engine::junkdrawer;

/// Number of bytes required to represent an n-bit number.
#[pyfunction]
fn bits_to_bytes(n: usize) -> usize {
    junkdrawer::bits_to_bytes(n)
}

/// Finds a (hopefully large) integer n such that f(n) is True and f(n+1) is False.
/// f(0) is assumed to be True and will not be checked.
#[pyfunction]
fn find_integer(f: Bound<'_, PyAny>) -> PyResult<u64> {
    let result = junkdrawer::find_integer(|n: u64| -> bool {
        f.call1((n,))
            .and_then(|r| r.extract::<bool>())
            .unwrap_or(false)
    });
    Ok(result)
}

/// Binary search in [lo, hi) to find n such that f(n) == f(lo) but f(n+1) != f(lo).
#[pyfunction]
fn binary_search(lo: u64, hi: u64, f: Bound<'_, PyAny>) -> PyResult<u64> {
    let result = junkdrawer::binary_search(lo, hi, |n: u64| -> bool {
        f.call1((n,))
            .and_then(|r| r.extract::<bool>())
            .unwrap_or(false)
    });
    Ok(result)
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(bits_to_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(find_integer, m)?)?;
    m.add_function(wrap_pyfunction!(binary_search, m)?)?;
    Ok(())
}
