//! STORAGE OBSERVATION — metrics and tracing as a wrapping layer.
//!
//! [`ObservedStorage`] wraps any [`Storage`] and reports every operation:
//!
//! - a `tracing` span `storage` (fields `backend`, `op`, `key`) around the
//!   call, and one event at its end (`bytes`, `elapsed_us`, `ok`, `error`);
//! - an [`OpRecord`] to a [`StorageObserver`]. [`StorageMetrics`] is the
//!   observer AO ships: per backend and operation the calls, errors, bytes
//!   and a latency histogram, rendered as Prometheus text
//!   ([`StorageMetrics::render_prometheus`]) for a `/metrics` endpoint.
//!
//! The wrapper changes no result: errors pass through as they came.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use stor_ioc::PosixFsFlavor;

use crate::backend::{ObjectLock, ObjectVersion, Storage, StorageError, StorageStats, WormLock};

/// One storage operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StorageOp {
    Put,
    PutWorm,
    Get,
    GetRange,
    Head,
    Delete,
    List,
    HasObjectLock,
    ObjectLock,
    ListVersions,
    DeleteVersion,
    PutStream,
    GetStream,
}

impl StorageOp {
    /// Every operation, in the order metrics list them.
    pub const ALL: [StorageOp; 13] = [
        StorageOp::Put,
        StorageOp::PutWorm,
        StorageOp::Get,
        StorageOp::GetRange,
        StorageOp::Head,
        StorageOp::Delete,
        StorageOp::List,
        StorageOp::HasObjectLock,
        StorageOp::ObjectLock,
        StorageOp::ListVersions,
        StorageOp::DeleteVersion,
        StorageOp::PutStream,
        StorageOp::GetStream,
    ];

    /// The label value (`put`, `get_range`, …).
    pub fn as_str(self) -> &'static str {
        match self {
            StorageOp::Put => "put",
            StorageOp::PutWorm => "put_worm",
            StorageOp::Get => "get",
            StorageOp::GetRange => "get_range",
            StorageOp::Head => "head",
            StorageOp::Delete => "delete",
            StorageOp::List => "list",
            StorageOp::HasObjectLock => "has_object_lock",
            StorageOp::ObjectLock => "object_lock",
            StorageOp::ListVersions => "list_versions",
            StorageOp::DeleteVersion => "delete_version",
            StorageOp::PutStream => "put_stream",
            StorageOp::GetStream => "get_stream",
        }
    }
}

/// What one operation did.
#[derive(Debug, Clone)]
pub struct OpRecord<'a> {
    /// The backend's label (`posix`, `s3`, `azure_blob`, or what the caller named).
    pub backend: &'a str,
    pub op: StorageOp,
    /// The key or prefix (empty for bucket-wide calls).
    pub key: &'a str,
    /// Bytes moved (written for a put, read for a get).
    pub bytes: u64,
    pub elapsed: Duration,
    /// The error's text when the operation failed.
    pub error: Option<String>,
}

impl OpRecord<'_> {
    pub fn ok(&self) -> bool {
        self.error.is_none()
    }
}

/// Receives every operation of an [`ObservedStorage`].
pub trait StorageObserver: Send + Sync {
    fn record(&self, r: &OpRecord<'_>);
}

/// The upper bounds of the latency histogram, in seconds (Prometheus `le`).
pub const LATENCY_BUCKETS_S: [f64; 12] = [0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 5.0];

/// Counters of one backend and operation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpStats {
    pub calls: u64,
    pub errors: u64,
    pub bytes: u64,
    pub latency_sum: Duration,
    /// Cumulative counts per bucket of [`LATENCY_BUCKETS_S`] (as Prometheus counts them).
    pub buckets: [u64; LATENCY_BUCKETS_S.len()],
}

/// The metrics observer: calls, errors, bytes and latency per backend and operation.
#[derive(Debug, Default)]
pub struct StorageMetrics {
    stats: Mutex<BTreeMap<(String, StorageOp), OpStats>>,
}

impl StorageMetrics {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The counters of one backend and operation (zero when none ran).
    pub fn get(&self, backend: &str, op: StorageOp) -> OpStats {
        self.lock().get(&(backend.to_string(), op)).cloned().unwrap_or_default()
    }

