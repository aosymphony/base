//! In-memory [`KvStore`] implementation for testing. Not for production use.
//!
//! Uses a `RwLock<BTreeMap<(String, Vec<u8>), Vec<u8>>>` for storage.
//! Transactions are backed by a staging buffer that applies atomically
//! on commit. No Raft, no snapshots, no watch — this is a
//! test-fixtures helper, not a backend.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use parking_lot::RwLock;
use tokio::sync::mpsc;

use crate::{
    Capabilities, ColumnFamily, Direction, KvError, KvEvent, KvResult, KvStore, ReadTxn,
    ScanRange, WriteTxn,
};

type Storage = BTreeMap<(String, Vec<u8>), Vec<u8>>;

/// In-memory `KvStore`. Thread-safe but single-process.
pub struct MockKvStore {
    data: Arc<RwLock<Storage>>,
    cfs: Arc<RwLock<Vec<String>>>,
}

impl MockKvStore {
    pub fn new() -> Self {
        Self {
            data: Arc::new(RwLock::new(BTreeMap::new())),
            cfs: Arc::new(RwLock::new(vec!["default".into()])),
        }
    }
}

impl Default for MockKvStore {
    fn default() -> Self { Self::new() }
}

// ───────────────── KvStore ─────────────────

#[async_trait]
impl KvStore for MockKvStore {
    fn backend_name(&self) -> &str { "mock" }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            transactions: true,
            delete_range: true,
            snapshots: false,
            watch: false,
            raft: false,
            distributed: false,
        }
    }

    fn cf(&self, name: &str) -> KvResult<ColumnFamily> {
        let mut cfs = self.cfs.write();
        if !cfs.iter().any(|n| n == name) {
            cfs.push(name.to_string());
        }
        Ok(ColumnFamily::new(name))
    }

    async fn list_cfs(&self) -> KvResult<Vec<String>> {
        Ok(self.cfs.read().clone())
    }

    async fn get(&self, cf: &ColumnFamily, key: &[u8]) -> KvResult<Option<Bytes>> {
        let data = self.data.read();
        Ok(data.get(&(cf.name.clone(), key.to_vec())).cloned().map(Bytes::from))
    }

    async fn put(&self, cf: &ColumnFamily, key: &[u8], value: &[u8]) -> KvResult<()> {
        let mut data = self.data.write();
        data.insert((cf.name.clone(), key.to_vec()), value.to_vec());
        Ok(())
    }

    async fn delete(&self, cf: &ColumnFamily, key: &[u8]) -> KvResult<()> {
        let mut data = self.data.write();
        data.remove(&(cf.name.clone(), key.to_vec()));
        Ok(())
    }

    async fn scan(
        &self,
        cf: &ColumnFamily,
        range: ScanRange,
    ) -> KvResult<Vec<(Bytes, Bytes)>> {
        let data = self.data.read();
        let prefix_check: Option<&[u8]> = range.prefix.as_deref();
        let mut out: Vec<(Bytes, Bytes)> = Vec::new();

        let matches_range = |k: &[u8]| -> bool {
            if let Some(p) = prefix_check {
                return k.starts_with(p);
            }
            if let Some(ref lo) = range.start {
                if k < lo.as_slice() {
                    return false;
                }
            }
            if let Some(ref hi) = range.end {
                if k >= hi.as_slice() {
                    return false;
                }
            }
            true
        };

        let entries = data
            .iter()
            .filter(|((cf_name, _), _)| cf_name == &cf.name)
            .filter(|((_, k), _)| matches_range(k));

        match range.direction {
            Direction::Forward => {
                for ((_, k), v) in entries {
                    out.push((Bytes::from(k.clone()), Bytes::from(v.clone())));
                    if range.limit > 0 && out.len() >= range.limit {
                        break;
                    }
                }
            }
            Direction::Reverse => {
                let collected: Vec<_> = entries.collect();
                for ((_, k), v) in collected.into_iter().rev() {
                    out.push((Bytes::from(k.clone()), Bytes::from(v.clone())));
                    if range.limit > 0 && out.len() >= range.limit {
                        break;
                    }
                }
            }
        }
        Ok(out)
    }

    async fn begin_ro(&self) -> KvResult<Box<dyn ReadTxn>> {
        Ok(Box::new(MockTxn::new(self.data.clone(), false)))
    }

    async fn begin_rw(&self) -> KvResult<Box<dyn WriteTxn>> {
        Ok(Box::new(MockTxn::new(self.data.clone(), true)))
    }

    async fn watch(
        &self,
        _cf: &ColumnFamily,
        _key_prefix: &[u8],
        _since_seq: Option<u64>,
    ) -> KvResult<mpsc::Receiver<KvEvent>> {
        Err(KvError::Unsupported("watch in MockKvStore"))
    }

    async fn flush(&self) -> KvResult<()> { Ok(()) }

    async fn close(self: Arc<Self>) -> KvResult<()> { Ok(()) }
}

// ───────────────── MockTxn ─────────────────

