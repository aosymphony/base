//! Backup mode — canonical primitive for "what kind of backup
//! operation is this?".
//!
//! Replaces three independent enums that lived in extractor crates:
//! `etr-lib-db-core::BackupType` (Full / Incremental /
//! ArchiveLog), `etr-lib-vm-core::VmBackupType` (Full /
//! Incremental / Cbt), and `etr-lib-vm-vsphere::VmBackupType`
//! (Full / Incremental / Differential). All three converge on
//! Full + Incremental and split on the third axis (ArchiveLog for
//! databases, Cbt for hypervisor-native delta tracking,
//! Differential for vsphere CBT-without-incremental-history).
//!
//! Consolidated as the canonical 5-variant superset + Custom escape
//! in the round-4 enum audit.

use serde::{Deserialize, Serialize};

/// Backup operation mode.
///
/// Built-in variants cover what every database / VM / filesystem
/// backup tool offers natively. Operators with vendor-specific
/// modes (synthetic-full chains, RMAN cumulative, journal
/// continuous-replay, …) use `Custom(String)`. `#[non_exhaustive]`
/// so future built-ins are additive.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BackupMode {
    /// Complete backup of all data. Largest, slowest, most reliable
    /// — the canonical reference point for restore.
    Full,
    /// Backup of changes since the last backup of any kind (full
    /// or incremental). Smallest size; restore requires the full
    /// + every incremental in the chain.
    Incremental,
    /// Backup of changes since the last FULL only. Larger than
    /// incremental but restore needs only full + the latest
    /// differential. Used by vsphere CBT-without-history,
    /// some database tools.
    Differential,
    /// Database transaction log / archive log backup
    /// (RMAN BACKUP ARCHIVELOG, pg_basebackup -X stream, etc.).
    /// Database-only.
    ArchiveLog,
    /// Changed-block-tracking marker — an ongoing CBT session that
    /// ships deltas continuously rather than per-run. Hypervisor-
    /// only (vSphere CBT, Hyper-V RCT, KubeVirt CDI).
    Cbt,
    /// Deployment-defined mode (e.g. `synthetic_full`,
    /// `rman_cumulative`, `journal_continuous`).
    Custom(String),
}

impl BackupMode {
    /// Stable string id (matches serde-snake-case for built-ins,
    /// passes through verbatim for `Custom`).
    pub fn id(&self) -> String {
        match self {
            Self::Full => "full".into(),
            Self::Incremental => "incremental".into(),
            Self::Differential => "differential".into(),
            Self::ArchiveLog => "archive_log".into(),
            Self::Cbt => "cbt".into(),
            Self::Custom(s) => s.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_matches_serde_snake_case() {
        assert_eq!(BackupMode::Full.id(), "full");
        assert_eq!(BackupMode::Incremental.id(), "incremental");
        assert_eq!(BackupMode::ArchiveLog.id(), "archive_log");
        assert_eq!(BackupMode::Cbt.id(), "cbt");
        assert_eq!(BackupMode::Custom("synthetic_full".into()).id(), "synthetic_full");
    }

    #[test]
    fn serde_round_trip() {
        for m in [
            BackupMode::Full, BackupMode::Incremental, BackupMode::Differential,
            BackupMode::ArchiveLog, BackupMode::Cbt,
            BackupMode::Custom("x".into()),
        ] {
            let j = serde_json::to_string(&m).unwrap();
            let back: BackupMode = serde_json::from_str(&j).unwrap();
            assert_eq!(back, m);
        }
    }
}
