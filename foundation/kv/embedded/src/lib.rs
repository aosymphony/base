//! # kv-embedded — embedded single-node backend for kv-store
//!
//! Pure-Rust ACID KV backed by `redb`. Used in
//! [`DeploymentMode::Embedded`](foundation_kv_store::DeploymentMode::Embedded).
//! Service-mode deployments use `kv-tikv` instead.
//!
//! ## Why redb (not RocksDB)
//!
//! RocksDB was the original first choice but its C++ codebase is heavy:
//! the bundled `librocksdb-sys` compile takes 20-40 minutes in debug
//! mode on typical CI runners and requires `libclang` plus the full
//! GCC/G++ toolchain. redb is:
//!
//! - Pure Rust (no C++ toolchain, no libclang)
//! - ACID with single-writer / multi-reader serializability
//! - Single-file on-disk layout (simpler ops than RocksDB's CF directory tree)
//! - MIT / Apache-2.0 dual-licensed (compatible sovereignty story)
//!
//! Trade-offs vs RocksDB: redb has lower throughput under very heavy
//! write contention and no compaction-tuning knobs. For AO's embedded
//! deployment target (single-tenant installs, hundreds of writes/sec
//! peak on the self-service path), redb is comfortably sufficient.
//!
//! ## Semantics
//!
//! - **Transactions**: staged-writes model. `begin_rw()` returns a
//!   handle that buffers puts/deletes in memory; `commit()` opens a
//!   single redb write txn and applies everything atomically. This
//!   keeps the `WriteTxn` trait object Send+Sync without awkward
//!   borrow-the-db-for-the-whole-txn semantics.
//! - **Column families**: modelled as named redb tables.
//! - **Snapshots**: implicit (every redb read txn is a consistent
//!   snapshot, even if it started before a concurrent writer committed).
//! - **Watch**: emulated via 200 ms polling of prefix scans.
//!   `Capabilities.watch` is `false`; TiKV backend has native CDC.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use foundation_kv_store::{
    Capabilities, ColumnFamily, Direction, KvError, KvEvent, KvEventKind, KvResult,
    KvStore, ReadTxn, ScanRange, WriteTxn,
};
use async_trait::async_trait;
use bytes::Bytes;
use parking_lot::{Mutex, RwLock};
use redb::{Database, ReadableTable, TableDefinition};
use tokio::sync::mpsc;

fn table_def(name: &str) -> TableDefinition<'_, &'static [u8], &'static [u8]> {
    TableDefinition::new(name)
}

// ═══════════════════════════════════════════════════════════════════
// EmbeddedKv
// ═══════════════════════════════════════════════════════════════════

pub struct EmbeddedKv {
    db: Arc<Database>,
    #[allow(dead_code)]
    path: PathBuf,
    known_cfs: RwLock<Vec<String>>,
    auto_create_cf: RwLock<bool>,
    seq: Arc<std::sync::atomic::AtomicU64>,
}

impl EmbeddedKv {
    /// Open an embedded store at `path`. Creates the file if absent.
    /// Auto-create-CF is on by default.
    pub async fn open(path: impl AsRef<Path>) -> KvResult<Arc<Self>> {
        Self::open_with_cfs(path, &["default"], true).await
    }

    /// Open a store with a pre-declared set of CFs.
    pub async fn open_with_cfs(
        path: impl AsRef<Path>,
        cfs: &[&str],
        auto_create_cf: bool,
    ) -> KvResult<Arc<Self>> {
        let path = path.as_ref().to_path_buf();
        let cfs_owned: Vec<String> = cfs.iter().map(|s| s.to_string()).collect();
        tokio::task::spawn_blocking(move || Self::open_blocking(path, cfs_owned, auto_create_cf))
            .await
            .map_err(|e| KvError::Io(format!("spawn_blocking: {e}")))?
    }

