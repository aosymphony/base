//! [`RawTapeStore`] — the `Storage` impl over a POOL of raw cartridges:
//! a chain appended to tape, record by record, never updated.
//!
//! WRITE (`put_object`): the key is appended as one record (one tape file:
//! header block, payload, filemark) at the end of data of the pool's
//! current cartridge — a blank cartridge gets its label first; a full one
//! (end of medium) is closed and the record is written again, whole, on the
//! next cartridge of the pool. A key belongs to a TRANSACTION (`txn_of`:
//! for a chain, its package `packages/<m>`); the transaction's records are
//! INVISIBLE until its COMMIT record — the key named `commit_name`, the
//! package metadata a publish writes last — is on tape, carrying the list
//! of every member and where it is. A key of no transaction (`chain.meta`)
//! is visible once written, the newest record of it winning. Writing a key
//! again with the same bytes is a no-op (a retried publish); with other
//! bytes it is refused for a committed transaction: NOTHING WRITTEN IS
//! UPDATED.
//!
//! READ: the CATALOG says where each committed key is (volume, tape file);
//! the drive is positioned there by filemark and the record read
//! sequentially, its SHA-256 checked. Ranged reads move forward through the
//! open record (a backward one re-positions). Small objects — a package's
//! metadata and parquet files — are kept in a local cache by their SHA-256,
//! so listing, hydrating and planning do not mount a tape.
//!
//! THE CATALOG (`<state>/catalog.json`) is derived: missing, it is rebuilt
//! from the cartridges' headers ([`RawTapeStore::rebuild_catalog`]); behind
//! the tape (a writer died between its commit record and the catalog save)
//! it is caught up before the next append ([`RawTapeStore::reconcile`]).
//!
//! ONE WRITER per pool: the first write takes `<state>/pool.lock`.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base_stor_retention::{Storage, StorageError, StorageStats};
use serde::{Deserialize, Serialize};
use stor_ioc::PosixFsFlavor;

use super::drive::TapeDrive;
use super::keys::TapeKeys;
use super::library::LibraryDef;
use super::record::{self, Header, Kind, Placement, HEADER_LEN};
use crate::TapeError;

/// Which transaction a key belongs to (`None`: a standalone object).
pub type TxnOf = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The catalog's file name in the state directory.
pub const CATALOG_FILENAME: &str = "catalog.json";
const LOCK_FILENAME: &str = "pool.lock";
const CACHE_DIRNAME: &str = "cache";
/// Objects up to this size are cached locally by their SHA-256.
pub const DEFAULT_CACHE_MAX: u64 = 16 << 20;

/// One cartridge as the catalog knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeState {
    pub volume: String,
    /// Its place in the pool (1 = the first cartridge written).
    pub sequence: u32,
    /// The tape files on it (its label included) — the catalog's end of data.
    pub files: u64,
    /// The end of the medium was reached: nothing more is appended.
    #[serde(default)]
    pub full: bool,
    /// The KAD of the key the cartridge is written with (LTO hardware
    /// encryption, [`super::keys`]); `None`: written in clear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kad: Option<String>,
}

/// A committed transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitEntry {
    pub key: String,
    pub volume: String,
    pub file: u64,
    pub members: usize,
    #[serde(default)]
    pub written_at: String,
}

/// THE CATALOG — where each committed object is.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RawTapeCatalog {
    pub schema: u32,
    pub library: String,
    pub pool: String,
    /// The cartridges written so far, in pool order.
    pub volumes: Vec<VolumeState>,
    /// Every visible object: key → where it is.
    pub objects: BTreeMap<String, Placement>,
    /// Every committed transaction: txn → its commit record.
    pub commits: BTreeMap<String, CommitEntry>,
}

