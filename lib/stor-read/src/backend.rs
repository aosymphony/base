//! Storage backend trait and POSIX implementation.

use crate::commit::{CommitStrategy, CopyStrategy};
use crate::detect::detect_fs_flavor;
use stor_ioc::PosixFsFlavor;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("key not found: {0}")]
    NotFound(String),
    #[error("invalid storage key: {0}")]
    InvalidKey(String),
    /// A non-POSIX backend (e.g. S3) failed at the protocol/transport
    /// level — HTTP error, auth rejection, malformed config, etc. The
    /// string carries the operationally-useful detail.
    #[error("backend error: {0}")]
    Backend(String),
}

/// Statistics returned by a backend after a write or read operation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StorageStats {
    pub bytes_written: u64,
    pub bytes_read: u64,
    pub objects_written: u64,
    pub objects_read: u64,
    pub fsync_calls: u64,
}

/// Object-lock retention mode for a WORM (write-once-read-many) write.
/// Maps to S3 Object Lock modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WormMode {
    /// COMPLIANCE — not even the root account can shorten/remove the lock
    /// before the retain-until date.
    Compliance,
    /// GOVERNANCE — can be bypassed with the special permission.
    Governance,
}

impl WormMode {
    pub fn as_s3(self) -> &'static str {
        match self {
            WormMode::Compliance => "COMPLIANCE",
            WormMode::Governance => "GOVERNANCE",
        }
    }
}

/// A WORM lock to apply to an object: a retention mode + the date until which
/// the object is immutable.
#[derive(Debug, Clone)]
pub struct WormLock {
    pub mode: WormMode,
    /// RFC3339 retain-until timestamp (e.g. `2026-07-10T00:00:00Z`).
    pub retain_until: String,
}

/// WHAT PROTECTS AN OBJECT FROM DELETION, as the store answers it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectLock {
    /// The mode of its retention, when it has one.
    pub mode: Option<WormMode>,
    /// Until when the retention runs (unix seconds).
    pub retain_until: Option<i64>,
    /// A legal hold of the store stands on it.
    pub legal_hold: bool,
}

impl ObjectLock {
    /// It may not be deleted at `now` (unix seconds).
    pub fn stands(&self, now: i64) -> bool {
        self.legal_hold || self.retain_until.is_some_and(|t| t > now)
    }
}

/// One version of an object, as the store lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectVersion {
    pub key: String,
    /// The version's id (empty = the store keeps none).
    pub version: String,
    /// The version a plain read gives.
    pub latest: bool,
    /// A delete marker: the object is hidden, its data are another version.
    pub delete_marker: bool,
}

/// Storage backend trait.
///
/// Backends deal in "objects" identified by string keys. The key is
/// the relative path within the backend's root (for POSIX) or the
/// object key (for object stores). Backends are responsible for
/// translating keys to whatever their underlying primitive needs.
pub trait Storage: Send + Sync {
    /// Write an object. The object is identified by a key, which is
    /// a `/`-separated path-like string.
    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError>;

    /// Write an object **under a WORM object-lock** (write-once). Backends that
    /// support object lock (e.g. S3 with Object Lock enabled on the bucket)
    /// apply the retention at write time; others return an error. Default: not
    /// supported.
    fn put_object_worm(
        &self,
        _key: &str,
        _data: &[u8],
        _lock: &WormLock,
    ) -> Result<StorageStats, StorageError> {
        Err(StorageError::Backend(
            "WORM object-lock not supported by this backend".into(),
        ))
    }

    /// Can objects of this store be locked against deletion at all (an S3
    /// bucket with Object Lock)? `Ok(false)` = none can, so none is. An
    /// answer the store refuses is an error: the caller must not take it for
    /// "no lock".
    fn has_object_lock(&self) -> Result<bool, StorageError> {
        Ok(false)
    }

    /// What protects the object `key` (its current version) from deletion.
    fn object_lock(&self, _key: &str) -> Result<ObjectLock, StorageError> {
        Ok(ObjectLock::default())
    }

    /// Every version and delete marker under `prefix`.
    fn list_versions(&self, _prefix: &str) -> Result<Vec<ObjectVersion>, StorageError> {
        Err(StorageError::Backend("object versions not supported by this backend".into()))
    }