    fn open_blocking(
        path: PathBuf,
        cfs: Vec<String>,
        auto_create_cf: bool,
    ) -> KvResult<Arc<Self>> {
        let db = Database::create(&path)
            .map_err(|e| KvError::Backend(format!("open: {e}")))?;
        // Pre-create each CF's redb table
        let wtxn = db
            .begin_write()
            .map_err(|e| KvError::Backend(format!("init.begin_write: {e}")))?;
        for cf in &cfs {
            let td = table_def(cf);
            let _ = wtxn
                .open_table(td)
                .map_err(|e| KvError::Backend(format!("init.open_table {cf}: {e}")))?;
        }
        wtxn.commit()
            .map_err(|e| KvError::Backend(format!("init.commit: {e}")))?;

        Ok(Arc::new(Self {
            db: Arc::new(db),
            path,
            known_cfs: RwLock::new(cfs),
            auto_create_cf: RwLock::new(auto_create_cf),
            seq: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }))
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
        let wtxn = self
            .db
            .begin_write()
            .map_err(|e| KvError::Backend(format!("ensure_cf.begin_write: {e}")))?;
        {
            let td = table_def(name);
            let _ = wtxn
                .open_table(td)
                .map_err(|e| KvError::Backend(format!("ensure_cf.open_table {name}: {e}")))?;
        }
        wtxn.commit()
            .map_err(|e| KvError::Backend(format!("ensure_cf.commit: {e}")))?;
        self.known_cfs.write().push(name.to_string());
        Ok(())
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    }

    pub fn set_auto_create_cf(&self, v: bool) {
        *self.auto_create_cf.write() = v;
    }
}

// ═══════════════════════════════════════════════════════════════════
// KvStore impl
// ═══════════════════════════════════════════════════════════════════

