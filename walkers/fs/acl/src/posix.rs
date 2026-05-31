//! POSIX.1e ACL parsing — the `system.posix_acl_access` and
//! `system.posix_acl_default` extended attributes.
//!
//! Linux exposes POSIX ACLs (named-user / named-group entries beyond
//! the base mode bits) through these xattrs; NFSv3 ACLs also surface
//! here, mapped to POSIX form by the kernel's NFSACL sideband. The
//! binary format is a 4-byte version header (`0x0002`) followed by
//! 8-byte `{u16 tag, u16 perm, u32 id}` entries — see `acl(5)` and
//! `<linux/posix_acl_xattr.h>`.

use serde::{Deserialize, Serialize};

/// A POSIX.1e ACL — the access ACL plus, for directories, the
/// default ACL inherited by newly created children.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PosixAcl {
    /// The access ACL — from `system.posix_acl_access`.
    pub access: Vec<PosixAclEntry>,
    /// The default ACL — from `system.posix_acl_default`; directories
    /// only, empty otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default: Vec<PosixAclEntry>,
}

/// One entry of a POSIX ACL — see `acl(5)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PosixAclEntry {
    pub tag: AclTag,
    /// User or group id when `tag` is `User` / `Group`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualifier: Option<u32>,
    /// rwx bitmask: `0o4` read, `0o2` write, `0o1` execute.
    pub perms: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AclTag {
    UserObj,
    User,
    GroupObj,
    Group,
    Mask,
    Other,
}

/// Parse the binary `system.posix_acl_*` xattr format — a 4-byte
/// version header (`0x0002`) followed by 8-byte `{tag, perm, id}`
/// entries.
pub fn parse_posix_acl(bytes: &[u8]) -> Option<Vec<PosixAclEntry>> {
    if bytes.len() < 4 {
        return None;
    }
    let version = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if version != 0x0002 {
        return None;
    }
    let body = &bytes[4..];
    if body.len() % 8 != 0 {
        return None;
    }
    let mut out = Vec::new();
    for chunk in body.chunks_exact(8) {
        let tag_raw = u16::from_le_bytes([chunk[0], chunk[1]]);
        let perm = u16::from_le_bytes([chunk[2], chunk[3]]);
        let id = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let (tag, qualifier) = match tag_raw {
            0x01 => (AclTag::UserObj, None),
            0x02 => (AclTag::User, Some(id)),
            0x04 => (AclTag::GroupObj, None),
            0x08 => (AclTag::Group, Some(id)),
            0x10 => (AclTag::Mask, None),
            0x20 => (AclTag::Other, None),
            _ => continue,
        };
        out.push(PosixAclEntry { tag, qualifier, perms: (perm & 0x07) as u8 });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_acl_basic() {
        let bytes: Vec<u8> = vec![
            0x02, 0x00, 0x00, 0x00, // version
            0x01, 0x00, 0x07, 0x00, 0xff, 0xff, 0xff, 0xff, // user_obj rwx
            0x04, 0x00, 0x06, 0x00, 0xff, 0xff, 0xff, 0xff, // group_obj rw
            0x20, 0x00, 0x04, 0x00, 0xff, 0xff, 0xff, 0xff, // other r
        ];
        let acl = parse_posix_acl(&bytes).expect("acl parse");
        assert_eq!(acl.len(), 3);
        assert_eq!(acl[0].tag, AclTag::UserObj);
        assert_eq!(acl[0].perms, 0o7);
        assert_eq!(acl[2].tag, AclTag::Other);
        assert_eq!(acl[2].perms, 0o4);
    }

    #[test]
    fn parse_acl_with_named_user() {
        let bytes: Vec<u8> = vec![
            0x02, 0x00, 0x00, 0x00, // version
            0x02, 0x00, 0x07, 0x00, 0xe8, 0x03, 0x00, 0x00, // user 1000 rwx
        ];
        let acl = parse_posix_acl(&bytes).expect("acl parse");
        assert_eq!(acl.len(), 1);
        assert_eq!(acl[0].tag, AclTag::User);
        assert_eq!(acl[0].qualifier, Some(1000));
        assert_eq!(acl[0].perms, 0o7);
    }

    #[test]
    fn parse_acl_rejects_bad_version() {
        assert!(parse_posix_acl(&[0x01, 0x00, 0x00, 0x00]).is_none());
    }
}
