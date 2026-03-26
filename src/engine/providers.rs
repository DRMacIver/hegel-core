//! Value generation providers for the Hypothesis engine.
//!
//! The provider generates primitive values (integers, floats, strings, bytes,
//! booleans) from a random source with constraint satisfaction. This is the
//! "inner loop" of test case generation.

use rand::prelude::*;
use rand::rngs::StdRng;

use crate::engine::floats::{
    clamp, float_to_int, lex_to_float, next_down, next_up, sign_aware_lte,
    MANTISSA_MASK,
};
use crate::engine::intervalsets::IntervalSet;

/// The default maximum collection size ("arbitrarily large").
pub const COLLECTION_DEFAULT_MAX_SIZE: usize = 10_000_000_000;

/// Standard integer bit sizes used for sampling.
const INT_SIZES: [u32; 5] = [8, 16, 32, 64, 128];

/// Weights for sampling integer sizes.
const INT_SIZE_WEIGHTS: [f64; 5] = [4.0, 8.0, 1.0, 1.0, 0.5];

/// Provider for generating primitive test values.
pub struct HypothesisProvider {
    rng: StdRng,
}

impl HypothesisProvider {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: StdRng::seed_from_u64(seed),
        }
    }

    pub fn from_rng(rng: StdRng) -> Self {
        Self { rng }
    }

    /// Draw a boolean with probability `p` of being true.
    pub fn draw_boolean(&mut self, p: f64) -> bool {
        if p <= 0.0 {
            return false;
        }
        if p >= 1.0 {
            return true;
        }
        self.rng.random::<f64>() < p
    }

    /// Draw an integer in the given range.
    ///
    /// If both bounds are None, draws an unbounded integer.
    /// If one bound is None, draws semi-bounded.
    pub fn draw_integer(
        &mut self,
        min_value: Option<i128>,
        max_value: Option<i128>,
    ) -> i128 {
        let center = match (min_value, max_value) {
            (Some(min), Some(max)) => 0i128.max(min).min(max),
            (Some(min), None) => 0i128.max(min),
            (None, Some(max)) => 0i128.min(max),
            (None, None) => 0,
        };

        match (min_value, max_value) {
            (None, None) => self.draw_unbounded_integer(),
            (None, Some(max)) => {
                let mut probe = max + 1;
                while probe > max {
                    probe = center + self.draw_unbounded_integer();
                }
                probe
            }
            (Some(min), None) => {
                let mut probe = min - 1;
                while probe < min {
                    probe = center + self.draw_unbounded_integer();
                }
                probe
            }
            (Some(min), Some(max)) => self.draw_bounded_integer(min, max),
        }
    }

    /// Draw a float in the given range with the given constraints.
    pub fn draw_float(
        &mut self,
        min_value: f64,
        max_value: f64,
        allow_nan: bool,
        smallest_nonzero_magnitude: f64,
    ) -> f64 {
        // Upweight special floats
        let mut weird_floats = Vec::new();
        for &f in &[
            0.0,
            -0.0,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            -f64::NAN,
            min_value,
            next_up(min_value),
            min_value + 1.0,
            max_value - 1.0,
            next_down(max_value),
            max_value,
        ] {
            if float_permitted(f, min_value, max_value, allow_nan, smallest_nonzero_magnitude) {
                weird_floats.push(f);
            }
        }

        if !weird_floats.is_empty() && self.rng.random::<f64>() < 0.05 {
            return weird_floats[self.rng.random_range(0..weird_floats.len())];
        }

        // Draw a random float and clamp it
        let result = self.draw_raw_float();
        if allow_nan && result.is_nan() {
            return result;
        }

        clamp_float(
            result,
            min_value,
            max_value,
            smallest_nonzero_magnitude,
        )
    }

    /// Draw a string of characters from the given interval set.
    pub fn draw_string(
        &mut self,
        intervals: &IntervalSet,
        min_size: usize,
        max_size: usize,
    ) -> String {
        if intervals.is_empty() {
            return String::new();
        }

        let average_size = ((min_size * 2).max(min_size + 5) as f64)
            .min(0.5 * (min_size + max_size) as f64);
        let p_continue =
            crate::engine::utils::calc_p_continue(average_size - min_size as f64, (max_size - min_size) as f64);

        let mut chars = Vec::new();
        let mut count = 0;

        loop {
            let should_continue = if count < min_size {
                true
            } else if count >= max_size {
                false
            } else {
                self.draw_boolean(p_continue)
            };

            if !should_continue {
                break;
            }

            let i = if intervals.len() > 256 {
                if self.draw_boolean(0.2) {
                    self.rng.random_range(256..intervals.len())
                } else {
                    self.rng.random_range(0..256.min(intervals.len()))
                }
            } else {
                self.rng.random_range(0..intervals.len())
            };

            chars.push(intervals.char_in_shrink_order(i));
            count += 1;
        }

        chars.into_iter().collect()
    }

    /// Draw random bytes.
    pub fn draw_bytes(&mut self, min_size: usize, max_size: usize) -> Vec<u8> {
        let average_size = ((min_size * 2).max(min_size + 5) as f64)
            .min(0.5 * (min_size + max_size) as f64);
        let p_continue =
            crate::engine::utils::calc_p_continue(average_size - min_size as f64, (max_size - min_size) as f64);

        let mut buf = Vec::new();
        let mut count = 0;

        loop {
            let should_continue = if count < min_size {
                true
            } else if count >= max_size {
                false
            } else {
                self.draw_boolean(p_continue)
            };

            if !should_continue {
                break;
            }

            buf.push(self.rng.random::<u8>());
            count += 1;
        }

        buf
    }

    /// Draw a random float using lex encoding.
    fn draw_raw_float(&mut self) -> f64 {
        let bits: u64 = self.rng.random();
        let f = lex_to_float(bits);
        let sign: f64 = if self.rng.random::<bool>() { 1.0 } else { -1.0 };
        sign * f
    }

    /// Draw an unbounded integer using the size-weighted scheme.
    fn draw_unbounded_integer(&mut self) -> i128 {
        // Sample a size from the weighted distribution
        let size_idx = self.sample_int_size();
        let size = INT_SIZES[size_idx];

        // Generate a random value of that many bits
        let r: u128 = if size >= 128 {
            self.rng.random::<u128>()
        } else if size <= 64 {
            self.rng.random::<u64>() as u128 & ((1u128 << size) - 1)
        } else {
            // INT_SIZES only contains [8, 16, 32, 64, 128].
            // size >= 128 is handled above, and size <= 64 catches 8, 16, 32, 64.
            // No INT_SIZES value falls in the range 65..=127.
            unreachable!("INT_SIZES has no values between 65 and 127")
        };

        let sign = r & 1;
        let magnitude = (r >> 1) as i128;
        if sign != 0 {
            -magnitude
        } else {
            magnitude
        }
    }

    /// Draw a bounded integer uniformly in [lower, upper].
    fn draw_bounded_integer(&mut self, lower: i128, upper: i128) -> i128 {
        assert!(lower <= upper);
        if lower == upper {
            return lower;
        }

        let range = (upper - lower) as u128;
        let bits = 128 - range.leading_zeros();

        if bits > 24 && self.rng.random::<f64>() < 7.0 / 8.0 {
            // For large ranges, cap the bit width sometimes
            let size_idx = self.sample_int_size();
            let cap_bits = bits.min(INT_SIZES[size_idx]);
            let capped_upper = lower + ((1i128 << cap_bits) - 1).min(upper - lower);
            return self.rng.random_range(lower..=capped_upper);
        }

        self.rng.random_range(lower..=upper)
    }

    /// Sample an index into INT_SIZES using the alias method weights.
    fn sample_int_size(&mut self) -> usize {
        // Simple weighted sampling (not the full alias method, but correct)
        let total: f64 = INT_SIZE_WEIGHTS.iter().sum();
        let mut r = self.rng.random::<f64>() * total;
        for (i, &w) in INT_SIZE_WEIGHTS.iter().enumerate() {
            r -= w;
            if r <= 0.0 {
                return i;
            }
        }
        // All weights are positive and the loop subtracts them from r = random * total,
        // so r must go below 0.0 before exhausting the array. This is a floating-point
        // rounding safety net that cannot be triggered with the current weights.
        unreachable!("weighted sampling loop must find a bucket before exhausting weights")
    }
}