#[async_trait]
impl KvStore for EmbeddedKv {
    fn backend_name(&self) -> &str { "embedded-redb" }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            transactions: true,
            delete_range: false,
            snapshots: true,
            watch: false,
            raft: false,
            distributed: false,
        }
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
        let db = self.db.clone();
        let cf_name = cf.name.clone();
        let key = key.to_vec();
        tokio::task::spawn_blocking(move || -> KvResult<Option<Bytes>> {
            let rtxn = db
                .begin_read()
                .map_err(|e| KvError::Backend(format!("get.begin_read: {e}")))?;
            let td = table_def(&cf_name);
            let table = match rtxn.open_table(td) {
                Ok(t) => t,
                Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
                Err(e) => return Err(KvError::Backend(format!("get.open_table: {e}"))),
            };
            let v = table
                .get(key.as_slice())
                .map_err(|e| KvError::Backend(format!("get: {e}")))?;
            Ok(v.map(|access| Bytes::from(access.value().to_vec())))
        })
        .await
        .map_err(|e| KvError::Io(format!("spawn_blocking: {e}")))?
    }

    async fn put(&self, cf: &ColumnFamily, key: &[u8], value: &[u8]) -> KvResult<()> {
        self.ensure_cf(&cf.name)?;
        let db = self.db.clone();
        let cf_name = cf.name.clone();
        let key = key.to_vec();
        let value = value.to_vec();
        tokio::task::spawn_blocking(move || -> KvResult<()> {
            let wtxn = db
                .begin_write()
                .map_err(|e| KvError::Backend(format!("put.begin_write: {e}")))?;
            {
                let td = table_def(&cf_name);
                let mut table = wtxn
                    .open_table(td)
                    .map_err(|e| KvError::Backend(format!("put.open_table: {e}")))?;
                table
                    .insert(key.as_slice(), value.as_slice())
                    .map_err(|e| KvError::Backend(format!("put.insert: {e}")))?;
            }
            wtxn.commit()
                .map_err(|e| KvError::Backend(format!("put.commit: {e}")))?;
            Ok(())
        })
        .await
        .map_err(|e| KvError::Io(format!("spawn_blocking: {e}")))??;
        let _ = self.next_seq();
        Ok(())
    }

    async fn delete(&self, cf: &ColumnFamily, key: &[u8]) -> KvResult<()> {
        self.ensure_cf(&cf.name)?;
        let db = self.db.clone();
        let cf_name = cf.name.clone();
        let key = key.to_vec();
        tokio::task::spawn_blocking(move || -> KvResult<()> {
            let wtxn = db
                .begin_write()
                .map_err(|e| KvError::Backend(format!("delete.begin_write: {e}")))?;
            {
                let td = table_def(&cf_name);
                let mut table = wtxn
                    .open_table(td)
                    .map_err(|e| KvError::Backend(format!("delete.open_table: {e}")))?;
                let _ = table
                    .remove(key.as_slice())
                    .map_err(|e| KvError::Backend(format!("delete.remove: {e}")))?;
            }
            wtxn.commit()
                .map_err(|e| KvError::Backend(format!("delete.commit: {e}")))?;
            Ok(())
        })
        .await
        .map_err(|e| KvError::Io(format!("spawn_blocking: {e}")))??;
        let _ = self.next_seq();
        Ok(())
    }

    async fn scan(
        &self,
        cf: &ColumnFamily,
        range: ScanRange,
    ) -> KvResult<Vec<(Bytes, Bytes)>> {
        self.ensure_cf(&cf.name)?;
        let db = self.db.clone();
        let cf_name = cf.name.clone();
        tokio::task::spawn_blocking(move || embedded_scan(&db, &cf_name, range))
            .await
            .map_err(|e| KvError::Io(format!("spawn_blocking: {e}")))?
    }

    async fn begin_ro(&self) -> KvResult<Box<dyn ReadTxn>> {
        Ok(Box::new(EmbeddedTxn::new(self.db.clone(), false)))
    }

    async fn begin_rw(&self) -> KvResult<Box<dyn WriteTxn>> {
        Ok(Box::new(EmbeddedTxn::new(self.db.clone(), true)))
    }

    async fn watch(
        &self,
        cf: &ColumnFamily,
        key_prefix: &[u8],
        _since_seq: Option<u64>,
    ) -> KvResult<mpsc::Receiver<KvEvent>> {
        let (tx, rx) = mpsc::channel::<KvEvent>(64);
        let cf_name = cf.name.clone();
        let prefix = key_prefix.to_vec();
        let db = self.db.clone();
        let seq = self.seq.clone();
        tokio::spawn(async move {
            let mut last: HashMap<Vec<u8>, Vec<u8>> = HashMap::new();
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                if tx.is_closed() {
                    return;
                }
                let cf_name2 = cf_name.clone();
                let prefix2 = prefix.clone();
                let db2 = db.clone();
                let rows_res =
                    tokio::task::spawn_blocking(move || -> KvResult<Vec<(Vec<u8>, Vec<u8>)>> {
                        let range = ScanRange::prefix(prefix2);
                        let r = embedded_scan(&db2, &cf_name2, range)?;
                        Ok(r.into_iter().map(|(k, v)| (k.to_vec(), v.to_vec())).collect())
                    })
                    .await;
                let current = match rows_res {
                    Ok(Ok(v)) => v,
                    _ => continue,
                };
                let current_map: HashMap<Vec<u8>, Vec<u8>> = current.into_iter().collect();
                for (k, v) in &current_map {
                    if last.get(k) != Some(v) {
                        let s = seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let _ = tx.send(KvEvent {
                            cf: cf_name.clone(), key: k.clone(),
                            kind: KvEventKind::Put, seq: s,
                        }).await;
                    }
                }
                for k in last.keys() {
                    if !current_map.contains_key(k) {
                        let s = seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let _ = tx.send(KvEvent {
                            cf: cf_name.clone(), key: k.clone(),
                            kind: KvEventKind::Delete, seq: s,
                        }).await;
                    }
                }
                last = current_map;
            }
        });
        Ok(rx)
    }

    async fn flush(&self) -> KvResult<()> { Ok(()) }
    async fn close(self: Arc<Self>) -> KvResult<()> { Ok(()) }
}

// ═══════════════════════════════════════════════════════════════════
// Scan helper (sync)
// ═══════════════════════════════════════════════════════════════════

