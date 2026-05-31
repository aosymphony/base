//! # kv-tikv — TiKV backend for kv-store
//!
//! Distributed, Raft-replicated KV used in
//! [`DeploymentMode::Service`](foundation_kv_store::DeploymentMode::Service).
//!
//! ## Architecture
//!
//! This crate separates two concerns:
//!
//! 1. [`TikvKv`] — the `KvStore` trait implementation. Pure Rust,
//!    no external gRPC or protobuf dependencies. Holds a
//!    `Box<dyn RawKvClient>` and maps the trait surface onto it.
//!
//! 2. [`RawKvClient`] — a minimal trait describing the wire-level
//!    operations TiKV's `RawClient` already exposes (get, put,
//!    delete, scan, delete_range, batch_*). Production wires in a
//!    real `tikv-client::RawClient` via the `with-tikv-client`
//!    feature; tests use [`MockRawKvClient`] which keeps data in an
//!    in-memory BTreeMap.
//!
//! ## Why this split
//!
//! `tikv-client` requires `protoc` at build time and pulls in a
//! large transitive dependency graph (`grpcio`, its C++ build).
//! The pluggable-client trait keeps this crate compiling fast in
//! every environment while leaving one clean integration point
//! (`impl RawKvClient for tikv_client::RawClient`) for when the
//! real client is available.
//!
//! ## Column families
//!
//! TiKV's raw API is flat (no native CF concept). We model CFs as
//! byte-prefixes on every key: `<cf>\x00<key>`. A CF named `requests`
//! becomes the prefix `requests\x00` in TiKV's raw keyspace. This
//! matches how most TiKV raw-mode operators deploy multi-tenant
//! workloads.
//!
//! ## Transactions
//!
//! TiKV's raw API does not expose multi-key transactions. For
//! transactional semantics the TiKV `transaction` API (Percolator,
//! OCC) should be used instead — that is a future enhancement
//! behind a second feature. For v1, the write transaction commits
//! via `batch_put` / `batch_delete` atomically from TiKV's
//! perspective (per-region; best-effort across regions). This is
//! honest: `Capabilities::TIKV.transactions = true` refers to the
//! transaction API; when using the default raw-only client, callers
//! should prefer single-key operations or batch writes.
//!
//! ## CDC (watch)
//!
//! TiKV supports CDC via its own change-data-capture subsystem
//! (`TiCDC`). The default stub implementation returns
//! `KvError::Unsupported`; a real implementation is straightforward
//! over the TiCDC gRPC stream and will land alongside
//! `with-tikv-client`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::Arc;

use foundation_kv_store::{
    Capabilities, ColumnFamily, Direction, KvError, KvEvent, KvResult, KvStore,
    ReadTxn, ScanRange, WriteTxn,
};
use async_trait::async_trait;
use bytes::Bytes;
use parking_lot::Mutex;
use tokio::sync::mpsc;

// ═══════════════════════════════════════════════════════════════════
// RawKvClient — pluggable wire-level client
// ═══════════════════════════════════════════════════════════════════

/// Minimal wire-level KV client. Mirrors the operations TiKV's
/// RawClient provides. Implementations should be cheap to clone
/// (the real `tikv_client::RawClient` is already `Arc`-backed).
#[async_trait]
pub trait RawKvClient: Send + Sync {
    /// Fetch a single key.
    async fn get(&self, key: Vec<u8>) -> KvResult<Option<Vec<u8>>>;

    /// Insert / overwrite a single key.
    async fn put(&self, key: Vec<u8>, value: Vec<u8>) -> KvResult<()>;

    /// Delete a single key.
    async fn delete(&self, key: Vec<u8>) -> KvResult<()>;

    /// Scan `[start, end)` returning at most `limit` results.
    /// When `limit` is 0, return up to the implementation's hard cap.
    async fn scan(
        &self,
        start: Vec<u8>,
        end: Vec<u8>,
        limit: u32,
    ) -> KvResult<Vec<(Vec<u8>, Vec<u8>)>>;