impl RawTapeCatalog {
    fn load(path: &Path) -> Result<Option<Self>, TapeError> {
        match std::fs::read(path) {
            Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| TapeError::Catalog { path: path.display().to_string(), msg: e.to_string() }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        fndn_prim::durable::atomic_write(path, &serde_json::to_vec_pretty(self).map_err(io::Error::other)?, 0o666)
    }

    fn volume_mut(&mut self, v: &str) -> Option<&mut VolumeState> {
        self.volumes.iter_mut().find(|s| s.volume == v)
    }

    fn adopt_commit(&mut self, txn: &str, entry: CommitEntry, members: Vec<Placement>) {
        for m in members {
            self.objects.insert(m.key.clone(), m);
        }
        self.commits.insert(txn.to_string(), entry);
    }
}

struct Cursor {
    key: String,
    volume: String,
    /// Bytes of the payload consumed so far.
    pos: u64,
}

struct Inner {
    catalog: RawTapeCatalog,
    drive: Option<(String, Box<dyn TapeDrive>)>,
    /// Records written of transactions not yet committed: txn → members.
    pending: BTreeMap<String, Vec<Placement>>,
    cursor: Option<Cursor>,
    stats: StorageStats,
    lock: Option<std::fs::File>,
    reconciled: bool,
    /// The KAD of the cartridge in the drive (`None`: clear or blank).
    loaded_kad: Option<String>,
}

/// A chain's (or any transactional key space's) store on a tape pool.
pub struct RawTapeStore {
    library: String,
    pool: String,
    def: LibraryDef,
    volumes: Vec<String>,
    state_dir: PathBuf,
    commit_name: String,
    txn_of: TxnOf,
    cache_max: u64,
    /// How long a write waits for another writer of the pool.
    lock_wait: std::time::Duration,
    /// The host's tape keys (`None`: no pool of this host is encrypted).
    keys: Option<std::sync::Arc<TapeKeys>>,
    inner: Mutex<Inner>,
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn backend(e: impl std::fmt::Display) -> StorageError {
    StorageError::Backend(format!("tape: {e}"))
}

/// Read exactly the header block of the current tape file.
fn read_header(drive: &mut dyn TapeDrive) -> io::Result<Option<Header>> {
    let mut b = vec![0u8; HEADER_LEN];
    let mut got = 0;
    while got < HEADER_LEN {
        let n = drive.read(&mut b[got..])?;
        if n == 0 {
            break;
        }
        got += n;
    }
    if got < HEADER_LEN {
        return Ok(None);
    }
    Ok(Header::decode(&b).ok())
}

/// Read `len` bytes of the current record's payload (fewer at its end).
fn read_payload(drive: &mut dyn TapeDrive, len: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(len.min(1 << 30) as usize);
    let mut buf = vec![0u8; drive.block_size().max(64 * 1024)];
    while (out.len() as u64) < len {
        let want = ((len - out.len() as u64) as usize).min(buf.len());
        let n = drive.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

impl RawTapeStore {
    /// The store of `pool` in the library `library` defined by `def`, its
    /// catalog and cache in `state_dir`. A missing catalog is rebuilt from
    /// the cartridges.
    /// The host's tape keys are read from [`TapeKeys::load_default`].
    pub fn open(library: &str, def: &LibraryDef, pool: &str, state_dir: &Path, commit_name: &str, txn_of: TxnOf) -> Result<Self, TapeError> {
        let keys = TapeKeys::load_default()?.map(std::sync::Arc::new);
        Self::open_with_keys(library, def, pool, state_dir, commit_name, txn_of, keys)
    }

    /// [`RawTapeStore::open`] with the tape keys given (`None`: in clear).
    pub fn open_with_keys(
        library: &str,
        def: &LibraryDef,
        pool: &str,
        state_dir: &Path,
        commit_name: &str,
        txn_of: TxnOf,
        keys: Option<std::sync::Arc<TapeKeys>>,
    ) -> Result<Self, TapeError> {
        let volumes = def.pool(library, pool)?.volumes.clone();
        std::fs::create_dir_all(state_dir.join(CACHE_DIRNAME))?;
        let found = RawTapeCatalog::load(&state_dir.join(CATALOG_FILENAME))?;
        let fresh = found.is_none();
        let catalog = found.unwrap_or_else(|| RawTapeCatalog { schema: 1, library: library.into(), pool: pool.into(), ..Default::default() });
        if catalog.library != library || catalog.pool != pool {
            return Err(TapeError::Catalog {
                path: state_dir.join(CATALOG_FILENAME).display().to_string(),
                msg: format!("the catalog is of {}/{}, not {library}/{pool}", catalog.library, catalog.pool),
            });
        }
        let store = RawTapeStore {
            library: library.into(),
            pool: pool.into(),
            def: def.clone(),
            volumes,
            state_dir: state_dir.to_path_buf(),
            commit_name: commit_name.into(),
            txn_of,
            cache_max: DEFAULT_CACHE_MAX,
            lock_wait: std::time::Duration::from_secs(600),
            keys,
            inner: Mutex::new(Inner { catalog, drive: None, pending: BTreeMap::new(), cursor: None, stats: StorageStats::default(), lock: None, reconciled: false, loaded_kad: None }),
        };
        if fresh {
            store.rebuild_catalog()?;
        }
        Ok(store)
    }

    /// The catalog as it stands.
    pub fn catalog(&self) -> RawTapeCatalog {
        self.inner.lock().unwrap().catalog.clone()
    }

    /// `tape://<library>/<pool>`.
    pub fn uri(&self) -> String {
        format!("tape://{}/{}", self.library, self.pool)
    }

    fn catalog_path(&self) -> PathBuf {
        self.state_dir.join(CATALOG_FILENAME)
    }

    fn cache_path(&self, sha: &str) -> PathBuf {
        self.state_dir.join(CACHE_DIRNAME).join(sha)
    }

    fn cached(&self, p: &Placement) -> Option<Vec<u8>> {
        let b = std::fs::read(self.cache_path(&p.sha256)).ok()?;
        (record::sha256_hex(&b) == p.sha256).then_some(b)
    }

    fn cache(&self, sha: &str, bytes: &[u8]) {
        if bytes.len() as u64 <= self.cache_max {
            let p = self.cache_path(sha);
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &p);
            }
        }
    }

    /// The drive with `volume` in it — loaded (the changer, the emulated
    /// cartridge) when another or none is; a cartridge with data must carry
    /// this pool's label for `volume`.
    fn load<'a>(&self, inner: &'a mut Inner, volume: &str) -> Result<&'a mut Box<dyn TapeDrive>, TapeError> {
        if inner.drive.as_ref().map(|(v, _)| v.as_str()) != Some(volume) {
            inner.drive = None;
            inner.cursor = None;
            let mut d = self.def.open_drive(volume)?;
            let eod = d.position_eod()?;
            let kad = self.set_key(d.as_mut(), volume, eod)?;
            if let Some(s) = inner.catalog.volume_mut(volume) {
                s.kad = kad.clone();
            }
            inner.loaded_kad = kad;
            if eod > 0 {
                d.position(0)?;
                let label = read_header(d.as_mut())?;
                match label {
                    Some(h) if h.kind == Kind::Label && h.library == self.library && h.pool == self.pool && h.volume == volume => {}
                    Some(h) if h.kind == Kind::Label => {
                        return Err(TapeError::Volume {
                            volume: volume.into(),
                            msg: format!("the cartridge is labelled {}/{}/{} — not {}/{}/{volume}; it is left as it is", h.library, h.pool, h.volume, self.library, self.pool),
                        })
                    }
                    _ => return Err(TapeError::Volume { volume: volume.into(), msg: "the cartridge holds data that is no AO tape chain — it is left as it is".into() }),
                }
            }
            inner.drive = Some((volume.to_string(), d));
        }
        Ok(&mut inner.drive.as_mut().unwrap().1)
    }