    /// Every (backend, operation) that ran, with its counters.
    pub fn snapshot(&self) -> Vec<((String, StorageOp), OpStats)> {
        self.lock().iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// The counters in the Prometheus text exposition format (version 0.0.4):
    /// `ao_storage_operations_total`, `ao_storage_errors_total`,
    /// `ao_storage_bytes_total` and the histogram `ao_storage_operation_seconds`,
    /// each labelled `backend` and `op`.
    pub fn render_prometheus(&self) -> String {
        use std::fmt::Write;
        let snap = self.snapshot();
        let mut s = String::new();
        let lbl = |b: &str, o: StorageOp| format!("backend=\"{}\",op=\"{}\"", escape_label(b), o.as_str());
        for (name, help, pick) in [
            ("ao_storage_operations_total", "Storage operations by backend and operation.", 0u8),
            ("ao_storage_errors_total", "Failed storage operations by backend and operation.", 1),
            ("ao_storage_bytes_total", "Bytes moved by storage operations.", 2),
        ] {
            let _ = writeln!(s, "# HELP {name} {help}\n# TYPE {name} counter");
            for ((b, o), st) in &snap {
                let v = match pick {
                    0 => st.calls,
                    1 => st.errors,
                    _ => st.bytes,
                };
                let _ = writeln!(s, "{name}{{{}}} {v}", lbl(b, *o));
            }
        }
        let name = "ao_storage_operation_seconds";
        let _ = writeln!(s, "# HELP {name} Latency of storage operations.\n# TYPE {name} histogram");
        for ((b, o), st) in &snap {
            for (i, le) in LATENCY_BUCKETS_S.iter().enumerate() {
                let _ = writeln!(s, "{name}_bucket{{{},le=\"{le}\"}} {}", lbl(b, *o), st.buckets[i]);
            }
            let _ = writeln!(s, "{name}_bucket{{{},le=\"+Inf\"}} {}", lbl(b, *o), st.calls);
            let _ = writeln!(s, "{name}_sum{{{}}} {}", lbl(b, *o), st.latency_sum.as_secs_f64());
            let _ = writeln!(s, "{name}_count{{{}}} {}", lbl(b, *o), st.calls);
        }
        s
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<(String, StorageOp), OpStats>> {
        self.stats.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn escape_label(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

impl StorageObserver for StorageMetrics {
    fn record(&self, r: &OpRecord<'_>) {
        let mut m = self.lock();
        let st = m.entry((r.backend.to_string(), r.op)).or_default();
        st.calls += 1;
        if !r.ok() {
            st.errors += 1;
        }
        st.bytes += r.bytes;
        st.latency_sum += r.elapsed;
        let secs = r.elapsed.as_secs_f64();
        for (i, le) in LATENCY_BUCKETS_S.iter().enumerate() {
            if secs <= *le {
                st.buckets[i] += 1;
            }
        }
    }
}

/// Any storage, observed: every operation traced and recorded.
pub struct ObservedStorage {
    inner: Box<dyn Storage>,
    backend: String,
    observer: Arc<dyn StorageObserver>,
}

impl ObservedStorage {
    /// Wrap `inner`; `backend` labels its spans and metrics.
    pub fn new(inner: Box<dyn Storage>, backend: impl Into<String>, observer: Arc<dyn StorageObserver>) -> Self {
        Self { inner, backend: backend.into(), observer }
    }

    /// The label the backend's flavor suggests (`posix`, `s3`, …).
    pub fn label_for(storage: &dyn Storage) -> &'static str {
        if storage.root_path().is_some() {
            "posix"
        } else {
            "object"
        }
    }

    fn run<T>(&self, op: StorageOp, key: &str, bytes_in: u64, f: impl FnOnce() -> Result<T, StorageError>, bytes_out: impl Fn(&T) -> u64) -> Result<T, StorageError> {
        let span = tracing::info_span!("storage", backend = %self.backend, op = op.as_str(), key = %key);
        let _g = span.enter();
        let t0 = Instant::now();
        let res = f();
        let elapsed = t0.elapsed();
        let (bytes, error) = match &res {
            Ok(v) => (bytes_in + bytes_out(v), None),
            Err(e) => (0, Some(e.to_string())),
        };
        let rec = OpRecord { backend: &self.backend, op, key, bytes, elapsed, error };
        match &rec.error {
            None => tracing::debug!(bytes = rec.bytes, elapsed_us = elapsed.as_micros() as u64, ok = true, "storage op"),
            Some(e) => tracing::warn!(bytes = 0u64, elapsed_us = elapsed.as_micros() as u64, ok = false, error = %e, "storage op failed"),
        }
        self.observer.record(&rec);
        res
    }
}

fn none<T>(_: &T) -> u64 {
    0
}

impl Storage for ObservedStorage {
    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError> {
        self.run(StorageOp::Put, key, data.len() as u64, || self.inner.put_object(key, data), none)
    }
    fn put_object_worm(&self, key: &str, data: &[u8], lock: &WormLock) -> Result<StorageStats, StorageError> {
        self.run(StorageOp::PutWorm, key, data.len() as u64, || self.inner.put_object_worm(key, data, lock), none)
    }
    fn has_object_lock(&self) -> Result<bool, StorageError> {
        self.run(StorageOp::HasObjectLock, "", 0, || self.inner.has_object_lock(), none)
    }
    fn object_lock(&self, key: &str) -> Result<ObjectLock, StorageError> {
        self.run(StorageOp::ObjectLock, key, 0, || self.inner.object_lock(key), none)
    }
    fn list_versions(&self, prefix: &str) -> Result<Vec<ObjectVersion>, StorageError> {
        self.run(StorageOp::ListVersions, prefix, 0, || self.inner.list_versions(prefix), none)
    }
    fn delete_version(&self, key: &str, version: &str) -> Result<(), StorageError> {
        self.run(StorageOp::DeleteVersion, key, 0, || self.inner.delete_version(key, version), none)
    }
    fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        self.run(StorageOp::Get, key, 0, || self.inner.get_object(key), |v| v.as_ref().map_or(0, |b| b.len() as u64))
    }
    fn get_object_range(&self, key: &str, offset: u64, len: u64) -> Result<Option<Vec<u8>>, StorageError> {
        self.run(StorageOp::GetRange, key, 0, || self.inner.get_object_range(key, offset, len), |v| v.as_ref().map_or(0, |b| b.len() as u64))
    }
    fn put_object_stream(&self, key: &str, reader: &mut dyn std::io::Read, size: Option<u64>) -> Result<StorageStats, StorageError> {
        self.run(StorageOp::PutStream, key, 0, || self.inner.put_object_stream(key, reader, size), |st| st.bytes_written)
    }
    /// Recorded when the reader is handed out (latency to the first byte;
    /// the bytes read later are the backend's `bytes_read`).
    fn get_object_reader(&self, key: &str) -> Result<Option<Box<dyn std::io::Read + Send>>, StorageError> {
        self.run(StorageOp::GetStream, key, 0, || self.inner.get_object_reader(key), none)
    }
    fn head_object(&self, key: &str) -> Result<bool, StorageError> {
        self.run(StorageOp::Head, key, 0, || self.inner.head_object(key), none)
    }
    fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        self.run(StorageOp::Delete, key, 0, || self.inner.delete_object(key), none)
    }
    fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        self.run(StorageOp::List, prefix, 0, || self.inner.list_prefix(prefix), none)
    }
    fn flavor(&self) -> PosixFsFlavor {
        self.inner.flavor()
    }
    fn root_path(&self) -> Option<&Path> {
        self.inner.root_path()
    }
    fn stats(&self) -> StorageStats {
        self.inner.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::PosixStorage;
    use std::io::Read;

    fn observed(label: &str) -> (tempfile_dir::Dir, ObservedStorage, Arc<StorageMetrics>) {
        let d = tempfile_dir::Dir::new(label);
        let m = StorageMetrics::new();
        let s = ObservedStorage::new(Box::new(PosixStorage::new(d.path()).unwrap()), "posix", m.clone());
        (d, s, m)
    }

    #[test]
    fn every_operation_is_counted_with_its_bytes() {
        let (_d, s, m) = observed("count");
        s.put_object("a/b", b"hello").unwrap();
        assert_eq!(s.get_object("a/b").unwrap().as_deref(), Some(&b"hello"[..]));
        assert_eq!(s.get_object_range("a/b", 1, 2).unwrap().as_deref(), Some(&b"el"[..]));
        assert!(s.head_object("a/b").unwrap());
        assert_eq!(s.list_prefix("a/").unwrap().len(), 1);
        let put = m.get("posix", StorageOp::Put);
        assert_eq!((put.calls, put.errors, put.bytes), (1, 0, 5));
        assert_eq!(m.get("posix", StorageOp::Get).bytes, 5);
        assert_eq!(m.get("posix", StorageOp::GetRange).bytes, 2);
        assert_eq!(m.get("posix", StorageOp::Head).calls, 1);
        assert_eq!(m.get("posix", StorageOp::List).calls, 1);
        assert_eq!(m.get("posix", StorageOp::Put).buckets.last().copied(), Some(1), "a local put ends within 5 s");
    }

    #[test]
    fn a_failed_operation_counts_as_error_and_passes_the_error_through() {
        let (_d, s, m) = observed("err");
        let e = s.delete_object("missing").unwrap_err();
        assert!(matches!(e, StorageError::Io(_) | StorageError::NotFound(_)), "{e:?}");
        let del = m.get("posix", StorageOp::Delete);
        assert_eq!((del.calls, del.errors, del.bytes), (1, 1, 0));
        // WORM is refused by POSIX: counted as an error too
        assert!(s.put_object_worm("w", b"x", &WormLock { mode: crate::WormMode::Compliance, retain_until: "2099-01-01T00:00:00Z".into() }).is_err());
        assert_eq!(m.get("posix", StorageOp::PutWorm).errors, 1);
    }

    #[test]
    fn prometheus_text_has_counters_and_a_histogram() {
        let (_d, s, m) = observed("prom");
        s.put_object("k", b"12345678").unwrap();
        let t = m.render_prometheus();
        assert!(t.contains("# TYPE ao_storage_operations_total counter"), "{t}");
        assert!(t.contains("ao_storage_operations_total{backend=\"posix\",op=\"put\"} 1"), "{t}");
        assert!(t.contains("ao_storage_bytes_total{backend=\"posix\",op=\"put\"} 8"), "{t}");
        assert!(t.contains("ao_storage_operation_seconds_bucket{backend=\"posix\",op=\"put\",le=\"+Inf\"} 1"), "{t}");
        assert!(t.contains("ao_storage_operation_seconds_count{backend=\"posix\",op=\"put\"} 1"), "{t}");
    }

    #[test]
    fn the_wrapper_keeps_the_backend_identity() {
        let (d, s, _m) = observed("ident");
        assert_eq!(s.root_path(), Some(d.path()));
        assert_eq!(ObservedStorage::label_for(&s), "posix");
        s.put_object("x", b"1").unwrap();
        assert_eq!(s.stats().objects_written, 1);
    }

    #[test]
    fn streams_are_observed_with_their_bytes() {
        let (_d, s, m) = observed("stream");
        s.put_object_stream("big", &mut std::io::repeat(7).take(3 << 20), None).unwrap();
        let mut r = s.get_object_reader("big").unwrap().unwrap();
        let n = std::io::copy(&mut r, &mut std::io::sink()).unwrap();
        assert_eq!(n, 3 << 20);
        assert_eq!(m.get("posix", StorageOp::PutStream).bytes, 3 << 20);
        assert_eq!(m.get("posix", StorageOp::GetStream).calls, 1);
        assert!(s.get_object_reader("missing").unwrap().is_none());
    }

    #[test]
    fn labels_are_escaped() {
        assert_eq!(escape_label("a\"b\\c"), "a\\\"b\\\\c");
    }

    /// A temp dir without the tempfile crate (stor-read's tests use plain dirs).
    mod tempfile_dir {
        use std::path::{Path, PathBuf};
        pub struct Dir(PathBuf);
        impl Dir {
            pub fn new(label: &str) -> Self {
                let p = std::env::temp_dir().join(format!("ao-stor-observe-{label}-{}-{}", std::process::id(), fastnow()));
                std::fs::create_dir_all(&p).unwrap();
                Dir(p)
            }
            pub fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        fn fastnow() -> u128 {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        }
    }
}
