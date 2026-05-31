//! `snapshot` — pluggable filesystem snapshot provider
//! trait for the AO Platform data services.
//!
//! ## What this crate gives you
//!
//! A small trait-based abstraction around "take a read-only
//! view of a filesystem so a walker/packer can process it
//! without worrying about concurrent writes". The trait is
//! deliberately minimal — real implementations (LVM, ZFS,
//! btrfs, VSS) add their own configuration knobs but from
//! the caller's perspective a snapshot is a path you can read
//! from plus an RAII handle you drop when done.
//!
//! ## Concrete providers
//!
//! Concrete `SnapshotProvider` impls live in sibling crates,
//! each per backend:
//!
//!   - `snapshot-live` — fallback that doesn't actually
//!     snapshot (passes the source path through). RAII drop is
//!     a no-op. Default for dev / small datasets / quiet periods.
//!   - `snapshot-lvm` — LVM2 snapshots (stub; real impl pending).
//!   - `snapshot-zfs` — `zfs snapshot` / `zfs destroy` wrapper.
//!   - `snapshot-btrfs` — `btrfs subvolume snapshot -r` wrapper.
//!   - `snapshot-{ontap,pure-fa,pure-fb,hnas,huawei-dorado,
//!      huawei-pacific,fujitsu}` — vendor-array providers.
//!   - `snapshot-{kubevirt,libvirt,proxmox,vsphere,nutanix,
//!      hyperv}` — hypervisor providers.
//!
//! ## RAII and release
//!
//! [`SnapshotHandle`] is a trait object with a `Drop` impl.
//! Dropping the handle releases the snapshot: unmounts an
//! LVM snapshot LV, destroys a ZFS snapshot, releases a btrfs
//! subvolume, calls vendor REST DELETE, etc. The live
//! handle is a no-op drop. This means the caller never has to
//! remember to clean up — scope exit handles it.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use thiserror::Error;

// ─── Errors ────────────────────────────────────────────────────────

#[derive(Debug, Error)]
pub enum SnapshotError {
    #[error("snapshot provider '{provider}' does not support path {path:?}: {reason}")]
    Unsupported {
        provider: &'static str,
        path: PathBuf,
        reason: String,
    },
    #[error("permission denied creating snapshot at {path:?}: {reason}")]
    PermissionDenied { path: PathBuf, reason: String },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("provider {provider}: {message}")]
    ProviderSpecific {
        provider: &'static str,
        message: String,
    },
    #[error("source path does not exist: {0}")]
    SourceMissing(PathBuf),
    #[error("source path is not a directory: {0}")]
    SourceNotDir(PathBuf),
}

// ─── Trait surface ─────────────────────────────────────────────────

/// A provider that knows how to take a read-only view of a
/// filesystem. Implementations wrap LVM, ZFS, btrfs, VSS, or
/// simply hand back the source path as-is.
pub trait SnapshotProvider: Send + Sync {
    /// Provider name for audit logs and the backup catalog.
    /// Short stable identifier like "lvm", "zfs", "btrfs",
    /// "live".
    fn name(&self) -> &'static str;

    /// Whether this provider can snapshot the given path.
    /// Checks filesystem type, kernel modules, permissions,
    /// etc. Should be cheap — callers may invoke it for many
    /// providers during auto-detection.
    fn can_snapshot(&self, source: &Path) -> bool;

    /// Create a snapshot of `source` and return a handle
    /// pointing at the snapshot's read path. The handle's
    /// `Drop` impl releases the snapshot.
    fn create_snapshot(
        &self,
        source: &Path,
    ) -> Result<Box<dyn SnapshotHandle>, SnapshotError>;

    // ── Snap-diff capability (default: unsupported) ──
    //
    // Providers backed by vendor snap-diff APIs (NetApp ONTAP
    // SnapDiff, Pure FlashBlade file-system-snapshots/diff,
    // Dell PowerScale ChangeList, Azure Files snapshot-changes,
    // AWS EBS ListChangedBlocks, etc.) override these to expose
    // the change set between two snapshots without re-walking.
    //
    // Snap-diff is treated as a **path list only**. The walker
    // is still responsible for stat-ing each path to capture
    // current metadata — vendor-supplied metadata in the
    // snap-diff response is not trusted (often stale or
    // missing fields per vendor). See the architecture note in
    // `docs/aippackage-architecture.md` §"Manifest skip index".