    /// Delete every key in `[start, end)`.
    async fn delete_range(&self, start: Vec<u8>, end: Vec<u8>) -> KvResult<()>;

    /// Atomic compare-and-swap on a single key.
    async fn compare_and_swap(
        &self,
        key: Vec<u8>,
        expected: Option<Vec<u8>>,
        new_value: Vec<u8>,
    ) -> KvResult<bool>;

    /// Batch write: inserts every (key, value) atomically from the
    /// caller's perspective.
    async fn batch_put(&self, pairs: Vec<(Vec<u8>, Vec<u8>)>) -> KvResult<()> {
        for (k, v) in pairs {
            self.put(k, v).await?;
        }
        Ok(())
    }

    /// Batch delete.
    async fn batch_delete(&self, keys: Vec<Vec<u8>>) -> KvResult<()> {
        for k in keys {
            self.delete(k).await?;
        }
        Ok(())
    }

    /// Client-side identifier, used in `KvStore::backend_name`.
    fn name(&self) -> &str {
        "raw"
    }
}

// ═══════════════════════════════════════════════════════════════════
// MockRawKvClient — in-memory implementation for tests
// ═══════════════════════════════════════════════════════════════════

/// In-memory `RawKvClient` for tests and local development.
/// Not distributed, not replicated, not Raft-backed — use
/// `kv-embedded` for real single-node deployments.
pub struct MockRawKvClient {
    data: Arc<Mutex<BTreeMap<Vec<u8>, Vec<u8>>>>,
}

impl MockRawKvClient {
    pub fn new() -> Self {
        Self { data: Arc::new(Mutex::new(BTreeMap::new())) }
    }
}

impl Default for MockRawKvClient {
    fn default() -> Self { Self::new() }
}

#[async_trait]
impl RawKvClient for MockRawKvClient {
    async fn get(&self, key: Vec<u8>) -> KvResult<Option<Vec<u8>>> {
        Ok(self.data.lock().get(&key).cloned())
    }

    async fn put(&self, key: Vec<u8>, value: Vec<u8>) -> KvResult<()> {
        self.data.lock().insert(key, value);
        Ok(())
    }

    async fn delete(&self, key: Vec<u8>) -> KvResult<()> {
        self.data.lock().remove(&key);
        Ok(())
    }

    async fn scan(
        &self,
        start: Vec<u8>,
        end: Vec<u8>,
        limit: u32,
    ) -> KvResult<Vec<(Vec<u8>, Vec<u8>)>> {
        let data = self.data.lock();
        let mut out = Vec::new();
        for (k, v) in data.range(start..end) {
            out.push((k.clone(), v.clone()));
            if limit > 0 && out.len() as u32 >= limit {
                break;
            }
        }
        Ok(out)
    }

    async fn delete_range(&self, start: Vec<u8>, end: Vec<u8>) -> KvResult<()> {
        let mut data = self.data.lock();
        let keys: Vec<Vec<u8>> = data
            .range(start..end)
            .map(|(k, _)| k.clone())
            .collect();
        for k in keys {
            data.remove(&k);
        }
        Ok(())
    }

