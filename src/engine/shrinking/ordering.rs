//! Shrinker that tries to make a sequence more sorted.
//!
//! Will not change the length or contents, only reorders elements.

use crate::engine::junkdrawer::find_integer;

/// Shrink a sequence by trying to sort it.
///
/// Returns the most-sorted permutation that satisfies `predicate`.
/// The `key` function maps elements to their sort order.
pub fn shrink_ordering<T, F, K>(
    initial: &[T],
    mut predicate: F,
    key: K,
) -> Vec<T>
where
    T: Clone + PartialEq,
    F: FnMut(&[T]) -> bool,
    K: Fn(&T) -> u64,
{
    let mut current: Vec<T> = initial.to_vec();

    // Short circuit: try flat out sorting
    let mut sorted = current.clone();
    sorted.sort_by_key(|x| key(x));
    if predicate(&sorted) {
        return sorted;
    }

    // Sort contiguous regions
    let mut i = 0;
    while i + 1 < current.len() {
        let prefix: Vec<T> = current[..i].to_vec();
        let k = find_integer(|k| {
            if i + k as usize > current.len() {
                return false;
            }
            let mut candidate = prefix.clone();
            let mut region = current[i..i + k as usize].to_vec();
            region.sort_by_key(|x| key(x));
            candidate.extend(region);
            candidate.extend_from_slice(&current[i + k as usize..]);
            if predicate(&candidate) {
                current = candidate;
                true
            } else {
                false
            }
        });
        i += k as usize;
    }

    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_already_sorted() {
        let result = shrink_ordering(&[1, 2, 3], |_| true, |x| *x);
        assert_eq!(result, vec![1, 2, 3]);
    }

    #[test]
    fn test_reverse_sort() {
        let result = shrink_ordering(&[3, 2, 1], |_| true, |x| *x);
        assert_eq!(result, vec![1, 2, 3]);
    }

    #[test]
    fn test_partial_sort() {
        // Only accept if first element is 3
        let result = shrink_ordering(&[3, 2, 1], |v| v[0] == 3, |x| *x);
        // Can't fully sort (3 must stay first), but can sort the rest
        assert_eq!(result[0], 3);
    }
}
