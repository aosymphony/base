//! [`TapeStorage`] — the `Storage` impl over **LTFS volume mounts**, with the
//! catalog for placement and the changer for readiness.
//!
//! An object key is `<package-id>/<relative-path>` (the emit replication
//! contract). The package id resolves the volume: reads go to the volume the
//! catalog **placed** the package on; writes go to the explicit volume
//! override or the catalog's **active** volume (first non-full), recording
//! the placement on first write. Before any volume I/O the changer ensures
//! the volume is in the drive, and the volume's mount directory
//! (`<mount-root>/<volume-id>`) must exist — the writer drives the changer but
//! **never mounts**: LTFS mounting stays with the platform (fstab/automount/
//! operator), symmetric with the no-mount rule of the storage-array layer.
//!
//! Listing never loads tapes: `list_prefix` with a package prefix readies
//! that one volume; a bare prefix only consults volumes that are **already
//! mounted**.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base_stor_retention::{
    PosixStorage, Storage, StorageError, StorageStats, WormLock,
};
use stor_ioc::PosixFsFlavor;

use crate::catalog::TapeCatalog;
use crate::changer::TapeChanger;
use crate::TapeError;

/// Tape-backed [`Storage`]. See the module docs for the model.
pub struct TapeStorage {
    catalog_path: PathBuf,
    mount_root: PathBuf,
    drive: u32,
    changer: Box<dyn TapeChanger>,
    /// Explicit write volume (`tape-volume=`); `None` = the catalog's active.
    volume_override: Option<String>,
    /// The catalog, cached; placements are persisted on change.
    catalog: Mutex<TapeCatalog>,
    /// Per-volume delegate stores (accumulate their own stats).
    stores: Mutex<HashMap<String, PosixStorage>>,
    /// Probe for `flavor()`/`root_path()` — the mount root itself.
    probe: PosixStorage,
}

fn tape_err(e: TapeError) -> StorageError {
    StorageError::Backend(format!("tape: {e}"))
}

impl TapeStorage {
    /// Open a tape storage over `catalog` + `mount_root`. The catalog file
    /// and the mount root must exist (create the catalog with
    /// [`TapeCatalog::new`] + `save` during library setup).
    pub fn open(
        catalog_path: &Path,
        mount_root: &Path,
        changer: Box<dyn TapeChanger>,
        drive: u32,
        volume_override: Option<String>,
    ) -> Result<Self, TapeError> {
        let catalog = TapeCatalog::load(catalog_path)?;
        let probe = PosixStorage::new(mount_root.to_str().ok_or_else(|| TapeError::Volume {
            volume: "-".into(),
            msg: format!("mount root {} is not UTF-8", mount_root.display()),
        })?)
        .map_err(|e| TapeError::Volume {
            volume: "-".into(),
            msg: format!("open mount root {}: {e}", mount_root.display()),
        })?;
        Ok(Self {
            catalog_path: catalog_path.to_path_buf(),
            mount_root: mount_root.to_path_buf(),
            drive,
            changer,
            volume_override,
            catalog: Mutex::new(catalog),
            stores: Mutex::new(HashMap::new()),
            probe,
        })
    }

    /// The package prefix of an object key: its first segment — or, in the
    /// numbered chain layout (user-ruled 2026-10-24: `packages/<m>/…`), its
    /// first two, so each package still lands on a volume of its own.
    fn package_of(key: &str) -> &str {
        if let Some(rest) = key.strip_prefix("packages/") {
            let m = rest.split('/').next().unwrap_or(rest);
            return &key[..("packages/".len() + m.len())];
        }
        key.split('/').next().unwrap_or(key)
    }

    fn volume_mount(&self, volume: &str) -> PathBuf {
        self.mount_root.join(volume)
    }

    /// Ensure `volume` is in the drive (swapping if needed) and its mount
    /// dir is present.
    fn ensure_ready(&self, volume: &str) -> Result<(), StorageError> {
        crate::changer::ensure_loaded(self.changer.as_ref(), volume, self.drive)
            .map_err(tape_err)?;
        let mount = self.volume_mount(volume);
        if !mount.is_dir() {
            return Err(StorageError::Backend(format!(
                "tape: volume {volume} not mounted at {} (LTFS mount is the platform's job)",
                mount.display()
            )));
        }
        Ok(())
    }

