//! Commit strategy and copy strategy decisions driven by the
//! filesystem flavor.

use stor_ioc::PosixFsFlavor;

/// What the writer needs to do after writing a container file to
/// guarantee its durability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitStrategy {
    /// Call `fsync()` on the container file before considering it
    /// committed. Always true for any filesystem we care about; the
    /// field exists so it can be turned off in unit tests.
    pub fsync_file: bool,
    /// Call `fsync()` on the parent directory after `rename()` to
    /// the final filename. True for every filesystem: a rename is only
    /// in memory until its directory is synced, on a local one too — a
    /// write that was reported as done was gone after a power loss.
    pub fsync_parent_dir: bool,
    /// Use `O_DIRECT` to bypass the kernel page cache. Useful when
    /// writing very large containers to a parallel filesystem where
    /// the kernel page cache adds latency without buying anything.
    /// Defaults off; enabling it correctly requires alignment that
    /// the writer doesn't currently guarantee.
    pub use_o_direct: bool,
}

impl CommitStrategy {
    /// Choose the right commit strategy for a given filesystem flavor.
    pub fn for_flavor(_flavor: PosixFsFlavor) -> Self {
        Self {
            fsync_file: true,
            fsync_parent_dir: true,
            use_o_direct: false,
        }
    }
}

impl Default for CommitStrategy {
    fn default() -> Self {
        Self::for_flavor(PosixFsFlavor::Generic)
    }
}

/// How the writer should copy bytes from one place to another within
/// the same storage backend (e.g., copying a content blob from a
/// staging path to its final sharded path).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CopyStrategy {
    /// Plain `read()` + `write()`. Always works, never fast.
    #[default]
    ReadWrite,
    /// Use `copy_file_range()` for in-kernel zero-copy. Works on
    /// Btrfs, XFS (reflink), and NFSv4.2 (server-side COPY).
    CopyFileRange,
}

impl CopyStrategy {
    pub fn for_flavor(flavor: PosixFsFlavor) -> Self {
        if flavor.supports_efficient_copy_file_range() {
            Self::CopyFileRange
        } else {
            Self::ReadWrite
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_flavor_default_commit() {
        let s = CommitStrategy::for_flavor(PosixFsFlavor::Generic);
        assert!(s.fsync_file);
        assert!(s.fsync_parent_dir);
        assert!(!s.use_o_direct);
    }

    #[test]
    fn nfs3_needs_parent_dir_fsync() {
        let s = CommitStrategy::for_flavor(PosixFsFlavor::for_nfs3());
        assert!(s.fsync_file);
        assert!(s.fsync_parent_dir);
    }

    #[test]
    fn nfs42_needs_parent_dir_fsync() {
        let s = CommitStrategy::for_flavor(PosixFsFlavor::for_nfs4(2));
        assert!(s.fsync_parent_dir);
    }

    #[test]
    fn lustre_needs_parent_dir_fsync() {
        let s = CommitStrategy::for_flavor(PosixFsFlavor::Lustre);
        assert!(s.fsync_parent_dir);
    }

    #[test]
    fn gpfs_needs_parent_dir_fsync() {
        let s = CommitStrategy::for_flavor(PosixFsFlavor::Gpfs);
        assert!(s.fsync_parent_dir);
    }

    #[test]
    fn nfs42_uses_copy_file_range() {
        assert_eq!(
            CopyStrategy::for_flavor(PosixFsFlavor::for_nfs4(2)),
            CopyStrategy::CopyFileRange
        );
    }

    #[test]
    fn nfs3_doesnt_use_copy_file_range() {
        assert_eq!(
            CopyStrategy::for_flavor(PosixFsFlavor::for_nfs3()),
            CopyStrategy::ReadWrite
        );
    }

    #[test]
    fn nfs41_doesnt_use_copy_file_range() {
        assert_eq!(
            CopyStrategy::for_flavor(PosixFsFlavor::for_nfs4(1)),
            CopyStrategy::ReadWrite
        );
    }

    #[test]
    fn nfs40_doesnt_use_copy_file_range() {
        assert_eq!(
            CopyStrategy::for_flavor(PosixFsFlavor::for_nfs4(0)),
            CopyStrategy::ReadWrite
        );
    }

    #[test]
    fn btrfs_uses_copy_file_range() {
        assert_eq!(
            CopyStrategy::for_flavor(PosixFsFlavor::Btrfs),
            CopyStrategy::CopyFileRange
        );
    }

    #[test]
    fn xfs_uses_copy_file_range() {
        assert_eq!(
            CopyStrategy::for_flavor(PosixFsFlavor::Xfs),
            CopyStrategy::CopyFileRange
        );
    }

    #[test]
    fn generic_uses_read_write() {
        assert_eq!(
            CopyStrategy::for_flavor(PosixFsFlavor::Generic),
            CopyStrategy::ReadWrite
        );
    }

    #[test]
    fn lustre_uses_read_write() {
        assert_eq!(
            CopyStrategy::for_flavor(PosixFsFlavor::Lustre),
            CopyStrategy::ReadWrite
        );
    }

    #[test]
    fn defaults_are_safe() {
        // Defaults should always be the maximally-safe choice
        let c = CommitStrategy::default();
        assert!(c.fsync_file);
        let cp = CopyStrategy::default();
        assert_eq!(cp, CopyStrategy::ReadWrite);
    }
}