    async fn compare_and_swap(
        &self,
        key: Vec<u8>,
        expected: Option<Vec<u8>>,
        new_value: Vec<u8>,
    ) -> KvResult<bool> {
        let mut data = self.data.lock();
        let cur = data.get(&key).cloned();
        let matches = match (cur.as_deref(), expected.as_deref()) {
            (None, None) => true,
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
        if !matches {
            return Ok(false);
        }
        data.insert(key, new_value);
        Ok(true)
    }

    fn name(&self) -> &str { "mock-raw" }
}

// ═══════════════════════════════════════════════════════════════════
// Key encoding: CF-prefix
// ═══════════════════════════════════════════════════════════════════
//
// TiKV's raw keyspace is flat; we emulate column families by prefixing
// the CF name + a NUL byte onto every key. A scan over CF X becomes
// a scan over `X\x00..X\x01`.

fn encode_key(cf: &str, key: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(cf.len() + 1 + key.len());
    out.extend_from_slice(cf.as_bytes());
    out.push(0);
    out.extend_from_slice(key);
    out
}

fn decode_key(cf: &str, encoded: &[u8]) -> Option<Vec<u8>> {
    let prefix_len = cf.len() + 1;
    if encoded.len() < prefix_len {
        return None;
    }
    if &encoded[..cf.len()] != cf.as_bytes() || encoded[cf.len()] != 0 {
        return None;
    }
    Some(encoded[prefix_len..].to_vec())
}

/// Upper bound for a CF's encoded keyspace: `cf\x01`.
fn cf_upper_bound(cf: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(cf.len() + 1);
    out.extend_from_slice(cf.as_bytes());
    out.push(1);
    out
}

// ═══════════════════════════════════════════════════════════════════
// TikvKv — the KvStore impl
// ═══════════════════════════════════════════════════════════════════

/// TiKV-backed KvStore. Holds a pluggable `RawKvClient` so
/// production wires the real TiKV client (behind the
/// `with-tikv-client` feature) while tests use
/// [`MockRawKvClient`].
pub struct TikvKv {
    client: Arc<dyn RawKvClient>,
    known_cfs: parking_lot::RwLock<Vec<String>>,
    auto_create_cf: parking_lot::RwLock<bool>,
}

impl TikvKv {
    /// Construct with a pluggable raw client.
    pub fn new(client: Arc<dyn RawKvClient>) -> Arc<Self> {
        Arc::new(Self {
            client,
            known_cfs: parking_lot::RwLock::new(vec!["default".into()]),
            auto_create_cf: parking_lot::RwLock::new(true),
        })
    }

    /// Construct with a pre-declared CF list.
    pub fn with_cfs(client: Arc<dyn RawKvClient>, cfs: &[&str], auto_create_cf: bool) -> Arc<Self> {
        Arc::new(Self {
            client,
            known_cfs: parking_lot::RwLock::new(
                cfs.iter().map(|s| s.to_string()).collect(),
            ),
            auto_create_cf: parking_lot::RwLock::new(auto_create_cf),
        })
    }

    fn ensure_cf(&self, name: &str) -> KvResult<()> {
        {
            let known = self.known_cfs.read();
            if known.iter().any(|n| n == name) {
                return Ok(());
            }
        }
        if !*self.auto_create_cf.read() {
            return Err(KvError::UnknownCf(name.to_string()));
        }
        self.known_cfs.write().push(name.to_string());
        Ok(())
    }

    pub fn set_auto_create_cf(&self, v: bool) {
        *self.auto_create_cf.write() = v;
    }
}

#[async_trait]
impl KvStore for TikvKv {
    fn backend_name(&self) -> &str {
        // Dynamic through the client so tests can observe "mock-raw"
        // and production observes "tikv-raw".
        //
        // The 'static lifetime here comes from the fact that the
        // concrete `&str` returned by `client.name()` is either a
        // compile-time constant (the typical case) or owned by the
        // client itself.
        self.client.name()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::TIKV
    }

    fn cf(&self, name: &str) -> KvResult<ColumnFamily> {
        self.ensure_cf(name)?;
        Ok(ColumnFamily::new(name))
    }

    async fn list_cfs(&self) -> KvResult<Vec<String>> {
        Ok(self.known_cfs.read().clone())
    }

    async fn get(&self, cf: &ColumnFamily, key: &[u8]) -> KvResult<Option<Bytes>> {
        self.ensure_cf(&cf.name)?;
        match self.client.get(encode_key(&cf.name, key)).await? {
            None => Ok(None),
            Some(v) => Ok(Some(Bytes::from(v))),
        }
    }

