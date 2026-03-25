//! Shrinker for non-negative floats.
//!
//! Tries to simplify floats by rounding, truncating precision bits,
//! and delegating to integer shrinking when possible.

use crate::engine::floats::{float_to_lex, MAX_PRECISE_INTEGER};
use crate::engine::shrinking::integer::shrink_integer;

/// Shrink a non-negative float (including NaN/Infinity).
///
/// Returns the simplest float satisfying `predicate`, where "simpler"
/// means smaller lex encoding value.
pub fn shrink_float<F: FnMut(f64) -> bool>(initial: f64, mut predicate: F) -> f64 {
    assert!(!(initial < 0.0), "Float shrinker only handles non-negative values");

    let mut current = initial;
    let mut seen = std::collections::HashSet::new();
    seen.insert(current.to_bits());

    let mut consider = |value: f64, current: &mut f64, seen: &mut std::collections::HashSet<u64>| -> bool {
        if value.to_bits() == current.to_bits() {
            return true;
        }
        if !seen.insert(value.to_bits()) {
            return false;
        }
        if float_to_lex(value) >= float_to_lex(*current) {
            return false;
        }
        if predicate(value) {
            *current = value;
            true
        } else {
            false
        }
    };

    // Short circuit: try standard large floats
    for g in [f64::MAX, f64::INFINITY, f64::NAN] {
        consider(g, &mut current, &mut seen);
    }

    if !current.is_finite() {
        return current;
    }

    // If above MAX_PRECISE_INTEGER, shrink as integer
    if current > MAX_PRECISE_INTEGER as f64 {
        let result = shrink_integer(current as u64, |v| {
            consider(v as f64, &mut current, &mut seen)
        });
        let _ = result;
        return current;
    }

    // Try rounding to reduce precision
    for p in 0..10u32 {
        let scale = (2.0f64).powi(p as i32);
        let scaled = current * scale;
        for truncate in [f64::floor, f64::ceil] {
            consider(truncate(scaled) / scale, &mut current, &mut seen);
        }
    }

    // Try converting to integer
    let int_val = current as u64;
    if int_val as f64 == current {
        // It's already an integer, shrink as one
        shrink_integer(int_val, |v| consider(v as f64, &mut current, &mut seen));
        return current;
    }

    // Try to minimize the integer part
    if consider(int_val as f64, &mut current, &mut seen) {
        shrink_integer(int_val, |v| consider(v as f64, &mut current, &mut seen));
    }

    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shrink_float_to_zero() {
        let result = shrink_float(3.14, |_| true);
        assert_eq!(result, 0.0);
    }

    #[test]
    fn test_shrink_float_to_integer() {
        let result = shrink_float(3.7, |x| x >= 2.0);
        assert!(result >= 2.0);
        assert!(result <= 3.7);
        // Should find an integer
        assert_eq!(result, result.floor());
    }

    #[test]
    fn test_shrink_infinity() {
        let result = shrink_float(f64::INFINITY, |x| x.is_infinite());
        assert!(result.is_infinite());
    }

    #[test]
    fn test_shrink_nan() {
        let result = shrink_float(f64::NAN, |x| x.is_nan());
        assert!(result.is_nan());
    }

    #[test]
    fn test_shrink_large_float() {
        let result = shrink_float(1e15, |x| x >= 1000.0);
        assert_eq!(result, 1000.0);
    }
}
