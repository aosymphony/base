//! AO-PACM storage backend trait + POSIX backend + S3-compatible
//! object-store backend + lifecycle tiering.
//!
//! ## Storage unification (Session A3, April 2026)
//!
//! Prior to the unification, this crate had two parallel `Storage`
//! trait / `PosixStorage` struct definitions: a simple one in this
//! file, and a richer one in `backend.rs` that was never wired into
//! the module tree. Call sites across the workspace split roughly
//! 85/15 between expecting the richer type (`::new() -> io::Result<Self>`,
//! recursive `list_prefix`, object-store semantics) and the simple
//! one. See `docs/storage-layer-unification.md` for the full design
//! + audit.
//!
//! After unification: the richer `backend.rs` contents ARE the
//! canonical types, re-exported at the crate root. The simple trait
//! is deleted. A `backend` module is retained as a backward-compat
//! alias for call sites writing `retention_storage::backend::*`.

#![forbid(unsafe_code)]

// ─── Submodules ──────────────────────────────────────────────────
//
// `backend` is `pub` (not `pub(crate)`) so the external import path
// `retention_storage::backend::{Storage, PosixStorage, ...}` keeps
// working. That's the dominant import style across the workspace.
// The top-level re-exports below are the preferred style for new code.

// The interface + reference backends moved to `pkng-storage-read`
// (open-core carve §1.2); re-exported wholesale so every existing
// `base_stor_retention::` path keeps resolving.
pub use base_stor_read::*;
pub use base_stor_read::{backend, commit, detect, s3};

// ─── Re-exports — these are the canonical types ─────────────────


// ─── Storage lifecycle / tiering ────────────────────────────────
//
// These types predate the backend/trait split and apply regardless
// of which Storage impl is used. They come from the old lib.rs.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageLifecycle {
    pub name: String,
    pub tiers: Vec<TierTransition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierTransition {
    pub from: StorageTier,
    pub to: StorageTier,
    pub after_days: u32,
    pub auto_migrate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageTier {
    LocalSsd,
    LocalHdd,
    NetworkNas,
    ObjectS3,
    ObjectGcs,
    ObjectAzure,
    TapeLibrary,
    AirGapVault,
}

/// Compute the next tier a given-age artifact should transition to,
/// per a lifecycle policy. Returns None if no transition applies.
pub fn next_tier(
    current: StorageTier,
    age_days: u32,
    lifecycle: &StorageLifecycle,
) -> Option<StorageTier> {
    lifecycle
        .tiers
        .iter()
        .find(|t| t.from == current && age_days >= t.after_days && t.auto_migrate)
        .map(|t| t.to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_transition() {
        let l = StorageLifecycle {
            name: "std".into(),
            tiers: vec![
                TierTransition {
                    from: StorageTier::LocalSsd,
                    to: StorageTier::ObjectS3,
                    after_days: 30,
                    auto_migrate: true,
                },
                TierTransition {
                    from: StorageTier::ObjectS3,
                    to: StorageTier::TapeLibrary,
                    after_days: 365,
                    auto_migrate: true,
                },
            ],
        };
        assert_eq!(
            next_tier(StorageTier::LocalSsd, 45, &l),
            Some(StorageTier::ObjectS3)
        );
        assert_eq!(next_tier(StorageTier::LocalSsd, 10, &l), None);
    }

    #[test]
    fn lifecycle_serializes() {
        let l = StorageLifecycle {
            name: "t".into(),
            tiers: vec![TierTransition {
                from: StorageTier::LocalHdd,
                to: StorageTier::TapeLibrary,
                after_days: 90,
                auto_migrate: false,
            }],
        };
        let j = serde_json::to_string(&l).unwrap();
        let b: StorageLifecycle = serde_json::from_str(&j).unwrap();
        assert_eq!(b.tiers[0].after_days, 90);
    }
}