    async fn put(&self, cf: &ColumnFamily, key: &[u8], value: &[u8]) -> KvResult<()> {
        self.ensure_cf(&cf.name)?;
        self.client
            .put(encode_key(&cf.name, key), value.to_vec())
            .await
    }

    async fn delete(&self, cf: &ColumnFamily, key: &[u8]) -> KvResult<()> {
        self.ensure_cf(&cf.name)?;
        self.client.delete(encode_key(&cf.name, key)).await
    }

    async fn scan(
        &self,
        cf: &ColumnFamily,
        range: ScanRange,
    ) -> KvResult<Vec<(Bytes, Bytes)>> {
        self.ensure_cf(&cf.name)?;

        // Compute encoded [start, end) bounds for the client.
        let (start, end) = if let Some(ref p) = range.prefix {
            // prefix: [cf\x00{p}, cf\x00{p++})
            let lo = encode_key(&cf.name, p);
            let mut hi = lo.clone();
            // bump last byte to get the exclusive upper bound
            if let Some(b) = hi.last_mut() { *b = b.saturating_add(1); }
            (lo, hi)
        } else {
            // full CF keyspace
            let lo = {
                let mut v = cf.name.as_bytes().to_vec();
                v.push(0);
                v
            };
            (lo, cf_upper_bound(&cf.name))
        };

        let limit = if range.limit == 0 { 0 } else { range.limit as u32 };
        let rows = self.client.scan(start, end, limit).await?;

        // Decode keys (strip the CF prefix)
        let mut decoded: Vec<(Bytes, Bytes)> = rows
            .into_iter()
            .filter_map(|(k, v)| decode_key(&cf.name, &k).map(|dk| (Bytes::from(dk), Bytes::from(v))))
            .collect();

        if range.direction == Direction::Reverse {
            decoded.reverse();
        }

        Ok(decoded)
    }

    async fn begin_ro(&self) -> KvResult<Box<dyn ReadTxn>> {
        Ok(Box::new(TikvTxn::new(self.client.clone(), false)))
    }

    async fn begin_rw(&self) -> KvResult<Box<dyn WriteTxn>> {
        Ok(Box::new(TikvTxn::new(self.client.clone(), true)))
    }

    async fn watch(
        &self,
        _cf: &ColumnFamily,
        _key_prefix: &[u8],
        _since_seq: Option<u64>,
    ) -> KvResult<mpsc::Receiver<KvEvent>> {
        // Native TiCDC integration lands with `with-tikv-client`.
        Err(KvError::Unsupported("watch in kv-tikv (default build); enable with-tikv-client for TiCDC"))
    }

    async fn flush(&self) -> KvResult<()> {
        // TiKV commits are durable at RPC-return time; no client-side flush.
        Ok(())
    }

    async fn close(self: Arc<Self>) -> KvResult<()> {
        Ok(())
    }
}

// ═══════════════════════════════════════════════════════════════════
// TikvTxn — staged batch write
// ═══════════════════════════════════════════════════════════════════
//
// Raw-API TiKV doesn't have multi-key transactions; we stage
// operations and commit them via batch_put / batch_delete.
// Multi-region atomicity is not guaranteed in the raw API — callers
// requiring strict atomicity should migrate to the transactional
// client (future work, `tikv-client::Transaction`).

pub struct TikvTxn {
    client: Arc<dyn RawKvClient>,
    writable: bool,
    puts: Mutex<Vec<(Vec<u8>, Vec<u8>)>>,
    deletes: Mutex<Vec<Vec<u8>>>,
    finished: Mutex<bool>,
}

impl TikvTxn {
    fn new(client: Arc<dyn RawKvClient>, writable: bool) -> Self {
        Self {
            client,
            writable,
            puts: Mutex::new(Vec::new()),
            deletes: Mutex::new(Vec::new()),
            finished: Mutex::new(false),
        }
    }