    /// Delete ONE VERSION of an object for good (no delete marker).
    fn delete_version(&self, _key: &str, _version: &str) -> Result<(), StorageError> {
        Err(StorageError::Backend("object versions not supported by this backend".into()))
    }

    /// Read an object by key. Returns `None` if the object doesn't
    /// exist.
    fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError>;

    /// Read the byte range `[offset, offset + len)` of the object at `key`.
    /// Returns `None` if the object doesn't exist, or fewer than `len` bytes if
    /// the range runs past the object's end (a read starting at/after the end
    /// yields an empty `Vec`). The default reads the whole object and slices —
    /// correct but O(object); backends with server-side range reads (S3 `Range`,
    /// POSIX `seek`) override this for O(len) transfer/memory, which is what makes
    /// object-store restore bounded (a seeking container reader rides on it).
    fn get_object_range(
        &self,
        key: &str,
        offset: u64,
        len: u64,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(self.get_object(key)?.map(|b| {
            let start = (offset as usize).min(b.len());
            let end = start.saturating_add(len as usize).min(b.len());
            b[start..end].to_vec()
        }))
    }

    /// WRITE AN OBJECT FROM A READER — streaming, without the whole object
    /// in memory where the backend can: POSIX copies into its temp file, S3
    /// sends parts of the profile's part size (two parts in memory at most).
    /// `size` is the length when the caller knows it (it sizes the parts).
    /// The default reads the reader to its end and calls [`Storage::put_object`]
    /// — correct for every backend, bounded only where a backend overrides it.
    fn put_object_stream(
        &self,
        key: &str,
        reader: &mut dyn std::io::Read,
        size: Option<u64>,
    ) -> Result<StorageStats, StorageError> {
        let mut buf = Vec::with_capacity(size.unwrap_or(0).min(64 << 20) as usize);
        reader.read_to_end(&mut buf)?;
        self.put_object(key, &buf)
    }

    /// A READER OVER THE OBJECT — streaming; `None` if the object doesn't
    /// exist. POSIX hands out the open file, S3 the response body. The
    /// default reads the whole object and hands out a cursor over it.
    fn get_object_reader(&self, key: &str) -> Result<Option<Box<dyn std::io::Read + Send>>, StorageError> {
        Ok(self.get_object(key)?.map(|b| Box::new(std::io::Cursor::new(b)) as Box<dyn std::io::Read + Send>))
    }

    /// Check whether an object exists, without fetching its bytes.
    fn head_object(&self, key: &str) -> Result<bool, StorageError>;

    /// Delete an object.
    fn delete_object(&self, key: &str) -> Result<(), StorageError>;

    /// List object keys with a given prefix. The order is
    /// implementation-defined.
    fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError>;

    /// The flavor of filesystem this backend is writing to (for
    /// POSIX backends) or a synthetic identifier for object backends.
    fn flavor(&self) -> PosixFsFlavor;

    /// The on-disk root path this backend writes to, when meaningful.
    /// POSIX backends return `Some(&root)`; object backends return
    /// `None` (no path semantics — they're keyed by object name).
    /// Used by callers (e.g. the unpack v9 facade) that need to drive
    /// path-based walkers over the backend's contents.
    fn root_path(&self) -> Option<&Path> {
        None
    }

    /// Cumulative stats since this backend was created.
    fn stats(&self) -> StorageStats;
}

/// POSIX filesystem storage backend.
///
/// Writes objects as files under a root directory. Object keys are
/// translated to relative paths under the root. The backend is
/// NFS-aware: when the root is on an NFS mount, it uses explicit
/// `fsync()` after each write and uses parent-directory `fsync()`
/// after `rename()` operations.
pub struct PosixStorage {
    root: PathBuf,
    flavor: PosixFsFlavor,
    commit: CommitStrategy,
    copy: CopyStrategy,
    stats: Arc<Mutex<StorageStats>>,
}

