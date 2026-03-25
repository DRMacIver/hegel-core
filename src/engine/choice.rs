//! Choice types and constraint definitions for the Hypothesis engine.
//!
//! The engine represents test cases as sequences of "choices" — primitive
//! values (integers, floats, strings, bytes, booleans) drawn with constraints.
//! Each choice type has an associated constraint type and an ordering scheme
//! used for shrinking (simplification).

use std::collections::BTreeMap;

use crate::engine::floats::{float_to_int, float_to_lex, lex_to_float, sign_aware_lte};

/// The type of a choice in the choice sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChoiceType {
    Integer,
    Float,
    String,
    Bytes,
    Boolean,
}

/// A value in the choice sequence.
#[derive(Debug, Clone)]
pub enum ChoiceValue {
    Integer(i128),
    Float(f64),
    String(String),
    Bytes(Vec<u8>),
    Boolean(bool),
}

/// Constraints on integer choices.
#[derive(Debug, Clone)]
pub struct IntegerConstraints {
    pub min_value: Option<i128>,
    pub max_value: Option<i128>,
    pub weights: Option<BTreeMap<i128, f64>>,
    pub shrink_towards: i128,
}

/// Constraints on float choices.
#[derive(Debug, Clone)]
pub struct FloatConstraints {
    pub min_value: f64,
    pub max_value: f64,
    pub allow_nan: bool,
    pub smallest_nonzero_magnitude: f64,
}

/// Constraints on string choices.
#[derive(Debug, Clone)]
pub struct StringConstraints {
    pub intervals: Vec<(u32, u32)>, // ranges of valid codepoints
    pub min_size: usize,
    pub max_size: usize,
}

/// Constraints on bytes choices.
#[derive(Debug, Clone)]
pub struct BytesConstraints {
    pub min_size: usize,
    pub max_size: usize,
}

/// Constraints on boolean choices.
#[derive(Debug, Clone)]
pub struct BooleanConstraints {
    pub p: f64,
}

/// All possible constraint types.
#[derive(Debug, Clone)]
pub enum ChoiceConstraints {
    Integer(IntegerConstraints),
    Float(FloatConstraints),
    String(StringConstraints),
    Bytes(BytesConstraints),
    Boolean(BooleanConstraints),
}

/// A single node in the choice sequence — a value with its constraints.
#[derive(Debug, Clone)]
pub struct ChoiceNode {
    pub choice_type: ChoiceType,
    pub value: ChoiceValue,
    pub constraints: ChoiceConstraints,
    pub was_forced: bool,
    pub index: Option<usize>,
}

// ===== Zigzag encoding for integers =====
// Maps integers to non-negative indices centered around shrink_towards:
// value: [a, a+1, a-1, a+2, a-2, ...]
// index: [0, 1,   2,   3,   4,   ...]

pub fn zigzag_index(value: i128, shrink_towards: i128) -> u128 {
    let distance = (shrink_towards - value).unsigned_abs();
    let idx = 2 * distance;
    if value > shrink_towards {
        idx - 1
    } else {
        idx
    }
}

pub fn zigzag_value(index: u128, shrink_towards: i128) -> i128 {
    let n = ((index + 1) / 2) as i128;
    if index % 2 == 0 {
        shrink_towards - n
    } else {
        shrink_towards + n
    }
}

/// Check if a choice value is permitted by its constraints.
pub fn choice_permitted(value: &ChoiceValue, constraints: &ChoiceConstraints) -> bool {
    match (value, constraints) {
        (ChoiceValue::Integer(v), ChoiceConstraints::Integer(c)) => {
            if let Some(min) = c.min_value {
                if *v < min {
                    return false;
                }
            }
            if let Some(max) = c.max_value {
                if *v > max {
                    return false;
                }
            }
            true
        }
        (ChoiceValue::Float(v), ChoiceConstraints::Float(c)) => {
            if v.is_nan() {
                return c.allow_nan;
            }
            if 0.0 < v.abs() && v.abs() < c.smallest_nonzero_magnitude {
                return false;
            }
            sign_aware_lte(c.min_value, *v) && sign_aware_lte(*v, c.max_value)
        }
        (ChoiceValue::String(v), ChoiceConstraints::String(c)) => {
            if v.len() < c.min_size {
                return false;
            }
            if v.len() > c.max_size {
                return false;
            }
            v.chars().all(|ch| {
                let cp = ch as u32;
                c.intervals.iter().any(|&(lo, hi)| cp >= lo && cp <= hi)
            })
        }
        (ChoiceValue::Bytes(v), ChoiceConstraints::Bytes(c)) => {
            if v.len() < c.min_size {
                return false;
            }
            v.len() <= c.max_size
        }
        (ChoiceValue::Boolean(v), ChoiceConstraints::Boolean(c)) => {
            if c.p <= 0.0 {
                return !v;
            }
            if c.p >= 1.0 {
                return *v;
            }
            true
        }
        _ => false,
    }
}

/// Simple index for a choice value (without constraints).
/// Used by sort_key for comparing choice sequences.
pub fn choice_to_index_simple(value: &ChoiceValue) -> u128 {
    match value {
        ChoiceValue::Integer(v) => {
            // zigzag encoding centered at 0
            zigzag_index(*v, 0)
        }
        ChoiceValue::Boolean(v) => {
            if *v { 1 } else { 0 }
        }
        ChoiceValue::Float(v) => float_to_index(*v),
        ChoiceValue::String(v) => v.len() as u128,
        ChoiceValue::Bytes(v) => v.len() as u128,
    }
}