fn embedded_scan(
    db: &Database,
    cf_name: &str,
    range: ScanRange,
) -> KvResult<Vec<(Bytes, Bytes)>> {
    let rtxn = db
        .begin_read()
        .map_err(|e| KvError::Backend(format!("scan.begin_read: {e}")))?;
    let td = table_def(cf_name);
    let table = match rtxn.open_table(td) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
        Err(e) => return Err(KvError::Backend(format!("scan.open_table: {e}"))),
    };

    let iter = table
        .iter()
        .map_err(|e| KvError::Backend(format!("scan.iter: {e}")))?;

    let mut collected: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for item in iter {
        let (k, v) = item.map_err(|e| KvError::Backend(format!("scan.next: {e}")))?;
        collected.push((k.value().to_vec(), v.value().to_vec()));
    }

    let iter: Box<dyn Iterator<Item = (Vec<u8>, Vec<u8>)>> = match range.direction {
        Direction::Forward => Box::new(collected.into_iter()),
        Direction::Reverse => Box::new(collected.into_iter().rev()),
    };

    let mut out: Vec<(Bytes, Bytes)> = Vec::new();
    let prefix_check: Option<&[u8]> = range.prefix.as_deref();
    for (k, v) in iter {
        if let Some(p) = prefix_check {
            if !k.starts_with(p) { continue; }
        } else {
            if let Some(ref lo) = range.start {
                if k.as_slice() < lo.as_slice() { continue; }
            }
            if let Some(ref hi) = range.end {
                if k.as_slice() >= hi.as_slice() { continue; }
            }
        }
        out.push((Bytes::from(k), Bytes::from(v)));
        if range.limit > 0 && out.len() >= range.limit { break; }
    }
    Ok(out)
}

// ═══════════════════════════════════════════════════════════════════
// EmbeddedTxn — staged-writes transaction
// ═══════════════════════════════════════════════════════════════════

pub struct EmbeddedTxn {
    db: Arc<Database>,
    writable: bool,
    puts: Mutex<Vec<(String, Vec<u8>, Vec<u8>)>>,
    deletes: Mutex<Vec<(String, Vec<u8>)>>,
    finished: Mutex<bool>,
}

impl EmbeddedTxn {
    fn new(db: Arc<Database>, writable: bool) -> Self {
        Self {
            db, writable,
            puts: Mutex::new(Vec::new()),
            deletes: Mutex::new(Vec::new()),
            finished: Mutex::new(false),
        }
    }

    fn staged_value(&self, cf: &str, key: &[u8]) -> Option<Option<Vec<u8>>> {
        let puts = self.puts.lock();
        for (c, k, v) in puts.iter().rev() {
            if c == cf && k == key { return Some(Some(v.clone())); }
        }
        let deletes = self.deletes.lock();
        for (c, k) in deletes.iter() {
            if c == cf && k == key { return Some(None); }
        }
        None
    }
}

#[async_trait]
impl ReadTxn for EmbeddedTxn {
    async fn get(&self, cf: &ColumnFamily, key: &[u8]) -> KvResult<Option<Bytes>> {
        if let Some(staged) = self.staged_value(&cf.name, key) {
            return Ok(staged.map(Bytes::from));
        }
        let db = self.db.clone();
        let cf_name = cf.name.clone();
        let key = key.to_vec();
        tokio::task::spawn_blocking(move || -> KvResult<Option<Bytes>> {
            let rtxn = db
                .begin_read()
                .map_err(|e| KvError::Backend(format!("txn.get.begin_read: {e}")))?;
            let td = table_def(&cf_name);
            let table = match rtxn.open_table(td) {
                Ok(t) => t,
                Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
                Err(e) => return Err(KvError::Backend(format!("txn.get.open_table: {e}"))),
            };
            let v = table
                .get(key.as_slice())
                .map_err(|e| KvError::Backend(format!("txn.get: {e}")))?;
            Ok(v.map(|access| Bytes::from(access.value().to_vec())))
        })
        .await
        .map_err(|e| KvError::Io(format!("spawn_blocking: {e}")))?
    }

    async fn scan(
        &self,
        cf: &ColumnFamily,
        range: ScanRange,
    ) -> KvResult<Vec<(Bytes, Bytes)>> {
        let db = self.db.clone();
        let cf_name = cf.name.clone();
        tokio::task::spawn_blocking(move || embedded_scan(&db, &cf_name, range))
            .await
            .map_err(|e| KvError::Io(format!("spawn_blocking: {e}")))?
    }

    async fn rollback(self: Box<Self>) -> KvResult<()> {
        *self.finished.lock() = true;
        Ok(())
    }
}

#[async_trait]
impl WriteTxn for EmbeddedTxn {
    async fn put(&mut self, cf: &ColumnFamily, key: &[u8], value: &[u8]) -> KvResult<()> {
        if !self.writable {
            return Err(KvError::Unsupported("put on read-only txn"));
        }
        self.puts
            .lock()
            .push((cf.name.clone(), key.to_vec(), value.to_vec()));
        Ok(())
    }

