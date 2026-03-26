//! Example database for persisting interesting test cases.
//!
//! Uses a directory to store examples as files, keyed by SHA-384 hash.
//! This allows reproducing failures across test runs.

use sha2::{Digest, Sha384};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Compute the SHA-384 hash of data, returning the hex string.
fn hash_bytes(data: &[u8]) -> String {
    let mut hasher = Sha384::new();
    hasher.update(data);
    let result = hasher.finalize();
    hex::encode(result)
}

/// Trait for example databases.
pub trait ExampleDatabase: Send + Sync {
    /// Fetch all stored values for the given key.
    fn fetch(&self, key: &[u8]) -> Vec<Vec<u8>>;

    /// Save a value under the given key.
    fn save(&self, key: &[u8], value: &[u8]);

    /// Delete a specific value from the given key.
    fn delete(&self, key: &[u8], value: &[u8]);

    /// Move a value from one key to another.
    fn move_value(&self, src: &[u8], dest: &[u8], value: &[u8]) {
        self.delete(src, value);
        self.save(dest, value);
    }
}

/// A directory-based example database.
///
/// Each key maps to a subdirectory (named by hash), and each value to a
/// file within that directory (also named by hash). Values are the raw
/// bytes of the example.
pub struct DirectoryBasedExampleDatabase {
    path: PathBuf,
}

impl DirectoryBasedExampleDatabase {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn key_path(&self, key: &[u8]) -> PathBuf {
        self.path.join(hash_bytes(key))
    }

    fn value_path(&self, key: &[u8], value: &[u8]) -> PathBuf {
        self.key_path(key).join(hash_bytes(value))
    }
}

impl ExampleDatabase for DirectoryBasedExampleDatabase {
    fn fetch(&self, key: &[u8]) -> Vec<Vec<u8>> {
        let kp = self.key_path(key);
        if !kp.is_dir() {
            return Vec::new();
        }

        let mut results = Vec::new();
        if let Ok(entries) = fs::read_dir(&kp) {
            for entry in entries.flatten() {
                if let Ok(data) = fs::read(entry.path()) {
                    results.push(data);
                }
            }
        }
        results
    }

    fn save(&self, key: &[u8], value: &[u8]) {
        let key_path = self.key_path(key);
        if fs::create_dir_all(&key_path).is_err() {
            return;
        }

        let path = self.value_path(key, value);
        if path.exists() {
            return;
        }

        // Write to a temp file first, then rename for atomicity
        let tmp_path = key_path.join(format!(".tmp-{}", hash_bytes(value)));
        if fs::write(&tmp_path, value).is_ok() {
            let _ = fs::rename(&tmp_path, &path);
            // Clean up temp file if rename failed
            let _ = fs::remove_file(&tmp_path);
        }
    }

    fn delete(&self, key: &[u8], value: &[u8]) {
        let _ = fs::remove_file(self.value_path(key, value));

        // Try to remove the key directory if it's now empty
        let _ = fs::remove_dir(self.key_path(key));
    }

    fn move_value(&self, src: &[u8], dest: &[u8], value: &[u8]) {
        if src == dest {
            self.save(src, value);
            return;
        }

        let src_path = self.value_path(src, value);
        let dest_path = self.value_path(dest, value);

        if let Some(parent) = dest_path.parent() {
            let _ = fs::create_dir_all(parent);
        }

        if fs::rename(&src_path, &dest_path).is_err() {
            self.delete(src, value);
            self.save(dest, value);
        }
    }
}

/// An in-memory example database, useful for testing.
pub struct InMemoryExampleDatabase {
    data: std::sync::Mutex<std::collections::HashMap<Vec<u8>, Vec<Vec<u8>>>>,
}

