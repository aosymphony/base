//! [`TapeChainIndex`] — the **catalog-integrated `ChainIndex`** the
//! architecture lists under expected implementations ("queries tape library
//! catalog"). All chain-shaped questions answer from the catalog without
//! tape motion; a chain is a root and its packages by number, with no
//! links between them, so nothing here needs to read a placed package.
//!
//! The logical-delete tier lives in the catalog (the medium-specific flag),
//! with the same `deleted_at` semantics as the POSIX marker — so the
//! housekeeping grace period works identically on tape.

use std::path::{Path, PathBuf};

use chpk_chain_index::{ChainIndex, ChainIndexError, PackageId, PackageLocation};

use crate::catalog::TapeCatalog;
use crate::changer::TapeChanger;
use crate::TapeError;

/// `ChainIndex` over a tape catalog + volume mounts.
pub struct TapeChainIndex {
    catalog_path: PathBuf,
    mount_root: PathBuf,
    drive: u32,
    changer: Box<dyn TapeChanger>,
}

fn catalog_err(e: TapeError) -> ChainIndexError {
    ChainIndexError::Xattr(format!("tape catalog: {e}"))
}

impl TapeChainIndex {
    pub fn open(
        catalog_path: &Path,
        mount_root: &Path,
        changer: Box<dyn TapeChanger>,
        drive: u32,
    ) -> Result<Self, TapeError> {
        // Validate the catalog parses up front (fail fast, like
        // PosixChainIndex validates the chain root).
        TapeCatalog::load(catalog_path)?;
        Ok(Self {
            catalog_path: catalog_path.to_path_buf(),
            mount_root: mount_root.to_path_buf(),
            drive,
            changer,
        })
    }

    fn catalog(&self) -> Result<TapeCatalog, ChainIndexError> {
        TapeCatalog::load(&self.catalog_path).map_err(catalog_err)
    }

    /// Ready `volume` (changer load, swapping if needed, + mount check) and
    /// return its mount dir.
    fn ready_volume(&self, volume: &str) -> Result<PathBuf, ChainIndexError> {
        crate::changer::ensure_loaded(self.changer.as_ref(), volume, self.drive)
            .map_err(|e| ChainIndexError::Xattr(format!("tape changer: {e}")))?;
        let mount = self.mount_root.join(volume);
        if !mount.is_dir() {
            return Err(ChainIndexError::ChainRootMissing(mount));
        }
        Ok(mount)
    }
}

impl ChainIndex for TapeChainIndex {
    fn enumerate(&self) -> Result<Vec<PackageId>, ChainIndexError> {
        Ok(self
            .catalog()?
            .placements
            .keys()
            .map(|p| PackageId::new(p))
            .collect())
    }

    fn is_logically_deleted(&self, pkg: &PackageId) -> Result<bool, ChainIndexError> {
        let catalog = self.catalog()?;
        if catalog.volume_of(pkg.as_str()).is_none() {
            return Err(ChainIndexError::PackageNotFound(pkg.as_str().to_string()));
        }
        Ok(catalog.is_deleted(pkg.as_str()))
    }

    fn routing_at(
        &self,
        pkg: &PackageId,
    ) -> Result<Vec<pacm_columnar::RoutingRow>, ChainIndexError> {
        // locate() answers Tape, so the POSIX default cannot help —
        // resolve through the volume mount.
        let catalog = self.catalog()?;
        let volume = catalog
            .volume_of(pkg.as_str())
            .ok_or_else(|| ChainIndexError::PackageNotFound(pkg.as_str().to_string()))?;
        let mount = self.ready_volume(volume)?;
        pacm_columnar::RoutingReader::open(
            &mount.join(pkg.as_str()).join("files-virtual.parquet"),
            pkg.as_str(),
        )
        .map(pacm_columnar::RoutingReader::into_rows)
        .map_err(|e| ChainIndexError::Columnar(format!("{e}")))
    }

    fn live_at(
        &self,
        pkg: &PackageId,
    ) -> Result<Vec<pacm_columnar::FilesVirtualRow>, ChainIndexError> {
        // The complete live routing at pkg — every files-virtual row,
        // resolved through the volume mount (an unpack plan against a
        // tape chain works like any other).
        let catalog = self.catalog()?;
        let volume = catalog
            .volume_of(pkg.as_str())
            .ok_or_else(|| ChainIndexError::PackageNotFound(pkg.as_str().to_string()))?;
        let mount = self.ready_volume(volume)?;
        let path = mount.join(pkg.as_str()).join("files-virtual.parquet");
        let reader = pacm_columnar::FilesVirtualReader::open(&path)
            .map_err(|e| ChainIndexError::Columnar(format!("open live routing: {e}")))?;
        let mut rows = Vec::new();
        for row in reader.rows() {
            rows.push(row.map_err(|e| {
                ChainIndexError::Columnar(format!("read live routing: {e}"))
            })?);
        }
        Ok(rows)
    }

    fn locate(&self, pkg: &PackageId) -> Result<PackageLocation, ChainIndexError> {
        let catalog = self.catalog()?;
        let volume = catalog
            .volume_of(pkg.as_str())
            .ok_or_else(|| ChainIndexError::PackageNotFound(pkg.as_str().to_string()))?;
        Ok(PackageLocation::Tape {
            library: catalog.library.clone(),
            volume: volume.to_string(),
            position: None,
        })
    }
}

/// Set the medium-specific logical-delete flag (tier 1) in the tape catalog.
/// `deleted_at` (epoch seconds) feeds the physical sweep's grace period —
/// same semantics as the POSIX marker file.
pub fn set_logical_delete_marker(
    catalog_path: &Path,
    pkg: &PackageId,
    deleted_at: i64,
    reason: &str,
) -> Result<(), TapeError> {
    let mut catalog = TapeCatalog::load(catalog_path)?;
    catalog.mark_deleted(pkg.as_str(), deleted_at, reason);
    catalog.save(catalog_path)
}