impl PosixStorage {
    /// Create a new backend with auto-detected filesystem flavor.
    pub fn new(root: impl Into<PathBuf>) -> std::io::Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        let flavor = detect_fs_flavor(&root);
        Ok(Self::with_flavor(root, flavor))
    }

    /// Create a new backend with an explicitly specified flavor.
    /// Useful in tests, or when the caller has already detected
    /// the flavor and wants to skip the redundant `/proc` read.
    pub fn with_flavor(root: PathBuf, flavor: PosixFsFlavor) -> Self {
        Self {
            root,
            flavor,
            commit: CommitStrategy::for_flavor(flavor),
            copy: CopyStrategy::for_flavor(flavor),
            stats: Arc::new(Mutex::new(StorageStats::default())),
        }
    }

    /// The filesystem flavor of the root path.
    pub fn detected_flavor(&self) -> PosixFsFlavor {
        self.flavor
    }

    pub fn commit_strategy(&self) -> CommitStrategy {
        self.commit
    }

    pub fn copy_strategy(&self) -> CopyStrategy {
        self.copy
    }

    fn key_to_path(&self, key: &str) -> Result<PathBuf, StorageError> {
        if key.is_empty() {
            return Err(StorageError::InvalidKey("empty key".into()));
        }
        if key.contains("..") {
            return Err(StorageError::InvalidKey(format!("contains ..: {}", key)));
        }
        if key.starts_with('/') {
            return Err(StorageError::InvalidKey(format!("absolute key: {}", key)));
        }
        Ok(self.root.join(key))
    }

    /// Write `reader` to its end as `key`: into a temp file beside the
    /// target, then renamed (atomic even on NFS), with the flavor's barriers.
    fn put_from(&self, key: &str, reader: &mut dyn std::io::Read) -> Result<StorageStats, StorageError> {
        let path = self.key_to_path(key)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // Write to a temp file in the same directory, then rename.
        // This gives atomicity even on NFS. The name is this write's own: two
        // writers of one key at the same time mixed their bytes in one file.
        let (tmp_path, mut file) = new_temp(&path)?;

        let data_len: u64;
        {
            let written = {
                let mut w = std::io::BufWriter::with_capacity(1 << 20, &mut file);
                let n = std::io::copy(reader, &mut w);
                let flushed = w.flush();
                match (n, flushed) {
                    (Ok(n), Ok(())) => n,
                    (Err(e), _) | (_, Err(e)) => {
                        drop(w);
                        let _ = std::fs::remove_file(&tmp_path);
                        return Err(StorageError::Io(e));
                    }
                }
            };
            data_len = written;
            if self.commit.fsync_file {
                if let Err(e) = file.sync_all() {
                    let _ = std::fs::remove_file(&tmp_path);
                    return Err(StorageError::Io(e));
                }
                self.bump_stats(|s| s.fsync_calls += 1);
            }
        }

        drop(file);
        if let Err(e) = std::fs::rename(&tmp_path, &path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(StorageError::Io(e));
        }

        // Parent-directory fsync: the rename itself reaches the disk — open the parent dir and
        // fsync its file descriptor. Std doesn't have a portable
        // wrapper for this; we use File::open + sync_all which works
        // on Linux because the kernel treats fsync(dir_fd) correctly.
        if self.commit.fsync_parent_dir {
            if let Some(parent) = path.parent() {
                // Propagate a failed barrier rather than silently degrading it —
                // a caller that asked for fsync_parent_dir must not be told the
                // rename is durable when the barrier didn't happen. Only count a
                // barrier that actually completed.
                let dir_file = std::fs::File::open(parent)?;
                dir_file.sync_all()?;
                self.bump_stats(|s| s.fsync_calls += 1);
            }
        }

        let stats = StorageStats {
            bytes_written: data_len,
            objects_written: 1,
            ..Default::default()
        };
        self.bump_stats(|s| {
            s.bytes_written += data_len;
            s.objects_written += 1;
        });
        Ok(stats)
    }

    fn bump_stats(&self, f: impl FnOnce(&mut StorageStats)) {
        if let Ok(mut s) = self.stats.lock() {
            f(&mut s);
        }
    }
}

impl Storage for PosixStorage {
    fn root_path(&self) -> Option<&Path> {
        Some(&self.root)
    }

    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError> {
        self.put_from(key, &mut &data[..])
    }

    fn put_object_stream(
        &self,
        key: &str,
        reader: &mut dyn std::io::Read,
        _size: Option<u64>,
    ) -> Result<StorageStats, StorageError> {
        self.put_from(key, reader)
    }

