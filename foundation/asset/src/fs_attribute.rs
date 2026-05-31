//! # FsAttribute
//!
//! Vocabulary for tagging filesystem products with their
//! characteristics — network role, topology, capabilities,
//! POSIX-compliance, metadata extensions, use case.
//!
//! Each [`product-fs-X`] crate declares
//! `pub const ATTRIBUTES: &[FsAttribute]` describing what
//! the product *is*. Sister to [`crate::StorAttribute`].

use serde::{Deserialize, Serialize};

/// Characteristics of a filesystem product. Multiple
/// attributes per product are expected (e.g. Lustre:
/// Client + Server + Distributed + Posix + Hpc).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FsAttribute {
    // ─── Network role (pick one or more) ─────────────
    /// Local kernel filesystem — no network role
    /// (ext4 / xfs / btrfs / ntfs / refs / apfs / hfs+
    /// / f2fs / tmpfs / exfat).
    Local,
    /// Provides client-side mount / access — can MOUNT
    /// remote shares / volumes (NFS client, SMB client,
    /// Lustre client, GPFS client, …).
    Client,
    /// Provides server-side export / share — can SERVE
    /// data over the network (NFS server, Samba server,
    /// Lustre OSS/MDS, GPFS NSD server, …).
    Server,

    // ─── Topology ────────────────────────────────────
    /// Single-host scope — no scale-out across nodes.
    SingleHost,
    /// Distributed / scale-out parallel filesystem (GPFS,
    /// Lustre, BeeGFS, Ceph, OneFS, Qumulo, VAST, Weka,
    /// VDURA / PanFS).
    Distributed,
    /// Clustered filesystem — multiple hosts share a
    /// single filesystem with coherent locking (OCFS2,
    /// GFS2, CXFS, VxFS-cluster).
    Clustered,

    // ─── Capabilities ────────────────────────────────
    /// Native CoW snapshot primitive (zfs / btrfs /
    /// nilfs2 / apfs / refs Block Clone / VxFS Storage
    /// Checkpoints).
    Snapshot,
    /// Cross-host / cross-site replication (zfs send-recv,
    /// btrfs send-recv, GPFS AFM, …).
    Replication,
    /// Native FS-level compression.
    Compression,
    /// Native FS-level deduplication.
    Deduplication,
    /// Native FS-level encryption.
    Encryption,
    /// HSM tiering (cold-tier offload to S3 / tape /
    /// archive — Lustre HSM, GPFS, Weka object-tier).
    Tiering,
    /// Native quota system (POSIX user/group quotas + any
    /// vendor-specific equivalents — XFS project quotas,
    /// btrfs qgroups, ZFS dataset quotas).
    Quotas,

    // ─── POSIX-compliance ────────────────────────────
    /// Full POSIX semantics (rename atomicity, fcntl
    /// locking, hard links, etc.).
    Posix,
    /// Non-POSIX (object-store-shaped, removable-media
    /// FAT-style, …) — backup tooling must NOT expect
    /// POSIX guarantees.
    NonPosix,

    // ─── Metadata extensions ─────────────────────────
    /// POSIX ACLs (access control lists beyond rwx).
    PosixAcls,
    /// NT-style ACLs (SID-based DACL/SACL — NTFS, ReFS,
    /// HFS+, NSS).
    NtAcls,
    /// Extended attributes (xattrs).
    Xattrs,
    /// Alternate data streams / resource forks (NTFS ADS,
    /// HFS+ resource forks).
    Forks,
    /// Inherited Rights Filters (NSS-specific — see
    /// [`product-lnx-srv-nss`]).
    InheritedRightsFilters,

    // ─── Use case ────────────────────────────────────
    /// General-purpose (default for most local + general
    /// network FS).
    General,
    /// Enterprise-grade — production-hardening, vendor
    /// support, snapshot / replication / encryption SLAs
    /// (vs hobbyist / single-developer FS).
    Enterprise,
    /// HPC / scientific computing — bandwidth + parallel
    /// I/O priority.
    Hpc,
    /// AI / ML training data lake — high-throughput
    /// sequential read.
    Ai,
    /// Removable media (SD cards / USB sticks — exFAT,
    /// FAT32).
    Removable,
    /// RAM-backed ephemeral (tmpfs).
    Ephemeral,

    // ─── Host OS (which platform the client / server binary
    //              runs on; multiple OSes per product are
    //              normal — `clt-nfs` is Linux-only as
    //              `lnx-clt-nfs`; mac/win equivalents would
    //              live in `mac-clt-nfs` / `win-clt-nfs`) ─
    /// Runs on Linux.
    Lnx,
    /// Runs on macOS.
    Mac,
    /// Runs on Windows.
    Win,
}

impl FsAttribute {
    pub fn as_label(self) -> &'static str {
        match self {
            FsAttribute::Local => "local",
            FsAttribute::Client => "client",
            FsAttribute::Server => "server",
            FsAttribute::SingleHost => "single_host",
            FsAttribute::Distributed => "distributed",
            FsAttribute::Clustered => "clustered",
            FsAttribute::Snapshot => "snapshot",
            FsAttribute::Replication => "replication",
            FsAttribute::Compression => "compression",
            FsAttribute::Deduplication => "deduplication",
            FsAttribute::Encryption => "encryption",
            FsAttribute::Tiering => "tiering",
            FsAttribute::Quotas => "quotas",
            FsAttribute::Posix => "posix",
            FsAttribute::NonPosix => "non_posix",
            FsAttribute::PosixAcls => "posix_acls",
            FsAttribute::NtAcls => "nt_acls",
            FsAttribute::Xattrs => "xattrs",
            FsAttribute::Forks => "forks",
            FsAttribute::InheritedRightsFilters => "inherited_rights_filters",
            FsAttribute::General => "general",
            FsAttribute::Enterprise => "enterprise",
            FsAttribute::Hpc => "hpc",
            FsAttribute::Ai => "ai",
            FsAttribute::Removable => "removable",
            FsAttribute::Ephemeral => "ephemeral",
            FsAttribute::Lnx => "lnx",
            FsAttribute::Mac => "mac",
            FsAttribute::Win => "win",
        }
    }
}
