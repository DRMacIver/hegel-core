//! Miscellaneous useful utilities for the engine.

/// Finds a (hopefully large) integer n such that f(n) is true and f(n+1) is false.
///
/// f(0) is assumed to be true and will not be checked. Uses a linear scan
/// for small values, then exponential probe + binary search for larger ones.
pub fn find_integer<F: FnMut(u64) -> bool>(mut f: F) -> u64 {
    // Linear scan for small values (0..5)
    for i in 1..5 {
        if !f(i) {
            return i - 1;
        }
    }

    // Exponential probe upwards
    let mut lo: u64 = 4;
    let mut hi: u64 = 5;
    while f(hi) {
        lo = hi;
        hi = hi.saturating_mul(2);
        if hi == lo {
            // overflow protection
            return lo;
        }
    }

    // Binary search
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        if f(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Binary search in [lo, hi) to find n such that f(n) == f(lo) but f(n+1) != f(lo).
pub fn binary_search<F: FnMut(u64) -> bool>(lo: u64, hi: u64, mut f: F) -> u64 {
    let reference = f(lo);
    let mut lo = lo;
    let mut hi = hi;
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        if f(mid) == reference {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Substitute multiple replacement values into a slice.
///
/// Replacements is a list of (start, end, values) triples. They must be
/// non-overlapping and in order.
pub fn replace_all<T: Clone>(
    ls: &[T],
    replacements: &[(usize, usize, Vec<T>)],
) -> Vec<T> {
    let mut result = Vec::new();
    let mut prev = 0;
    for (u, v, r) in replacements {
        result.extend_from_slice(&ls[prev..*u]);
        result.extend_from_slice(r);
        prev = *v;
    }
    result.extend_from_slice(&ls[prev..]);
    result
}

/// Check if sequence `ls` starts with `prefix`.
pub fn starts_with<T: PartialEq>(ls: &[T], prefix: &[T]) -> bool {
    ls.len() >= prefix.len() && ls[..prefix.len()] == *prefix
}

/// Check if sequence `ls` ends with `suffix`.
pub fn ends_with<T: PartialEq>(ls: &[T], suffix: &[T]) -> bool {
    ls.len() >= suffix.len() && ls[ls.len() - suffix.len()..] == *suffix
}

/// Number of bytes required to represent an n-bit number.
pub fn bits_to_bytes(n: usize) -> usize {
    (n + 7) >> 3
}

/// A "copy" of a sequence that works by inserting a mask in front of the
/// underlying data, allowing mutation without changing the original.
/// Effectively O(1) clone of a Vec.
pub struct LazySequenceCopy<T: Clone> {
    values: Vec<T>,
    mask: Option<std::collections::HashMap<usize, T>>,
    popped: Vec<usize>, // sorted list of popped underlying indices
}

impl<T: Clone> LazySequenceCopy<T> {
    pub fn new(values: &[T]) -> Self {
        Self {
            values: values.to_vec(),
            mask: None,
            popped: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.values.len() - self.popped.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn underlying_index(&self, mut i: usize) -> usize {
        for &popped_idx in &self.popped {
            if popped_idx > i {
                break;
            }
            i += 1;
        }
        i
    }

    pub fn get(&self, i: usize) -> &T {
        let idx = self.underlying_index(i);
        if let Some(mask) = &self.mask {
            if let Some(v) = mask.get(&idx) {
                return v;
            }
        }
        &self.values[idx]
    }

    pub fn set(&mut self, i: usize, v: T) {
        let idx = self.underlying_index(i);
        self.mask.get_or_insert_with(std::collections::HashMap::new).insert(idx, v);
    }

    pub fn pop(&mut self, i: usize) -> T {
        assert!(!self.is_empty());
        let idx = self.underlying_index(i);
        let v = if let Some(mask) = &mut self.mask {
            mask.remove(&idx)
        } else {
            None
        };
        let v = v.unwrap_or_else(|| self.values[idx].clone());

        // Insert into sorted position
        match self.popped.binary_search(&idx) {
            Ok(_) => unreachable!("index already popped: binary_search found duplicate in sorted vec"),
            Err(pos) => self.popped.insert(pos, idx),
        }
        v
    }

    pub fn swap(&mut self, i: usize, j: usize) {
        if i == j {
            return;
        }
        let a = self.get(i).clone();
        let b = self.get(j).clone();
        self.set(i, b);
        self.set(j, a);
    }
}

impl<T: Clone> std::ops::Index<usize> for LazySequenceCopy<T> {
    type Output = T;
    fn index(&self, i: usize) -> &T {
        self.get(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_integer_zero() {
        assert_eq!(find_integer(|_| false), 0);
    }

    #[test]
    fn test_find_integer_small() {
        assert_eq!(find_integer(|n| n <= 3), 3);
    }

    #[test]
    fn test_find_integer_large() {
        assert_eq!(find_integer(|n| n <= 1000), 1000);
    }

    #[test]
    fn test_find_integer_power_of_two() {
        assert_eq!(find_integer(|n| n <= 1024), 1024);
    }

    #[test]
    fn test_replace_all_empty() {
        let v = vec![1, 2, 3, 4, 5];
        assert_eq!(replace_all(&v, &[]), v);
    }

    #[test]
    fn test_replace_all_single() {
        let v = vec![1, 2, 3, 4, 5];
        assert_eq!(replace_all(&v, &[(1, 3, vec![9])]), vec![1, 9, 4, 5]);
    }

    #[test]
    fn test_replace_all_multiple() {
        let v = vec![1, 2, 3, 4, 5];
        assert_eq!(
            replace_all(&v, &[(0, 1, vec![10]), (3, 5, vec![40, 50])]),
            vec![10, 2, 3, 40, 50]
        );
    }

    #[test]
    fn test_starts_with() {
        assert!(starts_with(&[1, 2, 3], &[1, 2]));
        assert!(!starts_with(&[1, 2, 3], &[2, 3]));
        assert!(starts_with(&[1, 2, 3], &[]));
        assert!(!starts_with(&[1], &[1, 2]));
    }

    #[test]
    fn test_ends_with() {
        assert!(ends_with(&[1, 2, 3], &[2, 3]));
        assert!(!ends_with(&[1, 2, 3], &[1, 2]));
        assert!(ends_with(&[1, 2, 3], &[]));
    }

    #[test]
    fn test_bits_to_bytes() {
        assert_eq!(bits_to_bytes(0), 0);
        assert_eq!(bits_to_bytes(1), 1);
        assert_eq!(bits_to_bytes(8), 1);
        assert_eq!(bits_to_bytes(9), 2);
        assert_eq!(bits_to_bytes(64), 8);
    }

    #[test]
    fn test_lazy_sequence_copy() {
        let data = vec![1, 2, 3, 4, 5];
        let mut copy = LazySequenceCopy::new(&data);
        assert_eq!(copy.len(), 5);
        assert_eq!(*copy.get(0), 1);
        assert_eq!(*copy.get(4), 5);

        copy.set(2, 99);
        assert_eq!(*copy.get(2), 99);
        // Original unchanged conceptually (we cloned into LazySequenceCopy)
    }

    #[test]
    fn test_lazy_sequence_pop() {
        let data = vec![1, 2, 3, 4, 5];
        let mut copy = LazySequenceCopy::new(&data);
        let v = copy.pop(2); // pop index 2 (value 3)
        assert_eq!(v, 3);
        assert_eq!(copy.len(), 4);
        assert_eq!(*copy.get(0), 1);
        assert_eq!(*copy.get(1), 2);
        assert_eq!(*copy.get(2), 4); // shifted
        assert_eq!(*copy.get(3), 5);
    }

    #[test]
    fn test_lazy_sequence_swap() {
        let data = vec![1, 2, 3];
        let mut copy = LazySequenceCopy::new(&data);
        copy.swap(0, 2);
        assert_eq!(*copy.get(0), 3);
        assert_eq!(*copy.get(2), 1);
        assert_eq!(*copy.get(1), 2);
    }

    // Line 23: overflow protection — find_integer when f is always true hits saturating_mul ceiling
    #[test]
    fn test_find_integer_always_true_hits_overflow() {
        // f always returns true, so exponential probe keeps doubling until saturating_mul
        // returns the same value (u64::MAX), triggering the overflow protection return.
        let result = find_integer(|_| true);
        // The result should be u64::MAX or the last lo before overflow.
        assert!(result > 0);
    }

    // Lines 40-53: binary_search function
    #[test]
    fn test_binary_search_finds_boundary() {
        // f(n) == true for n < 10, false for n >= 10; reference = f(5) = true
        let result = binary_search(5, 20, |n| n < 10);
        assert_eq!(result, 9);
    }

    #[test]
    fn test_binary_search_reference_false() {
        // f(n) == false for n >= 10, true for n < 10; reference = f(15) = false
        let result = binary_search(15, 25, |n| n < 10);
        assert_eq!(result, 24);
    }

    #[test]
    fn test_binary_search_adjacent() {
        // lo + 1 == hi, loop body never executes, returns lo immediately
        let result = binary_search(5, 6, |n| n < 10);
        assert_eq!(result, 5);
    }

    // Line 144: pop when the value has been masked (set) via `set`
    #[test]
    fn test_lazy_sequence_pop_masked_value() {
        let data = vec![1, 2, 3, 4, 5];
        let mut copy = LazySequenceCopy::new(&data);
        copy.set(2, 99); // put 99 into the mask at logical index 2
        let v = copy.pop(2); // should remove and return the masked value 99
        assert_eq!(v, 99);
        assert_eq!(copy.len(), 4);
        // logical index 2 now maps to what was index 3 (value 4)
        assert_eq!(*copy.get(2), 4);
    }

    // Line 152: the "index already popped" panic is a defensive assertion inside the
    // binary_search Ok branch of pop(). It is not reachable through the public API because
    // popped logical indices no longer exist in the logical sequence. The assertion on
    // line 141 (!self.is_empty()) fires before any possibility of a double-pop via public
    // calls. We cover the reachable panic (is_empty assertion) to document that behaviour.
    #[test]
    #[should_panic(expected = "assertion failed: !self.is_empty()")]
    fn test_lazy_sequence_pop_empty_panics() {
        let mut copy = LazySequenceCopy::<u32>::new(&[]);
        copy.pop(0);
    }

    // Line 160: swap with i == j is a no-op (early return)
    #[test]
    fn test_lazy_sequence_swap_same_index() {
        let data = vec![10, 20, 30];
        let mut copy = LazySequenceCopy::new(&data);
        copy.swap(1, 1); // should return early without changing anything
        assert_eq!(*copy.get(0), 10);
        assert_eq!(*copy.get(1), 20);
        assert_eq!(*copy.get(2), 30);
    }

    // Lines 171-173: Index trait impl
    #[test]
    fn test_lazy_sequence_index_operator() {
        let data = vec![7, 8, 9];
        let mut copy = LazySequenceCopy::new(&data);
        assert_eq!(copy[0], 7);
        assert_eq!(copy[2], 9);
        copy.set(1, 42);
        assert_eq!(copy[1], 42);
    }
}