impl InMemoryExampleDatabase {
    pub fn new() -> Self {
        Self {
            data: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }
}

impl Default for InMemoryExampleDatabase {
    fn default() -> Self {
        Self::new()
    }
}

impl ExampleDatabase for InMemoryExampleDatabase {
    fn fetch(&self, key: &[u8]) -> Vec<Vec<u8>> {
        let data = self.data.lock().unwrap();
        data.get(key).cloned().unwrap_or_default()
    }

    fn save(&self, key: &[u8], value: &[u8]) {
        let mut data = self.data.lock().unwrap();
        let entry = data.entry(key.to_vec()).or_default();
        if !entry.contains(&value.to_vec()) {
            entry.push(value.to_vec());
        }
    }

    fn delete(&self, key: &[u8], value: &[u8]) {
        let mut data = self.data.lock().unwrap();
        if let Some(entry) = data.get_mut(key) {
            entry.retain(|v| v != value);
            if entry.is_empty() {
                data.remove(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_directory_db_save_and_fetch() {
        let dir = TempDir::new().unwrap();
        let db = DirectoryBasedExampleDatabase::new(dir.path());

        db.save(b"key1", b"value1");
        db.save(b"key1", b"value2");

        let fetched = db.fetch(b"key1");
        assert_eq!(fetched.len(), 2);
        assert!(fetched.contains(&b"value1".to_vec()));
        assert!(fetched.contains(&b"value2".to_vec()));
    }

    #[test]
    fn test_directory_db_delete() {
        let dir = TempDir::new().unwrap();
        let db = DirectoryBasedExampleDatabase::new(dir.path());

        db.save(b"key1", b"value1");
        db.save(b"key1", b"value2");
        db.delete(b"key1", b"value1");

        let fetched = db.fetch(b"key1");
        assert_eq!(fetched.len(), 1);
        assert_eq!(fetched[0], b"value2");
    }

    #[test]
    fn test_directory_db_fetch_empty() {
        let dir = TempDir::new().unwrap();
        let db = DirectoryBasedExampleDatabase::new(dir.path());

        let fetched = db.fetch(b"nonexistent");
        assert!(fetched.is_empty());
    }

    #[test]
    fn test_directory_db_idempotent_save() {
        let dir = TempDir::new().unwrap();
        let db = DirectoryBasedExampleDatabase::new(dir.path());

        db.save(b"key1", b"value1");
        db.save(b"key1", b"value1"); // duplicate

        let fetched = db.fetch(b"key1");
        assert_eq!(fetched.len(), 1);
    }

    #[test]
    fn test_in_memory_db() {
        let db = InMemoryExampleDatabase::new();

        db.save(b"key1", b"value1");
        db.save(b"key1", b"value2");

        let fetched = db.fetch(b"key1");
        assert_eq!(fetched.len(), 2);

        db.delete(b"key1", b"value1");
        let fetched = db.fetch(b"key1");
        assert_eq!(fetched.len(), 1);
    }

    #[test]
    fn test_in_memory_db_move() {
        let db = InMemoryExampleDatabase::new();

        db.save(b"src", b"value1");
        db.move_value(b"src", b"dest", b"value1");

        assert!(db.fetch(b"src").is_empty());
        assert_eq!(db.fetch(b"dest"), vec![b"value1".to_vec()]);
    }

    #[test]
    fn test_directory_db_path() {
        let dir = TempDir::new().unwrap();
        let db = DirectoryBasedExampleDatabase::new(dir.path());
        assert_eq!(db.path(), dir.path());
    }

    #[test]
    fn test_directory_db_move_value_same_key() {
        let dir = TempDir::new().unwrap();
        let db = DirectoryBasedExampleDatabase::new(dir.path());

        // move_value with src == dest should just save the value
        db.move_value(b"key1", b"key1", b"value1");
        let fetched = db.fetch(b"key1");
        assert_eq!(fetched.len(), 1);
        assert!(fetched.contains(&b"value1".to_vec()));
    }

    #[test]
    fn test_directory_db_move_value_different_keys() {
        let dir = TempDir::new().unwrap();
        let db = DirectoryBasedExampleDatabase::new(dir.path());

        db.save(b"src", b"value1");
        db.move_value(b"src", b"dest", b"value1");

        assert!(db.fetch(b"src").is_empty());
        let fetched = db.fetch(b"dest");
        assert_eq!(fetched.len(), 1);
        assert!(fetched.contains(&b"value1".to_vec()));
    }

    #[test]
    fn test_directory_db_move_value_nonexistent_falls_back_to_save() {
        let dir = TempDir::new().unwrap();
        let db = DirectoryBasedExampleDatabase::new(dir.path());

        // move_value when value doesn't exist at src: rename will fail,
        // falls back to delete (no-op) + save
        db.move_value(b"src", b"dest", b"value1");

        assert!(db.fetch(b"src").is_empty());
        let fetched = db.fetch(b"dest");
        assert_eq!(fetched.len(), 1);
        assert!(fetched.contains(&b"value1".to_vec()));
    }

    #[test]
    fn test_in_memory_db_default() {
        let db = InMemoryExampleDatabase::default();
        // A default database starts empty
        assert!(db.fetch(b"any_key").is_empty());
    }

    // Exercise the None branch of `if let Some(entry) = data.get_mut(key)` (line 169):
    // Calling delete on a key that was never saved should be a no-op.
    #[test]
    fn test_in_memory_db_delete_nonexistent_key() {
        let db = InMemoryExampleDatabase::new();
        // Deleting from a key that doesn't exist should not panic
        db.delete(b"nonexistent", b"value");
        assert!(db.fetch(b"nonexistent").is_empty());
    }

    // Exercise the Err branch of fs::read_dir in DirectoryDB::fetch (line 78):
    // When the key directory exists but fs::read fails, results should be empty.
    // We create the key directory then make it unreadable (on Unix).
    #[cfg(unix)]
    #[test]
    fn test_directory_db_fetch_unreadable_dir() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let db = DirectoryBasedExampleDatabase::new(dir.path());
        db.save(b"key1", b"value1");

        // Make the key directory unreadable
        let key_path = db.key_path(b"key1");
        let metadata = std::fs::metadata(&key_path).unwrap();
        let mut perms = metadata.permissions();
        perms.set_mode(0o000);
        std::fs::set_permissions(&key_path, perms).unwrap();

        // Fetch should return empty (can't read directory entries)
        let fetched = db.fetch(b"key1");
        assert!(fetched.is_empty());

        // Restore permissions for cleanup
        let mut perms2 = std::fs::metadata(&key_path).unwrap().permissions();
        perms2.set_mode(0o755);
        std::fs::set_permissions(&key_path, perms2).unwrap();
    }

    #[test]
    fn test_in_memory_db_delete_removes_key_when_empty() {
        let db = InMemoryExampleDatabase::new();

        db.save(b"key1", b"value1");
        // After deleting the only value, the key should be fully removed
        db.delete(b"key1", b"value1");

        // Fetch should return empty (key was removed from the map)
        assert!(db.fetch(b"key1").is_empty());
        // Saving a new value under the same key should work cleanly
        db.save(b"key1", b"value2");
        assert_eq!(db.fetch(b"key1"), vec![b"value2".to_vec()]);
    }

    #[test]
    fn test_directory_db_save_create_dir_fails() {
        // Point the database at a path whose parent is a file (not a dir),
        // so create_dir_all will fail. save() should silently return.
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("not_a_dir");
        std::fs::write(&file_path, b"I am a file").unwrap();
        // Use a path nested under the file — impossible to create as a dir
        let db = DirectoryBasedExampleDatabase::new(file_path.join("subdir"));
        // Should not panic; error is swallowed
        db.save(b"key1", b"value1");
        // fetch returns empty because the directory doesn't exist
        assert!(db.fetch(b"key1").is_empty());
    }
}
