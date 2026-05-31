//! # walkers-fs-fsmeta — filesystem-specific per-file metadata.
//!
//! Parallel filesystems attach per-file metadata beyond the POSIX
//! baseline — stripe layout, storage pool, recursive stats. Where
//! that metadata is **xattr-borne** the walker can read it on the
//! same pass as everything else; this crate parses it:
//!
//! - [`lustre`] — Lustre file layout (the `trusted.lov` /
//!   `lustre.lov` LOV extended attribute).
//! - [`ceph`]   — CephFS layout / recursive stats / quota (the
//!   `ceph.*` virtual extended attributes).
//!
//! Metadata that is *not* xattr-borne — Lustre HSM state (ioctl),
//! GPFS pool/fileset (`mmlsattr` / API), BeeGFS striping
//! (`beegfs-ctl`) — is out of scope here; it needs a per-filesystem
//! extractor, not the xattr pass.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

pub mod ceph;
pub mod lustre;

pub use ceph::CephMeta;
pub use lustre::{LustreLayout, LustreLayoutVersion};

/// Filesystem-specific per-file metadata, tagged by the filesystem
/// that produced it. A single file carries at most one variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "fs", rename_all = "snake_case")]
pub enum FsSpecific {
    /// Lustre file layout — from the `trusted.lov` / `lustre.lov`
    /// LOV extended attribute.
    Lustre(LustreLayout),
    /// CephFS metadata — from the `ceph.*` virtual xattrs.
    Ceph(CephMeta),
}