    /// The delegate store for a ready volume.
    fn store_for(&self, volume: &str) -> Result<StoreHandle<'_>, StorageError> {
        self.ensure_ready(volume)?;
        let mut stores = self.stores.lock().unwrap();
        if !stores.contains_key(volume) {
            let mount = self.volume_mount(volume);
            let store = PosixStorage::new(mount.to_str().ok_or_else(|| {
                StorageError::Backend(format!("tape: non-UTF-8 mount {}", mount.display()))
            })?)
            .map_err(|e| StorageError::Backend(format!("tape: open volume {volume}: {e}")))?;
            stores.insert(volume.to_string(), store);
        }
        drop(stores);
        Ok(StoreHandle { storage: self, volume: volume.to_string() })
    }

    /// The volume to write `package` to: the placed volume if the package is
    /// already on tape, else the override, else the catalog's active volume —
    /// recording (and persisting) a new placement.
    fn write_volume(&self, package: &str) -> Result<String, StorageError> {
        let mut catalog = self.catalog.lock().unwrap();
        if let Some(v) = catalog.volume_of(package) {
            return Ok(v.to_string());
        }
        let volume = match &self.volume_override {
            Some(v) => v.clone(),
            None => catalog
                .active_volume()
                .map(|v| v.volume_id.clone())
                .ok_or_else(|| {
                    StorageError::Backend("tape: no non-full volume in the catalog".into())
                })?,
        };
        if catalog.record_placement(package, &volume) {
            catalog.save(&self.catalog_path).map_err(tape_err)?;
        }
        Ok(volume)
    }

    /// The volume to read `package` from (`None` = never placed here).
    fn read_volume(&self, package: &str) -> Option<String> {
        self.catalog.lock().unwrap().volume_of(package).map(str::to_string)
    }

    fn with_store<T>(
        &self,
        volume: &str,
        f: impl FnOnce(&PosixStorage) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        let handle = self.store_for(volume)?;
        let stores = handle.storage.stores.lock().unwrap();
        f(stores.get(&handle.volume).expect("store inserted by store_for"))
    }
}

/// Marker tying a resolved volume to its owning storage (keeps the borrow
/// story simple: the delegate lives in the map; access re-locks).
struct StoreHandle<'a> {
    storage: &'a TapeStorage,
    volume: String,
}

impl Storage for TapeStorage {
    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError> {
        let volume = self.write_volume(Self::package_of(key))?;
        self.with_store(&volume, |s| s.put_object(key, data))
    }

    fn put_object_worm(
        &self,
        _key: &str,
        _data: &[u8],
        _lock: &WormLock,
    ) -> Result<StorageStats, StorageError> {
        Err(StorageError::Backend(
            "tape WORM is the medium's own write-once (WORM cartridges / VTL retention); \
             the tape backend does not emulate it on the LTFS view"
                .into(),
        ))
    }

    fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        match self.read_volume(Self::package_of(key)) {
            Some(v) => self.with_store(&v, |s| s.get_object(key)),
            None => Ok(None),
        }
    }

    fn get_object_range(
        &self,
        key: &str,
        offset: u64,
        len: u64,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        match self.read_volume(Self::package_of(key)) {
            Some(v) => self.with_store(&v, |s| s.get_object_range(key, offset, len)),
            None => Ok(None),
        }
    }

    fn head_object(&self, key: &str) -> Result<bool, StorageError> {
        match self.read_volume(Self::package_of(key)) {
            Some(v) => self.with_store(&v, |s| s.head_object(key)),
            None => Ok(false),
        }
    }

    fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        match self.read_volume(Self::package_of(key)) {
            Some(v) => self.with_store(&v, |s| s.delete_object(key)),
            None => Ok(()),
        }
    }

    fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let package = Self::package_of(prefix);
        if !package.is_empty() {
            if let Some(v) = self.read_volume(package) {
                return self.with_store(&v, |s| s.list_prefix(prefix));
            }
        }
        // Bare / unplaced prefix: consult only volumes that are ALREADY
        // mounted — listing must never cause tape loads.
        let volumes: Vec<String> = {
            let catalog = self.catalog.lock().unwrap();
            catalog.volumes.iter().map(|v| v.volume_id.clone()).collect()
        };
        let mut keys = Vec::new();
        for v in volumes {
            if !self.volume_mount(&v).is_dir() {
                continue;
            }
            let store = PosixStorage::new(
                self.volume_mount(&v)
                    .to_str()
                    .ok_or_else(|| StorageError::Backend("tape: non-UTF-8 mount".into()))?,
            )
            .map_err(|e| StorageError::Backend(format!("tape: open volume {v}: {e}")))?;
            keys.extend(store.list_prefix(prefix)?);
        }
        keys.sort();
        keys.dedup();
        Ok(keys)
    }

    fn flavor(&self) -> PosixFsFlavor {
        self.probe.flavor()
    }

    fn root_path(&self) -> Option<&Path> {
        Some(&self.mount_root)
    }

    fn stats(&self) -> StorageStats {
        let stores = self.stores.lock().unwrap();
        let mut agg = StorageStats::default();
        for s in stores.values() {
            let st = s.stats();
            agg.bytes_written += st.bytes_written;
            agg.bytes_read += st.bytes_read;
            agg.objects_written += st.objects_written;
            agg.objects_read += st.objects_read;
            agg.fsync_calls += st.fsync_calls;
        }
        agg
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{TapeCatalog, TapeVolume};
    use crate::changer::MockChanger;

    #[test]
    fn a_package_key_of_the_numbered_layout_names_its_package() {
        assert_eq!(TapeStorage::package_of("packages/12/containers/1/000.pacm.tar"), "packages/12");
        assert_eq!(TapeStorage::package_of("packages/3"), "packages/3");
        assert_eq!(TapeStorage::package_of("pkg-000001/package-meta.msgpack"), "pkg-000001");
    }

    fn setup(volumes: &[&str]) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let mount_root = dir.path().join("ltfs");
        for v in volumes {
            std::fs::create_dir_all(mount_root.join(v)).unwrap();
        }
        let catalog_path = dir.path().join("catalog.json");
        let vols = volumes
            .iter()
            .enumerate()
            .map(|(i, v)| TapeVolume {
                volume_id: v.to_string(),
                slot: Some(i as u32 + 1),
                full: false,
            })
            .collect();
        TapeCatalog::new("lib0", vols).save(&catalog_path).unwrap();
        (dir, catalog_path, mount_root)
    }

    fn open(
        catalog: &Path,
        mount_root: &Path,
        volumes: &[&str],
        volume_override: Option<&str>,
    ) -> TapeStorage {
        TapeStorage::open(
            catalog,
            mount_root,
            Box::new(MockChanger::new(1, volumes)),
            0,
            volume_override.map(str::to_string),
        )
        .unwrap()
    }

    #[test]
    fn put_places_and_get_reads_back() {
        let (_d, catalog, mount) = setup(&["VOL01", "VOL02"]);
        let ts = open(&catalog, &mount, &["VOL01", "VOL02"], None);
        ts.put_object("pkg-1/package-meta.msgpack", b"meta").unwrap();
        ts.put_object("pkg-1/containers/c-1.pacm.tar", b"tar").unwrap();
        // Placement recorded + persisted on the active (first non-full) volume.
        let cat = TapeCatalog::load(&catalog).unwrap();
        assert_eq!(cat.volume_of("pkg-1"), Some("VOL01"));
        // Bytes land under the volume mount.
        assert!(mount.join("VOL01/pkg-1/containers/c-1.pacm.tar").is_file());
        assert_eq!(ts.get_object("pkg-1/package-meta.msgpack").unwrap().unwrap(), b"meta");
        assert!(ts.head_object("pkg-1/containers/c-1.pacm.tar").unwrap());
        // Unknown package: None/false, no error, no tape motion.
        assert_eq!(ts.get_object("pkg-9/x").unwrap(), None);
        assert!(!ts.head_object("pkg-9/x").unwrap());
        let stats = ts.stats();
        assert_eq!(stats.objects_written, 2);
    }

    #[test]
    fn volume_override_and_reopen_read() {
        let (_d, catalog, mount) = setup(&["VOL01", "VOL02"]);
        {
            let ts = open(&catalog, &mount, &["VOL01", "VOL02"], Some("VOL02"));
            ts.put_object("pkg-2/f", b"x").unwrap();
        }
        // A fresh instance (new process) reads via the persisted placement.
        let ts = open(&catalog, &mount, &["VOL01", "VOL02"], None);
        assert_eq!(ts.get_object("pkg-2/f").unwrap().unwrap(), b"x");
        assert_eq!(
            TapeCatalog::load(&catalog).unwrap().volume_of("pkg-2"),
            Some("VOL02")
        );
    }

    #[test]
    fn full_volumes_are_skipped_and_no_volume_errors() {
        let (_d, catalog, mount) = setup(&["VOL01"]);
        let mut cat = TapeCatalog::load(&catalog).unwrap();
        cat.volumes[0].full = true;
        cat.save(&catalog).unwrap();
        let ts = open(&catalog, &mount, &["VOL01"], None);
        let err = ts.put_object("pkg-3/f", b"x").unwrap_err();
        assert!(format!("{err}").contains("no non-full volume"), "{err}");
    }

    #[test]
    fn unmounted_volume_is_an_error_not_a_hang() {
        let (_d, catalog, mount) = setup(&["VOL01"]);
        std::fs::remove_dir(mount.join("VOL01")).unwrap();
        let ts = open(&catalog, &mount, &["VOL01"], None);
        let err = ts.put_object("pkg-4/f", b"x").unwrap_err();
        assert!(format!("{err}").contains("not mounted"), "{err}");
    }

    #[test]
    fn list_prefix_never_loads_unmounted_volumes() {
        let (_d, catalog, mount) = setup(&["VOL01", "VOL02"]);
        let ts = open(&catalog, &mount, &["VOL01", "VOL02"], None);
        ts.put_object("pkg-1/a", b"1").unwrap();
        {
            let ts2 = open(&catalog, &mount, &["VOL01", "VOL02"], Some("VOL02"));
            ts2.put_object("pkg-2/b", b"2").unwrap();
        }
        // Unmount VOL02: the bare-prefix list silently skips it.
        std::fs::remove_dir_all(mount.join("VOL02")).unwrap();
        let keys = ts.list_prefix("").unwrap();
        assert!(keys.iter().any(|k| k.contains("pkg-1")));
        assert!(!keys.iter().any(|k| k.contains("pkg-2")));
    }

    #[test]
    fn worm_is_refused() {
        let (_d, catalog, mount) = setup(&["VOL01"]);
        let ts = open(&catalog, &mount, &["VOL01"], None);
        let lock = WormLock {
            mode: base_stor_retention::WormMode::Compliance,
            retain_until: "2030-01-01T00:00:00Z".into(),
        };
        assert!(ts.put_object_worm("pkg-1/f", b"x", &lock).is_err());
    }
}
