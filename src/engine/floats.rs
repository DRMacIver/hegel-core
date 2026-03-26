//! IEEE 754 float utilities for the Hypothesis engine.
//!
//! Provides bit-level float/int reinterpretation, next_up/next_down,
//! sign-aware comparison, and the lex encoding used for shrinking.

/// Reinterpret the bits of a float as a u64.
pub fn float_to_int(value: f64) -> u64 {
    value.to_bits()
}

/// Reinterpret the bits of a u64 as a float.
pub fn int_to_float(value: u64) -> f64 {
    f64::from_bits(value)
}

/// Reinterpret the bits of a 32-bit float as a u32.
pub fn float32_to_int(value: f32) -> u32 {
    value.to_bits()
}

/// Reinterpret the bits of a u32 as a 32-bit float.
pub fn int_to_float32(value: u32) -> f32 {
    f32::from_bits(value)
}

/// Less-than-or-equals, but strictly orders -0.0 before 0.0.
pub fn sign_aware_lte(x: f64, y: f64) -> bool {
    if x == 0.0 && y == 0.0 {
        // copysign(1.0, -0.0) = -1.0, copysign(1.0, 0.0) = 1.0
        x.signum() <= y.signum()
    } else {
        x <= y
    }
}

/// Returns true if the float is negative (including -0.0).
pub fn is_negative(x: f64) -> bool {
    x.signum() < 0.0
}

/// Clamp a float to [lower, upper], with sign-aware -0.0/0.0 handling.
/// NaN is mapped to lower.
pub fn clamp(lower: f64, value: f64, upper: f64) -> f64 {
    if !sign_aware_lte(lower, value) {
        return lower;
    }
    if !sign_aware_lte(value, upper) {
        return upper;
    }
    value
}

/// Count the number of distinct IEEE 754 f64 values in [x, y].
/// Assumes x <= y (using normal float ordering).
pub fn count_between_floats(x: f64, y: f64) -> u64 {
    if is_negative(x) {
        if is_negative(y) {
            // Both negative: higher magnitude (x) has larger int repr
            float_to_int(x) - float_to_int(y) + 1
        } else {
            // Spans zero: count negatives + count non-negatives
            count_between_floats(x, -0.0_f64) + count_between_floats(0.0_f64, y)
        }
    } else {
        // Both non-negative
        float_to_int(y) - float_to_int(x) + 1
    }
}

/// IEEE 754 nextUp: the smallest float strictly greater than `value`.
pub fn next_up(value: f64) -> f64 {
    if value.is_nan() || (value.is_infinite() && value > 0.0) {
        return value;
    }
    if value == 0.0 && is_negative(value) {
        return 0.0;
    }
    let bits = value.to_bits() as i64;
    if bits >= 0 {
        f64::from_bits((bits + 1) as u64)
    } else {
        f64::from_bits((bits - 1) as u64)
    }
}

/// IEEE 754 nextDown: the largest float strictly less than `value`.
pub fn next_down(value: f64) -> f64 {
    -next_up(-value)
}

/// The smallest positive subnormal float.
pub const SMALLEST_SUBNORMAL: f64 = 5e-324; // f64::MIN_POSITIVE is the smallest *normal*

/// Maximum integer that can be represented exactly as f64.
pub const MAX_PRECISE_INTEGER: u64 = 1u64 << 53;

pub const MANTISSA_MASK: u64 = (1u64 << 52) - 1;

// ===== Lex encoding for float shrinking =====
//
// Maps non-negative floats to u64 values with good lexical shrinking:
// simpler lex values correspond to simpler floats.

const MAX_EXPONENT: u32 = 0x7FF;
const BIAS: i32 = 1023;

