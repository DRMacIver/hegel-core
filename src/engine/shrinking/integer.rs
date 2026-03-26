//! Shrinker for non-negative integers.
//!
//! Attempts to find a smaller integer satisfying the predicate.
//! Guaranteed to try 0, 1, current-1, current-2.

use crate::engine::junkdrawer::find_integer;

/// Try `value` as a candidate improvement for shrinking.
///
/// Returns true if `current` is canonically equal to `value` after the call,
/// either because the value was incorporated as an improvement or because
/// it was already the current value. Defensive guards handle the case where
/// `value` has been seen before or is not an improvement (>= current).
fn consider(
    value: u64,
    current: &mut u64,
    seen: &mut std::collections::HashSet<u64>,
    predicate: &mut impl FnMut(u64) -> bool,
) -> bool {
    if value == *current {
        return true;
    }
    if !seen.insert(value) {
        return false;
    }
    if value >= *current {
        return false;
    }
    if predicate(value) {
        *current = value;
        true
    } else {
        false
    }
}

/// Shrink a non-negative integer.
///
/// Returns the smallest value >= 0 that satisfies `predicate`,
/// starting from `initial`.
pub fn shrink_integer<F: FnMut(u64) -> bool>(initial: u64, mut predicate: F) -> u64 {
    let mut current = initial;
    let mut seen = std::collections::HashSet::new();
    seen.insert(current);

    // Short circuit: try 0 and 1
    for i in 0..2u64 {
        if consider(i, &mut current, &mut seen, &mut predicate) {
            return current;
        }
    }
    if current == 2 {
        return current;
    }

    // Mask high bits
    {
        let base = current;
        let n = 64 - base.leading_zeros();
        find_integer(|k| {
            if k >= n as u64 {
                return false;
            }
            let mask = (1u64 << (n as u64 - k)) - 1;
            consider(mask & base, &mut current, &mut seen, &mut predicate)
        });
    }

    // If large, try squeezing into a byte
    let size = 64 - current.leading_zeros();
    if size > 8 {
        consider(current >> (size - 8), &mut current, &mut seen, &mut predicate);
        consider(current & 0xFF, &mut current, &mut seen, &mut predicate);
    }

    // Main shrink loop
    // Shift right
    {
        let base = current;
        let size = 64 - base.leading_zeros();
        find_integer(|k| k <= size as u64 && consider(base >> k, &mut current, &mut seen, &mut predicate));
    }

    // Shrink by multiples of 2
    {
        let base = current;
        find_integer(|n| {
            let attempt = base.checked_sub(n * 2);
            matches!(attempt, Some(a) if consider(a, &mut current, &mut seen, &mut predicate))
        });
    }

    // Shrink by multiples of 1
    {
        let base = current;
        find_integer(|n| {
            let attempt = base.checked_sub(n);
            matches!(attempt, Some(a) if consider(a, &mut current, &mut seen, &mut predicate))
        });
    }

    current
}

#[cfg(test)]
mod tests {
    use super::*;

    // These tests are cross-validated against the Python implementation.
    // Each expected value was produced by running:
    //   Integer.shrink(initial, predicate)
    // in the vendored hegel_hypothesis.

    #[test]
    fn test_shrink_to_zero() {
        assert_eq!(shrink_integer(100, |_| true), 0);
    }

    #[test]
    fn test_shrink_to_minimum() {
        assert_eq!(shrink_integer(100, |x| x >= 42), 42);
    }

    #[test]
    fn test_shrink_no_change() {
        assert_eq!(shrink_integer(0, |x| x == 0), 0);
    }

    #[test]
    fn test_shrink_to_one() {
        assert_eq!(shrink_integer(1000, |x| x > 0), 1);
    }

    #[test]
    fn test_shrink_power_of_two() {
        assert_eq!(shrink_integer(1000, |x| x >= 64), 64);
    }

    #[test]
    fn test_shrink_high_minimum() {
        // Python: Integer.shrink(255, lambda x: x >= 200) == 200
        assert_eq!(shrink_integer(255, |x| x >= 200), 200);
    }

    #[test]
    fn test_shrink_large_to_small() {
        // Python: Integer.shrink(1000000, lambda x: x >= 999) == 999
        assert_eq!(shrink_integer(1_000_000, |x| x >= 999), 999);
    }

    #[test]
    fn test_shrink_odd() {
        // Python: Integer.shrink(7, lambda x: x % 2 == 1) == 1
        assert_eq!(shrink_integer(7, |x| x % 2 == 1), 1);
    }

    #[test]
    fn test_shrink_range() {
        // Python: Integer.shrink(100, lambda x: 50 <= x <= 60) == 50
        assert_eq!(shrink_integer(100, |x| x >= 50 && x <= 60), 50);
    }