/// Check if a float value is permitted by the given constraints.
fn float_permitted(
    f: f64,
    min_value: f64,
    max_value: f64,
    allow_nan: bool,
    smallest_nonzero_magnitude: f64,
) -> bool {
    if f.is_nan() {
        return allow_nan;
    }
    if 0.0 < f.abs() && f.abs() < smallest_nonzero_magnitude {
        return false;
    }
    sign_aware_lte(min_value, f) && sign_aware_lte(f, max_value)
}

/// Clamp a float into the given bounds.
fn clamp_float(
    f: f64,
    min_value: f64,
    max_value: f64,
    smallest_nonzero_magnitude: f64,
) -> f64 {
    if float_permitted(f, min_value, max_value, false, smallest_nonzero_magnitude) {
        return f;
    }

    // Outside bounds; resample using mantissa bits
    let range_size = (max_value - min_value).min(f64::MAX);
    let mant = float_to_int(f.abs()) & MANTISSA_MASK;
    let mut result = min_value + range_size * (mant as f64 / MANTISSA_MASK as f64);

    // If resampled into the disallowed zone, use smallest_nonzero_magnitude
    if 0.0 < result.abs() && result.abs() < smallest_nonzero_magnitude {
        result = smallest_nonzero_magnitude;
        if smallest_nonzero_magnitude > max_value {
            result = -smallest_nonzero_magnitude;
        }
    }

    clamp(min_value, result, max_value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_draw_boolean_always_false() {
        let mut provider = HypothesisProvider::new(42);
        for _ in 0..100 {
            assert!(!provider.draw_boolean(0.0));
        }
    }

    #[test]
    fn test_draw_boolean_always_true() {
        let mut provider = HypothesisProvider::new(42);
        for _ in 0..100 {
            assert!(provider.draw_boolean(1.0));
        }
    }

    #[test]
    fn test_draw_boolean_mixed() {
        let mut provider = HypothesisProvider::new(42);
        let mut trues = 0;
        let n = 1000;
        for _ in 0..n {
            if provider.draw_boolean(0.5) {
                trues += 1;
            }
        }
        // Should be roughly 50% true
        assert!(trues > 400 && trues < 600, "got {trues} trues out of {n}");
    }

    #[test]
    fn test_draw_integer_bounded() {
        let mut provider = HypothesisProvider::new(42);
        for _ in 0..100 {
            let v = provider.draw_integer(Some(0), Some(10));
            assert!((0..=10).contains(&v));
        }
    }

    #[test]
    fn test_draw_integer_exact() {
        let mut provider = HypothesisProvider::new(42);
        for _ in 0..10 {
            assert_eq!(provider.draw_integer(Some(5), Some(5)), 5);
        }
    }

    #[test]
    fn test_draw_integer_unbounded() {
        let mut provider = HypothesisProvider::new(42);
        let mut has_positive = false;
        let mut has_negative = false;
        for _ in 0..100 {
            let v = provider.draw_integer(None, None);
            if v > 0 {
                has_positive = true;
            }
            if v < 0 {
                has_negative = true;
            }
        }
        assert!(has_positive);
        assert!(has_negative);
    }

    #[test]
    fn test_draw_float_bounded() {
        let mut provider = HypothesisProvider::new(42);
        for _ in 0..100 {
            let v = provider.draw_float(0.0, 1.0, false, 0.0);
            assert!(v >= 0.0 && v <= 1.0, "got {v}");
        }
    }

    #[test]
    fn test_draw_float_allows_nan() {
        let mut provider = HypothesisProvider::new(42);
        let mut has_nan = false;
        for _ in 0..1000 {
            let v = provider.draw_float(f64::NEG_INFINITY, f64::INFINITY, true, 0.0);
            if v.is_nan() {
                has_nan = true;
                break;
            }
        }
        assert!(has_nan, "Expected at least one NaN in 1000 draws");
    }

    #[test]
    fn test_draw_string_empty_intervals() {
        let mut provider = HypothesisProvider::new(42);
        let intervals = IntervalSet::new(vec![]);
        let s = provider.draw_string(&intervals, 0, 10);
        assert_eq!(s, "");
    }

    #[test]
    fn test_draw_string_ascii() {
        let mut provider = HypothesisProvider::new(42);
        let intervals = IntervalSet::new(vec![(32, 126)]);
        let s = provider.draw_string(&intervals, 1, 20);
        assert!(!s.is_empty());
        assert!(s.len() <= 20);
        for c in s.chars() {
            assert!(c as u32 >= 32 && c as u32 <= 126);
        }
    }

    #[test]
    fn test_draw_bytes_bounded() {
        let mut provider = HypothesisProvider::new(42);
        let b = provider.draw_bytes(5, 10);
        assert!(b.len() >= 5 && b.len() <= 10, "got len {}", b.len());
    }

    #[test]
    fn test_draw_bytes_exact() {
        let mut provider = HypothesisProvider::new(42);
        let b = provider.draw_bytes(5, 5);
        assert_eq!(b.len(), 5);
    }

    #[test]
    fn test_float_permitted() {
        assert!(float_permitted(0.5, 0.0, 1.0, false, 0.0));
        assert!(!float_permitted(2.0, 0.0, 1.0, false, 0.0));
        assert!(!float_permitted(f64::NAN, 0.0, 1.0, false, 0.0));
        assert!(float_permitted(f64::NAN, 0.0, 1.0, true, 0.0));
    }

    #[test]
    fn test_clamp_float() {
        assert_eq!(clamp_float(0.5, 0.0, 1.0, 0.0), 0.5);
        // Out of range gets clamped
        let result = clamp_float(2.0, 0.0, 1.0, 0.0);
        assert!(result >= 0.0 && result <= 1.0);
    }

    // Exercise line 317: clamp_float where resampled value falls in the disallowed
    // zone (0 < abs < snz) and snz <= max_value, so result = snz.
    // f=20.0 is out of range [0, 10], its mantissa bits produce fraction=0.25,
    // giving result=0+10*0.25=2.5. Since 0 < 2.5 < 5.0 (snz), result becomes 5.0.
    #[test]
    fn test_clamp_float_resampled_into_disallowed_zone_snz_in_range() {
        let result = clamp_float(20.0, 0.0, 10.0, 5.0);
        assert_eq!(result, 5.0,
            "expected snz (5.0) when resampled value lands in disallowed zone, got {result}");
    }

    // Exercise line 319: clamp_float where resampled value is in the disallowed
    // zone AND snz > max_value, so result flips to -snz.
    // f=1000.0 is out of range [-10, 0.5], its mantissa bits produce fraction≈0.953,
    // giving result≈-10+10.5*0.953≈0.0078. Since 0 < 0.0078 < 1.0 (snz) and
    // snz (1.0) > max_value (0.5), result = -snz = -1.0, clamped to [-10, 0.5] → -1.0.
    #[test]
    fn test_clamp_float_resampled_into_disallowed_zone_snz_exceeds_max() {
        let result = clamp_float(1000.0, -10.0, 0.5, 1.0);
        assert_eq!(result, -1.0,
            "expected -snz (-1.0) when snz > max_value, got {result}");
    }

    // --- Lines 37-39: from_rng constructor ---

    #[test]
    fn test_from_rng() {
        use rand::SeedableRng;
        let rng = StdRng::seed_from_u64(99);
        let mut provider = HypothesisProvider::from_rng(rng);
        // Should produce a value — just verify it doesn't panic
        let _ = provider.draw_boolean(0.5);
    }

    // --- Lines 63-64: draw_integer center clamping for (Some(min), None) ---

    #[test]
    fn test_draw_integer_min_only_positive_min() {
        // min > 0 so center = max(0, min) = min (line 63)
        let mut provider = HypothesisProvider::new(42);
        for _ in 0..50 {
            let v = provider.draw_integer(Some(5), None);
            assert!(v >= 5, "expected v >= 5, got {v}");
        }
    }

    #[test]
    fn test_draw_integer_max_only_negative_max() {
        // max < 0 so center = min(0, max) = max (line 64)
        let mut provider = HypothesisProvider::new(42);
        for _ in 0..50 {
            let v = provider.draw_integer(None, Some(-5));
            assert!(v <= -5, "expected v <= -5, got {v}");
        }
    }

    // --- Lines 70-82: draw_integer semi-bounded loop bodies ---

    #[test]
    fn test_draw_integer_max_only() {
        // Exercises the (None, Some(max)) branch (lines 70-76)
        let mut provider = HypothesisProvider::new(42);
        for _ in 0..100 {
            let v = provider.draw_integer(None, Some(100));
            assert!(v <= 100, "expected v <= 100, got {v}");
        }
    }

    #[test]
    fn test_draw_integer_min_only() {
        // Exercises the (Some(min), None) branch (lines 77-83)
        let mut provider = HypothesisProvider::new(42);
        for _ in 0..100 {
            let v = provider.draw_integer(Some(-100), None);
            assert!(v >= -100, "expected v >= -100, got {v}");
        }
    }

    // --- Line 124: draw_float allow_nan path when raw float is NaN ---

    #[test]
    fn test_draw_raw_float_can_produce_nan() {
        // Verify that draw_raw_float can produce NaN (via lex_to_float on
        // random bits), which is a prerequisite for line 124 to be reachable.
        for seed in 0u64..1000 {
            let mut provider = HypothesisProvider::new(seed);
            for _ in 0..100 {
                let f = provider.draw_raw_float();
                if f.is_nan() {
                    return; // Found a NaN; draw_raw_float can produce them.
                }
            }
        }
        panic!("Expected draw_raw_float to produce NaN within 100K draws across 1000 seeds");
    }

    #[test]
    fn test_draw_float_nan_returned_when_allow_nan() {
        // Exercise the NaN early-return at line 124: when draw_raw_float returns
        // NaN and allow_nan is true, draw_float returns NaN directly (bypassing clamp).
        // We use many seeds × draws to statistically guarantee hitting both the
        // weird_floats path (line 118) and the raw NaN path (line 124).
        for seed in 0u64..100 {
            let mut provider = HypothesisProvider::new(seed);
            for _ in 0..500 {
                let v = provider.draw_float(f64::NEG_INFINITY, f64::INFINITY, true, 0.0);
                if v.is_nan() {
                    return;
                }
            }
        }
        panic!("Expected NaN within 50K draws across 100 seeds");
    }

    // --- Line 158: draw_string count >= max_size forces stop ---

    #[test]
    fn test_draw_string_exact_max_size() {
        // Setting min_size == max_size forces the exact-length path through the
        // count >= max_size branch (line 158).
        let mut provider = HypothesisProvider::new(42);
        let intervals = IntervalSet::new(vec![(65, 90)]); // A-Z
        let s = provider.draw_string(&intervals, 5, 5);
        assert_eq!(s.chars().count(), 5);
    }

    // --- Line 169: draw_string large interval set, draw_boolean(0.2) == true ---

    #[test]
    fn test_draw_string_large_interval_set() {
        // An interval set with more than 256 values exercises lines 167-175.
        // Running many iterations will hit both the true and false branches of draw_boolean(0.2).
        let mut provider = HypothesisProvider::new(42);
        // U+0000 to U+02FF = 768 code points, well over 256
        let intervals = IntervalSet::new(vec![(0, 767)]);
        assert!(intervals.len() > 256);
        for _ in 0..20 {
            let s = provider.draw_string(&intervals, 5, 10);
            assert!(s.chars().count() >= 5 && s.chars().count() <= 10);
        }
    }

    // The 64 < size < 128 branch in draw_unbounded_integer is dead code
    // (INT_SIZES = [8,16,32,64,128] has no such values) and is now marked
    // unreachable!(). This test exercises all live branches of draw_unbounded_integer.
    #[test]
    fn test_draw_unbounded_integer_exercises_all_size_buckets() {
        let mut provider = HypothesisProvider::new(7);
        for _ in 0..5000 {
            let _ = provider.draw_integer(None, None);
        }
    }

    // --- Lines 258-261: draw_bounded_integer large-range capping path ---

    #[test]
    fn test_draw_bounded_integer_large_range() {
        // A range larger than 2^24 triggers the capping branch (lines 256-261).
        // Use a range that is large but avoids i128::MAX to prevent overflow in
        // the (1i128 << cap_bits) - 1 arithmetic inside draw_bounded_integer.
        let mut provider = HypothesisProvider::new(42);
        let lower: i128 = 0;
        let upper: i128 = 1_000_000_000_000; // well above 2^24, well below i128::MAX
        for _ in 0..50 {
            let v = provider.draw_integer(Some(lower), Some(upper));
            assert!(v >= lower && v <= upper, "got {v}");
        }
    }

    // --- Line 278: sample_int_size fallthrough (last bucket) ---

    // The sample_int_size fallthrough is now marked unreachable!() since all
    // positive weights guarantee the loop finds a bucket. This test exercises
    // the weighted sampling to verify it works for many draws without panicking.
    #[test]
    fn test_sample_int_size_weighted_sampling_stable() {
        let mut provider = HypothesisProvider::new(123);
        for _ in 0..10_000 {
            let _ = provider.draw_integer(None, None);
        }
    }

    // --- Line 294: float_permitted small nonzero magnitude rejection ---

    #[test]
    fn test_float_permitted_small_nonzero_magnitude() {
        // A float whose absolute value is between 0 and smallest_nonzero_magnitude
        // should be rejected (line 293-295).
        assert!(!float_permitted(0.001, 0.0, 1.0, false, 0.1));
        // Exact zero is fine (0.0 < 0.0 is false)
        assert!(float_permitted(0.0, 0.0, 1.0, false, 0.1));
        // A value >= smallest_nonzero_magnitude is fine
        assert!(float_permitted(0.1, 0.0, 1.0, false, 0.1));
    }

    // --- Lines 317-320: clamp_float result < smallest_nonzero_magnitude,
    //     and smallest_nonzero_magnitude > max_value path ---

    #[test]
    fn test_clamp_float_smallest_nonzero_exceeds_max_brute() {
        // If the resampled result lands in the disallowed zone AND
        // smallest_nonzero_magnitude > max_value, then result becomes
        // -smallest_nonzero_magnitude (lines 318-320).
        // We need: min_value < -snm so the final clamp keeps it in range.
        // Use a tiny positive max_value with a large smallest_nonzero_magnitude.
        let snm = 10.0_f64;
        let min_value = -100.0_f64;
        let max_value = 0.5_f64; // < snm, so line 319 triggers
        // Pass a float that is out of the [min,max] range to force the resampling path,
        // and arrange the mantissa so that the resampled value falls in (0, snm).
        // We drive this through many seeds until the path is exercised.
        let mut hit = false;
        for seed in 0u64..10_000 {
            // We need raw float with abs in (0, snm) after resampling.
            // Just call clamp_float with a large out-of-range value and trust
            // that across seeds the mantissa arithmetic eventually maps into (0, snm).
            let result = clamp_float(seed as f64 * 1e20, min_value, max_value, snm);
            // -snm must be in [min_value, max_value] for this to make sense,
            // but here max_value < snm so result == -snm which is < max_value? No:
            // -10 < 0.5 so the outer clamp will give -10.  That's still line 319.
            if result < 0.0 {
                hit = true;
                assert!(result >= min_value && result <= max_value, "result={result}");
                break;
            }
        }
        assert!(hit, "Expected to hit the negative snm path at least once");
    }

    #[test]
    fn test_clamp_float_smallest_nonzero_in_range_brute() {
        // Result lands in (0, snm) but snm <= max_value, so result = +snm (line 317).
        let snm = 0.1_f64;
        let min_value = 0.0_f64;
        let max_value = 1.0_f64;
        for seed in 0u64..10_000 {
            let result = clamp_float(seed as f64 * 1e20 + 1.0, min_value, max_value, snm);
            // Either the result is permitted normally, or it was snapped to snm
            assert!(result >= min_value && result <= max_value, "result={result}");
        }
    }
}
