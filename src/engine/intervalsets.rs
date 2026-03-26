//! A compact representation of a set of integer intervals.
//!
//! Used to represent sets of valid codepoints for string generation.

/// A set of non-overlapping `(start, end)` intervals (inclusive on both ends).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IntervalSet {
    /// Sorted, non-overlapping intervals.
    pub intervals: Vec<(u32, u32)>,
    /// Prefix sums of interval sizes, for O(log n) indexing.
    offsets: Vec<usize>,
    /// Total number of values in the set.
    size: usize,
    /// Precomputed indices for shrink ordering.
    idx_of_zero: usize,
    idx_of_z_upper: usize,
}

impl IntervalSet {
    pub fn new(intervals: Vec<(u32, u32)>) -> Self {
        let mut offsets = vec![0usize];
        for &(u, v) in &intervals {
            let prev = *offsets.last().unwrap();
            offsets.push(prev + (v - u + 1) as usize);
        }
        let size = offsets.pop().unwrap();

        let result = Self {
            intervals,
            offsets,
            size,
            idx_of_zero: 0,
            idx_of_z_upper: 0,
        };

        let idx_of_zero = result.index_above(b'0' as u32);
        let idx_of_z_upper = result.index_above(b'Z' as u32).min(result.len().saturating_sub(1));

        Self {
            idx_of_zero,
            idx_of_z_upper,
            ..result
        }
    }