    async fn delete(&mut self, cf: &ColumnFamily, key: &[u8]) -> KvResult<()> {
        if !self.writable {
            return Err(KvError::Unsupported("delete on read-only txn"));
        }
        self.deletes.lock().push((cf.name.clone(), key.to_vec()));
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
        // Resolve keys in range against the committed snapshot and stage deletes
        let db = self.db.clone();
        let cf_name = cf.name.clone();
        let start_v = start.to_vec();
        let end_v = end.to_vec();
        let keys = tokio::task::spawn_blocking(move || -> KvResult<Vec<Vec<u8>>> {
            let rtxn = db
                .begin_read()
                .map_err(|e| KvError::Backend(format!("dr.begin_read: {e}")))?;
            let td = table_def(&cf_name);
            let table = match rtxn.open_table(td) {
                Ok(t) => t,
                Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
                Err(e) => return Err(KvError::Backend(format!("dr.open_table: {e}"))),
            };
            let iter = table
                .iter()
                .map_err(|e| KvError::Backend(format!("dr.iter: {e}")))?;
            let mut out = Vec::new();
            for item in iter {
                let (k, _) = item.map_err(|e| KvError::Backend(format!("dr.next: {e}")))?;
                let kb = k.value().to_vec();
                if kb.as_slice() >= start_v.as_slice() && kb.as_slice() < end_v.as_slice() {
                    out.push(kb);
                }
            }
            Ok(out)
        })
        .await
        .map_err(|e| KvError::Io(format!("spawn_blocking: {e}")))??;
        let mut deletes = self.deletes.lock();
        for k in keys {
            deletes.push((cf.name.clone(), k));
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
        let cur = self.get(cf, key).await?;
        let matches = match (cur.as_deref(), expected) {
            (None, None) => true,
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
        if !matches { return Ok(false); }
        self.puts.lock().push((cf.name.clone(), key.to_vec(), new_value.to_vec()));
        Ok(true)
    }

    async fn commit(self: Box<Self>) -> KvResult<()> {
        {
            let mut fin = self.finished.lock();
            if *fin { return Err(KvError::TxnAborted); }
            *fin = true;
        }
        let puts = std::mem::take(&mut *self.puts.lock());
        let deletes = std::mem::take(&mut *self.deletes.lock());
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || -> KvResult<()> {
            let wtxn = db
                .begin_write()
                .map_err(|e| KvError::Backend(format!("commit.begin_write: {e}")))?;
            {
                let mut by_cf: BTreeMap<String, Vec<(Vec<u8>, Vec<u8>)>> = BTreeMap::new();
                for (cf, k, v) in puts { by_cf.entry(cf).or_default().push((k, v)); }
                let mut dels_by_cf: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
                for (cf, k) in deletes { dels_by_cf.entry(cf).or_default().push(k); }
                let all_cfs: BTreeSet<String> =
                    by_cf.keys().chain(dels_by_cf.keys()).cloned().collect();
                for cf in all_cfs {
                    let td = table_def(&cf);
                    let mut table = wtxn
                        .open_table(td)
                        .map_err(|e| KvError::Backend(format!("commit.open_table {cf}: {e}")))?;
                    if let Some(ps) = by_cf.get(&cf) {
                        for (k, v) in ps {
                            table
                                .insert(k.as_slice(), v.as_slice())
                                .map_err(|e| KvError::Backend(format!("commit.insert: {e}")))?;
                        }
                    }
                    if let Some(ds) = dels_by_cf.get(&cf) {
                        for k in ds {
                            let _ = table
                                .remove(k.as_slice())
                                .map_err(|e| KvError::Backend(format!("commit.remove: {e}")))?;
                        }
                    }
                }
            }
            wtxn.commit()
                .map_err(|e| KvError::Backend(format!("commit: {e}")))?;
            Ok(())
        })
        .await
        .map_err(|e| KvError::Io(format!("spawn_blocking: {e}")))?
    }
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    async fn mkstore() -> (Arc<EmbeddedKv>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        let kv = EmbeddedKv::open_with_cfs(&path, &["requests", "audit", "partners"], true)
            .await
            .unwrap();
        (kv, dir)
    }

    #[tokio::test]
    async fn open_reports_backend_name() {
        let (kv, _d) = mkstore().await;
        assert_eq!(kv.backend_name(), "embedded-redb");
    }

    #[tokio::test]
    async fn put_get_delete_roundtrip() {
        let (kv, _d) = mkstore().await;
        let cf = kv.cf("requests").unwrap();
        kv.put(&cf, b"req:abc", b"hello").await.unwrap();
        let got = kv.get(&cf, b"req:abc").await.unwrap();
        assert_eq!(got.as_deref(), Some(b"hello" as &[u8]));
        kv.delete(&cf, b"req:abc").await.unwrap();
        assert_eq!(kv.get(&cf, b"req:abc").await.unwrap(), None);
    }

    #[tokio::test]
    async fn get_missing_returns_none() {
        let (kv, _d) = mkstore().await;
        let cf = kv.cf("requests").unwrap();
        assert_eq!(kv.get(&cf, b"no-such").await.unwrap(), None);
    }

    #[tokio::test]
    async fn prefix_scan_returns_matching_keys_in_order() {
        let (kv, _d) = mkstore().await;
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
    async fn scan_limit_enforced() {
        let (kv, _d) = mkstore().await;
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
    async fn transaction_commits_writes_atomically() {
        let (kv, _d) = mkstore().await;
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
        let (kv, _d) = mkstore().await;
        let cf = kv.cf("requests").unwrap();
        let mut txn = kv.begin_rw().await.unwrap();
        txn.put(&cf, b"req:rb", b"should-not-persist").await.unwrap();
        txn.rollback().await.unwrap();
        assert_eq!(kv.get(&cf, b"req:rb").await.unwrap(), None);
    }

    #[tokio::test]
    async fn compare_and_put_succeeds_when_expected_matches() {
        let (kv, _d) = mkstore().await;
        let cf = kv.cf("requests").unwrap();
        kv.put(&cf, b"k", b"v1").await.unwrap();
        let mut txn = kv.begin_rw().await.unwrap();
        let ok = txn.compare_and_put(&cf, b"k", Some(b"v1"), b"v2").await.unwrap();
        assert!(ok);
        txn.commit().await.unwrap();
        assert_eq!(kv.get(&cf, b"k").await.unwrap().as_deref(), Some(b"v2" as &[u8]));
    }

    #[tokio::test]
    async fn compare_and_put_fails_when_expected_mismatches() {
        let (kv, _d) = mkstore().await;
        let cf = kv.cf("requests").unwrap();
        kv.put(&cf, b"k", b"v1").await.unwrap();
        let mut txn = kv.begin_rw().await.unwrap();
        let ok = txn.compare_and_put(&cf, b"k", Some(b"stale"), b"v2").await.unwrap();
        assert!(!ok);
    }

    #[tokio::test]
    async fn unknown_cf_with_auto_create_disabled_errs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        let kv = EmbeddedKv::open_with_cfs(&path, &["a"], false).await.unwrap();
        let err = kv.cf("b").unwrap_err();
        assert!(matches!(err, KvError::UnknownCf(_)));
    }

    #[tokio::test]
    async fn delete_range_stages_deletes() {
        let (kv, _d) = mkstore().await;
        let cf = kv.cf("requests").unwrap();
        for i in 0..5 {
            let k = format!("req:{i}");
            kv.put(&cf, k.as_bytes(), b"v").await.unwrap();
        }
        let mut txn = kv.begin_rw().await.unwrap();
        txn.delete_range(&cf, b"req:1", b"req:4").await.unwrap();
        txn.commit().await.unwrap();
        // Remaining: req:0 and req:4
        let rows = kv.scan(&cf, ScanRange::prefix("req:")).await.unwrap();
        assert_eq!(rows.len(), 2);
    }

    #[tokio::test]
    async fn persistence_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        {
            let kv = EmbeddedKv::open_with_cfs(&path, &["data"], true).await.unwrap();
            let cf = kv.cf("data").unwrap();
            kv.put(&cf, b"key", b"persistent-value").await.unwrap();
        }
        // Reopen
        let kv = EmbeddedKv::open_with_cfs(&path, &["data"], true).await.unwrap();
        let cf = kv.cf("data").unwrap();
        let got = kv.get(&cf, b"key").await.unwrap();
        assert_eq!(got.as_deref(), Some(b"persistent-value" as &[u8]));
    }
}