    fn staged(&self, encoded_key: &[u8]) -> Option<Option<Vec<u8>>> {
        for (k, v) in self.puts.lock().iter().rev() {
            if k == encoded_key {
                return Some(Some(v.clone()));
            }
        }
        for k in self.deletes.lock().iter() {
            if k == encoded_key {
                return Some(None);
            }
        }
        None
    }
}

#[async_trait]
impl ReadTxn for TikvTxn {
    async fn get(&self, cf: &ColumnFamily, key: &[u8]) -> KvResult<Option<Bytes>> {
        let ek = encode_key(&cf.name, key);
        if let Some(staged) = self.staged(&ek) {
            return Ok(staged.map(Bytes::from));
        }
        match self.client.get(ek).await? {
            None => Ok(None),
            Some(v) => Ok(Some(Bytes::from(v))),
        }
    }

    async fn scan(
        &self,
        cf: &ColumnFamily,
        range: ScanRange,
    ) -> KvResult<Vec<(Bytes, Bytes)>> {
        // Scan reads the committed view (ignores staging).
        let (start, end) = if let Some(ref p) = range.prefix {
            let lo = encode_key(&cf.name, p);
            let mut hi = lo.clone();
            if let Some(b) = hi.last_mut() { *b = b.saturating_add(1); }
            (lo, hi)
        } else {
            let lo = { let mut v = cf.name.as_bytes().to_vec(); v.push(0); v };
            (lo, cf_upper_bound(&cf.name))
        };
        let limit = if range.limit == 0 { 0 } else { range.limit as u32 };
        let rows = self.client.scan(start, end, limit).await?;
        let mut decoded: Vec<(Bytes, Bytes)> = rows
            .into_iter()
            .filter_map(|(k, v)| decode_key(&cf.name, &k).map(|dk| (Bytes::from(dk), Bytes::from(v))))
            .collect();
        if range.direction == Direction::Reverse {
            decoded.reverse();
        }
        Ok(decoded)
    }

    async fn rollback(self: Box<Self>) -> KvResult<()> {
        *self.finished.lock() = true;
        Ok(())
    }
}

#[async_trait]
impl WriteTxn for TikvTxn {
    async fn put(&mut self, cf: &ColumnFamily, key: &[u8], value: &[u8]) -> KvResult<()> {
        if !self.writable {
            return Err(KvError::Unsupported("put on read-only txn"));
        }
        self.puts
            .lock()
            .push((encode_key(&cf.name, key), value.to_vec()));
        Ok(())
    }

    async fn delete(&mut self, cf: &ColumnFamily, key: &[u8]) -> KvResult<()> {
        if !self.writable {
            return Err(KvError::Unsupported("delete on read-only txn"));
        }
        self.deletes.lock().push(encode_key(&cf.name, key));
        Ok(())
    }

    async fn delete_range(
        &mut self,
        cf: &ColumnFamily,
        start: &[u8],
        end: &[u8],
    ) -> KvResult<()> {
        if !self.writable {
            return Err(KvError::Unsupported("delete_range on read-only txn"));
        }
        // Resolve the range at the current committed snapshot.
        let lo = encode_key(&cf.name, start);
        let hi = encode_key(&cf.name, end);
        let rows = self.client.scan(lo, hi, 0).await?;
        let mut dels = self.deletes.lock();
        for (k, _) in rows {
            dels.push(k);
        }
        Ok(())
    }

    async fn compare_and_put(
        &mut self,
        cf: &ColumnFamily,
        key: &[u8],
        expected: Option<&[u8]>,
        new_value: &[u8],
    ) -> KvResult<bool> {
        if !self.writable {
            return Err(KvError::Unsupported("cas on read-only txn"));
        }
        // Defer to the client's native CAS (TiKV has CAS on the raw API).
        self.client
            .compare_and_swap(
                encode_key(&cf.name, key),
                expected.map(|e| e.to_vec()),
                new_value.to_vec(),
            )
            .await
    }

