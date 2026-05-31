//! NFSv4 ACL parsing — the `system.nfs4_acl` extended attribute.
//!
//! NFSv4 ACLs (RFC 8881 §6) are ACE-based — richer than POSIX ACLs,
//! and the model SMB / Windows ACLs map onto. Linux surfaces them
//! through the `system.nfs4_acl` xattr, written by the kernel NFSv4
//! client and read by `nfs4-acl-tools`.
//!
//! ## Binary format
//!
//! All integers are **big-endian** `u32` (the NFSv4 XDR encoding):
//!
//! ```text
//! u32  ace_count
//! ace_count × {
//!     u32  type          ACE4_ACCESS_{ALLOWED,DENIED}_ACE_TYPE / AUDIT / ALARM
//!     u32  flag
//!     u32  access_mask
//!     u32  who_len
//!     u8   who[who_len]  identity string — "OWNER@" / "GROUP@" /
//!                        "EVERYONE@", or a uid/gid / name@domain
//! }
//! ```
//!
//! The `who` string is neither NUL-terminated nor padded in the
//! xattr representation.

use serde::{Deserialize, Serialize};

/// An NFSv4 ACL — an ordered list of access-control entries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfs4Acl {
    pub aces: Vec<Nfs4Ace>,
}

/// One NFSv4 access-control entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfs4Ace {
    pub ace_type: Nfs4AceType,
    /// Raw ACE flags bitmask.
    pub flags: u32,
    /// Decoded `flags` — e.g. `DIRECTORY_INHERIT`, `INHERITED`.
    pub flag_labels: Vec<String>,
    /// Raw access mask bitmask.
    pub access_mask: u32,
    /// Decoded `access_mask` — e.g. `READ_DATA`, `WRITE_ACL`.
    pub access_rights: Vec<String>,
    /// The identity this ACE applies to — a special principal
    /// (`OWNER@`, `GROUP@`, `EVERYONE@`) or a uid/gid / name@domain.
    pub who: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Nfs4AceType {
    Allow,
    Deny,
    Audit,
    Alarm,
    /// Unrecognised type — raw value preserved.
    Other(u32),
}

impl Nfs4AceType {
    fn from_u32(v: u32) -> Self {
        match v {
            0 => Nfs4AceType::Allow,
            1 => Nfs4AceType::Deny,
            2 => Nfs4AceType::Audit,
            3 => Nfs4AceType::Alarm,
            other => Nfs4AceType::Other(other),
        }
    }
}

/// Decode an NFSv4 ACE access mask into rights labels (RFC 8881 §6.2.1.3).
pub fn decode_nfs4_mask(mask: u32) -> Vec<&'static str> {
    let mut out = Vec::new();
    if mask & 0x0000_0001 != 0 { out.push("READ_DATA"); }
    if mask & 0x0000_0002 != 0 { out.push("WRITE_DATA"); }
    if mask & 0x0000_0004 != 0 { out.push("APPEND_DATA"); }
    if mask & 0x0000_0008 != 0 { out.push("READ_NAMED_ATTRS"); }
    if mask & 0x0000_0010 != 0 { out.push("WRITE_NAMED_ATTRS"); }
    if mask & 0x0000_0020 != 0 { out.push("EXECUTE"); }
    if mask & 0x0000_0040 != 0 { out.push("DELETE_CHILD"); }
    if mask & 0x0000_0080 != 0 { out.push("READ_ATTRIBUTES"); }
    if mask & 0x0000_0100 != 0 { out.push("WRITE_ATTRIBUTES"); }
    if mask & 0x0000_0200 != 0 { out.push("WRITE_RETENTION"); }
    if mask & 0x0000_0400 != 0 { out.push("WRITE_RETENTION_HOLD"); }
    if mask & 0x0001_0000 != 0 { out.push("DELETE"); }
    if mask & 0x0002_0000 != 0 { out.push("READ_ACL"); }
    if mask & 0x0004_0000 != 0 { out.push("WRITE_ACL"); }
    if mask & 0x0008_0000 != 0 { out.push("WRITE_OWNER"); }
    if mask & 0x0010_0000 != 0 { out.push("SYNCHRONIZE"); }
    out
}

/// Decode NFSv4 ACE flags into labels (RFC 8881 §6.2.1.4).
pub fn decode_nfs4_flags(flags: u32) -> Vec<&'static str> {
    let mut out = Vec::new();
    if flags & 0x0000_0001 != 0 { out.push("FILE_INHERIT"); }
    if flags & 0x0000_0002 != 0 { out.push("DIRECTORY_INHERIT"); }
    if flags & 0x0000_0004 != 0 { out.push("NO_PROPAGATE_INHERIT"); }
    if flags & 0x0000_0008 != 0 { out.push("INHERIT_ONLY"); }
    if flags & 0x0000_0010 != 0 { out.push("SUCCESSFUL_ACCESS"); }
    if flags & 0x0000_0020 != 0 { out.push("FAILED_ACCESS"); }
    if flags & 0x0000_0040 != 0 { out.push("IDENTIFIER_GROUP"); }
    if flags & 0x0000_0080 != 0 { out.push("INHERITED"); }
    out
}

