//! PyO3 bindings for the database module.
//!
//! Exposes a Rust-backed DirectoryBasedExampleDatabase that inherits from
//! the Python ExampleDatabase ABC, so it passes isinstance checks and
//! works with Hypothesis settings validation.

use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyModule};

use crate::engine::database::{DirectoryBasedExampleDatabase, ExampleDatabase};

/// Low-level Rust database implementation.
#[pyclass(name = "_RustDirectoryDB")]
pub struct PyRustDirectoryDB {
    inner: DirectoryBasedExampleDatabase,
}

#[pymethods]
impl PyRustDirectoryDB {
    #[new]
    fn new(path: &str) -> Self {
        Self {
            inner: DirectoryBasedExampleDatabase::new(path),
        }
    }

    fn fetch(&self, py: Python<'_>, key: &[u8]) -> PyResult<Vec<Py<PyBytes>>> {
        let results = self.inner.fetch(key);
        Ok(results
            .into_iter()
            .map(|v| PyBytes::new(py, &v).unbind())
            .collect())
    }

    fn save(&self, key: &[u8], value: &[u8]) -> PyResult<()> {
        self.inner.save(key, value);
        Ok(())
    }

    fn delete(&self, key: &[u8], value: &[u8]) -> PyResult<()> {
        self.inner.delete(key, value);
        Ok(())
    }

    fn move_value(&self, src: &[u8], dest: &[u8], value: &[u8]) -> PyResult<()> {
        self.inner.move_value(src, dest, value);
        Ok(())
    }
}

/// Register database classes. Creates a Python wrapper class that inherits
/// from the Hypothesis ExampleDatabase ABC and delegates to the Rust impl.
pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyRustDirectoryDB>()?;

    let py = m.py();

    // Create a proper Python subclass of ExampleDatabase that delegates to Rust.
    // This is necessary because Hypothesis settings validates:
    //   isinstance(database, ExampleDatabase)
    let code = c"
from hegel_hypothesis.database import ExampleDatabase as _ExampleDatabase

class DirectoryBasedExampleDatabase(_ExampleDatabase):
    '''Directory-based example database backed by Rust implementation.'''
    def __init__(self, path):
        super().__init__()
        from pathlib import Path
        from hegel_core_rs import _RustDirectoryDB
        self.path = Path(path)
        self._rust = _RustDirectoryDB(str(path))

    def fetch(self, key):
        return self._rust.fetch(key)

    def save(self, key, value):
        self._rust.save(key, value)

    def delete(self, key, value):
        self._rust.delete(key, value)

    def move(self, src, dest, value):
        self._rust.move_value(src, dest, value)

    def __repr__(self):
        return f'DirectoryBasedExampleDatabase({self.path!r})'

    def __eq__(self, other):
        return isinstance(other, DirectoryBasedExampleDatabase) and self.path == other.path
";

    let globals = py
        .import("__main__")?
        .getattr("__dict__")?
        .downcast_into::<pyo3::types::PyDict>()?;
    py.run(code, Some(&globals), None)?;
    let cls = globals
        .get_item("DirectoryBasedExampleDatabase")?
        .unwrap();
    m.add("DirectoryBasedExampleDatabase", cls)?;
    // Clean up __main__ namespace
    let _ = globals.del_item("DirectoryBasedExampleDatabase");
    let _ = globals.del_item("_ExampleDatabase");

    Ok(())
}
