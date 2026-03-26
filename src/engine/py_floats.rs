//! PyO3 bindings for float utility functions.
//!
//! Exposes float_to_lex, lex_to_float (from conjecture/floats),
//! and sign_aware_lte, clamp (from internal/floats).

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

/// Less-than-or-equals with sign-aware -0.0/0.0 handling.
#[pyfunction]
fn sign_aware_lte(x: f64, y: f64) -> bool {
    floats::sign_aware_lte(x, y)
}

/// Clamp a value to [lower, upper] with sign-aware -0.0/0.0 handling.
/// NaN is mapped to lower.
#[pyfunction]
fn clamp(lower: f64, value: f64, upper: f64) -> f64 {
    floats::clamp(lower, value, upper)
}

/// Returns true if the float is negative (including -0.0).
#[pyfunction]
fn is_negative(x: f64) -> bool {
    floats::is_negative(x)
}

/// IEEE 754 nextUp for f64.
#[pyfunction]
fn next_up(value: f64) -> f64 {
    floats::next_up(value)
}

/// IEEE 754 nextDown for f64.
#[pyfunction]
fn next_down(value: f64) -> f64 {
    floats::next_down(value)
}

/// Reinterpret the bits of a f64 as a u64.
#[pyfunction]
fn float_to_int(value: f64) -> u64 {
    floats::float_to_int(value)
}

/// Reinterpret the bits of a u64 as a f64.
#[pyfunction]
fn int_to_float(value: u64) -> f64 {
    floats::int_to_float(value)
}

/// Count the number of distinct IEEE 754 f64 values in [x, y].
#[pyfunction]
fn count_between_floats(x: f64, y: f64) -> u64 {
    floats::count_between_floats(x, y)
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(float_to_lex, m)?)?;
    m.add_function(wrap_pyfunction!(lex_to_float, m)?)?;
    m.add_function(wrap_pyfunction!(sign_aware_lte, m)?)?;
    m.add_function(wrap_pyfunction!(clamp, m)?)?;
    m.add_function(wrap_pyfunction!(is_negative, m)?)?;
    m.add_function(wrap_pyfunction!(next_up, m)?)?;
    m.add_function(wrap_pyfunction!(next_down, m)?)?;
    m.add_function(wrap_pyfunction!(float_to_int, m)?)?;
    m.add_function(wrap_pyfunction!(int_to_float, m)?)?;
    m.add_function(wrap_pyfunction!(count_between_floats, m)?)?;
    Ok(())
}
