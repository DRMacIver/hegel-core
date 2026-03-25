//! PyO3 bindings for IntervalSet.
//!
//! Exposes IntervalSet with the same interface as
//! hegel_hypothesis.internal.intervalsets.IntervalSet.

use pyo3::prelude::*;
use pyo3::types::PyModule;

use crate::engine::intervalsets::IntervalSet;

#[pyclass(name = "IntervalSet")]
#[derive(Clone)]
pub struct PyIntervalSet {
    inner: IntervalSet,
}

#[pymethods]
impl PyIntervalSet {
    #[new]
    fn new(intervals: Vec<(u32, u32)>) -> Self {
        Self {
            inner: IntervalSet::new(intervals),
        }
    }

    fn __len__(&self) -> usize {
        self.inner.len()
    }

    fn __getitem__(&self, i: isize) -> PyResult<u32> {
        let len = self.inner.len();
        let idx = if i < 0 {
            (len as isize + i) as usize
        } else {
            i as usize
        };
        if idx >= len {
            return Err(pyo3::exceptions::PyIndexError::new_err(format!(
                "index {i} out of range for IntervalSet of size {len}"
            )));
        }
        Ok(self.inner.get(idx))
    }

    fn __contains__(&self, elem: u32) -> bool {
        self.inner.contains(elem)
    }

    fn __repr__(&self) -> String {
        format!("IntervalSet({:?})", self.inner.intervals)
    }

    fn __eq__(&self, other: &PyIntervalSet) -> bool {
        self.inner == other.inner
    }

    fn __hash__(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.inner.hash(&mut hasher);
        hasher.finish()
    }

    fn index(&self, value: u32) -> PyResult<usize> {
        self.inner.index(value).ok_or_else(|| {
            pyo3::exceptions::PyValueError::new_err(format!("{value} is not in list"))
        })
    }

    fn index_above(&self, value: u32) -> usize {
        self.inner.index_above(value)
    }

    fn union(&self, other: &PyIntervalSet) -> PyIntervalSet {
        PyIntervalSet {
            inner: self.inner.union(&other.inner),
        }
    }

    fn difference(&self, other: &PyIntervalSet) -> PyIntervalSet {
        PyIntervalSet {
            inner: self.inner.difference(&other.inner),
        }
    }

    fn intersection(&self, other: &PyIntervalSet) -> PyIntervalSet {
        PyIntervalSet {
            inner: self.inner.intersection(&other.inner),
        }
    }

    fn __or__(&self, other: &PyIntervalSet) -> PyIntervalSet {
        self.union(other)
    }

    fn __sub__(&self, other: &PyIntervalSet) -> PyIntervalSet {
        self.difference(other)
    }

    fn __and__(&self, other: &PyIntervalSet) -> PyIntervalSet {
        self.intersection(other)
    }

    fn char_in_shrink_order(&self, i: usize) -> PyResult<String> {
        if i >= self.inner.len() {
            return Err(pyo3::exceptions::PyIndexError::new_err(format!(
                "index {i} out of range"
            )));
        }
        Ok(self.inner.char_in_shrink_order(i).to_string())
    }

    fn index_from_char_in_shrink_order(&self, c: &str) -> PyResult<usize> {
        if c.len() != 1 {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "expected single character",
            ));
        }
        let ch = c.chars().next().unwrap();
        Ok(self.inner.index_from_char_in_shrink_order(ch))
    }

    /// Python property: intervals as tuple of tuples.
    #[getter]
    fn intervals(&self) -> Vec<(u32, u32)> {
        self.inner.intervals.clone()
    }

    /// Python property: size (same as __len__).
    #[getter]
    fn size(&self) -> usize {
        self.inner.len()
    }

    /// Python property: offsets.
    #[getter]
    fn offsets(&self) -> Vec<usize> {
        // Reconstruct offsets from intervals
        let mut offsets = vec![0usize];
        for &(u, v) in &self.inner.intervals {
            let prev = *offsets.last().unwrap();
            offsets.push(prev + (v - u + 1) as usize);
        }
        offsets.pop(); // remove last (that's the size)
        offsets
    }
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyIntervalSet>()?;
    Ok(())
}
