//! Engine utility functions.
//!
//! Includes label calculation, the `many` collection helper, and the
//! Sampler (alias method for weighted random selection).

use sha2::{Digest, Sha384};

/// Calculate a 64-bit label from a string name, using SHA-384.
pub fn calc_label_from_name(name: &str) -> u64 {
    let mut hasher = Sha384::new();
    hasher.update(name.as_bytes());
    let result = hasher.finalize();
    u64::from_be_bytes(result[..8].try_into().unwrap())
}

/// Calculate the p_continue value for a collection with the given
/// desired average size and max size.
pub fn calc_p_continue(desired_avg: f64, max_size: f64) -> f64 {
    assert!(desired_avg <= max_size);
    if desired_avg == max_size {
        return 1.0;
    }
    let mut p_continue = 1.0 - 1.0 / (1.0 + desired_avg);
    if p_continue == 0.0 || max_size.is_infinite() {
        assert!((0.0..1.0).contains(&p_continue));
        return p_continue;
    }
    assert!((0.0..1.0).contains(&p_continue));

    // Mathematically, p_continue_to_avg(p, max_size) <= p/(1-p) for all finite max_size,
    // and the initial p = 1 - 1/(1+desired_avg) gives p/(1-p) = desired_avg. So the
    // initial estimate never overshoots, making this loop body unreachable. Preserved
    // to match the Python implementation's defensive structure.
    while p_continue_to_avg(p_continue, max_size) > desired_avg {
        unreachable!(
            "p_continue_to_avg(initial_p, max_size) <= desired_avg for all finite max_size; \
             the initial geometric estimate never overshoots"
        );
    }

    // Binary search for better estimate
    let mut hi = 1.0;
    while desired_avg - p_continue_to_avg(p_continue, max_size) > 0.01 {
        assert!(0.0 < p_continue && p_continue < hi);
        let mid = (p_continue + hi) / 2.0;
        if p_continue_to_avg(mid, max_size) <= desired_avg {
            p_continue = mid;
        } else {
            hi = mid;
        }
    }
    assert!((0.0..1.0).contains(&p_continue));
    assert!(p_continue_to_avg(p_continue, max_size) <= desired_avg);
    p_continue
}

fn p_continue_to_avg(p_continue: f64, max_size: f64) -> f64 {
    if p_continue >= 1.0 {
        return max_size;
    }
    (1.0 / (1.0 - p_continue) - 1.0) * (1.0 - p_continue.powf(max_size))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exercise p_continue_to_avg(p_continue >= 1.0, ...) — line 59.
    #[test]
    fn test_p_continue_to_avg_at_one_returns_max_size() {
        assert_eq!(p_continue_to_avg(1.0, 5.0), 5.0);
        assert_eq!(p_continue_to_avg(1.5, 3.0), 3.0);
    }

    // The decrement loop in calc_p_continue is provably unreachable because
    // p_continue_to_avg(p, max_size) <= p/(1-p) = desired_avg for the initial
    // geometric estimate p = 1 - 1/(1+desired_avg). The while condition is always
    // false, so the loop body (now containing unreachable!()) is never entered.
    // These tests verify calc_p_continue produces correct results for edge cases
    // near where the loop would have been relevant (small max_size, tight bounds).
    #[test]
    fn test_calc_p_continue_small_max_size_edge_cases() {
        // max_size=1, desired_avg=0.9: close to max, p must be well-tuned
        let result = calc_p_continue(0.9, 1.0);
        assert!(result > 0.0 && result < 1.0);
        assert!(p_continue_to_avg(result, 1.0) <= 0.9 + 0.01);

        // max_size=2, desired_avg=1.0: moderate constraint
        let result2 = calc_p_continue(1.0, 2.0);
        assert!(result2 > 0.0 && result2 < 1.0);
        assert!(p_continue_to_avg(result2, 2.0) <= 1.0 + 0.01);
    }

    #[test]
    fn test_calc_label_from_name() {
        let label = calc_label_from_name("Variables");
        assert_ne!(label, 0);
        // Same name always gives same label
        assert_eq!(label, calc_label_from_name("Variables"));
        // Different names give different labels
        assert_ne!(
            calc_label_from_name("foo"),
            calc_label_from_name("bar")
        );
    }

    #[test]
    fn test_calc_label_matches_python() {
        // Must match Python: int.from_bytes(hashlib.sha384(b"Variables").digest()[:8], "big")
        assert_eq!(calc_label_from_name("Variables"), 5801670309849966072);
    }

    #[test]
    fn test_calc_p_continue() {
        // With infinite max, p_continue is the classic geometric formula
        let p = calc_p_continue(5.0, f64::INFINITY);
        assert!((p - (1.0 - 1.0 / 6.0)).abs() < 0.001);

        // With max == desired, p_continue is 1.0
        assert_eq!(calc_p_continue(10.0, 10.0), 1.0);

        // With desired 0, p_continue is 0
        assert_eq!(calc_p_continue(0.0, 10.0), 0.0);
    }
}
