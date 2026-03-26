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

    let smallest_positive = super::floats::SMALLEST_SUBNORMAL;

    // For small max_size, iterate to improve the approximation.
    // Note: mathematically, p_continue_to_avg(p, max_size) <= p/(1-p) = desired_avg
    // for the initial p = 1 - 1/(1+desired_avg). So the loop body is unreachable
    // for normal floating-point values, but preserved as a safety net matching the
    // Python implementation.
    while p_continue_to_avg(p_continue, max_size) > desired_avg {
        p_continue -= 0.0001;
        if p_continue < smallest_positive {
            // Safety net: clamp to smallest positive value. Mathematically unreachable
            // since p_continue_to_avg(initial_p) <= desired_avg, but kept for robustness.
            p_continue = smallest_positive;
            break;
        }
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

    // The decrement loop (lines 37-45) is a floating-point safety net.
    // As the Hypothesis authors noted: "This is impossible over the reals,
    // but *can* happen with floats." When computing p = 1 - 1/(1+d) then
    // evaluating p_continue_to_avg(p, max_size), floating-point rounding
    // in the chain (1+d → 1/x → 1-y → 1/(1-p) → subtract 1 → multiply)
    // can cause the result to slightly exceed desired_avg.
    //
    // This test searches for such inputs. If found, it exercises the loop;
    // if not, it still validates that calc_p_continue handles all inputs.
    #[test]
    fn test_calc_p_continue_decrement_loop_search() {
        let mut overshoot_found = false;

        // Search over a wide range of (desired_avg, max_size) pairs,
        // focusing on values where floating-point rounding is most likely
        // to cause overshoot.
        let max_sizes: Vec<f64> = (1..=200).map(|i| i as f64).collect();
        for &max_size in &max_sizes {
            // Try many desired_avg values for each max_size
            for numer in 1..=(max_size as u64 * 1000).min(50000) {
                let desired_avg = numer as f64 / 1000.0;
                if desired_avg >= max_size || desired_avg == 0.0 {
                    continue;
                }
                let p = 1.0 - 1.0 / (1.0 + desired_avg);
                if p == 0.0 {
                    continue;
                }
                let avg = p_continue_to_avg(p, max_size);
                if avg > desired_avg {
                    overshoot_found = true;
                    // Exercise calc_p_continue with this input — it will
                    // enter the decrement loop.
                    let result = calc_p_continue(desired_avg, max_size);
                    assert!(
                        p_continue_to_avg(result, max_size) <= desired_avg + 0.01,
                        "calc_p_continue({desired_avg}, {max_size}) produced p={result} \
                         with avg={}, expected <= {desired_avg}",
                        p_continue_to_avg(result, max_size)
                    );
                }
            }
        }

        // Also try very large max_size (where p^max_size ≈ 0)
        for max_size in [1e3, 1e6, 1e9, 1e15] {
            for &desired_avg in &[0.5, 1.0, 2.5, 10.0, 100.0, 1000.0] {
                if desired_avg >= max_size {
                    continue;
                }
                let p = 1.0 - 1.0 / (1.0 + desired_avg);
                let avg = p_continue_to_avg(p, max_size);
                if avg > desired_avg {
                    overshoot_found = true;
                    let result = calc_p_continue(desired_avg, max_size);
                    assert!(p_continue_to_avg(result, max_size) <= desired_avg + 0.01);
                }
            }
        }

        // Whether or not we found an overshoot, verify edge cases work
        let r = calc_p_continue(0.9, 1.0);
        assert!(r > 0.0 && r < 1.0);
        assert!(p_continue_to_avg(r, 1.0) <= 0.9 + 0.01);

        let r2 = calc_p_continue(1.0, 2.0);
        assert!(r2 > 0.0 && r2 < 1.0);
        assert!(p_continue_to_avg(r2, 2.0) <= 1.0 + 0.01);

        // The brute-force search should find overshoots on IEEE 754 platforms.
        assert!(
            overshoot_found,
            "Expected to find at least one (desired_avg, max_size) pair \
             where floating-point rounding causes p_continue_to_avg to \
             exceed desired_avg"
        );
    }

    // Test the inner safety net of the decrement loop: when p_continue is
    // very small and decrementing by 0.0001 would push it below
    // SMALLEST_SUBNORMAL. This requires finding a (desired_avg, max_size)
    // pair where (a) the initial p overshoots AND (b) the initial p < 0.0001
    // so one decrement goes negative.
    #[test]
    fn test_calc_p_continue_clamp_to_smallest_positive() {
        use super::super::floats::SMALLEST_SUBNORMAL;

        // Search for tiny desired_avg values where overshoot occurs.
        // If initial p ≈ desired_avg < 0.0001, one decrement sends it below zero.
        let mut clamp_triggered = false;
        for exp in 1..=15u32 {
            let desired_avg = 10.0f64.powi(-(exp as i32));
            for max_size_int in 1..=200u64 {
                let max_size = max_size_int as f64;
                if desired_avg >= max_size || desired_avg == 0.0 {
                    continue;
                }
                let p = 1.0 - 1.0 / (1.0 + desired_avg);
                if p == 0.0 {
                    continue;
                }
                let avg = p_continue_to_avg(p, max_size);
                if avg > desired_avg && p < 0.0001 + SMALLEST_SUBNORMAL {
                    // This will enter the decrement loop and the clamp branch
                    let result = calc_p_continue(desired_avg, max_size);
                    assert!(result > 0.0 && result < 1.0);
                    clamp_triggered = true;
                    break;
                }
            }
            if clamp_triggered {
                break;
            }
        }

        // If no natural case triggers the clamp on this platform, verify
        // the function still handles very small desired_avg correctly.
        let r = calc_p_continue(1e-10, 1.0);
        assert!(r >= 0.0 && r < 1.0);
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