    fn get_object_reader(&self, key: &str) -> Result<Option<Box<dyn std::io::Read + Send>>, StorageError> {
        let path = self.key_to_path(key)?;
        match std::fs::File::open(&path) {
            Ok(f) => {
                self.bump_stats(|s| s.objects_read += 1);
                Ok(Some(Box::new(CountingReader { inner: std::io::BufReader::with_capacity(1 << 20, f), stats: self.stats.clone() })))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(StorageError::Io(e)),
        }
    }

    fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        let path = self.key_to_path(key)?;
        match std::fs::read(&path) {
            Ok(data) => {
                self.bump_stats(|s| {
                    s.bytes_read += data.len() as u64;
                    s.objects_read += 1;
                });
                Ok(Some(data))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(StorageError::Io(e)),
        }
    }

    fn get_object_range(
        &self,
        key: &str,
        offset: u64,
        len: u64,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        use std::io::{Read, Seek, SeekFrom};
        let path = self.key_to_path(key)?;
        let mut f = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(StorageError::Io(e)),
        };
        f.seek(SeekFrom::Start(offset)).map_err(StorageError::Io)?;
        // Read up to `len`; a short read (range past EOF) yields fewer bytes.
        let mut buf = vec![0u8; len as usize];
        let mut filled = 0usize;
        while filled < buf.len() {
            match f.read(&mut buf[filled..]).map_err(StorageError::Io)? {
                0 => break,
                n => filled += n,
            }
        }
        buf.truncate(filled);
        self.bump_stats(|s| {
            s.bytes_read += filled as u64;
            s.objects_read += 1;
        });
        Ok(Some(buf))
    }

    fn head_object(&self, key: &str) -> Result<bool, StorageError> {
        let path = self.key_to_path(key)?;
        // a directory that may not be read or a mount that is gone is an
        // error, not an absent object
        Ok(stat(&path)?.is_some())
    }

    fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        let path = self.key_to_path(key)?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(StorageError::NotFound(key.into()))
            }
            Err(e) => Err(StorageError::Io(e)),
        }
    }

    fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let prefix_path = if prefix.is_empty() {
            self.root.clone()
        } else {
            self.key_to_path(prefix)?
        };
        let mut out = Vec::new();
        // Walk the directory tree below prefix_path and collect
        // relative paths from self.root.
        if stat(&prefix_path)?.is_none() {
            return Ok(out);
        }
        walk_dir(&prefix_path, &self.root, &mut out)?;
        Ok(out)
    }

    fn flavor(&self) -> PosixFsFlavor {
        self.flavor
    }

    fn stats(&self) -> StorageStats {
        self.stats.lock().map(|s| *s).unwrap_or_default()
    }
}

/// What is at `path`; `None` = nothing. Another error is the caller's.
fn stat(path: &Path) -> std::io::Result<Option<std::fs::Metadata>> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    match std::fs::metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if matches!(e.kind(), NotFound | NotADirectory) => Ok(None),
        Err(e) => Err(e),
    }
}

