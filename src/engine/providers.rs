//! Value generation providers for the Hypothesis engine.
//!
//! The provider generates primitive values (integers, floats, strings, bytes,
//! booleans) from a random source with constraint satisfaction. This is the
//! "inner loop" of test case generation.

use rand::prelude::*;
use rand::rngs::StdRng;

use crate::engine::floats::{
    clamp, float_to_int, int_to_float, lex_to_float, next_down, next_up, sign_aware_lte,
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
            self.rng.random::<u128>() & ((1u128 << size) - 1)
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
        INT_SIZE_WEIGHTS.len() - 1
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
}
