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

// ===== Size/index conversions for collection indexing =====

/// Compute the index corresponding to a collection of the given size.
/// This is the closed form of a geometric series: sum of alphabet_size^i for i in 0..size.
pub fn size_to_index(size: u64, alphabet_size: u64) -> u128 {
    if alphabet_size == 0 {
        assert!(size == 0, "size must be 0 when alphabet_size is 0");
        return 0;
    }
    if alphabet_size == 1 {
        return size as u128;
    }
    // (alphabet_size^size - 1) / (alphabet_size - 1)
    // Use u128 to avoid overflow for reasonable sizes
    let base = alphabet_size as u128;
    let power = base.pow(size as u32);
    (power - 1) / (base - 1)
}

/// Inverse of size_to_index: given an index, find the collection size.
pub fn index_to_size(index: u128, alphabet_size: u64) -> u64 {
    if alphabet_size == 0 {
        return 0;
    }
    if alphabet_size == 1 {
        return index as u64;
    }
    let base = alphabet_size as u128;
    let total = index * (base - 1) + 1;
    let size = (total as f64).log(alphabet_size as f64);
    // If close to a boundary, use integer-only logarithm for precision
    if 0.0 < size.ceil() - size && size.ceil() - size < 1e-7 {
        let mut t = total;
        let mut s: u64 = 0;
        while t >= base {
            t /= base;
            s += 1;
        }
        return s;
    }
    size.floor() as u64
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

/// Compute the complexity index of a choice given its constraints.
///
/// Index 0 is the simplest value. Higher indices are more complex.
/// This is the primary ordering used by the shrinker.
pub fn choice_to_index(value: &ChoiceValue, constraints: &ChoiceConstraints) -> u128 {
    match (value, constraints) {
        (ChoiceValue::Integer(choice), ChoiceConstraints::Integer(c)) => {
            let choice = *choice;
            let mut shrink_towards = c.shrink_towards;
            if let Some(min) = c.min_value {
                shrink_towards = shrink_towards.max(min);
            }
            if let Some(max) = c.max_value {
                shrink_towards = shrink_towards.min(max);
            }

            match (c.min_value, c.max_value) {
                (None, None) => {
                    // unbounded
                    zigzag_index(choice, shrink_towards)
                }
                (Some(min_value), None) => {
                    // semi-bounded below
                    if (choice - shrink_towards).unsigned_abs() <= (shrink_towards - min_value).unsigned_abs() {
                        zigzag_index(choice, shrink_towards)
                    } else {
                        (choice - min_value) as u128
                    }
                }
                (None, Some(max_value)) => {
                    // semi-bounded above
                    if (choice - shrink_towards).unsigned_abs() <= (max_value - shrink_towards).unsigned_abs() {
                        zigzag_index(choice, shrink_towards)
                    } else {
                        (max_value - choice) as u128
                    }
                }
                (Some(min_value), Some(max_value)) => {
                    // bounded
                    if (shrink_towards - min_value) < (max_value - shrink_towards) {
                        // below exhausted first
                        if (choice - shrink_towards).unsigned_abs() <= (shrink_towards - min_value).unsigned_abs() {
                            zigzag_index(choice, shrink_towards)
                        } else {
                            (choice - min_value) as u128
                        }
                    } else {
                        // above exhausted first
                        if (choice - shrink_towards).unsigned_abs() <= (max_value - shrink_towards).unsigned_abs() {
                            zigzag_index(choice, shrink_towards)
                        } else {
                            (max_value - choice) as u128
                        }
                    }
                }
            }
        }
        (ChoiceValue::Boolean(choice), ChoiceConstraints::Boolean(c)) => {
            let p = c.p;
            if !(p > f64::powi(2.0, -64) && p < (1.0 - f64::powi(2.0, -64))) {
                // only one option possible
                return 0;
            }
            if *choice { 1 } else { 0 }
        }
        (ChoiceValue::Float(choice), ChoiceConstraints::Float(_)) => {
            float_to_index(*choice)
        }
        (ChoiceValue::String(choice), ChoiceConstraints::String(_c)) => {
            // Simplified: use length as a proxy for complexity
            choice.len() as u128
        }
        (ChoiceValue::Bytes(choice), ChoiceConstraints::Bytes(_c)) => {
            // Simplified: use length as a proxy for complexity
            choice.len() as u128
        }
        _ => 0,
    }
}

/// Simple index for a choice value (without constraints).
/// Used by sort_key in pareto front for comparing choice sequences.
pub fn choice_to_index_simple(value: &ChoiceValue) -> u128 {
    match value {
        ChoiceValue::Integer(v) => zigzag_index(*v, 0),
        ChoiceValue::Boolean(v) => if *v { 1 } else { 0 },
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

    // Cross-validated against Python choice_to_index
    #[test]
    fn test_choice_to_index_integer_unbounded() {
        let c = ChoiceConstraints::Integer(IntegerConstraints {
            min_value: None, max_value: None, weights: None, shrink_towards: 0,
        });
        assert_eq!(choice_to_index(&ChoiceValue::Integer(0), &c), 0);
        assert_eq!(choice_to_index(&ChoiceValue::Integer(5), &c), 9);
        assert_eq!(choice_to_index(&ChoiceValue::Integer(-3), &c), 6);
    }

    #[test]
    fn test_choice_to_index_integer_bounded() {
        let c = ChoiceConstraints::Integer(IntegerConstraints {
            min_value: Some(0), max_value: Some(10), weights: None, shrink_towards: 0,
        });
        assert_eq!(choice_to_index(&ChoiceValue::Integer(0), &c), 0);
        assert_eq!(choice_to_index(&ChoiceValue::Integer(5), &c), 5);
        assert_eq!(choice_to_index(&ChoiceValue::Integer(10), &c), 10);
    }

    #[test]
    fn test_choice_to_index_boolean() {
        let c = ChoiceConstraints::Boolean(BooleanConstraints { p: 0.5 });
        assert_eq!(choice_to_index(&ChoiceValue::Boolean(false), &c), 0);
        assert_eq!(choice_to_index(&ChoiceValue::Boolean(true), &c), 1);

        // p=1.0: only one option, always index 0
        let c1 = ChoiceConstraints::Boolean(BooleanConstraints { p: 1.0 });
        assert_eq!(choice_to_index(&ChoiceValue::Boolean(true), &c1), 0);
    }

    #[test]
    fn test_choice_to_index_float() {
        let c = ChoiceConstraints::Float(FloatConstraints {
            min_value: f64::NEG_INFINITY, max_value: f64::INFINITY,
            allow_nan: true, smallest_nonzero_magnitude: 0.0,
        });
        assert_eq!(choice_to_index(&ChoiceValue::Float(0.0), &c), 0);
        assert_eq!(choice_to_index(&ChoiceValue::Float(1.0), &c), 1);
        // Python: -1.0 -> 18446744073709551617 = (1 << 64) | 1
        assert_eq!(choice_to_index(&ChoiceValue::Float(-1.0), &c), (1u128 << 64) | 1);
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

    // --- choice_permitted: uncovered branches ---

    #[test]
    fn test_choice_permitted_integer_no_bounds() {
        // No min or max: any value is permitted (exercises the None arms on lines 123/128)
        let c = ChoiceConstraints::Integer(IntegerConstraints {
            min_value: None,
            max_value: None,
            weights: None,
            shrink_towards: 0,
        });
        assert!(choice_permitted(&ChoiceValue::Integer(i128::MIN), &c));
        assert!(choice_permitted(&ChoiceValue::Integer(i128::MAX), &c));
    }

    #[test]
    fn test_choice_permitted_float_smallest_nonzero_magnitude() {
        // Value with 0 < abs < smallest_nonzero_magnitude should be rejected (line 136)
        let c = ChoiceConstraints::Float(FloatConstraints {
            min_value: f64::NEG_INFINITY,
            max_value: f64::INFINITY,
            allow_nan: false,
            smallest_nonzero_magnitude: 1.0,
        });
        assert!(!choice_permitted(&ChoiceValue::Float(0.5), &c));
        // Exactly the magnitude boundary is permitted
        assert!(choice_permitted(&ChoiceValue::Float(1.0), &c));
        // Zero is always permitted (abs == 0.0, condition is 0.0 < 0.0 which is false)
        assert!(choice_permitted(&ChoiceValue::Float(0.0), &c));
    }

    #[test]
    fn test_choice_permitted_string_constraints() {
        let c = ChoiceConstraints::String(StringConstraints {
            intervals: vec![(b'a' as u32, b'z' as u32)],
            min_size: 2,
            max_size: 4,
        });
        // Valid string
        assert!(choice_permitted(&ChoiceValue::String("abc".to_string()), &c));
        // Too short (line 141-142)
        assert!(!choice_permitted(&ChoiceValue::String("a".to_string()), &c));
        // Too long (line 144-145)
        assert!(!choice_permitted(&ChoiceValue::String("abcde".to_string()), &c));
        // Character not in interval (line 147-150)
        assert!(!choice_permitted(&ChoiceValue::String("ab1".to_string()), &c));
    }

    #[test]
    fn test_choice_permitted_bytes_constraints() {
        let c = ChoiceConstraints::Bytes(BytesConstraints {
            min_size: 2,
            max_size: 4,
        });
        // Valid bytes
        assert!(choice_permitted(&ChoiceValue::Bytes(vec![1, 2, 3]), &c));
        // Too short (line 153-154)
        assert!(!choice_permitted(&ChoiceValue::Bytes(vec![1]), &c));
        // Too long (line 156)
        assert!(!choice_permitted(&ChoiceValue::Bytes(vec![1, 2, 3, 4, 5]), &c));
    }

    #[test]
    fn test_choice_permitted_boolean_never() {
        // p <= 0.0: only false is permitted (line 160)
        let c = ChoiceConstraints::Boolean(BooleanConstraints { p: 0.0 });
        assert!(choice_permitted(&ChoiceValue::Boolean(false), &c));
        assert!(!choice_permitted(&ChoiceValue::Boolean(true), &c));
    }

    #[test]
    fn test_choice_permitted_mismatched_types() {
        // Mismatched value/constraint types hit the _ => false arm (line 167)
        let int_c = ChoiceConstraints::Integer(IntegerConstraints {
            min_value: None, max_value: None, weights: None, shrink_towards: 0,
        });
        assert!(!choice_permitted(&ChoiceValue::Boolean(true), &int_c));
        assert!(!choice_permitted(&ChoiceValue::Float(1.0), &int_c));
    }

    // --- choice_to_index: semi-bounded and bounded branches ---

    #[test]
    fn test_choice_to_index_integer_semi_bounded_below() {
        // min_value only (lines 192, 194-195, 197)
        let c = ChoiceConstraints::Integer(IntegerConstraints {
            min_value: Some(0),
            max_value: None,
            weights: None,
            shrink_towards: 0,
        });
        // Near shrink_towards: uses zigzag (line 195)
        assert_eq!(choice_to_index(&ChoiceValue::Integer(0), &c), 0);
        assert_eq!(choice_to_index(&ChoiceValue::Integer(1), &c), 1);
        // Far above: uses choice - min_value (line 197)
        // shrink_towards clamped to 0 (min), distance from 0 > distance from 0 to 0 = 0
        // For value=100, distance=100, (shrink_towards - min_value)=0, 100 > 0 => line 197
        assert_eq!(choice_to_index(&ChoiceValue::Integer(100), &c), 100);
    }

    #[test]
    fn test_choice_to_index_integer_semi_bounded_above() {
        // max_value only (lines 200, 202-203, 205)
        // shrink_towards=5, max_value=10: shrink_towards clamped to min(5, 10) = 5
        // (max_value - shrink_towards).unsigned_abs() = 5
        let c = ChoiceConstraints::Integer(IntegerConstraints {
            min_value: None,
            max_value: Some(10),
            weights: None,
            shrink_towards: 5,
        });
        // choice=5: distance=0 <= 5, zigzag_index(5,5)=0 (line 203)
        assert_eq!(choice_to_index(&ChoiceValue::Integer(5), &c), 0);
        // choice=7: distance=2 <= 5, zigzag(7,5)=3 (line 203)
        assert_eq!(choice_to_index(&ChoiceValue::Integer(7), &c), 3);
        // choice=-1: distance=6 > 5, max_value - choice = 10 - (-1) = 11 (line 205)
        assert_eq!(choice_to_index(&ChoiceValue::Integer(-1), &c), 11);
    }

    #[test]
    fn test_choice_to_index_integer_bounded_above_exhausted_first() {
        // Bounded, above side exhausted first (lines 219-220, 222)
        // shrink_towards - min_value >= max_value - shrink_towards
        // e.g. min=0, max=4, shrink_towards=2 => below_dist=2, above_dist=2 (equal => above branch)
        let c = ChoiceConstraints::Integer(IntegerConstraints {
            min_value: Some(0),
            max_value: Some(4),
            weights: None,
            shrink_towards: 2,
        });
        // Near shrink_towards: zigzag (line 220)
        assert_eq!(choice_to_index(&ChoiceValue::Integer(2), &c), 0);
        assert_eq!(choice_to_index(&ChoiceValue::Integer(3), &c), 1);
        // Far from shrink_towards on the below side: max_value - choice (line 222)
        assert_eq!(choice_to_index(&ChoiceValue::Integer(0), &c), 4);

        // Trigger line 222 with shrink_towards closer to max_value:
        // min=0, max=10, shrink_towards=8: below_dist=8, above_dist=2, 8 >= 2 => above exhausted first
        // choice=0: distance=8, max-shrink=2, 8 > 2 => line 222: max_value - choice = 10 - 0 = 10
        let c2 = ChoiceConstraints::Integer(IntegerConstraints {
            min_value: Some(0),
            max_value: Some(10),
            weights: None,
            shrink_towards: 8,
        });
        assert_eq!(choice_to_index(&ChoiceValue::Integer(0), &c2), 10);
    }

    // --- choice_to_index: String and Bytes arms ---

    #[test]
    fn test_choice_to_index_string() {
        // Lines 239, 241
        let c = ChoiceConstraints::String(StringConstraints {
            intervals: vec![(0, 0x10FFFF)],
            min_size: 0,
            max_size: 100,
        });
        assert_eq!(choice_to_index(&ChoiceValue::String("".to_string()), &c), 0);
        assert_eq!(choice_to_index(&ChoiceValue::String("hello".to_string()), &c), 5);
    }

    #[test]
    fn test_choice_to_index_bytes() {
        // Lines 243, 245
        let c = ChoiceConstraints::Bytes(BytesConstraints { min_size: 0, max_size: 100 });
        assert_eq!(choice_to_index(&ChoiceValue::Bytes(vec![]), &c), 0);
        assert_eq!(choice_to_index(&ChoiceValue::Bytes(vec![1, 2, 3]), &c), 3);
    }

    #[test]
    fn test_choice_to_index_mismatched() {
        // Line 247: mismatched types return 0
        let bool_c = ChoiceConstraints::Boolean(BooleanConstraints { p: 0.5 });
        assert_eq!(choice_to_index(&ChoiceValue::Integer(42), &bool_c), 0);
    }

    // --- choice_to_index_simple: all arms ---

    #[test]
    fn test_choice_to_index_simple_all_variants() {
        // Lines 255-259
        assert_eq!(choice_to_index_simple(&ChoiceValue::Integer(0)), 0);
        assert_eq!(choice_to_index_simple(&ChoiceValue::Integer(1)), 1);
        assert_eq!(choice_to_index_simple(&ChoiceValue::Boolean(false)), 0);
        assert_eq!(choice_to_index_simple(&ChoiceValue::Boolean(true)), 1);
        assert_eq!(choice_to_index_simple(&ChoiceValue::Float(0.0)), 0);
        assert_eq!(choice_to_index_simple(&ChoiceValue::String("hi".to_string())), 2);
        assert_eq!(choice_to_index_simple(&ChoiceValue::Bytes(vec![1, 2])), 2);
    }

    // --- choice_key for String/Bytes and choice_equal ---

    #[test]
    fn test_choice_key_string_and_bytes() {
        // Lines 278-279
        let sk = choice_key(&ChoiceValue::String("foo".to_string()));
        assert_eq!(sk, ChoiceKey::String("foo".to_string()));

        let bk = choice_key(&ChoiceValue::Bytes(vec![1, 2, 3]));
        assert_eq!(bk, ChoiceKey::Bytes(vec![1, 2, 3]));
    }

    #[test]
    fn test_choice_equal() {
        // Lines 284-286
        assert!(choice_equal(&ChoiceValue::Integer(5), &ChoiceValue::Integer(5)));
        assert!(!choice_equal(&ChoiceValue::Integer(5), &ChoiceValue::Integer(6)));
        assert!(choice_equal(
            &ChoiceValue::String("abc".to_string()),
            &ChoiceValue::String("abc".to_string())
        ));
        assert!(!choice_equal(
            &ChoiceValue::Boolean(true),
            &ChoiceValue::Boolean(false)
        ));
        // Float: -0.0 != 0.0
        assert!(!choice_equal(&ChoiceValue::Float(0.0), &ChoiceValue::Float(-0.0)));
    }

    // --- size_to_index / index_to_size ---

    #[test]
    fn test_size_to_index_alphabet_zero() {
        assert_eq!(size_to_index(0, 0), 0);
    }

    #[test]
    #[should_panic(expected = "size must be 0 when alphabet_size is 0")]
    fn test_size_to_index_alphabet_zero_nonzero_size_panics() {
        size_to_index(3, 0);
    }

    #[test]
    fn test_size_to_index_alphabet_one() {
        assert_eq!(size_to_index(0, 1), 0);
        assert_eq!(size_to_index(5, 1), 5);
        assert_eq!(size_to_index(100, 1), 100);
    }

    #[test]
    fn test_size_to_index_alphabet_two() {
        // alphabet=2: (2^size - 1) / 1 = 2^size - 1
        assert_eq!(size_to_index(0, 2), 0);
        assert_eq!(size_to_index(1, 2), 1);
        assert_eq!(size_to_index(2, 2), 3);  // 1 + 2
        assert_eq!(size_to_index(3, 2), 7);  // 1 + 2 + 4
        assert_eq!(size_to_index(8, 2), 255); // 2^8 - 1
    }

    #[test]
    fn test_size_to_index_alphabet_256() {
        // alphabet=256 (bytes): (256^size - 1) / 255
        assert_eq!(size_to_index(0, 256), 0);
        assert_eq!(size_to_index(1, 256), 1);
        assert_eq!(size_to_index(2, 256), 257); // 1 + 256
    }

    #[test]
    fn test_size_to_index_alphabet_ten() {
        // alphabet=10: (10^size - 1) / 9
        assert_eq!(size_to_index(0, 10), 0);
        assert_eq!(size_to_index(1, 10), 1);   // (10 - 1) / 9 = 1
        assert_eq!(size_to_index(2, 10), 11);  // (100 - 1) / 9 = 11
        assert_eq!(size_to_index(3, 10), 111); // (1000 - 1) / 9 = 111
    }

    #[test]
    fn test_index_to_size_roundtrip() {
        for alphabet_size in [1, 2, 3, 10, 26, 256] {
            for size in 0..10 {
                let index = size_to_index(size, alphabet_size);
                let recovered = index_to_size(index, alphabet_size);
                assert_eq!(recovered, size, "roundtrip failed for size={size}, alphabet={alphabet_size}, index={index}");
            }
        }
    }

    #[test]
    fn test_index_to_size_alphabet_zero() {
        assert_eq!(index_to_size(0, 0), 0);
        assert_eq!(index_to_size(5, 0), 0);
    }

    #[test]
    fn test_index_to_size_alphabet_one() {
        assert_eq!(index_to_size(0, 1), 0);
        assert_eq!(index_to_size(5, 1), 5);
        assert_eq!(index_to_size(100, 1), 100);
    }

    #[test]
    fn test_index_to_size_mid_range_indices() {
        // Test with indices that fall between size boundaries
        // For alphabet=2: size_to_index gives 0, 1, 3, 7, 15, ...
        // Index 2 should map to size 1 (since 1 <= 2 < 3)
        assert_eq!(index_to_size(2, 2), 1);
        // Index 5 should map to size 2 (since 3 <= 5 < 7)
        assert_eq!(index_to_size(5, 2), 2);
        // Index 10 should map to size 3 (since 7 <= 10 < 15)
        assert_eq!(index_to_size(10, 2), 3);
    }
}