    // Cross-validation with Python on modular predicates
    #[test]
    fn test_shrink_mod3_eq1() {
        // Python: Integer.shrink(2548, lambda x: x % 3 == 1) == 1
        assert_eq!(shrink_integer(2548, |x| x % 3 == 1), 1);
    }

    #[test]
    fn test_shrink_mod2_eq1() {
        // Python: Integer.shrink(5515, lambda x: x % 2 == 1) == 1
        assert_eq!(shrink_integer(5515, |x| x % 2 == 1), 1);
    }

    #[test]
    fn test_shrink_mod5_eq0() {
        // Python: Integer.shrink(1520, lambda x: x % 5 == 0) == 0
        assert_eq!(shrink_integer(1520, |x| x % 5 == 0), 0);
    }

    #[test]
    fn test_shrink_mod6_eq2() {
        // Python: Integer.shrink(5636, lambda x: x % 6 == 2) == 176
        // This is harder — not a trivial minimum
        let result = shrink_integer(5636, |x| x % 6 == 2);
        // Must satisfy the predicate
        assert_eq!(result % 6, 2);
        // Should be <= 176 (Python's result)
        assert!(result <= 176, "got {result}, expected <= 176");
    }

    #[test]
    fn test_shrink_no_improvement_possible() {
        // Initial=3, predicate requires x >= 3. Only 3 satisfies.
        assert_eq!(shrink_integer(3, |x| x >= 3), 3);
    }

    // Direct tests for the `consider` function's defensive guards.
    // In Python, `consider` is a method on the Shrinker base class shared
    // across Integer, Float, and Collection shrinkers. Extracting it here
    // makes each guard independently testable.

    #[test]
    fn test_consider_value_equals_current_returns_true() {
        let mut current = 42u64;
        let mut seen = std::collections::HashSet::new();
        seen.insert(current);
        // value == current → true, no change
        assert!(consider(42, &mut current, &mut seen, &mut |_| panic!("should not call predicate")));
        assert_eq!(current, 42);
    }

    #[test]
    fn test_consider_value_already_seen_returns_false() {
        let mut current = 42u64;
        let mut seen = std::collections::HashSet::new();
        seen.insert(current);
        seen.insert(10); // pre-seen
        // value in seen → false
        assert!(!consider(10, &mut current, &mut seen, &mut |_| panic!("should not call predicate")));
        assert_eq!(current, 42);
    }

    #[test]
    fn test_consider_value_greater_than_current_returns_false() {
        let mut current = 42u64;
        let mut seen = std::collections::HashSet::new();
        seen.insert(current);
        // value > current → false (defensive guard)
        assert!(!consider(99, &mut current, &mut seen, &mut |_| panic!("should not call predicate")));
        assert_eq!(current, 42);
        // value == current (not >) is handled by the identity check above;
        // here we test strictly greater
        assert!(!consider(43, &mut current, &mut seen, &mut |_| panic!("should not call predicate")));
    }

    #[test]
    fn test_consider_predicate_accepts_updates_current() {
        let mut current = 42u64;
        let mut seen = std::collections::HashSet::new();
        seen.insert(current);
        // value < current, predicate accepts → true, current updated
        assert!(consider(7, &mut current, &mut seen, &mut |_| true));
        assert_eq!(current, 7);
    }

    #[test]
    fn test_consider_predicate_rejects_no_update() {
        let mut current = 42u64;
        let mut seen = std::collections::HashSet::new();
        seen.insert(current);
        // value < current, predicate rejects → false, current unchanged
        assert!(!consider(7, &mut current, &mut seen, &mut |_| false));
        assert_eq!(current, 42);
    }

    // Exercise `current == 2` early return (line 42):
    // shrink_integer(2, |x| x >= 2) tries 0 (rejected), 1 (rejected),
    // then current is still 2, hits line 41-42.
    #[test]
    fn test_shrink_to_two_early_return() {
        assert_eq!(shrink_integer(2, |x| x >= 2), 2);
    }

    // Bulk cross-validation: >=threshold predicates always find exact threshold
    #[test]
    fn test_shrink_threshold_exact() {
        let cases = [
            (83810u64, 14592u64),
            (3278, 3037),
            (36048, 16049),
            (96530, 13434),
            (88696, 71482),
            (55302, 2082),
            (3905, 383),
            (99458, 20926),
        ];
        for (initial, threshold) in cases {
            let result = shrink_integer(initial, |x| x >= threshold);
            assert_eq!(
                result, threshold,
                "shrink_integer({initial}, >= {threshold}) = {result}"
            );
        }
    }
}