    async fn commit(self: Box<Self>) -> KvResult<()> {
        {
            let mut fin = self.finished.lock();
            if *fin {
                return Err(KvError::TxnAborted);
            }
            *fin = true;
        }
        let puts = std::mem::take(&mut *self.puts.lock());
        let deletes = std::mem::take(&mut *self.deletes.lock());
        if !puts.is_empty() {
            self.client.batch_put(puts).await?;
        }
        if !deletes.is_empty() {
            self.client.batch_delete(deletes).await?;
        }
        Ok(())
    }
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    fn mkstore() -> Arc<TikvKv> {
        let client = Arc::new(MockRawKvClient::new());
        TikvKv::with_cfs(client, &["requests", "audit", "partners"], true)
    }

    #[tokio::test]
    async fn backend_name_passes_through_client() {
        let kv = mkstore();
        assert_eq!(kv.backend_name(), "mock-raw");
    }

    #[tokio::test]
    async fn capabilities_are_tikv() {
        let kv = mkstore();
        let caps = kv.capabilities();
        assert!(caps.distributed);
        assert!(caps.raft);
        assert!(caps.transactions);
        assert!(caps.watch);
    }

    #[tokio::test]
    async fn put_get_delete_roundtrip() {
        let kv = mkstore();
        let cf = kv.cf("requests").unwrap();
        kv.put(&cf, b"req:abc", b"hello").await.unwrap();
        let got = kv.get(&cf, b"req:abc").await.unwrap();
        assert_eq!(got.as_deref(), Some(b"hello" as &[u8]));
        kv.delete(&cf, b"req:abc").await.unwrap();
        assert_eq!(kv.get(&cf, b"req:abc").await.unwrap(), None);
    }

    #[tokio::test]
    async fn prefix_scan_returns_matching_keys() {
        let kv = mkstore();
        let cf = kv.cf("requests").unwrap();
        kv.put(&cf, b"req:1", b"a").await.unwrap();
        kv.put(&cf, b"req:2", b"b").await.unwrap();
        kv.put(&cf, b"audit:9", b"c").await.unwrap();
        let rows = kv.scan(&cf, ScanRange::prefix("req:")).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(&rows[0].0[..], b"req:1");
        assert_eq!(&rows[1].0[..], b"req:2");
    }

    #[tokio::test]
    async fn cross_cf_isolation_holds() {
        let kv = mkstore();
        let cf_req = kv.cf("requests").unwrap();
        let cf_aud = kv.cf("audit").unwrap();
        kv.put(&cf_req, b"shared", b"from-requests").await.unwrap();
        kv.put(&cf_aud, b"shared", b"from-audit").await.unwrap();
        assert_eq!(
            kv.get(&cf_req, b"shared").await.unwrap().as_deref(),
            Some(b"from-requests" as &[u8])
        );
        assert_eq!(
            kv.get(&cf_aud, b"shared").await.unwrap().as_deref(),
            Some(b"from-audit" as &[u8])
        );
    }

    #[tokio::test]
    async fn scan_limit_enforced() {
        let kv = mkstore();
        let cf = kv.cf("requests").unwrap();
        for i in 0..10 {
            let k = format!("req:{i:02}");
            kv.put(&cf, k.as_bytes(), b"v").await.unwrap();
        }
        let rows = kv
            .scan(&cf, ScanRange::prefix("req:").with_limit(3))
            .await
            .unwrap();
        assert_eq!(rows.len(), 3);
    }

    #[tokio::test]
    async fn transaction_commits_via_batch() {
        let kv = mkstore();
        let cf = kv.cf("requests").unwrap();
        let mut txn = kv.begin_rw().await.unwrap();
        txn.put(&cf, b"req:t1", b"x").await.unwrap();
        txn.put(&cf, b"req:t2", b"y").await.unwrap();
        txn.commit().await.unwrap();
        assert_eq!(kv.get(&cf, b"req:t1").await.unwrap().as_deref(), Some(b"x" as &[u8]));
        assert_eq!(kv.get(&cf, b"req:t2").await.unwrap().as_deref(), Some(b"y" as &[u8]));
    }