    /// THE KEY FOR THE CARTRIDGE JUST LOADED: a written one is read (and
    /// appended to) with the key its label record's KAD names; a blank one
    /// is written with the pool's key. Returns the cartridge's KAD.
    fn set_key(&self, d: &mut dyn TapeDrive, volume: &str, eod: u64) -> Result<Option<String>, TapeError> {
        let kad = if eod > 0 {
            d.position(0)?;
            d.record_kad()?
        } else {
            None
        };
        let refuse = |msg: String| TapeError::Volume { volume: volume.into(), msg };
        let Some(keys) = &self.keys else {
            return match kad {
                Some(k) => Err(refuse(format!("the cartridge is encrypted with key {k}; this host has no tape key definitions ($AO_HOME/config/tape/keys.yaml)"))),
                None => Ok(None),
            };
        };
        let key = match (&kad, eod) {
            (Some(k), _) => Some(keys.key(k).map_err(refuse)?),
            (None, 0) => keys.write_key(&self.library, &self.pool).map_err(refuse)?,
            (None, _) => None,
        };
        d.set_encryption(key.as_ref())?;
        Ok(key.map(|k| k.kad().to_string()))
    }

    /// KEY ROTATION: a written cartridge whose key is not the pool's
    /// current one takes no more appends.
    fn rotated_out(&self, cat: &RawTapeCatalog, volume: &str) -> bool {
        let Some(keys) = &self.keys else { return false };
        let want = keys.write_kad(&self.library, &self.pool);
        cat.volumes.iter().any(|s| s.volume == volume && s.files > 0 && s.kad.as_deref() != want)
    }

    /// The cartridge appends go to: the last one written unless full, else
    /// the pool's next.
    fn append_volume(&self, cat: &RawTapeCatalog) -> Option<(String, u32)> {
        match cat.volumes.last() {
            Some(v) if !v.full => Some((v.volume.clone(), v.sequence)),
            Some(v) => self.volumes.iter().position(|x| *x == v.volume).and_then(|i| self.volumes.get(i + 1)).map(|n| (n.clone(), v.sequence + 1)),
            None => self.volumes.first().map(|v| (v.clone(), 1)),
        }
    }

    /// Read the headers of tape files `from..eod` of the loaded `volume`:
    /// standalone objects and commits found are adopted into `cat`.
    fn scan(drive: &mut dyn TapeDrive, volume: &str, from: u64, eod: u64, cat: &mut RawTapeCatalog) -> Result<(), TapeError> {
        for f in from.max(1)..eod {
            drive.position(f)?;
            let Some(h) = read_header(drive)? else { continue };
            match h.kind {
                Kind::Object if h.txn.is_empty() => {
                    cat.objects.insert(h.key.clone(), Placement { key: h.key, volume: volume.into(), file: f, len: h.len, sha256: h.sha256 });
                }
                Kind::Commit => {
                    let payload = read_payload(drive, h.len)?;
                    if payload.len() as u64 != h.len || record::sha256_hex(&payload) != h.sha256 {
                        continue; // torn: a commit that is not whole is no commit
                    }
                    let Ok((_, members)) = record::split_commit(&payload) else { continue };
                    let entry = CommitEntry { key: h.key.clone(), volume: volume.into(), file: f, members: members.len(), written_at: h.written_at.clone() };
                    cat.adopt_commit(&h.txn, entry, members);
                }
                // a transaction's member: visible through its commit only
                _ => {}
            }
        }
        Ok(())
    }

    /// REBUILD THE CATALOG FROM THE TAPES: every cartridge of the pool in
    /// order, until the first blank one — its label checked, its records'
    /// headers read; standalone objects and committed transactions are
    /// adopted, a transaction without its commit record is not.
    pub fn rebuild_catalog(&self) -> Result<RawTapeCatalog, TapeError> {
        let mut inner = self.inner.lock().unwrap();
        let mut cat = RawTapeCatalog { schema: 1, library: self.library.clone(), pool: self.pool.clone(), ..Default::default() };
        for (i, v) in self.volumes.iter().enumerate() {
            let d = self.load(&mut inner, v)?;
            let eod = d.position_eod()?;
            if eod == 0 {
                break;
            }
            Self::scan(d.as_mut(), v, 1, eod, &mut cat)?;
            if let Some(prev) = cat.volumes.last_mut() {
                prev.full = true; // a later cartridge is written: this one was closed
            }
            let kad = inner.loaded_kad.clone();
            cat.volumes.push(VolumeState { volume: v.clone(), sequence: i as u32 + 1, files: eod, full: false, kad });
        }
        inner.cursor = None;
        cat.save(&self.catalog_path())?;
        inner.catalog = cat.clone();
        inner.reconciled = true;
        Ok(cat)
    }

    /// CATCH THE CATALOG UP with the tape before an append: the append
    /// cartridge holding more tape files than the catalog knows (a writer
    /// died after its commit record, before the catalog was saved) has them
    /// read and adopted; holding fewer, it is not the cartridge the catalog
    /// describes — refused, nothing written.
    pub fn reconcile(&self) -> Result<(), TapeError> {
        let mut inner = self.inner.lock().unwrap();
        self.reconcile_locked(&mut inner)
    }

    fn reconcile_locked(&self, inner: &mut Inner) -> Result<(), TapeError> {
        if inner.reconciled {
            return Ok(());
        }
        if let Some((v, seq)) = self.append_volume(&inner.catalog) {
            let known = inner.catalog.volumes.iter().find(|s| s.volume == v).map(|s| s.files).unwrap_or(0);
            let d = self.load(inner, &v)?;
            let eod = d.position_eod()?;
            if eod < known {
                return Err(TapeError::Volume {
                    volume: v,
                    msg: format!("the catalog knows {known} tape files on it, the cartridge holds {eod} — another or a rewritten cartridge; nothing is appended (rebuild the catalog from the tapes if the cartridge is right)"),
                });
            }
            if eod > known {
                let mut cat = inner.catalog.clone();
                let d = &mut inner.drive.as_mut().unwrap().1;
                Self::scan(d.as_mut(), &v, known, eod, &mut cat)?;
                match cat.volume_mut(&v) {
                    Some(s) => s.files = eod,
                    None => cat.volumes.push(VolumeState { volume: v.clone(), sequence: seq, files: eod, full: false, kad: inner.loaded_kad.clone() }),
                }
                cat.save(&self.catalog_path())?;
                inner.catalog = cat;
            }
        }
        inner.reconciled = true;
        Ok(())
    }

