//! `snap-diff` — canonical snap-diff DTOs.
//!
//! Shared between the snapshot trait crate (`snapshot`) and the
//! discover trait crate (`dsc-lib-core-core`) to eliminate the
//! parallel duplicate definitions that previously lived in both.
//! Pure data — no traits, no I/O, no dependencies beyond `serde`.
//!
//! ## Why a separate crate
//!
//! Adapters in `dsc/extn/<family>/` populate `ExtnDiscoveryOutcome`
//! (defined in `dsc-lib-core-core`) using `SnapDiffSummary` produced
//! by `SnapshotProvider::diff_snapshots()` (defined in `snapshot`).
//! Both crates need the same shape but neither should depend on the
//! other (would create a layering inversion). Lifting the DTOs into
//! `foundation/` breaks the symmetry cleanly.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

/// Vendor-side snap-diff capability advertised by a
/// `SnapshotProvider`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffCapability {
    /// No vendor snap-diff — caller must walk both trees and
    /// compare metadata to detect changes.
    None,
    /// Vendor returns the authoritative change set. No fallback
    /// walk needed.
    Authoritative,
    /// Vendor returns a best-effort change set; caller may
    /// supplement with a metadata walk if completeness matters.
    BestEffort,
}

/// Path-level changes between two snapshots, as reported by
/// the provider. Walker still re-stats each path for metadata.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffReport {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
}

impl DiffReport {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.modified.is_empty() && self.deleted.is_empty()
    }
    pub fn total(&self) -> usize {
        self.added.len() + self.modified.len() + self.deleted.len()
    }
}

/// Compact summary of a snap-diff suitable for audit logs and
/// the AIP package metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapDiffSummary {
    pub prev_snapshot_id: String,
    pub curr_snapshot_id: String,
    /// Lower-cased capability label
    /// ("authoritative" / "best_effort"). The "none" value
    /// never appears here — adapters only populate the
    /// summary when a diff actually ran.
    pub capability: String,
    pub added: u64,
    pub modified: u64,
    pub deleted: u64,
}

impl SnapDiffSummary {
    pub fn from_report(
        prev_snapshot_id: impl Into<String>,
        curr_snapshot_id: impl Into<String>,
        capability: DiffCapability,
        report: &DiffReport,
    ) -> Self {
        Self {
            prev_snapshot_id: prev_snapshot_id.into(),
            curr_snapshot_id: curr_snapshot_id.into(),
            capability: capability_label(capability).to_string(),
            added: report.added.len() as u64,
            modified: report.modified.len() as u64,
            deleted: report.deleted.len() as u64,
        }
    }

    pub fn total(&self) -> u64 {
        self.added + self.modified + self.deleted
    }
}

/// Stable lower-snake-case label for a `DiffCapability`.
/// Used by `SnapDiffSummary::from_report` and in audit logs.
pub fn capability_label(c: DiffCapability) -> &'static str {
    match c {
        DiffCapability::None => "none",
        DiffCapability::Authoritative => "authoritative",
        DiffCapability::BestEffort => "best_effort",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
