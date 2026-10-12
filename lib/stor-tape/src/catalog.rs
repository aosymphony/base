//! The **tape catalog** — the small JSON artifact that makes tape a
//! queryable medium: volumes, package→volume placements, and the
//! medium-specific logical-delete flags. Shared authority between
//! [`crate::storage::TapeStorage`] (writes placements) and
//! the tape chain index (`pacm_tape::TapeChainIndex`, reads everything).
//!
//! Deliberately JSON (not msgpack): the catalog is operator-facing state —
//! inspectable and, in a disaster, hand-editable. It is a **derived index
//! plus observed state**: placements can be rebuilt by scanning volumes;
//! the logical-delete flags are the one piece of primary state (the
//! architecture's "catalog flag in the tape library's catalog").
//!
//! Writes are atomic (`tmp` + `rename`), matching the fleet's
//! marker-file conventions.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::TapeError;

/// One tape cartridge known to the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TapeVolume {
    /// Volume identifier — the barcode / LTFS volume name. Doubles as the
    /// mount directory name under the mount root.
    pub volume_id: String,
    /// Home storage-element (slot) in the changer, when known. `None` for
    /// changerless setups.
    #[serde(default)]
    pub slot: Option<u32>,
    /// Marked full: the writer opens the next volume instead.
    #[serde(default)]
    pub full: bool,
}

/// Which volume holds a package's files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TapePlacement {
    pub volume_id: String,
}

/// The medium-specific logical-delete flag (tier 1 of two-tier deletion).
/// Carries `deleted_at` so the physical sweep's grace period works on tape
/// exactly as it does on POSIX (where the marker file carries the epoch).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedMarker {
    /// Epoch seconds when the marker was set.
    pub deleted_at: i64,
    /// Why (audit; mirrors the housekeeping plan's reason).
    #[serde(default)]
    pub reason: String,
}

/// The catalog document. `schema_version` guards forward evolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TapeCatalog {
    pub schema_version: u32,
    /// Library identity — lands in `PackageLocation::Tape { library, .. }`.
    pub library: String,
    pub volumes: Vec<TapeVolume>,
    /// package_id → placement.
    #[serde(default)]
    pub placements: BTreeMap<String, TapePlacement>,
    /// package_id → logical-delete marker.
    #[serde(default)]
    pub deleted: BTreeMap<String, DeletedMarker>,
}

pub const CATALOG_SCHEMA_VERSION: u32 = 1;

impl TapeCatalog {
    /// A fresh catalog for `library` with the given volumes.
    pub fn new(library: &str, volumes: Vec<TapeVolume>) -> Self {
        Self {
            schema_version: CATALOG_SCHEMA_VERSION,
            library: library.to_string(),
            volumes,
            placements: BTreeMap::new(),
            deleted: BTreeMap::new(),
        }
    }

    /// Load a catalog from `path`.
    pub fn load(path: &Path) -> Result<Self, TapeError> {
        let bytes = fs::read(path).map_err(|e| TapeError::Catalog {
            path: path.display().to_string(),
            msg: format!("read: {e}"),
        })?;
        serde_json::from_slice(&bytes).map_err(|e| TapeError::Catalog {
            path: path.display().to_string(),
            msg: format!("parse: {e}"),
        })
    }

    /// Atomically persist the catalog to `path` (`tmp` + `rename`).
    pub fn save(&self, path: &Path) -> Result<(), TapeError> {
        let json = serde_json::to_vec_pretty(self).map_err(|e| TapeError::Catalog {
            path: path.display().to_string(),
            msg: format!("serialize: {e}"),
        })?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, &json)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// The volume new packages are written to: the first non-full volume.
    pub fn active_volume(&self) -> Option<&TapeVolume> {
        self.volumes.iter().find(|v| !v.full)
    }

    pub fn volume(&self, volume_id: &str) -> Option<&TapeVolume> {
        self.volumes.iter().find(|v| v.volume_id == volume_id)
    }

    /// The volume holding `package_id`, when placed.
    pub fn volume_of(&self, package_id: &str) -> Option<&str> {
        self.placements
            .get(package_id)
            .map(|p| p.volume_id.as_str())
    }

    /// Record that `package_id` lives on `volume_id`. Returns whether this
    /// was a new placement (callers save the catalog only when it changed).
    pub fn record_placement(&mut self, package_id: &str, volume_id: &str) -> bool {
        match self.placements.get(package_id) {
            Some(p) if p.volume_id == volume_id => false,
            _ => {
                self.placements
                    .insert(package_id.to_string(), TapePlacement {
                        volume_id: volume_id.to_string(),
                    });
                true
            }
        }
    }

    pub fn is_deleted(&self, package_id: &str) -> bool {
        self.deleted.contains_key(package_id)
    }

    pub fn mark_deleted(&mut self, package_id: &str, deleted_at: i64, reason: &str) {
        self.deleted.insert(package_id.to_string(), DeletedMarker {
            deleted_at,
            reason: reason.to_string(),
        });
    }

    /// Returns whether a marker was present.
    pub fn clear_deleted(&mut self, package_id: &str) -> bool {
        self.deleted.remove(package_id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vols() -> Vec<TapeVolume> {
        vec![
            TapeVolume { volume_id: "VOL01".into(), slot: Some(1), full: true },
            TapeVolume { volume_id: "VOL02".into(), slot: Some(2), full: false },
        ]
    }

    #[test]
    fn roundtrips_and_places() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut c = TapeCatalog::new("lib0", vols());
        assert_eq!(c.active_volume().unwrap().volume_id, "VOL02");
        assert!(c.record_placement("pkg-1", "VOL02"));
        assert!(!c.record_placement("pkg-1", "VOL02"), "idempotent");
        c.mark_deleted("pkg-0", 1_700_000_000, "age-based");
        c.save(&path).unwrap();

        let back = TapeCatalog::load(&path).unwrap();
        assert_eq!(back, c);
        assert_eq!(back.volume_of("pkg-1"), Some("VOL02"));
        assert!(back.is_deleted("pkg-0"));
        assert!(!back.is_deleted("pkg-1"));
    }

    #[test]
    fn clear_deleted_reports_presence() {
        let mut c = TapeCatalog::new("lib0", vols());
        c.mark_deleted("p", 1, "r");
        assert!(c.clear_deleted("p"));
        assert!(!c.clear_deleted("p"));
    }
}