    /// Append one record; returns where its payload is. `payload_for` builds
    /// the payload for the place it lands (a commit lists itself).
    fn append(&self, inner: &mut Inner, mut header: Header, payload_for: &dyn Fn(&str, u64) -> io::Result<Vec<u8>>) -> Result<(String, u64), TapeError> {
        loop {
            let Some((v, seq)) = self.append_volume(&inner.catalog) else {
                return Err(TapeError::Volume {
                    volume: self.volumes.last().cloned().unwrap_or_default(),
                    msg: format!(
                        "pool {} of library {} is full: its {} cartridge(s) are written to the end — add cartridges to the pool's volumes",
                        self.pool,
                        self.library,
                        self.volumes.len()
                    ),
                });
            };
            if inner.catalog.volume_mut(&v).is_none() {
                inner.catalog.volumes.push(VolumeState { volume: v.clone(), sequence: seq, files: 0, full: false, kad: None });
            }
            // the cartridge already in the drive (loaded by the catch-up before
            // its catalog entry existed): its KAD is the one the drive holds
            if inner.drive.as_ref().is_some_and(|(x, _)| *x == v) {
                let k = inner.loaded_kad.clone();
                if let Some(s) = inner.catalog.volume_mut(&v) {
                    s.kad = k;
                }
            }
            if self.rotated_out(&inner.catalog, &v) {
                inner.catalog.volume_mut(&v).unwrap().full = true;
                inner.catalog.save(&self.catalog_path())?;
                continue;
            }
            let d = self.load(inner, &v)?;
            let mut f = d.position_eod()?;
            let result: io::Result<()> = (|| {
                if f == 0 {
                    d.write(&Header::label(&self.library, &self.pool, &v, seq, &now()).encode()?)?;
                    d.write_filemark()?;
                    f = 1;
                }
                let payload = payload_for(&v, f)?;
                header.len = payload.len() as u64;
                header.sha256 = record::sha256_hex(&payload);
                d.write(&header.encode()?)?;
                d.write(&payload)?;
                d.write_filemark()?;
                Ok(())
            })();
            inner.cursor = None;
            match result {
                Ok(()) => {
                    let s = inner.catalog.volume_mut(&v).unwrap();
                    s.files = f + 1;
                    return Ok((v, f));
                }
                Err(e) if e.kind() == io::ErrorKind::StorageFull => {
                    // the end of the medium: the torn file is closed, the
                    // cartridge is full, the record goes whole onto the next
                    let d = &mut inner.drive.as_mut().unwrap().1;
                    let _ = d.write_filemark();
                    let files = d.position_eod().unwrap_or(f + 1);
                    let s = inner.catalog.volume_mut(&v).unwrap();
                    s.files = files;
                    // A RECORD NO CARTRIDGE HOLDS: it did not fit an empty one
                    // either — refused here, before it burns the pool
                    if f == 1 {
                        inner.catalog.save(&self.catalog_path())?;
                        return Err(TapeError::Volume {
                            volume: v,
                            msg: format!(
                                "{}: {} bytes do not fit on one cartridge of pool {} — a record is never split across cartridges (a smaller container size fits)",
                                header.key,
                                header.len,
                                self.pool
                            ),
                        });
                    }
                    s.full = true;
                    inner.catalog.save(&self.catalog_path())?;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn take_lock(&self, inner: &mut Inner) -> Result<(), TapeError> {
        if inner.lock.is_none() {
            let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(self.state_dir.join(LOCK_FILENAME))?;
            // a writer before this one is waited for, a while
            let deadline = std::time::Instant::now() + self.lock_wait;
            while f.try_lock().is_err() {
                if std::time::Instant::now() >= deadline {
                    return Err(TapeError::Volume {
                        volume: self.pool.clone(),
                        msg: format!("another writer appends to {} (it holds {})", self.uri(), self.state_dir.join(LOCK_FILENAME).display()),
                    });
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            inner.lock = Some(f);
            // the lock taken, the catalog is read again: the writer before
            // this one may have moved it on
            if let Some(c) = RawTapeCatalog::load(&self.catalog_path())? {
                inner.catalog = c;
            }
            inner.reconciled = false;
        }
        Ok(())
    }

    fn put(&self, key: &str, data: &[u8]) -> Result<StorageStats, TapeError> {
        let mut inner = self.inner.lock().unwrap();
        self.take_lock(&mut inner)?;
        self.reconcile_locked(&mut inner)?;
        let txn = (self.txn_of)(key).unwrap_or_default();
        let sha = record::sha256_hex(data);
        // THE SAME BYTES AGAIN: already there (a retried publish)
        if inner.catalog.objects.get(key).is_some_and(|p| p.sha256 == sha) || inner.pending.get(&txn).is_some_and(|m| m.iter().any(|p| p.key == key && p.sha256 == sha)) {
            return Ok(StorageStats::default());
        }
        if !txn.is_empty() && inner.catalog.commits.contains_key(&txn) {
            return Err(TapeError::Volume {
                volume: self.pool.clone(),
                msg: format!("{key}: {txn} is committed on {} — a tape is append-only, nothing written is updated", self.uri()),
            });
        }
        let is_commit = !txn.is_empty() && key.rsplit('/').next() == Some(self.commit_name.as_str());
        let mut header = Header::object(key, data, &txn, &now());
        if is_commit {
            header.kind = Kind::Commit;
        }
        let members: Vec<Placement> = inner.pending.get(&txn).cloned().unwrap_or_default();
        let (volume, file) = self.append(&mut inner, header, &|vol: &str, file: u64| {
            if !is_commit {
                return Ok(data.to_vec());
            }
            let mut all = members.clone();
            all.retain(|m| m.key != key);
            all.push(Placement { key: key.into(), volume: vol.into(), file, len: data.len() as u64, sha256: sha.clone() });
            record::join_commit(data, &all)
        })?;
        let me = Placement { key: key.into(), volume: volume.clone(), file, len: data.len() as u64, sha256: sha.clone() };
        if txn.is_empty() {
            inner.catalog.objects.insert(key.into(), me);
        } else if is_commit {
            let mut all = inner.pending.remove(&txn).unwrap_or_default();
            all.retain(|m| m.key != key);
            all.push(me);
            let entry = CommitEntry { key: key.into(), volume, file, members: all.len(), written_at: now() };
            inner.catalog.adopt_commit(&txn, entry, all);
        } else {
            let p = inner.pending.entry(txn).or_default();
            p.retain(|m| m.key != key);
            p.push(me);
        }
        inner.catalog.save(&self.catalog_path())?;
        self.cache(&sha, data);
        let st = StorageStats { bytes_written: data.len() as u64, objects_written: 1, ..Default::default() };
        inner.stats.bytes_written += st.bytes_written;
        inner.stats.objects_written += 1;
        Ok(st)
    }

    /// Position at `p`'s record and read its header; the payload follows.
    fn open_record(&self, inner: &mut Inner, p: &Placement) -> Result<Header, TapeError> {
        let d = self.load(inner, &p.volume)?;
        d.position(p.file)?;
        let h = read_header(d.as_mut())?.ok_or_else(|| TapeError::Volume { volume: p.volume.clone(), msg: format!("tape file {}: no record header", p.file) })?;
        if h.key != p.key {
            return Err(TapeError::Volume { volume: p.volume.clone(), msg: format!("tape file {} holds {}, the catalog says {}", p.file, h.key, p.key) });
        }
        Ok(h)
    }

    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, TapeError> {
        let mut inner = self.inner.lock().unwrap();
        let Some(p) = inner.catalog.objects.get(key).cloned() else { return Ok(None) };
        if let Some(b) = self.cached(&p) {
            inner.stats.bytes_read += b.len() as u64;
            inner.stats.objects_read += 1;
            return Ok(Some(b));
        }
        let h = self.open_record(&mut inner, &p)?;
        let d = &mut inner.drive.as_mut().unwrap().1;
        let payload = read_payload(d.as_mut(), h.len)?;
        inner.cursor = None;
        if payload.len() as u64 != h.len || record::sha256_hex(&payload) != h.sha256 {
            return Err(TapeError::Volume { volume: p.volume, msg: format!("{key} (tape file {}): the record is torn or damaged — its SHA-256 does not match", p.file) });
        }
        let object = if h.kind == Kind::Commit { record::split_commit(&payload)?.0 } else { payload };
        if record::sha256_hex(&object) != p.sha256 {
            return Err(TapeError::Volume { volume: p.volume, msg: format!("{key}: the object's SHA-256 does not match the catalog's") });
        }
        self.cache(&p.sha256, &object);
        inner.stats.bytes_read += object.len() as u64;
        inner.stats.objects_read += 1;
        Ok(Some(object))
    }

    fn get_range(&self, key: &str, offset: u64, len: u64) -> Result<Option<Vec<u8>>, TapeError> {
        let mut inner = self.inner.lock().unwrap();
        let Some(p) = inner.catalog.objects.get(key).cloned() else { return Ok(None) };
        let end = offset.saturating_add(len).min(p.len);
        if offset >= end {
            return Ok(Some(Vec::new()));
        }
        if p.len <= self.cache_max {
            drop(inner);
            return Ok(self.get(key)?.map(|b| b[offset as usize..end as usize].to_vec()));
        }
        // forward through the open record; backward = position again
        let resume = inner.cursor.as_ref().is_some_and(|c| c.key == key && c.volume == p.volume && c.pos <= offset);
        if !resume {
            self.open_record(&mut inner, &p)?;
            inner.cursor = Some(Cursor { key: key.into(), volume: p.volume.clone(), pos: 0 });
        }
        let pos = inner.cursor.as_ref().unwrap().pos;
        let d = &mut inner.drive.as_mut().unwrap().1;
        if offset > pos {
            let skipped = read_payload_discard(d.as_mut(), offset - pos)?;
            if skipped < offset - pos {
                inner.cursor = None;
                return Ok(Some(Vec::new()));
            }
        }
        let bytes = read_payload(d.as_mut(), end - offset)?;
        inner.cursor.as_mut().unwrap().pos = offset + bytes.len() as u64;
        inner.stats.bytes_read += bytes.len() as u64;
        Ok(Some(bytes))
    }
}

fn read_payload_discard(drive: &mut dyn TapeDrive, mut n: u64) -> io::Result<u64> {
    let mut buf = vec![0u8; drive.block_size().max(64 * 1024)];
    let mut done = 0;
    while n > 0 {
        let want = (n as usize).min(buf.len());
        let got = drive.read(&mut buf[..want])?;
        if got == 0 {
            break;
        }
        n -= got as u64;
        done += got as u64;
    }
    Ok(done)
}

impl Storage for RawTapeStore {
    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError> {
        self.put(key, data).map_err(backend)
    }

    fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        self.get(key).map_err(backend)
    }

    fn get_object_range(&self, key: &str, offset: u64, len: u64) -> Result<Option<Vec<u8>>, StorageError> {
        self.get_range(key, offset, len).map_err(backend)
    }

    fn head_object(&self, key: &str) -> Result<bool, StorageError> {
        Ok(self.inner.lock().unwrap().catalog.objects.contains_key(key))
    }

    fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        Err(StorageError::Backend(format!(
            "tape: {key}: a tape is append-only — nothing written is deleted (a package is retired by its logical delete; the cartridge is reclaimed whole)"
        )))
    }

    fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let inner = self.inner.lock().unwrap();
        Ok(inner.catalog.objects.range(prefix.to_string()..).take_while(|(k, _)| k.starts_with(prefix)).map(|(k, _)| k.clone()).collect())
    }

    fn flavor(&self) -> PosixFsFlavor {
        PosixFsFlavor::Generic
    }

    fn stats(&self) -> StorageStats {
        self.inner.lock().unwrap().stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::library::{LibraryDef, PoolDef, TapeDriver};

    #[test]
    fn what_is_kept_is_on_the_disk_before_it_has_its_name() {
        let d = std::env::temp_dir().join(format!("ao-base-store-durable-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let before = fndn_prim::durable::written_here();
        RawTapeCatalog::default().save(&d.join("f.json")).unwrap();
        assert!(fndn_prim::durable::written_here() > before, "not written through fndn_prim::durable");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn lib(dir: &Path, capacity: Option<&str>, volumes: &[&str]) -> LibraryDef {
        LibraryDef {
            driver: TapeDriver::Emulated,
            dir: Some(dir.to_path_buf()),
            capacity: capacity.map(str::to_string),
            drives: vec![],
            changer: None,
            mt: None,
            block_size: 512,
            pools: [("p1".to_string(), PoolDef { volumes: volumes.iter().map(|v| v.to_string()).collect() })].into(),
        }
    }

    fn txn_of() -> TxnOf {
        Box::new(|k: &str| {
            let rest = k.strip_prefix("packages/")?;
            Some(format!("packages/{}", rest.split('/').next()?))
        })
    }

    fn open(tapes: &Path, state: &Path, cap: Option<&str>, vols: &[&str]) -> RawTapeStore {
        RawTapeStore::open("emu", &lib(tapes, cap, vols), "p1", state, "package-meta.msgpack", txn_of()).unwrap()
    }

    fn package(s: &RawTapeStore, m: u32, body: &[u8]) {
        s.put_object(&format!("packages/{m}/containers/1/c1.pacm.tar"), body).unwrap();
        s.put_object(&format!("packages/{m}/files-meta.parquet"), b"crawl").unwrap();
        s.put_object(&format!("packages/{m}/package-meta.msgpack"), format!("meta-{m}").as_bytes()).unwrap();
    }

    #[test]
    fn a_package_is_visible_once_its_commit_record_is_on_tape() {
        let (t, st) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let s = open(t.path(), st.path(), None, &["E1"]);
        s.put_object("chain.meta", b"{\"name\":\"p1\"}").unwrap();
        assert_eq!(s.list_prefix("").unwrap(), ["chain.meta"], "a standalone object is visible at once");
        s.put_object("packages/1/containers/1/c1.pacm.tar", b"body").unwrap();
        assert!(s.list_prefix("packages/").unwrap().is_empty(), "no commit yet: not there");
        assert_eq!(s.get_object("packages/1/containers/1/c1.pacm.tar").unwrap(), None);
        s.put_object("packages/1/package-meta.msgpack", b"meta").unwrap();
        assert_eq!(s.list_prefix("packages/1/").unwrap(), ["packages/1/containers/1/c1.pacm.tar", "packages/1/package-meta.msgpack"]);
        assert_eq!(s.get_object("packages/1/package-meta.msgpack").unwrap().unwrap(), b"meta");
        // label · chain.meta · container · commit
        assert_eq!(s.catalog().volumes[0].files, 4);
    }

    #[test]
    fn nothing_written_is_updated_and_the_same_bytes_again_are_a_no_op() {
        let (t, st) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let s = open(t.path(), st.path(), None, &["E1"]);
        package(&s, 1, b"body");
        let files = s.catalog().volumes[0].files;
        s.put_object("packages/1/files-meta.parquet", b"crawl").unwrap();
        assert_eq!(s.catalog().volumes[0].files, files, "a retried publish writes nothing");
        let e = s.put_object("packages/1/files-meta.parquet", b"other").unwrap_err().to_string();
        assert!(e.contains("append-only"), "{e}");
        assert!(s.delete_object("packages/1/files-meta.parquet").unwrap_err().to_string().contains("append-only"));
    }

    #[test]
    fn reads_go_to_the_tape_and_are_checked() {
        let (t, st) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let s = open(t.path(), st.path(), None, &["E1"]);
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        package(&s, 1, &big);
        // no cache: the bytes come off the tape
        std::fs::remove_dir_all(st.path().join(CACHE_DIRNAME)).unwrap();
        std::fs::create_dir_all(st.path().join(CACHE_DIRNAME)).unwrap();
        let s = open(t.path(), st.path(), None, &["E1"]);
        let mut s = s;
        s.cache_max = 1000;
        let k = "packages/1/containers/1/c1.pacm.tar";
        assert_eq!(s.get_object(k).unwrap().unwrap(), big);
        // ranged reads forward through the record, and a backward one
        assert_eq!(s.get_object_range(k, 10, 5).unwrap().unwrap(), &big[10..15]);
        assert_eq!(s.get_object_range(k, 150_000, 100).unwrap().unwrap(), &big[150_000..150_100]);
        assert_eq!(s.get_object_range(k, 3, 4).unwrap().unwrap(), &big[3..7]);
        assert_eq!(s.get_object_range(k, 199_990, 100).unwrap().unwrap(), &big[199_990..]);
        // damage on the tape is caught
        let f = t.path().join("E1").join("00000001.tf");
        let mut b = std::fs::read(&f).unwrap();
        let n = b.len();
        b[n - 10] ^= 0xff;
        std::fs::write(&f, b).unwrap();
        assert!(s.get_object(k).unwrap_err().to_string().contains("SHA-256"));
    }

    #[test]
    fn an_interrupted_package_is_dead_tape_and_the_next_one_follows_it() {
        let (t, st) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        {
            let s = open(t.path(), st.path(), None, &["E1"]);
            package(&s, 1, b"one");
            // package 2 dies before its commit record
            s.put_object("packages/2/containers/1/c1.pacm.tar", b"two").unwrap();
        }
        let s = open(t.path(), st.path(), None, &["E1"]);
        assert!(s.list_prefix("packages/2/").unwrap().is_empty());
        package(&s, 2, b"two-again");
        assert_eq!(s.get_object("packages/2/containers/1/c1.pacm.tar").unwrap().unwrap(), b"two-again");
        // the catalog rebuilt from the tape alone says the same
        std::fs::remove_file(st.path().join(CATALOG_FILENAME)).unwrap();
        let r = open(t.path(), st.path(), None, &["E1"]);
        assert_eq!(r.catalog().objects, s.catalog().objects);
        assert_eq!(r.catalog().commits.len(), 2);
    }

    #[test]
    fn a_catalog_behind_the_tape_is_caught_up_and_a_foreign_cartridge_refused() {
        let (t, st) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let s = open(t.path(), st.path(), None, &["E1"]);
        package(&s, 1, b"one");
        let behind = std::fs::read(st.path().join(CATALOG_FILENAME)).unwrap();
        package(&s, 2, b"two");
        drop(s);
        // the writer died after package 2's commit record, before its save
        std::fs::write(st.path().join(CATALOG_FILENAME), behind).unwrap();
        let s = open(t.path(), st.path(), None, &["E1"]);
        assert!(s.list_prefix("packages/2/").unwrap().is_empty(), "not yet caught up");
        s.reconcile().unwrap();
        assert_eq!(s.get_object("packages/2/package-meta.msgpack").unwrap().unwrap(), b"meta-2");
        drop(s);
        // a cartridge of another pool is left alone
        let st2 = tempfile::tempdir().unwrap();
        let mut other = lib(t.path(), None, &["E1"]);
        other.pools = [("p2".to_string(), PoolDef { volumes: vec!["E1".into()] })].into();
        let e = RawTapeStore::open("emu", &other, "p2", st2.path(), "package-meta.msgpack", txn_of()).err().unwrap().to_string();
        assert!(e.contains("labelled emu/p1/E1"), "{e}");
    }

    #[test]
    fn a_package_spans_cartridges_when_one_is_full() {
        let (t, st) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        // room for a label and a few records per cartridge
        let s = open(t.path(), st.path(), Some("20KiB"), &["E1", "E2", "E3"]);
        let body = vec![5u8; 6000];
        s.put_object("packages/1/containers/1/a.pacm.tar", &body).unwrap();
        s.put_object("packages/1/containers/2/b.pacm.tar", &body).unwrap();
        s.put_object("packages/1/containers/3/c.pacm.tar", &body).unwrap();
        s.put_object("packages/1/package-meta.msgpack", b"meta").unwrap();
        let c = s.catalog();
        assert!(c.volumes.len() >= 2, "{:?}", c.volumes);
        assert!(c.volumes[0].full);
        let vols: std::collections::BTreeSet<_> = c.objects.values().map(|p| p.volume.clone()).collect();
        assert!(vols.len() >= 2, "the package spans cartridges: {vols:?}");
        for k in ["a", "b", "c"] {
            let n = match k { "a" => 1, "b" => 2, _ => 3 };
            assert_eq!(s.get_object(&format!("packages/1/containers/{n}/{k}.pacm.tar")).unwrap().unwrap(), body);
        }
        // rebuilt from the tapes: the commit on the later cartridge names
        // the members on the earlier one
        std::fs::remove_file(st.path().join(CATALOG_FILENAME)).unwrap();
        let r = open(t.path(), st.path(), Some("20KiB"), &["E1", "E2", "E3"]);
        assert_eq!(r.catalog().objects, c.objects);
        // the pool full: refused by name
        drop((s, r));
        let s = open(t.path(), st.path(), Some("20KiB"), &["E1", "E2", "E3"]);
        let mut err = None;
        for i in 0..20 {
            if let Err(e) = s.put_object(&format!("packages/2/containers/{i}/x.pacm.tar"), &body) {
                err = Some(e.to_string());
                break;
            }
        }
        assert!(err.as_deref().is_some_and(|e| e.contains("is full")), "{err:?}");
    }

    #[test]
    fn a_record_larger_than_a_cartridge_is_refused_without_burning_the_pool() {
        let (t, st) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let s = open(t.path(), st.path(), Some("64KiB"), &["E1", "E2"]);
        let e = s.put_object("packages/1/containers/1/big.pacm.tar", &vec![1u8; 100_000]).unwrap_err().to_string();
        assert!(e.contains("do not fit on one cartridge"), "{e}");
        assert_eq!(s.catalog().volumes.len(), 1, "the next cartridge is not touched");
        assert!(!s.catalog().volumes[0].full);
        // a record that fits still goes on
        package(&s, 1, b"small");
        assert_eq!(s.get_object("packages/1/containers/1/c1.pacm.tar").unwrap().unwrap(), b"small");
    }

    #[test]
    fn one_writer_per_pool() {
        let (t, st) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let a = open(t.path(), st.path(), None, &["E1"]);
        a.put_object("chain.meta", b"x").unwrap();
        let mut b = open(t.path(), st.path(), None, &["E1"]);
        b.lock_wait = std::time::Duration::from_millis(200);
        assert!(b.put_object("chain.meta", b"y").unwrap_err().to_string().contains("another writer"));
        drop(a);
        b.lock_wait = std::time::Duration::from_secs(10);
        b.put_object("chain.meta", b"y").unwrap();
        assert_eq!(b.get_object("chain.meta").unwrap().unwrap(), b"y", "the newest record of a standalone key wins");
    }

    fn tape_keys(pool_key: &str, retired: &[&str]) -> Option<std::sync::Arc<TapeKeys>> {
        let mut y = String::from("keys:\n");
        for k in ["k1", "k2"] {
            y.push_str(&format!("  {k}:\n    ref: env:AO_TEST_{k}\n    retired: {}\n", retired.contains(&k)));
        }
        y.push_str(&format!("pools:\n  emu/p1: {pool_key}\n"));
        let defs = crate::raw::keys::TapeKeyDefs::parse(&y).unwrap();
        Some(std::sync::Arc::new(TapeKeys::with_resolver(
            defs,
            Box::new(|r| match r {
                "env:AO_TEST_k1" => Ok(vec![1u8; 32]),
                "env:AO_TEST_k2" => Ok(vec![2u8; 32]),
                other => Err(format!("{other}?")),
            }),
        )))
    }

    fn open_keyed(tapes: &Path, state: &Path, vols: &[&str], keys: Option<std::sync::Arc<TapeKeys>>) -> RawTapeStore {
        RawTapeStore::open_with_keys("emu", &lib(tapes, None, vols), "p1", state, "package-meta.msgpack", txn_of(), keys).unwrap()
    }

    fn clear_cache(state: &Path) {
        for e in std::fs::read_dir(state.join(CACHE_DIRNAME)).unwrap().flatten() {
            std::fs::remove_file(e.path()).unwrap();
        }
    }

    fn tape_bytes(dir: &Path) -> Vec<u8> {
        let mut all = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().extension().is_some_and(|x| x == "tf") {
                all.extend(std::fs::read(e.path()).unwrap());
            }
        }
        all
    }

    #[test]
    fn an_encrypted_pool_writes_its_kad_and_reads_only_with_the_key() {
        let (t, st) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let s = open_keyed(t.path(), st.path(), &["E1", "E2"], tape_keys("k1", &[]));
        let body = b"PLAINTEXT-PAYLOAD-THAT-MUST-NOT-BE-ON-TAPE".repeat(50);
        package(&s, 1, &body);
        assert_eq!(s.catalog().volumes[0].kad.as_deref(), Some("k1"));
        let raw = tape_bytes(&t.path().join("E1"));
        assert!(!raw.is_empty());
        assert!(!raw.windows(17).any(|w| w == b"PLAINTEXT-PAYLOAD"), "the payload is not on tape in clear");
        assert!(t.path().join("E1/00000000.kad").is_file(), "the label carries the KAD too");
        clear_cache(st.path());
        assert_eq!(s.get_object("packages/1/containers/1/c1.pacm.tar").unwrap().unwrap(), body);
        drop(s);
        // a host without the keys: refused by name, nothing read
        clear_cache(st.path());
        let none = open_keyed(t.path(), st.path(), &["E1", "E2"], None);
        let e = none.get_object("packages/1/containers/1/c1.pacm.tar").unwrap_err().to_string();
        assert!(e.contains("encrypted with key k1"), "{e}");
        drop(none);
        // the catalog lost: rebuilt from the encrypted tapes with the keys
        std::fs::remove_file(st.path().join(CATALOG_FILENAME)).unwrap();
        let r = open_keyed(t.path(), st.path(), &["E1", "E2"], tape_keys("k1", &[]));
        assert_eq!(r.catalog().volumes[0].kad.as_deref(), Some("k1"));
        assert_eq!(r.get_object("packages/1/package-meta.msgpack").unwrap().unwrap(), b"meta-1");
    }

    #[test]
    fn a_new_pool_key_starts_the_next_cartridge_and_the_old_key_still_reads() {
        let (t, st) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let s = open_keyed(t.path(), st.path(), &["E1", "E2"], tape_keys("k1", &[]));
        package(&s, 1, b"first");
        drop(s);
        // rotation: the pool now writes with k2, k1 is retired (reads only)
        let s = open_keyed(t.path(), st.path(), &["E1", "E2"], tape_keys("k2", &["k1"]));
        package(&s, 2, b"second");
        let c = s.catalog();
        assert_eq!(c.volumes.len(), 2, "{:?}", c.volumes);
        assert!(c.volumes[0].full, "the k1 cartridge takes no more appends");
        assert_eq!((c.volumes[0].kad.as_deref(), c.volumes[1].kad.as_deref()), (Some("k1"), Some("k2")));
        assert_eq!(c.objects["packages/2/package-meta.msgpack"].volume, "E2");
        clear_cache(st.path());
        assert_eq!(s.get_object("packages/1/containers/1/c1.pacm.tar").unwrap().unwrap(), b"first");
        assert_eq!(s.get_object("packages/2/containers/1/c1.pacm.tar").unwrap().unwrap(), b"second");
    }

    #[test]
    fn a_clear_pool_stays_clear_with_keys_defined_for_others() {
        let (t, st) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let defs = crate::raw::keys::TapeKeyDefs::parse("keys:\n  k1:\n    ref: env:AO_TEST_k1\npools:\n  emu/other: k1\n").unwrap();
        let keys = Some(std::sync::Arc::new(TapeKeys::with_resolver(defs, Box::new(|_| Ok(vec![1u8; 32])))));
        let s = open_keyed(t.path(), st.path(), &["E1"], keys);
        package(&s, 1, b"clear-body");
        assert_eq!(s.catalog().volumes[0].kad, None);
        assert!(tape_bytes(&t.path().join("E1")).windows(10).any(|w| w == b"clear-body"));
        assert!(!t.path().join("E1/00000000.kad").exists());
    }
}