/// A new file beside `path` for one write: `.<name>.<unique>.tmp` (listings
/// leave such names out).
fn new_temp(path: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // a name is at most 255 bytes: the front of a long one is enough here
    let name: String = path.file_name().map(|n| n.to_string_lossy().chars().take(48).collect()).unwrap_or_else(|| "tmp".into());
    loop {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // the clock tells the nodes of a shared store apart, the number the threads
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let tmp = path.with_file_name(format!(".{name}.{}-{n}-{t:x}.tmp", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => return Ok((tmp, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

fn walk_dir(
    dir: &Path,
    root: &Path,
    out: &mut Vec<String>,
) -> Result<(), StorageError> {
    match stat(dir)? {
        Some(m) if m.is_dir() => {}
        // It might be a single file matching the prefix
        Some(m) if m.is_file() => {
            if let Ok(rel) = dir.strip_prefix(root) {
                out.push(rel.to_string_lossy().into_owned());
            }
            return Ok(());
        }
        // (removed while the tree is walked, or no file)
        _ => return Ok(()),
    }
    let entries = std::fs::read_dir(dir)?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        // Skip hidden temp files from in-progress writes
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.starts_with('.') && n.ends_with(".tmp"))
            .unwrap_or(false)
        {
            continue;
        }
        walk_dir(&path, root, out)?;
    }
    Ok(())
}

/// A reader that adds what it reads to a backend's `bytes_read`.
pub(crate) struct CountingReader<R> {
    pub(crate) inner: R,
    pub(crate) stats: Arc<Mutex<StorageStats>>,
}

impl<R: std::io::Read> std::io::Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if let Ok(mut s) = self.stats.lock() {
            s.bytes_read += n as u64;
        }
        Ok(n)
    }
}

/// Helper used in unit tests to verify the trait works through
/// dynamic dispatch. Not part of the public API.
#[doc(hidden)]
pub fn put_via_trait(
    storage: &dyn Storage,
    key: &str,
    data: &[u8],
) -> Result<StorageStats, StorageError> {
    storage.put_object(key, data)
}

/// A KEY PREFIX over any storage: every key the caller names lives under
/// `prefix/` on the backend, so one bucket holds many chains the way one
/// filesystem store holds many chain directories (`s3://data/ao/pkgm/chains/
/// <name>/chain/…` mirrors `$AO_DATA/pkgm/chains/<name>/chain/…`).
/// Listing strips the prefix again, so the caller sees its own keys.
pub struct PrefixedStorage {
    inner: Box<dyn Storage>,
    prefix: String,
}

impl PrefixedStorage {
    /// `prefix` with or without a trailing slash; empty = no prefix.
    pub fn new(inner: Box<dyn Storage>, prefix: &str) -> Self {
        let p = prefix.trim_matches('/');
        Self { inner, prefix: if p.is_empty() { String::new() } else { format!("{p}/") } }
    }
    fn full(&self, key: &str) -> String {
        format!("{}{}", self.prefix, key.trim_start_matches('/'))
    }
}

impl Storage for PrefixedStorage {
    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError> {
        self.inner.put_object(&self.full(key), data)
    }
    fn put_object_worm(&self, key: &str, data: &[u8], lock: &WormLock) -> Result<StorageStats, StorageError> {
        self.inner.put_object_worm(&self.full(key), data, lock)
    }
    fn has_object_lock(&self) -> Result<bool, StorageError> {
        self.inner.has_object_lock()
    }
    fn object_lock(&self, key: &str) -> Result<ObjectLock, StorageError> {
        self.inner.object_lock(&self.full(key))
    }
    fn list_versions(&self, prefix: &str) -> Result<Vec<ObjectVersion>, StorageError> {
        let mut v = self.inner.list_versions(&self.full(prefix))?;
        for o in &mut v {
            if let Some(k) = o.key.strip_prefix(&self.prefix) {
                o.key = k.to_string();
            }
        }
        Ok(v)
    }
    fn delete_version(&self, key: &str, version: &str) -> Result<(), StorageError> {
        self.inner.delete_version(&self.full(key), version)
    }
    fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        self.inner.get_object(&self.full(key))
    }
    fn get_object_range(&self, key: &str, offset: u64, len: u64) -> Result<Option<Vec<u8>>, StorageError> {
        self.inner.get_object_range(&self.full(key), offset, len)
    }
    fn put_object_stream(&self, key: &str, reader: &mut dyn std::io::Read, size: Option<u64>) -> Result<StorageStats, StorageError> {
        self.inner.put_object_stream(&self.full(key), reader, size)
    }
    fn get_object_reader(&self, key: &str) -> Result<Option<Box<dyn std::io::Read + Send>>, StorageError> {
        self.inner.get_object_reader(&self.full(key))
    }
    fn head_object(&self, key: &str) -> Result<bool, StorageError> {
        self.inner.head_object(&self.full(key))
    }
    fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        self.inner.delete_object(&self.full(key))
    }
    fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let full = self.full(prefix);
        Ok(self
            .inner
            .list_prefix(&full)?
            .into_iter()
            .map(|k| k.strip_prefix(&self.prefix).map(str::to_string).unwrap_or(k))
            .collect())
    }
    fn flavor(&self) -> PosixFsFlavor {
        self.inner.flavor()
    }
    fn root_path(&self) -> Option<&Path> {
        None
    }
    fn stats(&self) -> StorageStats {
        self.inner.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_root(label: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!(
            "retention-storage-test-{}-{}",
            label,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn cleanup(p: &Path) {
        let _ = std::fs::remove_dir_all(p);
    }

    #[test]
    fn put_and_get_round_trip() {
        let root = tmp_root("put-get");
        let s = PosixStorage::new(&root).unwrap();
        let stats = s.put_object("foo/bar", b"hello").unwrap();
        assert_eq!(stats.bytes_written, 5);
        let got = s.get_object("foo/bar").unwrap();
        assert_eq!(got.as_deref(), Some(&b"hello"[..]));
        cleanup(&root);
    }

    #[test]
    fn get_missing_returns_none() {
        let root = tmp_root("get-missing");
        let s = PosixStorage::new(&root).unwrap();
        let got = s.get_object("nonexistent").unwrap();
        assert!(got.is_none());
        cleanup(&root);
    }

    #[test]
    fn head_object_existence() {
        let root = tmp_root("head");
        let s = PosixStorage::new(&root).unwrap();
        assert!(!s.head_object("x").unwrap());
        s.put_object("x", b"y").unwrap();
        assert!(s.head_object("x").unwrap());
        cleanup(&root);
    }

    #[test]
    fn delete_object() {
        let root = tmp_root("delete");
        let s = PosixStorage::new(&root).unwrap();
        s.put_object("x", b"y").unwrap();
        assert!(s.head_object("x").unwrap());
        s.delete_object("x").unwrap();
        assert!(!s.head_object("x").unwrap());
        cleanup(&root);
    }

    #[test]
    fn delete_missing_errors() {
        let root = tmp_root("delete-missing");
        let s = PosixStorage::new(&root).unwrap();
        let r = s.delete_object("nope");
        assert!(matches!(r, Err(StorageError::NotFound(_))));
        cleanup(&root);
    }

    #[test]
    fn list_prefix_empty() {
        let root = tmp_root("list-empty");
        let s = PosixStorage::new(&root).unwrap();
        let keys = s.list_prefix("").unwrap();
        assert!(keys.is_empty());
        cleanup(&root);
    }

    #[test]
    fn list_prefix_finds_objects() {
        let root = tmp_root("list-find");
        let s = PosixStorage::new(&root).unwrap();
        s.put_object("a/1", b"x").unwrap();
        s.put_object("a/2", b"y").unwrap();
        s.put_object("b/1", b"z").unwrap();
        let mut keys = s.list_prefix("a").unwrap();
        keys.sort();
        assert_eq!(keys, vec!["a/1", "a/2"]);
        cleanup(&root);
    }

    #[test]
    fn list_prefix_skips_temp_files() {
        let root = tmp_root("list-tmp");
        let s = PosixStorage::new(&root).unwrap();
        // Write something so the dir exists
        s.put_object("real", b"x").unwrap();
        // Manually create a leftover temp file
        std::fs::write(root.join(".real.tmp"), b"junk").unwrap();
        let keys = s.list_prefix("").unwrap();
        assert_eq!(keys, vec!["real"]);
        cleanup(&root);
    }

    #[test]
    fn rejects_absolute_keys() {
        let root = tmp_root("abs");
        let s = PosixStorage::new(&root).unwrap();
        let r = s.put_object("/etc/passwd", b"x");
        assert!(matches!(r, Err(StorageError::InvalidKey(_))));
        cleanup(&root);
    }

    #[test]
    fn rejects_dotdot_in_keys() {
        let root = tmp_root("dotdot");
        let s = PosixStorage::new(&root).unwrap();
        let r = s.put_object("foo/../../../etc/passwd", b"x");
        assert!(matches!(r, Err(StorageError::InvalidKey(_))));
        cleanup(&root);
    }

    #[test]
    fn rejects_empty_key() {
        let root = tmp_root("empty");
        let s = PosixStorage::new(&root).unwrap();
        let r = s.put_object("", b"x");
        assert!(matches!(r, Err(StorageError::InvalidKey(_))));
        cleanup(&root);
    }

    #[test]
    fn nested_directory_creation() {
        let root = tmp_root("nested");
        let s = PosixStorage::new(&root).unwrap();
        s.put_object("a/b/c/d/e/f.bin", b"deep").unwrap();
        let got = s.get_object("a/b/c/d/e/f.bin").unwrap();
        assert_eq!(got.as_deref(), Some(&b"deep"[..]));
        cleanup(&root);
    }

    #[test]
    fn stats_accumulate() {
        let root = tmp_root("stats");
        let s = PosixStorage::new(&root).unwrap();
        s.put_object("a", b"1234567890").unwrap();
        s.put_object("b", b"abcdef").unwrap();
        s.get_object("a").unwrap();
        let stats = s.stats();
        assert_eq!(stats.objects_written, 2);
        assert_eq!(stats.bytes_written, 16);
        assert_eq!(stats.objects_read, 1);
        assert_eq!(stats.bytes_read, 10);
        cleanup(&root);
    }

    /// TWO WRITERS OF ONE KEY: the object is one of the two, whole; no write
    /// fails and no temporary file stays.
    #[test]
    fn writers_of_one_key_do_not_mix() {
        let root = tmp_root("two-writers");
        let s = PosixStorage::new(&root).unwrap();
        // both writers are in the middle of their file at the same time
        struct Meet<'a>(u8, usize, &'a std::sync::Barrier);
        impl std::io::Read for Meet<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.1 == 0 {
                    return Ok(0);
                }
                self.2.wait();
                self.1 -= 1;
                let n = buf.len().min(4096);
                buf[..n].fill(self.0);
                Ok(n)
            }
        }
        let b = std::sync::Barrier::new(2);
        std::thread::scope(|t| {
            for c in [b'a', b'b'] {
                let (s, b) = (&s, &b);
                t.spawn(move || s.put_object_stream("dir/k", &mut Meet(c, 40, b), None).unwrap());
            }
        });
        let got = s.get_object("dir/k").unwrap().unwrap();
        assert!(!got.is_empty() && got.iter().all(|c| *c == got[0]), "the bytes of both");
        assert_eq!(std::fs::read_dir(root.join("dir")).unwrap().count(), 1, "a temporary file stayed");
        cleanup(&root);
    }

    #[test]
    fn a_rename_is_synced_on_a_local_file_system_too() {
        let root = tmp_root("dir-sync");
        let s = PosixStorage::with_flavor(root.clone(), PosixFsFlavor::Generic);
        s.put_object("a/k", b"x").unwrap();
        assert_eq!(s.stats().fsync_calls, 2, "the file and its directory");
        cleanup(&root);
    }

    /// What cannot be looked at is an error, never "not there".
    #[test]
    fn a_place_that_cannot_be_read_is_no_absent_object() {
        let root = tmp_root("unreadable");
        let s = PosixStorage::new(&root).unwrap();
        s.put_object("d/k", b"x").unwrap();
        // a link that leads to itself: an error for root as well
        std::os::unix::fs::symlink("loop", root.join("loop")).unwrap();
        assert!(s.head_object("loop/k").is_err());
        assert!(s.list_prefix("loop").is_err());
        std::fs::remove_file(root.join("loop")).unwrap();
        assert!(!s.head_object("d/none").unwrap());
        assert!(!s.head_object("d/k/below-a-file").unwrap());
        assert!(s.list_prefix("none").unwrap().is_empty());
        cleanup(&root);
    }

    #[test]
    fn explicit_flavor_for_nfs3() {
        let root = tmp_root("nfs3");
        let s = PosixStorage::with_flavor(root.clone(), PosixFsFlavor::for_nfs3());
        assert_eq!(s.detected_flavor(), PosixFsFlavor::for_nfs3());
        // The commit strategy should reflect NFSv3 semantics
        assert!(s.commit_strategy().fsync_parent_dir);
        cleanup(&root);
    }

    #[test]
    fn explicit_flavor_for_nfs42() {
        let root = tmp_root("nfs42");
        let s = PosixStorage::with_flavor(root.clone(), PosixFsFlavor::for_nfs4(2));
        assert_eq!(s.detected_flavor(), PosixFsFlavor::for_nfs4(2));
        assert!(s.commit_strategy().fsync_parent_dir);
        assert_eq!(s.copy_strategy(), CopyStrategy::CopyFileRange);
        cleanup(&root);
    }

    #[test]
    fn explicit_flavor_for_lustre() {
        let root = tmp_root("lustre");
        let s = PosixStorage::with_flavor(root.clone(), PosixFsFlavor::Lustre);
        assert_eq!(s.detected_flavor(), PosixFsFlavor::Lustre);
        // a rename is durable with its directory, here too
        assert!(s.commit_strategy().fsync_parent_dir);
        cleanup(&root);
    }

    #[test]
    fn nfs_flavor_actually_does_writes_through() {
        // Even though the sandbox isn't on NFS, the NFS-aware code
        // path should still successfully write a file (the parent
        // dir fsync is best-effort on non-NFS filesystems)
        let root = tmp_root("nfs-write");
        let s = PosixStorage::with_flavor(root.clone(), PosixFsFlavor::for_nfs3());
        let stats = s.put_object("test", b"hello").unwrap();
        assert_eq!(stats.bytes_written, 5);
        let got = s.get_object("test").unwrap();
        assert_eq!(got.as_deref(), Some(&b"hello"[..]));
        cleanup(&root);
    }

    #[test]
    fn trait_dispatch_works() {
        // Ensure the Storage trait can be used through dyn dispatch
        let root = tmp_root("dyn");
        let s = PosixStorage::new(&root).unwrap();
        let r = put_via_trait(&s, "key", b"data").unwrap();
        assert_eq!(r.bytes_written, 4);
        cleanup(&root);
    }

    #[test]
    fn streams_write_and_read_without_whole_buffers() {
        let root = tmp_root("stream");
        let s = PosixStorage::new(&root).unwrap();
        // 12 MiB from a reader that never exists as one buffer
        let st = s.put_object_stream("big/obj", &mut std::io::Read::take(std::io::repeat(0xa5), 12 << 20), None).unwrap();
        assert_eq!(st.bytes_written, 12 << 20);
        assert_eq!(std::fs::metadata(root.join("big/obj")).unwrap().len(), 12 << 20);
        let mut r = s.get_object_reader("big/obj").unwrap().unwrap();
        let mut buf = [0u8; 4096];
        let mut total = 0u64;
        loop {
            let n = std::io::Read::read(&mut r, &mut buf).unwrap();
            if n == 0 {
                break;
            }
            assert!(buf[..n].iter().all(|b| *b == 0xa5));
            total += n as u64;
        }
        assert_eq!(total, 12 << 20);
        assert_eq!(s.stats().bytes_read, 12 << 20);
        assert!(s.get_object_reader("nope").unwrap().is_none());
        // no temp file left behind
        assert_eq!(s.list_prefix("big").unwrap(), ["big/obj"]);
        cleanup(&root);
    }

    #[test]
    fn a_failing_reader_leaves_no_object_and_no_temp_file() {
        struct Broken(u32);
        impl std::io::Read for Broken {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                if self.0 == 0 {
                    return Err(std::io::Error::other("source gone"));
                }
                self.0 -= 1;
                b[0] = 1;
                Ok(1)
            }
        }
        let root = tmp_root("broken");
        let s = PosixStorage::new(&root).unwrap();
        assert!(s.put_object_stream("x", &mut Broken(3), None).is_err());
        assert!(!s.head_object("x").unwrap());
        assert!(std::fs::read_dir(&root).unwrap().next().is_none(), "temp file removed");
        cleanup(&root);
    }

    #[test]
    fn the_default_stream_methods_serve_every_backend() {
        let root = tmp_root("prefixed");
        let p = PrefixedStorage::new(Box::new(PosixStorage::new(&root).unwrap()), "t");
        p.put_object_stream("a", &mut &b"abc"[..], Some(3)).unwrap();
        assert!(root.join("t/a").is_file());
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut p.get_object_reader("a").unwrap().unwrap(), &mut out).unwrap();
        assert_eq!(out, b"abc");
        cleanup(&root);
    }

    #[test]
    fn many_small_writes_dont_leak_temp_files() {
        let root = tmp_root("many");
        let s = PosixStorage::new(&root).unwrap();
        for i in 0..50 {
            s.put_object(&format!("dir/{}", i), format!("data {}", i).as_bytes())
                .unwrap();
        }
        // Verify no .tmp leftovers
        let keys = s.list_prefix("").unwrap();
        assert_eq!(keys.len(), 50);
        for k in &keys {
            assert!(!k.contains(".tmp"));
        }
        cleanup(&root);
    }
}