    /// Number of values in the set.
    pub fn len(&self) -> usize {
        self.size
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Get the i-th value in the set (0-indexed).
    pub fn get(&self, i: usize) -> u32 {
        assert!(i < self.size, "Index {i} out of range [0, {})", self.size);

        // Binary search for the interval containing index i
        let mut j = self.intervals.len() - 1;
        if self.offsets[j] > i {
            let mut lo = 0;
            let mut hi = j;
            while lo + 1 < hi {
                let mid = (lo + hi) / 2;
                if self.offsets[mid] <= i {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            j = lo;
        }
        let t = i - self.offsets[j];
        let (u, v) = self.intervals[j];
        let r = u + t as u32;
        assert!(r <= v);
        r
    }

    /// Check if a value is in the set.
    pub fn contains(&self, value: u32) -> bool {
        self.intervals
            .iter()
            .any(|&(start, end)| start <= value && value <= end)
    }

    /// Find the index of `value` in the set.
    pub fn index(&self, value: u32) -> Option<usize> {
        for (offset, &(u, v)) in self.offsets.iter().zip(&self.intervals) {
            if value < u {
                return None;
            }
            if value <= v {
                return Some(offset + (value - u) as usize);
            }
        }
        None
    }

    /// Find the index of the first value >= `value`, or `len()` if none.
    pub fn index_above(&self, value: u32) -> usize {
        for (offset, &(u, v)) in self.offsets.iter().zip(&self.intervals) {
            if u >= value {
                return *offset;
            }
            if value <= v {
                return offset + (value - u) as usize;
            }
        }
        self.size
    }

    /// Union of two interval sets.
    pub fn union(&self, other: &IntervalSet) -> IntervalSet {
        if self.intervals.is_empty() {
            return other.clone();
        }
        if other.intervals.is_empty() {
            return self.clone();
        }

        let mut all: Vec<(u32, u32)> = self
            .intervals
            .iter()
            .chain(other.intervals.iter())
            .copied()
            .collect();
        all.sort();

        let mut result = vec![all[0]];
        for &(u, v) in &all[1..] {
            let (a, b) = result.last_mut().unwrap();
            if u <= *b + 1 {
                *b = v.max(*b);
            } else {
                result.push((u, v));
            }
        }
        IntervalSet::new(result)
    }

    /// Difference: values in self but not in other.
    pub fn difference(&self, other: &IntervalSet) -> IntervalSet {
        if other.intervals.is_empty() {
            return self.clone();
        }

        let mut x: Vec<[u32; 2]> = self.intervals.iter().map(|&(a, b)| [a, b]).collect();
        let y = &other.intervals;
        let mut i = 0;
        let mut j = 0;
        let mut result = Vec::new();

        while i < x.len() && j < y.len() {
            let [xl, xr] = x[i];
            let (yl, yr) = y[j];

            if yr < xl {
                j += 1;
            } else if yl > xr {
                result.push((xl, xr));
                i += 1;
            } else if yl <= xl {
                if yr >= xr {
                    i += 1;
                } else {
                    x[i][0] = yr + 1;
                    j += 1;
                }
            } else {
                result.push((xl, yl - 1));
                if yr + 1 <= xr {
                    x[i][0] = yr + 1;
                    j += 1;
                } else {
                    i += 1;
                }
            }
        }
        for k in i..x.len() {
            result.push((x[k][0], x[k][1]));
        }
        IntervalSet::new(result)
    }

    /// Intersection of two interval sets.
    pub fn intersection(&self, other: &IntervalSet) -> IntervalSet {
        let mut result = Vec::new();
        let mut i = 0;
        let mut j = 0;
        while i < self.intervals.len() && j < other.intervals.len() {
            let (u, v) = self.intervals[i];
            let (uu, vv) = other.intervals[j];
            if u > vv {
                j += 1;
            } else if uu > v {
                i += 1;
            } else {
                result.push((u.max(uu), v.min(vv)));
                if v < vv {
                    i += 1;
                } else {
                    j += 1;
                }
            }
        }
        IntervalSet::new(result)
    }

    /// Get a character by index using shrink-friendly ordering.
    ///
    /// Reorders so that '0'..'Z' come first, making ASCII characters
    /// appear as simpler values during shrinking.
    pub fn char_in_shrink_order(&self, i: usize) -> char {
        let i = self.shrink_order_to_index(i);
        char::from_u32(self.get(i)).expect("invalid codepoint")
    }

    /// Convert a character to its index in shrink order.
    pub fn index_from_char_in_shrink_order(&self, c: char) -> usize {
        let i = self.index(c as u32).expect("char not in interval set");
        self.index_to_shrink_order(i)
    }

    fn shrink_order_to_index(&self, mut i: usize) -> usize {
        if i <= self.idx_of_z_upper {
            let n = self.idx_of_z_upper - self.idx_of_zero;
            if i <= n {
                i += self.idx_of_zero;
            } else {
                i = self.idx_of_zero - (i - n);
            }
        }
        i
    }

    fn index_to_shrink_order(&self, mut i: usize) -> usize {
        if i <= self.idx_of_z_upper {
            let n = self.idx_of_z_upper - self.idx_of_zero;
            if self.idx_of_zero <= i && i <= self.idx_of_z_upper {
                i -= self.idx_of_zero;
            } else {
                i = self.idx_of_zero - i + n;
            }
        }
        i
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic() {
        let s = IntervalSet::new(vec![(1, 5), (10, 15)]);
        assert_eq!(s.len(), 11); // 5 + 6
        assert!(s.contains(1));
        assert!(s.contains(5));
        assert!(!s.contains(6));
        assert!(s.contains(10));
        assert!(s.contains(15));
        assert!(!s.contains(0));
    }

    #[test]
    fn test_get() {
        let s = IntervalSet::new(vec![(1, 3), (10, 12)]);
        assert_eq!(s.get(0), 1);
        assert_eq!(s.get(1), 2);
        assert_eq!(s.get(2), 3);
        assert_eq!(s.get(3), 10);
        assert_eq!(s.get(4), 11);
        assert_eq!(s.get(5), 12);
    }

    #[test]
    fn test_index() {
        let s = IntervalSet::new(vec![(1, 3), (10, 12)]);
        assert_eq!(s.index(1), Some(0));
        assert_eq!(s.index(3), Some(2));
        assert_eq!(s.index(10), Some(3));
        assert_eq!(s.index(5), None);
    }

    #[test]
    fn test_union() {
        let a = IntervalSet::new(vec![(1, 5)]);
        let b = IntervalSet::new(vec![(3, 10)]);
        let u = a.union(&b);
        assert_eq!(u.intervals, vec![(1, 10)]);
    }

    #[test]
    fn test_union_disjoint() {
        let a = IntervalSet::new(vec![(1, 3)]);
        let b = IntervalSet::new(vec![(10, 12)]);
        let u = a.union(&b);
        assert_eq!(u.intervals, vec![(1, 3), (10, 12)]);
    }

    #[test]
    fn test_union_adjacent() {
        let a = IntervalSet::new(vec![(1, 5)]);
        let b = IntervalSet::new(vec![(6, 10)]);
        let u = a.union(&b);
        assert_eq!(u.intervals, vec![(1, 10)]);
    }

    #[test]
    fn test_difference() {
        let a = IntervalSet::new(vec![(1, 10)]);
        let b = IntervalSet::new(vec![(3, 5)]);
        let d = a.difference(&b);
        assert_eq!(d.intervals, vec![(1, 2), (6, 10)]);
    }

    #[test]
    fn test_intersection() {
        let a = IntervalSet::new(vec![(1, 10)]);
        let b = IntervalSet::new(vec![(5, 15)]);
        let i = a.intersection(&b);
        assert_eq!(i.intervals, vec![(5, 10)]);
    }

    #[test]
    fn test_shrink_order_ascii() {
        // Full ASCII printable range
        let s = IntervalSet::new(vec![(32, 126)]);
        // '0' should be first in shrink order
        let c = s.char_in_shrink_order(0);
        assert_eq!(c, '0');
    }

    // --- Lines 65-70: binary search in get() with many intervals ---
    #[test]
    fn test_get_binary_search_multi_interval() {
        // Need enough intervals that binary search mid path is exercised.
        // With 3+ intervals, the binary search will have lo+1 < hi and hit the mid branch.
        let s = IntervalSet::new(vec![(0, 0), (10, 10), (20, 20), (30, 30)]);
        assert_eq!(s.get(0), 0);
        assert_eq!(s.get(1), 10);
        assert_eq!(s.get(2), 20);
        assert_eq!(s.get(3), 30);
    }

    // --- Line 98: index() returns None when value is past all intervals ---
    #[test]
    fn test_index_past_all_intervals() {
        let s = IntervalSet::new(vec![(1, 5), (10, 15)]);
        // 100 is past all intervals; loop exhausts without returning
        assert_eq!(s.index(100), None);
    }

    // --- Line 105: index_above() when interval start >= value ---
    #[test]
    fn test_index_above_interval_start_at_or_above_value() {
        let s = IntervalSet::new(vec![(10, 20), (30, 40)]);
        // value=5 is below the first interval start (10 >= 5), so returns offset 0
        assert_eq!(s.index_above(5), 0);
        // value=10 exactly: u >= value is 10 >= 10 = true, returns offset 0
        assert_eq!(s.index_above(10), 0);
        // value=25 is between intervals: 10 < 25, 25 > 20 skip; 30 >= 25, returns offset of second interval
        assert_eq!(s.index_above(25), 11); // second interval starts at offset 11 (11 values in first)
    }

    // --- Line 117: union() when self is empty ---
    #[test]
    fn test_union_self_empty() {
        let empty = IntervalSet::new(vec![]);
        let b = IntervalSet::new(vec![(1, 5)]);
        let u = empty.union(&b);
        assert_eq!(u.intervals, vec![(1, 5)]);
    }

    // --- Line 120: union() when other is empty ---
    #[test]
    fn test_union_other_empty() {
        let a = IntervalSet::new(vec![(1, 5)]);
        let empty = IntervalSet::new(vec![]);
        let u = a.union(&empty);
        assert_eq!(u.intervals, vec![(1, 5)]);
    }

    // --- Line 146: difference() when other is empty ---
    #[test]
    fn test_difference_other_empty() {
        let a = IntervalSet::new(vec![(1, 10)]);
        let empty = IntervalSet::new(vec![]);
        let d = a.difference(&empty);
        assert_eq!(d.intervals, vec![(1, 10)]);
    }

    // --- Line 160: difference() yr < xl → j += 1 ---
    #[test]
    fn test_difference_subtractor_before_interval() {
        // y interval (1,2) is entirely before x interval (5,10): yr=2 < xl=5, so j increments
        let a = IntervalSet::new(vec![(5, 10)]);
        let b = IntervalSet::new(vec![(1, 2), (6, 7)]);
        let d = a.difference(&b);
        assert_eq!(d.intervals, vec![(5, 5), (8, 10)]);
    }

    // --- Line 162: difference() yl > xr → push and i += 1 ---
    #[test]
    fn test_difference_subtractor_after_interval() {
        // y interval (20,30) is entirely after x interval (5,10): yl=20 > xr=10
        let a = IntervalSet::new(vec![(5, 10)]);
        let b = IntervalSet::new(vec![(20, 30)]);
        let d = a.difference(&b);
        assert_eq!(d.intervals, vec![(5, 10)]);
    }

    // --- Lines 164-169: difference() yl <= xl, yr >= xr → i += 1 (entire x consumed) ---
    #[test]
    fn test_difference_subtractor_covers_entire_interval() {
        // y (3,12) covers all of x (5,10): yl=3 <= xl=5, yr=12 >= xr=10 → i+=1
        let a = IntervalSet::new(vec![(5, 10)]);
        let b = IntervalSet::new(vec![(3, 12)]);
        let d = a.difference(&b);
        assert_eq!(d.intervals, vec![]);
    }

    // --- Lines 167-169: difference() yl <= xl, yr < xr → trim left of x, j += 1 ---
    #[test]
    fn test_difference_subtractor_trims_left() {
        // y (3,7) overlaps left of x (5,10): yl=3<=xl=5, yr=7 < xr=10 → x[0]=[8,10], j+=1
        let a = IntervalSet::new(vec![(5, 10)]);
        let b = IntervalSet::new(vec![(3, 7)]);
        let d = a.difference(&b);
        assert_eq!(d.intervals, vec![(8, 10)]);
    }

    // --- Lines 172, 177-178: difference() yl > xl, yr+1 > xr → push left part, i += 1 ---
    #[test]
    fn test_difference_subtractor_trims_right() {
        // y (8,15) overlaps right of x (5,10): yl=8>xl=5, yr=15>=xr=10 → push (5,7), i+=1
        let a = IntervalSet::new(vec![(5, 10)]);
        let b = IntervalSet::new(vec![(8, 15)]);
        let d = a.difference(&b);
        assert_eq!(d.intervals, vec![(5, 7)]);
    }

    // --- Lines 172-176: difference() yl > xl, yr+1 <= xr → push left part, trim x, j += 1 ---
    #[test]
    fn test_difference_subtractor_splits_interval() {
        // This is covered by test_difference already, but explicitly verify the split path
        let a = IntervalSet::new(vec![(1, 20)]);
        let b = IntervalSet::new(vec![(5, 10)]);
        let d = a.difference(&b);
        assert_eq!(d.intervals, vec![(1, 4), (11, 20)]);
    }

    // --- Lines 196, 198-199, 204-205: intersection() branches ---
    #[test]
    fn test_intersection_self_interval_past_other() {
        // u > vv: self interval starts past end of other interval → j += 1 (line 196)
        let a = IntervalSet::new(vec![(20, 30)]);
        let b = IntervalSet::new(vec![(1, 5), (25, 35)]);
        let i = a.intersection(&b);
        assert_eq!(i.intervals, vec![(25, 30)]);
    }

    #[test]
    fn test_intersection_other_interval_past_self() {
        // uu > v: other interval starts past end of self interval → i += 1 (line 198-199)
        let a = IntervalSet::new(vec![(1, 5), (20, 30)]);
        let b = IntervalSet::new(vec![(10, 25)]);
        let i = a.intersection(&b);
        assert_eq!(i.intervals, vec![(20, 25)]);
    }

    #[test]
    fn test_intersection_advance_j_when_v_ge_vv() {
        // overlap with v >= vv: push intersection, j += 1 (lines 204-205)
        let a = IntervalSet::new(vec![(1, 20)]);
        let b = IntervalSet::new(vec![(5, 10), (15, 18)]);
        let i = a.intersection(&b);
        assert_eq!(i.intervals, vec![(5, 10), (15, 18)]);
    }

    // --- Lines 221-224: index_from_char_in_shrink_order ---
    #[test]
    fn test_index_from_char_in_shrink_order_roundtrip() {
        let s = IntervalSet::new(vec![(32, 126)]);
        // '0' should be at shrink order index 0
        let idx = s.index_from_char_in_shrink_order('0');
        assert_eq!(idx, 0);
        // roundtrip: char_in_shrink_order(index_from_char_in_shrink_order(c)) == c
        for c in ['0', 'Z', 'a', ' ', '~'] {
            let i = s.index_from_char_in_shrink_order(c);
            assert_eq!(s.char_in_shrink_order(i), c);
        }
    }

    // --- Lines 238-248: index_to_shrink_order() ---
    #[test]
    fn test_index_to_shrink_order_past_z_upper() {
        // An index past idx_of_z_upper should be returned unchanged (line 239 condition false)
        let s = IntervalSet::new(vec![(32, 126)]);
        // idx_of_z_upper is the index of 'Z' (90 - 32 = 58)
        // Any index > 58 should pass through unchanged
        let idx_z_upper = s.idx_of_z_upper;
        let past = idx_z_upper + 1;
        // index_to_shrink_order is private; test via the public roundtrip
        let c = s.char_in_shrink_order(past);
        let back = s.index_from_char_in_shrink_order(c);
        assert_eq!(back, past);
    }

    #[test]
    fn test_index_to_shrink_order_before_idx_of_zero() {
        // i <= idx_of_z_upper but i < idx_of_zero → hits the else branch (line 243-245)
        let s = IntervalSet::new(vec![(32, 126)]);
        // idx_of_zero is index of '0' = 48 - 32 = 16
        // idx_of_z_upper is index of 'Z' = 90 - 32 = 58
        // An index between 0 and 15 is <= idx_of_z_upper but < idx_of_zero
        // In shrink order, index 0 maps to '0' (idx_of_zero=16), so shrink index 17 maps
        // to something before '0'. Let's verify the else branch by using the roundtrip.
        let idx_of_zero = s.idx_of_zero;
        // shrink_order_to_index for i=idx_of_zero+1 gives idx_of_zero+1 (the '1' char)
        // For i > n (where n = idx_of_z_upper - idx_of_zero), we get the else branch in
        // shrink_order_to_index, which maps to before idx_of_zero.
        // The reverse (index_to_shrink_order) for those indices should hit the else branch.
        // Test with index 5 (which is 5 < idx_of_zero=16, so hits else in index_to_shrink_order)
        let raw_index = 5usize; // before idx_of_zero
        assert!(raw_index < idx_of_zero);
        let c = s.get(raw_index as usize);
        let ch = char::from_u32(c).unwrap();
        let shrink_idx = s.index_from_char_in_shrink_order(ch);
        // roundtrip back
        assert_eq!(s.char_in_shrink_order(shrink_idx), ch);
    }
}
