//! IN-MEMORY STORAGE — the `in_memory` persistence mode's object store.
//!
//! A `BTreeMap` behind a lock: no durability, ordered listings, the same
//! key discipline as the POSIX backend (no empty, absolute or `..` keys).
//! What tests and `mode = "in_memory"` deployments put objects into.

use std::collections::BTreeMap;
use std::sync::Mutex;

use stor_ioc::PosixFsFlavor;

use crate::backend::{Storage, StorageError, StorageStats};

/// Objects held in this process.
#[derive(Debug, Default)]
pub struct MemStorage {
    objects: Mutex<BTreeMap<String, Vec<u8>>>,
    stats: Mutex<StorageStats>,
}

impl MemStorage {
    pub fn new() -> Self {
        Self::default()
    }

    /// How many objects it holds.
    pub fn len(&self) -> usize {
        self.map().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn map(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Vec<u8>>> {
        self.objects.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn bump(&self, f: impl FnOnce(&mut StorageStats)) {
        f(&mut self.stats.lock().unwrap_or_else(|p| p.into_inner()));
    }

    fn check(key: &str) -> Result<(), StorageError> {
        if key.is_empty() {
            return Err(StorageError::InvalidKey("empty key".into()));
        }
        if key.starts_with('/') {
            return Err(StorageError::InvalidKey(format!("absolute key: {key}")));
        }
        if key.split('/').any(|c| c == "..") {
            return Err(StorageError::InvalidKey(format!("contains ..: {key}")));
        }
        Ok(())
    }
}

impl Storage for MemStorage {
    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError> {
        Self::check(key)?;
        self.map().insert(key.to_string(), data.to_vec());
        let s = StorageStats { bytes_written: data.len() as u64, objects_written: 1, ..Default::default() };
        self.bump(|t| {
            t.bytes_written += s.bytes_written;
            t.objects_written += 1;
        });
        Ok(s)
    }
    fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        Self::check(key)?;
        let v = self.map().get(key).cloned();
        if let Some(b) = &v {
            self.bump(|t| {
                t.bytes_read += b.len() as u64;
                t.objects_read += 1;
            });
        }
        Ok(v)
    }
    fn get_object_range(&self, key: &str, offset: u64, len: u64) -> Result<Option<Vec<u8>>, StorageError> {
        Self::check(key)?;
        Ok(self.map().get(key).map(|b| {
            let start = (offset as usize).min(b.len());
            let end = start.saturating_add(len as usize).min(b.len());
            b[start..end].to_vec()
        }))
    }
    fn head_object(&self, key: &str) -> Result<bool, StorageError> {
        Self::check(key)?;
        Ok(self.map().contains_key(key))
    }
    fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        Self::check(key)?;
        self.map().remove(key).map(|_| ()).ok_or_else(|| StorageError::NotFound(key.to_string()))
    }
    fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        Ok(self.map().range(prefix.to_string()..).take_while(|(k, _)| k.starts_with(prefix)).map(|(k, _)| k.clone()).collect())
    }
    fn flavor(&self) -> PosixFsFlavor {
        PosixFsFlavor::Generic
    }
    fn stats(&self) -> StorageStats {
        *self.stats.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_list_delete() {
        let m = MemStorage::new();
        m.put_object("a/1", b"one").unwrap();
        m.put_object("a/2", b"two").unwrap();
        m.put_object("b/1", b"x").unwrap();
        assert_eq!(m.get_object("a/2").unwrap().as_deref(), Some(&b"two"[..]));
        assert_eq!(m.get_object_range("a/1", 1, 9).unwrap().as_deref(), Some(&b"ne"[..]));
        assert_eq!(m.list_prefix("a/").unwrap(), ["a/1", "a/2"]);
        m.delete_object("a/1").unwrap();
        assert!(matches!(m.delete_object("a/1"), Err(StorageError::NotFound(_))));
        assert_eq!(m.len(), 2);
        assert_eq!(m.stats().objects_written, 3);
    }

    #[test]
    fn key_discipline_matches_posix() {
        let m = MemStorage::new();
        for k in ["", "/abs", "a/../b"] {
            assert!(matches!(m.put_object(k, b"x"), Err(StorageError::InvalidKey(_))), "{k:?}");
        }
        assert!(m.put_object("notes..txt", b"x").is_ok());
    }
}