/// Parse the binary `system.nfs4_acl` xattr. Returns `None` on a
/// truncated or malformed blob.
pub fn parse_nfs4_acl(bytes: &[u8]) -> Option<Nfs4Acl> {
    let ace_count = be_u32(bytes, 0)?;
    let mut off = 4usize;
    // Don't pre-size from the untrusted count — a corrupt blob could
    // claim billions of ACEs. The loop is bounded by the real bytes:
    // each ACE is at least 16 bytes, so `be_u32` returns None and we
    // bail well before the count is exhausted.
    let mut aces = Vec::new();
    for _ in 0..ace_count {
        let ty = be_u32(bytes, off)?;
        let flags = be_u32(bytes, off + 4)?;
        let access_mask = be_u32(bytes, off + 8)?;
        let who_len = be_u32(bytes, off + 12)? as usize;
        off += 16;
        let who_bytes = bytes.get(off..off.checked_add(who_len)?)?;
        let who = String::from_utf8_lossy(who_bytes).into_owned();
        off += who_len;
        aces.push(Nfs4Ace {
            ace_type: Nfs4AceType::from_u32(ty),
            flags,
            flag_labels: decode_nfs4_flags(flags).into_iter().map(String::from).collect(),
            access_mask,
            access_rights: decode_nfs4_mask(access_mask).into_iter().map(String::from).collect(),
            who,
        });
    }
    Some(Nfs4Acl { aces })
}

fn be_u32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off.checked_add(4)?)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a `system.nfs4_acl` blob from `(type, flags, mask, who)`
    /// tuples — big-endian, who-string unpadded.
    fn make_nfs4_acl(aces: &[(u32, u32, u32, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(aces.len() as u32).to_be_bytes());
        for (ty, fl, mask, who) in aces {
            out.extend_from_slice(&ty.to_be_bytes());
            out.extend_from_slice(&fl.to_be_bytes());
            out.extend_from_slice(&mask.to_be_bytes());
            out.extend_from_slice(&(who.len() as u32).to_be_bytes());
            out.extend_from_slice(who.as_bytes());
        }
        out
    }

    #[test]
    fn parse_single_allow_ace() {
        // EVERYONE@ allowed READ_DATA | READ_ATTRIBUTES.
        let blob = make_nfs4_acl(&[(0, 0, 0x0000_0081, "EVERYONE@")]);
        let acl = parse_nfs4_acl(&blob).expect("parse");
        assert_eq!(acl.aces.len(), 1);
        let ace = &acl.aces[0];
        assert_eq!(ace.ace_type, Nfs4AceType::Allow);
        assert_eq!(ace.who, "EVERYONE@");
        assert!(ace.access_rights.contains(&"READ_DATA".to_string()));
        assert!(ace.access_rights.contains(&"READ_ATTRIBUTES".to_string()));
    }

    #[test]
    fn parse_multi_ace_with_flags() {
        let blob = make_nfs4_acl(&[
            (1, 0x0000_0040, 0x0000_0002, "1000"),     // deny, group, WRITE_DATA
            (0, 0x0000_0003, 0x0001_0000, "OWNER@"),   // allow, file+dir inherit, DELETE
        ]);
        let acl = parse_nfs4_acl(&blob).expect("parse");
        assert_eq!(acl.aces.len(), 2);
        assert_eq!(acl.aces[0].ace_type, Nfs4AceType::Deny);
        assert!(acl.aces[0].flag_labels.contains(&"IDENTIFIER_GROUP".to_string()));
        assert_eq!(acl.aces[1].who, "OWNER@");
        assert!(acl.aces[1].flag_labels.contains(&"FILE_INHERIT".to_string()));
        assert!(acl.aces[1].flag_labels.contains(&"DIRECTORY_INHERIT".to_string()));
        assert!(acl.aces[1].access_rights.contains(&"DELETE".to_string()));
    }

    #[test]
    fn parse_empty_acl() {
        let blob = make_nfs4_acl(&[]);
        let acl = parse_nfs4_acl(&blob).expect("parse");
        assert!(acl.aces.is_empty());
    }

    #[test]
    fn rejects_truncated() {
        assert!(parse_nfs4_acl(&[0x00, 0x00]).is_none());
        // count says 1 ACE, but the ACE body is missing.
        assert!(parse_nfs4_acl(&[0x00, 0x00, 0x00, 0x01]).is_none());
    }

    #[test]
    fn rejects_who_overrun() {
        // count=1, valid ACE header, who_len claims 99 bytes that
        // aren't there.
        let mut blob = Vec::new();
        blob.extend_from_slice(&1u32.to_be_bytes());
        blob.extend_from_slice(&0u32.to_be_bytes()); // type
        blob.extend_from_slice(&0u32.to_be_bytes()); // flags
        blob.extend_from_slice(&0u32.to_be_bytes()); // mask
        blob.extend_from_slice(&99u32.to_be_bytes()); // who_len
        blob.extend_from_slice(b"short");
        assert!(parse_nfs4_acl(&blob).is_none());
    }
}
