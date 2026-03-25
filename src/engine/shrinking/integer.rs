//! Shrinker for non-negative integers.
//!
//! Attempts to find a smaller integer satisfying the predicate.
//! Guaranteed to try 0, 1, current-1, current-2.

use crate::engine::junkdrawer::find_integer;

/// Shrink a non-negative integer.
///
/// Returns the smallest value >= 0 that satisfies `predicate`,
/// starting from `initial`.
pub fn shrink_integer<F: FnMut(u64) -> bool>(initial: u64, mut predicate: F) -> u64 {
    let mut current = initial;
    let mut seen = std::collections::HashSet::new();
    seen.insert(current);

    let mut consider = |value: u64, current: &mut u64, seen: &mut std::collections::HashSet<u64>| -> bool {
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
    };

    // Short circuit: try 0 and 1
    for i in 0..2u64 {
        if consider(i, &mut current, &mut seen) {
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
            consider(mask & base, &mut current, &mut seen)
        });
    }

    // If large, try squeezing into a byte
    let size = 64 - current.leading_zeros();
    if size > 8 {
        consider(current >> (size - 8), &mut current, &mut seen);
        consider(current & 0xFF, &mut current, &mut seen);
    }

    // Main shrink loop
    // Shift right
    {
        let base = current;
        let size = 64 - base.leading_zeros();
        find_integer(|k| k <= size as u64 && consider(base >> k, &mut current, &mut seen));
    }

    // Shrink by multiples of 2
    {
        let base = current;
        find_integer(|n| {
            let attempt = base.checked_sub(n * 2);
            matches!(attempt, Some(a) if consider(a, &mut current, &mut seen))
        });
    }

    // Shrink by multiples of 1
    {
        let base = current;
        find_integer(|n| {
            let attempt = base.checked_sub(n);
            matches!(attempt, Some(a) if consider(a, &mut current, &mut seen))
        });
    }

    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shrink_to_zero() {
        let result = shrink_integer(100, |_| true);
        assert_eq!(result, 0);
    }

    #[test]
    fn test_shrink_to_minimum() {
        let result = shrink_integer(100, |x| x >= 42);
        assert_eq!(result, 42);
    }

    #[test]
    fn test_shrink_no_change() {
        let result = shrink_integer(0, |x| x == 0);
        assert_eq!(result, 0);
    }

    #[test]
    fn test_shrink_to_one() {
        let result = shrink_integer(1000, |x| x > 0);
        assert_eq!(result, 1);
    }

    #[test]
    fn test_shrink_power_of_two() {
        let result = shrink_integer(1000, |x| x >= 64);
        assert_eq!(result, 64);
    }
}