/// Build the exponent encoding/decoding tables.
/// Reorders exponents so positive exponents come first (ascending),
/// then negative exponents (descending). Max exponent (NaN/Inf) stays last.
fn build_exponent_tables() -> ([u16; 2048], [u16; 2048]) {
    let mut indices: Vec<u16> = (0..=MAX_EXPONENT as u16).collect();

    indices.sort_by(|&a, &b| {
        let key_a = exponent_sort_key(a as u32);
        let key_b = exponent_sort_key(b as u32);
        key_a.partial_cmp(&key_b).unwrap()
    });

    let mut encoding = [0u16; 2048];
    let mut decoding = [0u16; 2048];

    for (i, &original) in indices.iter().enumerate() {
        encoding[i] = original;
        decoding[original as usize] = i as u16;
    }

    (encoding, decoding)
}

fn exponent_sort_key(e: u32) -> f64 {
    if e == MAX_EXPONENT {
        return f64::INFINITY;
    }
    let unbiased = e as i32 - BIAS;
    if unbiased < 0 {
        10000.0 - unbiased as f64
    } else {
        unbiased as f64
    }
}

/// Decode a lex-encoded exponent back to an IEEE exponent.
fn decode_exponent(e: u32) -> u32 {
    let (encoding, _) = EXPONENT_TABLES.get_or_init(build_exponent_tables);
    encoding[e as usize] as u32
}

/// Encode an IEEE exponent to the lex encoding.
fn encode_exponent(e: u32) -> u32 {
    let (_, decoding) = EXPONENT_TABLES.get_or_init(build_exponent_tables);
    decoding[e as usize] as u32
}

use std::sync::OnceLock;
static EXPONENT_TABLES: OnceLock<([u16; 2048], [u16; 2048])> = OnceLock::new();

/// Reverse the bits of a u64.
fn reverse64(v: u64) -> u64 {
    v.reverse_bits()
}

/// Reverse the low `n` bits of `x`.
fn reverse_bits(x: u64, n: u32) -> u64 {
    assert!(n <= 64);
    let reversed = reverse64(x);
    reversed >> (64 - n)
}

/// Transform the mantissa for lex encoding.
fn update_mantissa(unbiased_exponent: i32, mantissa: u64) -> u64 {
    if unbiased_exponent <= 0 {
        reverse_bits(mantissa, 52)
    } else if unbiased_exponent <= 51 {
        let n_fractional_bits = (52 - unbiased_exponent) as u32;
        let fractional_mask = (1u64 << n_fractional_bits) - 1;
        let fractional_part = mantissa & fractional_mask;
        (mantissa ^ fractional_part) | reverse_bits(fractional_part, n_fractional_bits)
    } else {
        mantissa
    }
}

/// Convert a lex-encoded u64 to a float.
///
/// The lex encoding maps integers 0..2^63 to "simple" floats (exact integers),
/// and integers 2^63..2^64 to all other non-negative floats with an ordering
/// that makes lexicographic shrinking produce simpler floats.
pub fn lex_to_float(i: u64) -> f64 {
    let has_fractional_part = i >> 63;
    if has_fractional_part != 0 {
        let exponent = ((i >> 52) & ((1 << 11) - 1)) as u32;
        let exponent = decode_exponent(exponent);
        let mantissa = i & MANTISSA_MASK;
        let mantissa = update_mantissa(exponent as i32 - BIAS, mantissa);
        int_to_float(((exponent as u64) << 52) | mantissa)
    } else {
        let integral_part = i & ((1u64 << 56) - 1);
        integral_part as f64
    }
}

/// Returns true if a float is "simple" — a non-negative integer that fits in 56 bits.
fn is_simple(f: f64) -> bool {
    if f.is_nan() || f.is_infinite() || f < 0.0 {
        return false;
    }
    let i = f as u64;
    if i as f64 != f {
        return false;
    }
    i < (1u64 << 56)
}

/// Convert a non-negative float to its lex encoding.
pub fn float_to_lex(f: f64) -> u64 {
    if is_simple(f) {
        debug_assert!(f >= 0.0);
        f as u64
    } else {
        base_float_to_lex(f)
    }
}

