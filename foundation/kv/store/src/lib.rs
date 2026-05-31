//! # kv-store — backend-agnostic KV store abstraction
//!
//! Defines the [`KvStore`] trait that backs every persistent
//! access pattern in the AO Platform: asset store, workflow
//! definitions, run state, audit log, partner registry, self-service
//! request store, policy rules. Two concrete backends implement this
//! trait:
//!
//! | DeploymentMode | Backend | Crate |
//! |---|---|---|
//! | Embedded | RocksDB | `ao-kv-rocksdb` |
//! | Service | TiKV | `kv-tikv` |
//!
//! There is deliberately no SQL backend. All workloads that want
//! SQL live on PostgreSQL upstack of this layer. There is deliberately
//! no ArangoDB. Graph traversals are built as secondary indices on
//! top of this KV surface (see `assets`).
//!
//! ## Design principles
//!
//! 1. **Column families**, not namespace prefixes. The trait exposes
//!    CFs explicitly so RocksDB and TiKV both get their native optimal
//!    storage layout. (RocksDB: native CFs; TiKV: CF via key prefix +
//!    Raft region separation.)
//!
//! 2. **Transaction mode is a type-level choice**. Read-only txns
//!    return `Txn<Ro>`; writable txns return `Txn<Rw>`. You can never
//!    accidentally call `put` on a read-only snapshot.
//!
//! 3. **No faked semantics**. If a backend can't do something (e.g.
//!    RocksDB multi-node Raft), the trait either requires it explicitly
//!    or exposes capability flags for the caller to check.
//!
//! 4. **Watch/subscribe is opt-in**. RocksDB has no native watch;
//!    `ao-kv-rocksdb` implements it via polling. TiKV has native CDC.
//!    Both implement the same trait.
//!
//! ## Usage
//!
//! ```no_run
//! # use foundation_kv_store::{KvStore, ColumnFamily, ReadOptions};
//! # async fn example(store: impl KvStore) -> Result<(), Box<dyn std::error::Error>> {
//! // Open the "requests" column family for the self-service store.
//! let cf = store.cf("requests")?;
//!
//! // Read one value.
//! let maybe_val = store.get(&cf, b"req:abc123").await?;
//!
//! // Write atomically with a transaction.
//! let mut txn = store.begin_rw().await?;
//! txn.put(&cf, b"req:abc123", b"submitted").await?;
//! txn.commit().await?;
//! # Ok(()) }
//! ```

#![forbid(unsafe_code)]

pub mod mock;

use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use thiserror::Error;

// ═══════════════════════════════════════════════════════════════════
// Errors
// ═══════════════════════════════════════════════════════════════════

#[derive(Debug, Error)]
pub enum KvError {
    /// The requested column family does not exist and could not be
    /// auto-created (the backend was configured with
    /// `auto_create_cf = false`).
    #[error("unknown column family: {0}")]
    UnknownCf(String),

    /// A transaction conflict occurred. For RocksDB, this is pessimistic
    /// lock failure; for TiKV, this is OCC validation failure at commit.
    #[error("transaction conflict")]
    TxnConflict,

    /// A transaction was aborted explicitly.
    #[error("transaction aborted")]
    TxnAborted,

    /// Key was not found (only returned by methods that explicitly
    /// distinguish "missing" from "ok(None)").
    #[error("key not found")]
    NotFound,

    /// An I/O error occurred in the underlying backend.
    #[error("backend i/o error: {0}")]
    Io(String),

    /// A serialization error occurred while encoding or decoding a
    /// typed value.
    #[error("serialization error: {0}")]
    Serde(String),

    /// A backend-specific error not mappable to the above.
    #[error("backend error: {0}")]
    Backend(String),

    /// The backend does not support this operation. Callers should
    /// gate optional features on [`KvStore::capabilities`].
    #[error("operation not supported: {0}")]
    Unsupported(&'static str),
}

impl From<serde_json::Error> for KvError {
    fn from(e: serde_json::Error) -> Self {
        Self::Serde(e.to_string())
    }
}

pub type KvResult<T> = Result<T, KvError>;

// ═══════════════════════════════════════════════════════════════════
// Column families
// ═══════════════════════════════════════════════════════════════════

/// A handle to a column family. CFs are declared at store-open time
/// and named by string. Backends map CFs to their native storage unit
/// (RocksDB column family, TiKV raw/txn namespace).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ColumnFamily {
    pub name: String,
}

