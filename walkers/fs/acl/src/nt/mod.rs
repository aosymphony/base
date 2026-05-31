//! NT / Windows security-descriptor parsing per MS-DTYP §2.4.
//!
//! A self-relative NT security descriptor is the format carried in
//! the `system.cifs_acl` (CIFS client, `cifsacl` mount option),
//! `system.ntfs_acl` (in-kernel `ntfs3` / `ntfs-3g`) and
//! `security.NTACL` (Samba `vfs_acl_xattr`) extended attributes.
//!
//! Parse with [`SecurityDescriptor::parse`]; it yields the owner /
//! group [`Sid`]s and the discretionary / system [`Acl`]s, each a
//! list of [`Ace`]s.

pub mod ace;
pub mod acl;
pub mod descriptor;
pub mod sid;

pub use ace::{decode_access_mask, Ace, AceFlags, AceType};
pub use acl::Acl;
pub use descriptor::{ControlFlags, SecurityDescriptor, SidInfo};
pub use sid::Sid;