/// Transaction backed by a staging buffer. Commit applies all
/// buffered puts/deletes atomically; rollback discards them.
pub struct MockTxn {
    data: Arc<RwLock<Storage>>,
    writable: bool,
    puts: RwLock<Vec<((String, Vec<u8>), Vec<u8>)>>,
    deletes: RwLock<Vec<(String, Vec<u8>)>>,
    committed_or_rolled: parking_lot::Mutex<bool>,
}

impl MockTxn {
    fn new(data: Arc<RwLock<Storage>>, writable: bool) -> Self {
        Self {
            data,
            writable,
            puts: RwLock::new(Vec::new()),
            deletes: RwLock::new(Vec::new()),
            committed_or_rolled: parking_lot::Mutex::new(false),
        }
    }
}

#[async_trait]
impl ReadTxn for MockTxn {
    async fn get(&self, cf: &ColumnFamily, key: &[u8]) -> KvResult<Option<Bytes>> {
        let k = (cf.name.clone(), key.to_vec());
        // Check staging: puts first, then deletes, then underlying.
        if let Some((_, v)) = self.puts.read().iter().rfind(|((cf_, k_), _)| cf_ == &cf.name && k_ == key) {
            return Ok(Some(Bytes::from(v.clone())));
        }
        if self.deletes.read().iter().any(|(cf_, k_)| cf_ == &cf.name && k_ == key) {
            return Ok(None);
        }
        Ok(self.data.read().get(&k).cloned().map(Bytes::from))
    }

    async fn scan(
        &self,
        cf: &ColumnFamily,
        range: ScanRange,
    ) -> KvResult<Vec<(Bytes, Bytes)>> {
        // Merge underlying + staged puts, subtract staged deletes.
        let mut merged: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
        for ((cf_, k), v) in self.data.read().iter() {
            if cf_ == &cf.name {
                merged.insert(k.clone(), v.clone());
            }
        }
        for ((cf_, k), v) in self.puts.read().iter() {
            if cf_ == &cf.name {
                merged.insert(k.clone(), v.clone());
            }
        }
        for (cf_, k) in self.deletes.read().iter() {
            if cf_ == &cf.name {
                merged.remove(k);
            }
        }
        let mut out: Vec<(Bytes, Bytes)> = Vec::new();
        let prefix_check: Option<&[u8]> = range.prefix.as_deref();
        let iter: Box<dyn Iterator<Item = (Vec<u8>, Vec<u8>)>> = match range.direction {
            Direction::Forward => Box::new(merged.into_iter()),
            Direction::Reverse => Box::new(merged.into_iter().rev().collect::<Vec<_>>().into_iter()),
        };
        for (k, v) in iter {
            if let Some(p) = prefix_check {
                if !k.starts_with(p) { continue; }
            } else {
                if let Some(ref lo) = range.start { if k < *lo { continue; } }
                if let Some(ref hi) = range.end { if k >= *hi { break; } }
            }
            out.push((Bytes::from(k), Bytes::from(v)));
            if range.limit > 0 && out.len() >= range.limit { break; }
        }
        Ok(out)
    }

    async fn rollback(self: Box<Self>) -> KvResult<()> {
        let mut flag = self.committed_or_rolled.lock();
        *flag = true;
        Ok(())
    }
}

#[async_trait]
impl WriteTxn for MockTxn {
    async fn put(&mut self, cf: &ColumnFamily, key: &[u8], value: &[u8]) -> KvResult<()> {
        if !self.writable {
            return Err(KvError::Unsupported("put on read-only txn"));
        }
        self.puts.write().push(((cf.name.clone(), key.to_vec()), value.to_vec()));
        Ok(())
    }

    async fn delete(&mut self, cf: &ColumnFamily, key: &[u8]) -> KvResult<()> {
        if !self.writable {
            return Err(KvError::Unsupported("delete on read-only txn"));
        }
        self.deletes.write().push((cf.name.clone(), key.to_vec()));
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
        let data = self.data.read();
        let keys: Vec<Vec<u8>> = data
            .iter()
            .filter(|((cf_, k), _)| cf_ == &cf.name && k.as_slice() >= start && k.as_slice() < end)
            .map(|((_, k), _)| k.clone())
            .collect();
        drop(data);
        for k in keys {
            self.deletes.write().push((cf.name.clone(), k));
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
        let cur = self.get(cf, key).await?;
        let matches = match (cur.as_deref(), expected) {
            (None, None) => true,
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
        if !matches { return Ok(false); }
        self.puts.write().push(((cf.name.clone(), key.to_vec()), new_value.to_vec()));
        Ok(true)
    }

    async fn commit(self: Box<Self>) -> KvResult<()> {
        {
            let mut flag = self.committed_or_rolled.lock();
            *flag = true;
        }
        let mut data = self.data.write();
        for ((cf, k), v) in self.puts.read().iter() {
            data.insert((cf.clone(), k.clone()), v.clone());
        }
        for (cf, k) in self.deletes.read().iter() {
            data.remove(&(cf.clone(), k.clone()));
        }
        Ok(())
    }
}