impl ColumnFamily {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

// ═══════════════════════════════════════════════════════════════════
// Read / write options
// ═══════════════════════════════════════════════════════════════════

/// Options for read operations.
#[derive(Debug, Clone, Default)]
pub struct ReadOptions {
    /// Read from a specific snapshot (ignored if backend does not
    /// support snapshots).
    pub snapshot: Option<SnapshotHandle>,
    /// Use async I/O if the backend supports it (RocksDB io_uring).
    pub async_io: bool,
    /// Fill block cache with reads (set false for range scans over
    /// cold data that you don't want to pollute the cache with).
    pub fill_cache: bool,
}

/// Options for write operations.
#[derive(Debug, Clone, Default)]
pub struct WriteOptions {
    /// If true, fsync after write. Defaults to false (WAL only).
    pub sync: bool,
    /// If true, disable the WAL (faster but data loss on crash;
    /// useful for bulk loads that will be re-driven from source).
    pub disable_wal: bool,
}

/// Opaque snapshot handle.
#[derive(Debug, Clone)]
pub struct SnapshotHandle(pub u64);

// ═══════════════════════════════════════════════════════════════════
// Iterators
// ═══════════════════════════════════════════════════════════════════

/// Direction of iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    #[default]
    Forward,
    Reverse,
}

/// Scan range specification.
#[derive(Debug, Clone, Default)]
pub struct ScanRange {
    /// Inclusive lower bound, or unbounded if None.
    pub start: Option<Vec<u8>>,
    /// Exclusive upper bound, or unbounded if None.
    pub end: Option<Vec<u8>>,
    /// Prefix scan shortcut — if set, start/end are ignored.
    pub prefix: Option<Vec<u8>>,
    /// Maximum entries to return (0 = unlimited).
    pub limit: usize,
    /// Iteration direction.
    pub direction: Direction,
}

impl ScanRange {
    pub fn prefix(p: impl Into<Vec<u8>>) -> Self {
        Self { prefix: Some(p.into()), direction: Direction::Forward, ..Default::default() }
    }
    pub fn all() -> Self {
        Self { direction: Direction::Forward, ..Default::default() }
    }
    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }
    pub fn reverse(mut self) -> Self {
        self.direction = Direction::Reverse;
        self
    }
}

// ═══════════════════════════════════════════════════════════════════
// Transactions
// ═══════════════════════════════════════════════════════════════════

/// Transaction marker — read-only vs read-write. Used as a
/// phantom type so the compiler rejects writes to a read-only txn.
pub mod mode {
    pub struct Ro;
    pub struct Rw;
}

/// Abstract transaction handle. Concrete backends implement this
/// trait twice (read-only + read-write) via the
/// [`ReadTxn`] and [`WriteTxn`] traits.
#[async_trait]
pub trait ReadTxn: Send + Sync {
    /// Fetch a value by key. Returns `None` if the key is absent.
    async fn get(&self, cf: &ColumnFamily, key: &[u8]) -> KvResult<Option<Bytes>>;

    /// Scan a range within a column family. Returns an in-memory Vec;
    /// for very large ranges, prefer a streaming API (TBD).
    async fn scan(
        &self,
        cf: &ColumnFamily,
        range: ScanRange,
    ) -> KvResult<Vec<(Bytes, Bytes)>>;

    /// Commit (no-op for read-only txns, but releases backend resources).
    async fn rollback(self: Box<Self>) -> KvResult<()>;
}

#[async_trait]
pub trait WriteTxn: ReadTxn + Send + Sync {
    /// Insert or overwrite a key.
    async fn put(&mut self, cf: &ColumnFamily, key: &[u8], value: &[u8]) -> KvResult<()>;