/// Clear the logical-delete flag (the operator's undo before the sweep).
/// Returns whether a marker was present.
pub fn clear_logical_delete_marker(
    catalog_path: &Path,
    pkg: &PackageId,
) -> Result<bool, TapeError> {
    let mut catalog = TapeCatalog::load(catalog_path)?;
    let was = catalog.clear_deleted(pkg.as_str());
    catalog.save(catalog_path)?;
    Ok(was)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{TapeCatalog, TapeVolume};
    use crate::changer::MockChanger;

    /// A catalog with two volumes and two placed packages: pkg-1 (a full,
    /// on VOL01) and pkg-2 (its delta, on VOL02) — with real
    /// package-meta.msgpack files under the volume mounts.
    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let mount_root = dir.path().join("ltfs");
        let catalog_path = dir.path().join("catalog.json");

        let full = pacm_types::PackageMetadata::for_filesystem_full(
            PackageId::new("pkg-1"),
            "/data",
            "2026-07-17T00:00:00Z",
            "op",
            "host",
        );
        let mut delta = pacm_types::PackageMetadata::for_filesystem_full(
            PackageId::new("pkg-2"),
            "/data",
            "2026-07-17T01:00:00Z",
            "op",
            "host",
        );
        delta.delta = true;

        for (vol, meta) in [("VOL01", &full), ("VOL02", &delta)] {
            let pkg_dir = mount_root.join(vol).join(meta.package_id.as_str());
            std::fs::create_dir_all(&pkg_dir).unwrap();
            std::fs::write(
                pkg_dir.join(pacm_types::PACKAGE_METADATA_FILENAME),
                meta.to_msgpack().unwrap(),
            )
            .unwrap();
        }

        let mut catalog = TapeCatalog::new("lib0", vec![
            TapeVolume { volume_id: "VOL01".into(), slot: Some(1), full: false },
            TapeVolume { volume_id: "VOL02".into(), slot: Some(2), full: false },
        ]);
        catalog.record_placement("pkg-1", "VOL01");
        catalog.record_placement("pkg-2", "VOL02");
        catalog.save(&catalog_path).unwrap();
        (dir, catalog_path, mount_root)
    }

    fn index(catalog: &Path, mount: &Path) -> TapeChainIndex {
        TapeChainIndex::open(
            catalog,
            mount,
            Box::new(MockChanger::new(1, &["VOL01", "VOL02"])),
            0,
        )
        .unwrap()
    }

    #[test]
    fn enumerates_locates_and_walks_the_chain() {
        let (_d, catalog, mount) = setup();
        let idx = index(&catalog, &mount);
        let mut pkgs: Vec<String> =
            idx.enumerate().unwrap().iter().map(|p| p.as_str().to_string()).collect();
        pkgs.sort();
        assert_eq!(pkgs, ["pkg-1", "pkg-2"]);

        match idx.locate(&PackageId::new("pkg-2")).unwrap() {
            PackageLocation::Tape { library, volume, position } => {
                assert_eq!(library, "lib0");
                assert_eq!(volume, "VOL02");
                assert_eq!(position, None);
            }
            other => panic!("expected Tape location, got {other:?}"),
        }

        // The chain is its packages by number: pkg-1 then pkg-2.
        let chain = idx.walk_back(&PackageId::new("pkg-2")).unwrap();
        assert_eq!(chain, vec![PackageId::new("pkg-1"), PackageId::new("pkg-2")]);
        assert!(matches!(
            idx.walk_back(&PackageId::new("pkg-9")),
            Err(ChainIndexError::PackageNotFound(_))
        ));
    }

    #[test]
    fn logical_delete_flags_live_in_the_catalog() {
        let (_d, catalog, mount) = setup();
        let idx = index(&catalog, &mount);
        let pkg = PackageId::new("pkg-1");
        assert!(!idx.is_logically_deleted(&pkg).unwrap());
        set_logical_delete_marker(&catalog, &pkg, 1_700_000_000, "age-based").unwrap();
        assert!(idx.is_logically_deleted(&pkg).unwrap());
        // The marker carries deleted_at for the sweep's grace period.
        let cat = TapeCatalog::load(&catalog).unwrap();
        assert_eq!(cat.deleted["pkg-1"].deleted_at, 1_700_000_000);
        assert!(clear_logical_delete_marker(&catalog, &pkg).unwrap());
        assert!(!idx.is_logically_deleted(&pkg).unwrap());
        assert!(!clear_logical_delete_marker(&catalog, &pkg).unwrap());
    }

    #[test]
    fn housekeeping_plans_over_the_tape_index() {
        // The whole point of a catalog-integrated ChainIndex: the existing
        // housekeeping engine works on tape unchanged.
        let (_d, catalog, mount) = setup();
        let idx = index(&catalog, &mount);
        let policy = prot_housekeeping::AgeBasedPolicy::new(0, 4_102_444_800); // year 2100
        let plan = prot_housekeeping::plan_housekeeping(&idx, &policy).unwrap();
        // The engine walks the tape index without error. Today the age policy
        // returns NoOpinion for tape packages: housekeeping's created_at
        // reader supports only Posix locations (its own noted follow-up is a
        // ChainIndex metadata helper — once that lands, tape gets age-based
        // decisions for free). The logical-delete flags already work (test
        // above), so plan → execute functions on tape.
        assert_eq!(plan.total_packages_evaluated(), 2);
        assert_eq!(plan.no_opinion_count, 2);
        assert!(plan.planned_deletions.is_empty());
    }
}
