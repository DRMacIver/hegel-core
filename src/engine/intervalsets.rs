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
}