    /// Delete a single key.
    async fn delete(&mut self, cf: &ColumnFamily, key: &[u8]) -> KvResult<()>;

    /// Delete a contiguous range (both inclusive start, exclusive end).
    /// Backends may implement this as a single operation (RocksDB
    /// `delete_range`) or as N individual deletes (TiKV).
    async fn delete_range(
        &mut self,
        cf: &ColumnFamily,
        start: &[u8],
        end: &[u8],
    ) -> KvResult<()>;

    /// Atomic CAS: put only if the existing value matches expected
    /// (None = only put if absent). Returns true if the CAS succeeded.
    async fn compare_and_put(
        &mut self,
        cf: &ColumnFamily,
        key: &[u8],
        expected: Option<&[u8]>,
        new_value: &[u8],
    ) -> KvResult<bool>;

    /// Commit all writes atomically. On conflict returns
    /// [`KvError::TxnConflict`]; the caller should retry from the
    /// beginning of the logical transaction.
    async fn commit(self: Box<Self>) -> KvResult<()>;
}

// ═══════════════════════════════════════════════════════════════════
// Watch / subscribe
// ═══════════════════════════════════════════════════════════════════

/// A change event emitted by a watch subscription.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KvEvent {
    pub cf: String,
    pub key: Vec<u8>,
    pub kind: KvEventKind,
    /// Monotonic sequence number, used to resume subscriptions
    /// after disconnection.
    pub seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KvEventKind {
    Put,
    Delete,
}

// ═══════════════════════════════════════════════════════════════════
// Capabilities
// ═══════════════════════════════════════════════════════════════════

/// Per-backend capability flags. Callers use these to avoid attempting
/// unsupported operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// Backend supports ACID multi-key transactions.
    pub transactions: bool,
    /// Backend supports `delete_range` as a single operation.
    pub delete_range: bool,
    /// Backend supports consistent snapshots.
    pub snapshots: bool,
    /// Backend supports native change-data-capture (watch).
    pub watch: bool,
    /// Backend replicates via Raft (true for TiKV).
    pub raft: bool,
    /// Backend is distributed across multiple nodes.
    pub distributed: bool,
}

impl Capabilities {
    pub const ROCKSDB: Capabilities = Capabilities {
        transactions: true,
        delete_range: true,
        snapshots: true,
        watch: false,       // emulated via polling
        raft: false,
        distributed: false,
    };
    pub const TIKV: Capabilities = Capabilities {
        transactions: true,
        delete_range: false, // emulated via scan+delete
        snapshots: true,
        watch: true,
        raft: true,
        distributed: true,
    };
}

// ═══════════════════════════════════════════════════════════════════
// Deployment mode
// ═══════════════════════════════════════════════════════════════════

/// Top-level deployment mode. Maps to concrete KV backend at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentMode {
    /// Single-node, on-disk RocksDB. Simplest to deploy;
    /// no external dependencies.
    Embedded,
    /// Distributed TiKV cluster with Placement Driver. Raft-replicated.
    /// Horizontally scalable.
    Service,
}

impl Default for DeploymentMode {
    fn default() -> Self { Self::Embedded }
}

// ═══════════════════════════════════════════════════════════════════
// Core trait
// ═══════════════════════════════════════════════════════════════════

/// The main KV store trait. Every concrete backend implements this.
#[async_trait]
pub trait KvStore: Send + Sync {
    // ---------------- introspection ----------------

    /// Backend identifier ("rocksdb", "tikv", "memory").
    fn backend_name(&self) -> &str;

    /// Backend capabilities.
    fn capabilities(&self) -> Capabilities;

    // ---------------- column families ----------------

    /// Return a handle for an existing column family, or create it if
    /// the store was opened with `auto_create_cf = true`.
    fn cf(&self, name: &str) -> KvResult<ColumnFamily>;

    /// List all column families.
    async fn list_cfs(&self) -> KvResult<Vec<String>>;

    // ---------------- direct (auto-txn) access ----------------

    /// Single-key get without an explicit transaction.
    async fn get(&self, cf: &ColumnFamily, key: &[u8]) -> KvResult<Option<Bytes>>;

