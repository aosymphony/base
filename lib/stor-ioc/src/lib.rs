//! Shared storage foundation for the AO platform.
//!
//! This crate is the common home for storage abstractions that are used by more
//! than one otherwise-independent tree (the PKMG archive layer, the protection
//! layer, the emit/replication layer). It lives in `ao-base`, the runtime
//! substrate, so every consumer depends **down** on it rather than reaching up
//! into a leaf product.
//!
//! Phase 1 seeds it with [`PosixFsFlavor`] — the filesystem-flavor / I/O-strategy
//! hint. Later phases move the `Storage` backend trait and the object backends
//! (POSIX, S3, Azure, GCS, ...) here too, collapsing the current duplication.

use serde::{Deserialize, Serialize};

/// What kind of POSIX filesystem the writer is writing to.
///
/// The flavor drives I/O strategy decisions: commit semantics (fsync vs explicit
/// COMMIT for NFSv3), copy strategy (`copy_file_range()` for NFSv4.2 / Btrfs /
/// XFS reflink, plain read+write otherwise), stripe alignment for parallel
/// filesystems, and so on.
///
/// Use [`PosixFsFlavor::Generic`] when the flavor is unknown or when no
/// flavor-specific tuning is desired. Use [`for_nfs4`]/[`for_nfs3`] to construct
/// an NFS variant from a minor version number.
///
/// [`for_nfs4`]: PosixFsFlavor::for_nfs4
/// [`for_nfs3`]: PosixFsFlavor::for_nfs3
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PosixFsFlavor {
    /// Generic POSIX semantics. ext4, default case.
    #[default]
    Generic,
    /// Lustre parallel filesystem. Stripe-aware writes preferred,
    /// large I/O preferred over many small I/Os.
    Lustre,
    /// IBM Spectrum Scale (formerly GPFS).
    Gpfs,
    /// WekaIO WekaFS parallel filesystem.
    Weka,
    /// BeeGFS parallel filesystem (formerly FhGFS).
    Beegfs,
    /// CephFS via the kernel `ceph` client.
    Cephfs,
    /// Btrfs. Has copy-on-write reflinks, native snapshots, and
    /// efficient `copy_file_range()` via reflink.
    Btrfs,
    /// ZFS (ZFS-on-Linux). Has native snapshots and dataset semantics.
    Zfs,
    /// XFS. Has reflinks (CoW copies) on modern kernels, used by
    /// `copy_file_range()`.
    Xfs,
    /// NFS. Behavior varies dramatically by version, hence the
    /// minor field. Major is always 3 or 4.
    Nfs {
        /// NFS major version: 3 or 4.
        major: u8,
        /// NFS minor version: 0 for v3, 0/1/2 for v4.x.
        minor: u8,
    },
}

impl PosixFsFlavor {
    /// Construct an NFSv4 variant with the given minor version.
    /// Convenience helper for the common case.
    pub fn for_nfs4(minor: u8) -> Self {
        Self::Nfs { major: 4, minor }
    }

    /// Construct an NFSv3 variant. NFSv3 doesn't have minor versions
    /// in any meaningful sense, so the minor is always 0.
    pub fn for_nfs3() -> Self {
        Self::Nfs { major: 3, minor: 0 }
    }

    /// True if this flavor is any kind of NFS mount.
    pub fn is_nfs(&self) -> bool {
        matches!(self, Self::Nfs { .. })
    }

    /// True if this flavor needs explicit parent-directory fsync()
    /// after rename() to be durable. NFSv3 needs it for sure;
    /// NFSv4.x can be configured either way but the safe default
    /// is "yes."
    pub fn needs_dir_fsync_on_rename(&self) -> bool {
        matches!(self, Self::Nfs { .. })
    }

    /// True if `copy_file_range()` is likely to be efficient on
    /// this flavor. For these flavors the writer should prefer
    /// `copy_file_range()` over `read()`+`write()` when copying
    /// content blobs.
    pub fn supports_efficient_copy_file_range(&self) -> bool {
        matches!(
            self,
            Self::Btrfs
                | Self::Xfs
                | Self::Nfs {
                    major: 4,
                    minor: 2,
                    ..
                }
        )
    }

    /// True if this flavor is a parallel cluster filesystem (Lustre,
    /// GPFS, WEKA, BeeGFS, CephFS). Parallel cluster filesystems
    /// generally benefit from stripe-aligned writes and large I/O
    /// sizes.
    pub fn is_parallel_cluster_fs(&self) -> bool {
        matches!(
            self,
            Self::Lustre | Self::Gpfs | Self::Weka | Self::Beegfs | Self::Cephfs
        )
    }