/// A hashable key for a choice value, used for deduplication.
/// Distinguishes -0.0/0.0 and bool/int.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChoiceKey {
    Integer(i128),
    Float(u64), // bits representation
    String(String),
    Bytes(Vec<u8>),
    Boolean(bool),
}

pub fn choice_key(value: &ChoiceValue) -> ChoiceKey {
    match value {
        ChoiceValue::Integer(v) => ChoiceKey::Integer(*v),
        ChoiceValue::Float(v) => ChoiceKey::Float(float_to_int(*v)),
        ChoiceValue::String(v) => ChoiceKey::String(v.clone()),
        ChoiceValue::Bytes(v) => ChoiceKey::Bytes(v.clone()),
        ChoiceValue::Boolean(v) => ChoiceKey::Boolean(*v),
    }
}

pub fn choice_equal(a: &ChoiceValue, b: &ChoiceValue) -> bool {
    choice_key(a) == choice_key(b)
}

/// Convert a float choice to its complexity index.
pub fn float_to_index(f: f64) -> u128 {
    let sign = if f.signum() < 0.0 { 1u128 } else { 0u128 };
    (sign << 64) | float_to_lex(f.abs()) as u128
}

/// Convert a complexity index back to a float.
pub fn float_from_index(index: u128) -> f64 {
    let sign: f64 = if index >> 64 != 0 { -1.0 } else { 1.0 };
    sign * lex_to_float((index & ((1u128 << 64) - 1)) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_zigzag_roundtrip() {
        for value in -10..=10 {
            let idx = zigzag_index(value, 0);
            let back = zigzag_value(idx, 0);
            assert_eq!(back, value, "Roundtrip failed for {value}");
        }
    }

    #[test]
    fn test_zigzag_ordering() {
        // 0 should be simplest (index 0)
        assert_eq!(zigzag_index(0, 0), 0);
        assert_eq!(zigzag_index(1, 0), 1);
        assert_eq!(zigzag_index(-1, 0), 2);
        assert_eq!(zigzag_index(2, 0), 3);
        assert_eq!(zigzag_index(-2, 0), 4);
    }

    #[test]
    fn test_zigzag_with_shrink_towards() {
        // shrink_towards=5: values near 5 should have lower indices
        assert_eq!(zigzag_index(5, 5), 0);
        assert_eq!(zigzag_index(6, 5), 1);
        assert_eq!(zigzag_index(4, 5), 2);
    }

    #[test]
    fn test_choice_permitted_integer() {
        let c = ChoiceConstraints::Integer(IntegerConstraints {
            min_value: Some(0),
            max_value: Some(10),
            weights: None,
            shrink_towards: 0,
        });
        assert!(choice_permitted(&ChoiceValue::Integer(5), &c));
        assert!(!choice_permitted(&ChoiceValue::Integer(-1), &c));
        assert!(!choice_permitted(&ChoiceValue::Integer(11), &c));
    }

    #[test]
    fn test_choice_permitted_boolean() {
        let c = ChoiceConstraints::Boolean(BooleanConstraints { p: 0.5 });
        assert!(choice_permitted(&ChoiceValue::Boolean(true), &c));
        assert!(choice_permitted(&ChoiceValue::Boolean(false), &c));

        let c_always = ChoiceConstraints::Boolean(BooleanConstraints { p: 1.0 });
        assert!(choice_permitted(&ChoiceValue::Boolean(true), &c_always));
        assert!(!choice_permitted(&ChoiceValue::Boolean(false), &c_always));
    }

    #[test]
    fn test_choice_permitted_float() {
        let c = ChoiceConstraints::Float(FloatConstraints {
            min_value: 0.0,
            max_value: 1.0,
            allow_nan: false,
            smallest_nonzero_magnitude: 0.0,
        });
        assert!(choice_permitted(&ChoiceValue::Float(0.5), &c));
        assert!(!choice_permitted(&ChoiceValue::Float(2.0), &c));
        assert!(!choice_permitted(&ChoiceValue::Float(f64::NAN), &c));
    }

    #[test]
    fn test_choice_key_float_distinguishes_zeros() {
        let pos_zero = choice_key(&ChoiceValue::Float(0.0));
        let neg_zero = choice_key(&ChoiceValue::Float(-0.0));
        assert_ne!(pos_zero, neg_zero);
    }

    #[test]
    fn test_choice_key_bool_vs_int() {
        let bool_key = choice_key(&ChoiceValue::Boolean(false));
        let int_key = choice_key(&ChoiceValue::Integer(0));
        assert_ne!(bool_key, int_key);
    }

    #[test]
    fn test_float_index_roundtrip() {
        for &f in &[0.0, 1.0, 0.5, 3.14, f64::INFINITY] {
            let idx = float_to_index(f);
            let back = float_from_index(idx);
            assert_eq!(back, f, "Roundtrip failed for {f}");
        }
        // Negative
        let idx = float_to_index(-1.0);
        let back = float_from_index(idx);
        assert_eq!(back, -1.0);
    }
}