    /// Single-key put without an explicit transaction.
    async fn put(&self, cf: &ColumnFamily, key: &[u8], value: &[u8]) -> KvResult<()>;

    /// Single-key delete without an explicit transaction.
    async fn delete(&self, cf: &ColumnFamily, key: &[u8]) -> KvResult<()>;

    /// Prefix scan without an explicit transaction.
    async fn scan(
        &self,
        cf: &ColumnFamily,
        range: ScanRange,
    ) -> KvResult<Vec<(Bytes, Bytes)>>;

    // ---------------- transactional access ----------------

    /// Start a read-only transaction / consistent snapshot.
    async fn begin_ro(&self) -> KvResult<Box<dyn ReadTxn>>;

    /// Start a read-write transaction.
    async fn begin_rw(&self) -> KvResult<Box<dyn WriteTxn>>;

    // ---------------- watch ----------------

    /// Subscribe to change events for a column family prefix.
    /// Returns a channel receiver that emits [`KvEvent`]s.
    ///
    /// If [`Capabilities::watch`] is false, backends may implement
    /// this via polling (periodic diff) or return
    /// [`KvError::Unsupported`].
    async fn watch(
        &self,
        cf: &ColumnFamily,
        key_prefix: &[u8],
        since_seq: Option<u64>,
    ) -> KvResult<tokio::sync::mpsc::Receiver<KvEvent>>;

    // ---------------- lifecycle ----------------

    /// Force a checkpoint / flush to stable storage.
    async fn flush(&self) -> KvResult<()>;

    /// Gracefully close the store. After this, no further operations
    /// should be issued.
    async fn close(self: Arc<Self>) -> KvResult<()>;
}

// ═══════════════════════════════════════════════════════════════════
// Typed convenience layer
// ═══════════════════════════════════════════════════════════════════

/// JSON-serialized typed KV helpers. Most callers use these rather
/// than the raw `Vec<u8>` trait methods.
pub async fn put_json<T: Serialize>(
    store: &impl KvStore,
    cf: &ColumnFamily,
    key: &[u8],
    value: &T,
) -> KvResult<()> {
    let bytes = serde_json::to_vec(value)?;
    store.put(cf, key, &bytes).await
}

pub async fn get_json<T: for<'de> Deserialize<'de>>(
    store: &impl KvStore,
    cf: &ColumnFamily,
    key: &[u8],
) -> KvResult<Option<T>> {
    match store.get(cf, key).await? {
        None => Ok(None),
        Some(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
    }
}

pub async fn scan_json<T: for<'de> Deserialize<'de>>(
    store: &impl KvStore,
    cf: &ColumnFamily,
    range: ScanRange,
) -> KvResult<Vec<(Bytes, T)>> {
    let rows = store.scan(cf, range).await?;
    let mut out = Vec::with_capacity(rows.len());
    for (k, v) in rows {
        out.push((k, serde_json::from_slice(&v)?));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_differ_between_backends() {
        let r = Capabilities::ROCKSDB;
        let t = Capabilities::TIKV;
        assert!(!r.distributed);
        assert!(t.distributed);
        assert!(!r.watch);
        assert!(t.watch);
    }

    #[test]
    fn scan_range_prefix_builder() {
        let r = ScanRange::prefix("req:").with_limit(10);
        assert_eq!(r.prefix.as_deref(), Some(b"req:" as &[u8]));
        assert_eq!(r.limit, 10);
    }

    #[test]
    fn column_family_handles_compare() {
        let a = ColumnFamily::new("requests");
        let b = ColumnFamily::new("requests");
        let c = ColumnFamily::new("audit");
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn default_deployment_is_embedded() {
        assert_eq!(DeploymentMode::default(), DeploymentMode::Embedded);
    }

    #[test]
    fn kv_error_from_serde_json() {
        let bad: serde_json::Error = serde_json::from_str::<i32>("not json").unwrap_err();
        let e: KvError = bad.into();
        assert!(matches!(e, KvError::Serde(_)));
    }
}
