//! # walkers-fs-acl — filesystem ACL parsing for the walker family.
//!
//! Binary-format parsers for the access-control models a filesystem
//! walk encounters, and the unified [`Acl`] type spanning them:
//!
//! - [`posix`] — POSIX.1e ACLs (`system.posix_acl_*`; NFSv3 too).
//! - [`nfs4`]  — NFSv4 ACLs (`system.nfs4_acl`).
//! - [`nt`]    — NT / Windows security descriptors (`system.cifs_acl`,
//!   `system.ntfs_acl`, `security.NTACL` — SMB / CIFS / NTFS).
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

pub mod nfs4;
pub mod nt;
pub mod posix;

pub use nfs4::{parse_nfs4_acl, Nfs4Ace, Nfs4Acl, Nfs4AceType};
pub use nt::SecurityDescriptor;
pub use posix::{parse_posix_acl, AclTag, PosixAcl, PosixAclEntry};

/// A file's access-control list, in whichever model the filesystem
/// expresses it. A walk of a mixed tree yields different variants
/// for different files; a single file normally carries at most one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "model", rename_all = "snake_case")]
pub enum Acl {
    /// POSIX.1e ACL — `system.posix_acl_access` / `_default`.
    Posix(PosixAcl),
    /// NFSv4 ACL — `system.nfs4_acl`.
    Nfs4(Nfs4Acl),
    /// NT / Windows security descriptor — `system.cifs_acl`,
    /// `system.ntfs_acl` or `security.NTACL` (SMB / CIFS / NTFS).
    Nt(SecurityDescriptor),
}