    /// Whether this provider's `diff_snapshots` implementation
    /// is authoritative, best-effort, or unavailable. Callers
    /// use this to decide whether snap-diff alone is enough or
    /// whether a metadata-comparison fallback is also needed.
    fn diff_capability(&self) -> DiffCapability {
        DiffCapability::None
    }

    /// Return the change set between two snapshots produced
    /// by THIS provider. Default implementation errors with
    /// `Unsupported`; vendors that have a real snap-diff API
    /// override this.
    ///
    /// `prev_snap_id` and `curr_snap_id` are the
    /// `SnapshotHandle::snapshot_id()` values from earlier
    /// `create_snapshot` calls.
    fn diff_snapshots(
        &self,
        _prev_snap_id: &str,
        _curr_snap_id: &str,
    ) -> Result<DiffReport, SnapshotError> {
        Err(SnapshotError::Unsupported {
            provider: self.name(),
            path: PathBuf::new(),
            reason: "snap-diff not supported by this provider".into(),
        })
    }
}

// Snap-diff DTOs (DiffCapability / DiffReport / SnapDiffSummary /
// capability_label) live in `snap-diff` (foundation/) so they
// can be shared with `dsc-lib-core-core` without creating a layering
// inversion. Re-exported here so existing callers keep working.
pub use foundation_snap_diff::{capability_label, DiffCapability, DiffReport, SnapDiffSummary};

/// A handle to a live snapshot. Drop releases it.
pub trait SnapshotHandle: Send + Sync {
    /// Path the walker should read to process the snapshot.
    /// May or may not equal the original source depending on
    /// the provider.
    fn path(&self) -> &Path;

    /// Provider name that created this snapshot (for audit).
    fn provider_name(&self) -> &'static str;

    /// Short identifier for this snapshot (for logs).
    /// Example: "live-1712650800" or
    /// "lvm-snap-20260409-0915".
    fn snapshot_id(&self) -> &str;
}

// ─── Provider kinds ────────────────────────────────────────────────

/// A named snapshot provider kind. Used by the CLI to parse
/// `--snapshot-provider <kind>` arguments. The mapping from
/// kind to concrete provider lives in caller code (each provider
/// is its own crate, no longer constructed via a central
/// resolver in this crate).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotProviderKind {
    Auto,
    Lvm,
    Zfs,
    Btrfs,
    Live,
}

impl SnapshotProviderKind {
    /// Parse a CLI argument string into a provider kind.
    pub fn from_str_kind(s: &str) -> Result<Self, String> {
        match s.to_lowercase().as_str() {
            "auto" | "" => Ok(Self::Auto),
            "lvm" => Ok(Self::Lvm),
            "zfs" => Ok(Self::Zfs),
            "btrfs" => Ok(Self::Btrfs),
            "none" | "live" | "walker" => Ok(Self::Live),
            _ => Err(format!(
                "unknown snapshot provider: {} (expected auto, lvm, zfs, btrfs, none)",
                s
            )),
        }
    }