    /// Human-readable short name for logging and audit.
    pub fn short_name(&self) -> String {
        match self {
            Self::Generic => "generic".into(),
            Self::Lustre => "lustre".into(),
            Self::Gpfs => "gpfs".into(),
            Self::Weka => "weka".into(),
            Self::Beegfs => "beegfs".into(),
            Self::Cephfs => "cephfs".into(),
            Self::Btrfs => "btrfs".into(),
            Self::Zfs => "zfs".into(),
            Self::Xfs => "xfs".into(),
            Self::Nfs { major, minor } => format!("nfs{}.{}", major, minor),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_generic() {
        assert_eq!(PosixFsFlavor::default(), PosixFsFlavor::Generic);
    }

    #[test]
    fn for_nfs3_constructor() {
        let f = PosixFsFlavor::for_nfs3();
        assert_eq!(f, PosixFsFlavor::Nfs { major: 3, minor: 0 });
        assert!(f.is_nfs());
    }

    #[test]
    fn for_nfs4_constructor() {
        for minor in [0u8, 1, 2] {
            let f = PosixFsFlavor::for_nfs4(minor);
            assert_eq!(f, PosixFsFlavor::Nfs { major: 4, minor });
            assert!(f.is_nfs());
        }
    }

    #[test]
    fn is_nfs_only_for_nfs_variants() {
        assert!(!PosixFsFlavor::Generic.is_nfs());
        assert!(!PosixFsFlavor::Lustre.is_nfs());
        assert!(PosixFsFlavor::for_nfs4(2).is_nfs());
    }

    #[test]
    fn nfs_needs_dir_fsync_on_rename() {
        assert!(PosixFsFlavor::for_nfs3().needs_dir_fsync_on_rename());
        assert!(PosixFsFlavor::for_nfs4(1).needs_dir_fsync_on_rename());
    }

    #[test]
    fn non_nfs_does_not_need_dir_fsync_on_rename() {
        assert!(!PosixFsFlavor::Generic.needs_dir_fsync_on_rename());
        assert!(!PosixFsFlavor::Xfs.needs_dir_fsync_on_rename());
    }

    #[test]
    fn copy_file_range_supported_on_reflink_and_nfs42() {
        assert!(PosixFsFlavor::Btrfs.supports_efficient_copy_file_range());
        assert!(PosixFsFlavor::Xfs.supports_efficient_copy_file_range());
        assert!(PosixFsFlavor::for_nfs4(2).supports_efficient_copy_file_range());
    }

    #[test]
    fn copy_file_range_not_supported_on_generic_or_zfs() {
        assert!(!PosixFsFlavor::Generic.supports_efficient_copy_file_range());
        assert!(!PosixFsFlavor::Zfs.supports_efficient_copy_file_range());
    }

    #[test]
    fn parallel_cluster_fs_classification() {
        for f in [
            PosixFsFlavor::Lustre,
            PosixFsFlavor::Gpfs,
            PosixFsFlavor::Weka,
            PosixFsFlavor::Beegfs,
            PosixFsFlavor::Cephfs,
        ] {
            assert!(f.is_parallel_cluster_fs());
        }
        assert!(!PosixFsFlavor::Generic.is_parallel_cluster_fs());
        assert!(!PosixFsFlavor::Xfs.is_parallel_cluster_fs());
    }

    #[test]
    fn short_name_strings() {
        assert_eq!(PosixFsFlavor::Generic.short_name(), "generic");
        assert_eq!(PosixFsFlavor::Xfs.short_name(), "xfs");
        assert_eq!(PosixFsFlavor::for_nfs4(2).short_name(), "nfs4.2");
    }

    #[test]
    fn flavor_serde_round_trip() {
        for f in [
            PosixFsFlavor::Generic,
            PosixFsFlavor::Lustre,
            PosixFsFlavor::for_nfs4(2),
        ] {
            let json = serde_json::to_string(&f).unwrap();
            let back: PosixFsFlavor = serde_json::from_str(&json).unwrap();
            assert_eq!(f, back);
        }
    }

    #[test]
    fn flavor_serde_uses_snake_case_kind_tag() {
        let json = serde_json::to_string(&PosixFsFlavor::Generic).unwrap();
        assert!(json.contains("\"kind\""));
        assert!(json.contains("generic"));
    }
}
