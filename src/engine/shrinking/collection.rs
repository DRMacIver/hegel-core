//! Shrinker for collections (lists/bytes/strings).
//!
//! Tries to reduce length, sort elements, and minimize individual elements.

use crate::engine::shrinking::integer::shrink_integer;
use crate::engine::shrinking::ordering::shrink_ordering;

/// Shrink a collection of elements.
///
/// `to_order` maps an element to its complexity index (lower = simpler).
/// `from_order` converts an index back to an element.
/// `min_size` is the minimum allowed collection size.
pub fn shrink_collection<T, F, TO, FO>(
    initial: &[T],
    mut predicate: F,
    to_order: TO,
    from_order: FO,
    min_size: usize,
) -> Vec<T>
where
    T: Clone + PartialEq,
    F: FnMut(&[T]) -> bool,
    TO: Fn(&T) -> u64,
    FO: Fn(u64) -> T,
{
    let mut current: Vec<T> = initial.to_vec();

    // Short circuit: try all-zero at min size
    let zero = from_order(0);
    let all_zero_min: Vec<T> = vec![zero.clone(); min_size];
    if predicate(&all_zero_min) {
        return all_zero_min;
    }

    // Try all-zero at current size
    let all_zero: Vec<T> = vec![from_order(0); current.len()];
    if predicate(&all_zero) {
        current = all_zero;
    }

    // Try deleting each element, starting from the back
    for i in (0..current.len()).rev() {
        if current.len() <= min_size {
            break;
        }
        let mut candidate = current.clone();
        candidate.remove(i);
        if predicate(&candidate) {
            current = candidate;
        }
    }

    // Try reordering
    current = shrink_ordering(&current, &mut predicate, &to_order);

    // Try minimizing each element
    for i in 0..current.len() {
        let val = to_order(&current[i]);
        let result = shrink_integer(val, |v| {
            let mut candidate = current.clone();
            candidate[i] = from_order(v);
            if predicate(&candidate) {
                current = candidate;
                true
            } else {
                false
            }
        });
        let _ = result;
    }

    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shrink_to_empty() {
        let result = shrink_collection(
            &[5u64, 3, 7],
            |_| true,
            |x| *x,
            |x| x,
            0,
        );
        assert!(result.is_empty());
    }

    #[test]
    fn test_shrink_to_min_size() {
        let result = shrink_collection(
            &[5u64, 3, 7, 2, 8],
            |v| v.len() >= 2,
            |x| *x,
            |x| x,
            0,
        );
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn test_shrink_elements() {
        let result = shrink_collection(
            &[100u64, 200, 300],
            |v| v.len() == 3 && v.iter().sum::<u64>() >= 10,
            |x| *x,
            |x| x,
            3,
        );
        assert_eq!(result.len(), 3);
        assert!(result.iter().sum::<u64>() >= 10);
        // Should minimize: most values should be 0, one should be 10
        assert!(result.iter().sum::<u64>() <= 100);
    }
}
