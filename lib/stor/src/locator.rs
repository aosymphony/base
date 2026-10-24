//! Where a set lives (moved from pkng-types, 2026-10-08).

use serde::{Deserialize, Serialize};
pub use stor_ioc::PosixFsFlavor;

/// Where the archive set lives, abstracted over POSIX and object stores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StorageLocator {
    /// POSIX filesystem path. Lustre, GPFS, WEKA, BeeGFS, NFS, or
    /// any local fs. The `flavor` field tells the writer what
    /// kind of filesystem it's writing to so it can adjust I/O
    /// strategy (commit semantics, copy strategy, stripe alignment).
    Posix {
        root: String,
        #[serde(default)]
        flavor: PosixFsFlavor,
    },
    /// Object store. S3, GCS, Azure Blob, MinIO, AIStore, Ceph RGW.
    Object {
        provider: String,
        bucket: String,
        prefix: String,
    },
}

impl StorageLocator {
    /// Construct a POSIX locator with the generic flavor.
    pub fn posix(root: impl Into<String>) -> Self {
        Self::Posix {
            root: root.into(),
            flavor: PosixFsFlavor::Generic,
        }
    }

    /// Construct a POSIX locator with an explicit flavor.
    pub fn posix_with_flavor(root: impl Into<String>, flavor: PosixFsFlavor) -> Self {
        Self::Posix {
            root: root.into(),
            flavor,
        }
    }

    pub fn object(
        provider: impl Into<String>,
        bucket: impl Into<String>,
        prefix: impl Into<String>,
    ) -> Self {
        Self::Object {
            provider: provider.into(),
            bucket: bucket.into(),
            prefix: prefix.into(),
        }
    }
}

/// How a sequence of backup runs is **laid out on disk** — the two
/// first-class archive layouts.
///
/// **What is common** (both layouts, identical): the v2 engine. Both use
/// the columnar `files-location` + `files-meta`, direct restore
/// (`fold_runs`), content-addressed (or path-named) containers, the
/// per-container/-filesystem Merkle integrity ladder, and within-container
/// dedup. A backup chain — full base + incremental deltas linked oldest→
/// newest — and its restore semantics (walk back to the origin, fold the
/// deltas into a `path → container-id` view, extract container-by-container)
/// are the same regardless of layout.
///
/// **What differs**: only how the run sequence is *packaged on disk*.
///
/// **Hard constraint — one chain per endpoint.** A chain/set archives **exactly
/// one** source endpoint (one filesystem, directory, storage system, or one of
/// their snapshots). Multiple endpoints are **never** bundled into one set;
/// they are packed and unpacked as **independent chains in parallel** (across
/// threads or nodes). Inter-endpoint parallelism (N independent chains) is the
/// primary parallelism axis; intra-chain parallelism (the walker + container
/// partitioning) is secondary.
///
/// Consequence: [`PackageChain`](ArchiveLayout::PackageChain) is **canonical**.
/// [`SegmentedSet`](ArchiveLayout::SegmentedSet)'s defining feature — many
/// filesystems in one set — **violates this constraint** (and is packed
/// *serially* today), so it is **rejected for new work** and slated for removal.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveLayout {
    /// **Each run is a self-contained package directory**, ordered by
    /// its package number (no links between packages):
    /// `<chain-root>/<package_id>/{package-meta.msgpack, files-locked.parquet,
    /// files-location.parquet, files-meta.parquet, containers-meta.msgpack,
    /// containers/}`.
    ///
    /// No shared mutable state — a package is portable and individual
    /// packages may live on **separate filesystems / object stores** (it is
    /// written through the `ChainStoreWrite` trait). One filesystem per
    /// chain; callers loop for N filesystems. This is the **spec-aligned**
    /// layout (impl: `pkng-pack::per_package::pack_package`).
    #[default]
    PackageChain,
    /// **READ-ONLY legacy layout — the write path is retired.** All runs
    /// shared one set directory; each run appended a *segment* to a shared
    /// columnar log plus a shared `set-index.msgpack`, and one set held
    /// **multiple filesystems** packed serially — the property that violated
    /// the one-chain-per-endpoint constraint.
    ///
    /// Nothing writes new sets: the production callers (ao-prot's protect
    /// model, the archive CLI, OAIS assembly) migrated to per-endpoint
    /// [`PackageChain`](ArchiveLayout::PackageChain)s (2026-07-03), and the
    /// set writers exist only behind pkng-pack's `set-write-test-support`
    /// feature for the read path's fixture tests. Existing sets stay
    /// readable, restorable (fold family) and verifiable forever.
    SegmentedSet,
}