fn base_float_to_lex(f: f64) -> u64 {
    let i = float_to_int(f);
    let i = i & ((1u64 << 63) - 1); // clear sign bit
    let exponent = (i >> 52) as u32;
    let mantissa = i & MANTISSA_MASK;
    let mantissa = update_mantissa(exponent as i32 - BIAS, mantissa);
    let exponent = encode_exponent(exponent);

    (1u64 << 63) | ((exponent as u64) << 52) | mantissa
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_float_int_roundtrip() {
        for &f in &[0.0, 1.0, -1.0, f64::INFINITY, f64::NEG_INFINITY, 3.14, -0.0] {
            assert_eq!(int_to_float(float_to_int(f)), f);
        }
        // NaN: bits roundtrip but NaN != NaN
        let nan_bits = float_to_int(f64::NAN);
        assert!(int_to_float(nan_bits).is_nan());
    }

    #[test]
    fn test_sign_aware_lte() {
        assert!(sign_aware_lte(-0.0, 0.0));
        assert!(!sign_aware_lte(0.0, -0.0));
        assert!(sign_aware_lte(0.0, 0.0));
        assert!(sign_aware_lte(-0.0, -0.0));
        assert!(sign_aware_lte(1.0, 2.0));
        assert!(!sign_aware_lte(2.0, 1.0));
    }

    #[test]
    fn test_is_negative() {
        assert!(is_negative(-1.0));
        assert!(is_negative(-0.0));
        assert!(!is_negative(0.0));
        assert!(!is_negative(1.0));
    }

    #[test]
    fn test_next_up() {
        assert_eq!(next_up(0.0), SMALLEST_SUBNORMAL);
        assert_eq!(next_up(-0.0), 0.0);
        assert!(next_up(1.0) > 1.0);
        assert!(next_up(f64::NAN).is_nan());
        assert_eq!(next_up(f64::INFINITY), f64::INFINITY);
    }

    #[test]
    fn test_next_down() {
        // next_down(0.0) = -next_up(-0.0) = -0.0
        assert_eq!(next_down(0.0).to_bits(), (-0.0f64).to_bits());
        assert!(next_down(1.0) < 1.0);
        assert!(next_down(1.0) > 0.0);
        // next_down(-0.0) is -SMALLEST_SUBNORMAL
        assert_eq!(next_down(-0.0), -SMALLEST_SUBNORMAL);
    }

    #[test]
    fn test_clamp() {
        assert_eq!(clamp(0.0, 5.0, 10.0), 5.0);
        assert_eq!(clamp(0.0, -1.0, 10.0), 0.0);
        assert_eq!(clamp(0.0, 15.0, 10.0), 10.0);
        // NaN is mapped to lower
        assert_eq!(clamp(0.0, f64::NAN, 10.0), 0.0);
    }

    #[test]
    fn test_lex_to_float_integers() {
        // Small integers map to themselves
        assert_eq!(lex_to_float(0), 0.0);
        assert_eq!(lex_to_float(1), 1.0);
        assert_eq!(lex_to_float(42), 42.0);
        assert_eq!(lex_to_float(1000), 1000.0);
    }

    #[test]
    fn test_float_to_lex_integers() {
        assert_eq!(float_to_lex(0.0), 0);
        assert_eq!(float_to_lex(1.0), 1);
        assert_eq!(float_to_lex(42.0), 42);
    }

    #[test]
    fn test_lex_roundtrip() {
        // Non-negative floats should roundtrip through lex encoding
        for &f in &[0.0, 1.0, 0.5, 3.14, 1e10, f64::INFINITY] {
            let lex = float_to_lex(f);
            let back = lex_to_float(lex);
            assert_eq!(back, f, "Roundtrip failed for {f}");
        }
        // NaN roundtrips as NaN
        let lex = float_to_lex(f64::NAN);
        assert!(lex_to_float(lex).is_nan());
    }

    #[test]
    fn test_lex_ordering() {
        // Smaller lex values should correspond to "simpler" floats
        assert!(float_to_lex(0.0) < float_to_lex(1.0));
        assert!(float_to_lex(1.0) < float_to_lex(2.0));
        assert!(float_to_lex(2.0) < float_to_lex(100.0));
        // Integers are simpler than non-integers
        assert!(float_to_lex(1.0) < float_to_lex(0.5));
        assert!(float_to_lex(1.0) < float_to_lex(1.5));
    }

    #[test]
    fn test_lex_infinity() {
        let inf_lex = float_to_lex(f64::INFINITY);
        let nan_lex = float_to_lex(f64::NAN);
        // NaN should be ordered after infinity
        assert!(inf_lex < nan_lex);
    }

    #[test]
    fn test_reverse_bits() {
        assert_eq!(reverse_bits(1, 8), 0x80);
        assert_eq!(reverse_bits(0xFF, 8), 0xFF);
        assert_eq!(reverse_bits(0, 8), 0);
    }

    #[test]
    fn test_count_between_floats_same() {
        assert_eq!(count_between_floats(1.0, 1.0), 1);
        assert_eq!(count_between_floats(0.0, 0.0), 1);
        assert_eq!(count_between_floats(-0.0, -0.0), 1);
    }

    #[test]
    fn test_count_between_floats_zero_crossing() {
        // -0.0 to 0.0 should be 2 (they are distinct floats)
        assert_eq!(count_between_floats(-0.0_f64, 0.0_f64), 2);
    }

    #[test]
    fn test_count_between_floats_positive() {
        // 0.0 to next_up(0.0) = 2
        assert_eq!(count_between_floats(0.0, next_up(0.0)), 2);
    }

    #[test]
    fn test_count_between_floats_negative() {
        // next_down(-0.0) is -SMALLEST_SUBNORMAL, so range has 2 values
        assert_eq!(count_between_floats(next_down(-0.0_f64), -0.0_f64), 2);
    }

    #[test]
    fn test_count_between_floats_symmetric() {
        // -1.0 to 1.0 should equal count(-1.0, -0.0) + count(0.0, 1.0)
        let full = count_between_floats(-1.0, 1.0);
        let neg = count_between_floats(-1.0, -0.0_f64);
        let pos = count_between_floats(0.0, 1.0);
        assert_eq!(full, neg + pos);
    }

    #[test]
    fn test_count_between_floats_both_negative() {
        // Both negative: -2.0 to -1.0
        let count = count_between_floats(-2.0, -1.0);
        assert!(count > 1);
        // Should equal count(1.0, 2.0) by symmetry of IEEE 754
        assert_eq!(count, count_between_floats(1.0, 2.0));
    }

    #[test]
    fn test_float32_to_int() {
        assert_eq!(float32_to_int(0.0f32), 0.0f32.to_bits());
        assert_eq!(float32_to_int(1.0f32), 1.0f32.to_bits());
        assert_eq!(float32_to_int(-1.0f32), (-1.0f32).to_bits());
        assert_eq!(float32_to_int(f32::INFINITY), f32::INFINITY.to_bits());
        let nan_bits = float32_to_int(f32::NAN);
        assert!(f32::from_bits(nan_bits).is_nan());
    }

    #[test]
    fn test_int_to_float32() {
        assert_eq!(int_to_float32(0.0f32.to_bits()), 0.0f32);
        assert_eq!(int_to_float32(1.0f32.to_bits()), 1.0f32);
        assert_eq!(int_to_float32((-1.0f32).to_bits()), -1.0f32);
        assert_eq!(int_to_float32(f32::INFINITY.to_bits()), f32::INFINITY);
        assert!(int_to_float32(f32::NAN.to_bits()).is_nan());
    }

    #[test]
    fn test_float32_int_roundtrip() {
        for &f in &[0.0f32, 1.0, -1.0, 3.14, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(int_to_float32(float32_to_int(f)), f);
        }
    }
}