    /// Name for logs and the catalog.
    pub fn as_name(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Lvm => "lvm",
            Self::Zfs => "zfs",
            Self::Btrfs => "btrfs",
            Self::Live => "live",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal stub provider for testing trait defaults
    /// (diff_capability + diff_snapshots) without depending on
    /// any of the concrete sibling crates.
    struct StubProvider;
    struct StubHandle;
    impl SnapshotProvider for StubProvider {
        fn name(&self) -> &'static str { "stub" }
        fn can_snapshot(&self, _source: &Path) -> bool { true }
        fn create_snapshot(&self, _source: &Path)
            -> Result<Box<dyn SnapshotHandle>, SnapshotError>
        {
            Ok(Box::new(StubHandle))
        }
    }
    impl SnapshotHandle for StubHandle {
        fn path(&self) -> &Path { Path::new("/") }
        fn provider_name(&self) -> &'static str { "stub" }
        fn snapshot_id(&self) -> &str { "stub-id" }
    }

    #[test]
    fn provider_kind_from_str_kind_parses_valid_inputs() {
        assert_eq!(
            SnapshotProviderKind::from_str_kind("auto").unwrap(),
            SnapshotProviderKind::Auto
        );
        assert_eq!(
            SnapshotProviderKind::from_str_kind("").unwrap(),
            SnapshotProviderKind::Auto
        );
        assert_eq!(
            SnapshotProviderKind::from_str_kind("lvm").unwrap(),
            SnapshotProviderKind::Lvm
        );
        assert_eq!(
            SnapshotProviderKind::from_str_kind("zfs").unwrap(),
            SnapshotProviderKind::Zfs
        );
        assert_eq!(
            SnapshotProviderKind::from_str_kind("btrfs").unwrap(),
            SnapshotProviderKind::Btrfs
        );
        assert_eq!(
            SnapshotProviderKind::from_str_kind("live").unwrap(),
            SnapshotProviderKind::Live
        );
        assert_eq!(
            SnapshotProviderKind::from_str_kind("none").unwrap(),
            SnapshotProviderKind::Live
        );
    }

    #[test]
    fn provider_kind_from_str_kind_rejects_invalid_input() {
        assert!(SnapshotProviderKind::from_str_kind("bogus").is_err());
    }

    #[test]
    fn default_diff_capability_is_none() {
        let p = StubProvider;
        assert_eq!(p.diff_capability(), DiffCapability::None);
    }

    #[test]
    fn default_diff_snapshots_returns_unsupported() {
        let p = StubProvider;
        match p.diff_snapshots("snap-prev", "snap-curr") {
            Err(SnapshotError::Unsupported { provider, reason, .. }) => {
                assert_eq!(provider, "stub");
                assert!(reason.contains("snap-diff"), "got: {reason}");
            }
            Err(other) => panic!("expected Unsupported, got: {other:?}"),
            Ok(_) => panic!("default impl should not succeed"),
        }
    }

    #[test]
    fn diff_report_helpers() {
        let empty = DiffReport::default();
        assert!(empty.is_empty());
        assert_eq!(empty.total(), 0);

        let r = DiffReport {
            added: vec!["a".into()],
            modified: vec!["b".into(), "c".into()],
            deleted: vec![],
        };
        assert!(!r.is_empty());
        assert_eq!(r.total(), 3);
    }

    #[test]
    fn diff_capability_serializes_snake_case() {
        let json = |c| serde_json::to_string(&c).unwrap();
        assert_eq!(json(DiffCapability::None), r#""none""#);
        assert_eq!(json(DiffCapability::Authoritative), r#""authoritative""#);
        assert_eq!(json(DiffCapability::BestEffort), r#""best_effort""#);
    }

    #[test]
    fn snap_diff_summary_from_report_captures_counts_and_label() {
        let report = DiffReport {
            added: vec!["a".into()],
            modified: vec!["b".into(), "c".into()],
            deleted: vec!["d".into(), "e".into(), "f".into()],
        };
        let s = SnapDiffSummary::from_report(
            "prev",
            "curr",
            DiffCapability::BestEffort,
            &report,
        );
        assert_eq!(s.prev_snapshot_id, "prev");
        assert_eq!(s.curr_snapshot_id, "curr");
        assert_eq!(s.capability, "best_effort");
        assert_eq!(s.added, 1);
        assert_eq!(s.modified, 2);
        assert_eq!(s.deleted, 3);
        assert_eq!(s.total(), 6);
    }

    #[test]
    fn capability_label_matches_serde_repr() {
        assert_eq!(capability_label(DiffCapability::None), "none");
        assert_eq!(
            capability_label(DiffCapability::Authoritative),
            "authoritative"
        );
        assert_eq!(capability_label(DiffCapability::BestEffort), "best_effort");
    }

    #[test]
    fn diff_report_round_trips_via_msgpack() {
        let r = DiffReport {
            added: vec!["new.txt".into()],
            modified: vec!["mod.txt".into()],
            deleted: vec!["del.txt".into()],
        };
        let bytes = rmp_serde::to_vec(&r).unwrap();
        let back: DiffReport = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(r, back);
    }
}