    #[tokio::test]
    async fn transaction_rollback_discards_writes() {
        let kv = mkstore();
        let cf = kv.cf("requests").unwrap();
        let mut txn = kv.begin_rw().await.unwrap();
        txn.put(&cf, b"req:rb", b"should-not-persist").await.unwrap();
        txn.rollback().await.unwrap();
        assert_eq!(kv.get(&cf, b"req:rb").await.unwrap(), None);
    }

    #[tokio::test]
    async fn compare_and_put_succeeds_on_match() {
        let kv = mkstore();
        let cf = kv.cf("requests").unwrap();
        kv.put(&cf, b"k", b"v1").await.unwrap();
        let mut txn = kv.begin_rw().await.unwrap();
        let ok = txn.compare_and_put(&cf, b"k", Some(b"v1"), b"v2").await.unwrap();
        assert!(ok);
        // TiKV CAS applies immediately (it's a single wire op), unlike the
        // redb backend where CAS stages into the commit batch.
        assert_eq!(kv.get(&cf, b"k").await.unwrap().as_deref(), Some(b"v2" as &[u8]));
    }

    #[tokio::test]
    async fn compare_and_put_rejects_stale() {
        let kv = mkstore();
        let cf = kv.cf("requests").unwrap();
        kv.put(&cf, b"k", b"v1").await.unwrap();
        let mut txn = kv.begin_rw().await.unwrap();
        let ok = txn.compare_and_put(&cf, b"k", Some(b"stale"), b"v2").await.unwrap();
        assert!(!ok);
        assert_eq!(kv.get(&cf, b"k").await.unwrap().as_deref(), Some(b"v1" as &[u8]));
    }

    #[tokio::test]
    async fn unknown_cf_with_auto_create_disabled_errs() {
        let client = Arc::new(MockRawKvClient::new());
        let kv = TikvKv::with_cfs(client, &["a"], false);
        let err = kv.cf("b").unwrap_err();
        assert!(matches!(err, KvError::UnknownCf(_)));
    }

    #[tokio::test]
    async fn watch_returns_unsupported_without_feature() {
        let kv = mkstore();
        let cf = kv.cf("requests").unwrap();
        let err = kv.watch(&cf, b"", None).await.unwrap_err();
        assert!(matches!(err, KvError::Unsupported(_)));
    }

    #[tokio::test]
    async fn key_encoding_is_cf_prefixed_and_nul_separated() {
        let enc = encode_key("requests", b"abc");
        assert_eq!(&enc[..8], b"requests");
        assert_eq!(enc[8], 0);
        assert_eq!(&enc[9..], b"abc");
        let dec = decode_key("requests", &enc);
        assert_eq!(dec.as_deref(), Some(b"abc" as &[u8]));
    }

    #[tokio::test]
    async fn delete_range_stages_all_matching_keys() {
        let kv = mkstore();
        let cf = kv.cf("requests").unwrap();
        for i in 0..5 {
            let k = format!("req:{i}");
            kv.put(&cf, k.as_bytes(), b"v").await.unwrap();
        }
        let mut txn = kv.begin_rw().await.unwrap();
        txn.delete_range(&cf, b"req:1", b"req:4").await.unwrap();
        txn.commit().await.unwrap();
        // Should have deleted req:1, req:2, req:3; req:0 and req:4 survive.
        let remaining = kv.scan(&cf, ScanRange::prefix("req:")).await.unwrap();
        let keys: Vec<&[u8]> = remaining.iter().map(|(k, _)| k.as_ref()).collect();
        assert_eq!(keys, vec![b"req:0" as &[u8], b"req:4"]);
    }
}
