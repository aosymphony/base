//! Access Control List (ACL) parser per MS-DTYP §2.4.5.
//!
//! ACL binary format:
//!
//! ```text
//!  0       1       2       4       6       8
//! ┌────────┬────────┬───────┬───────┬───────┐
//! │AclRev  │ Sbz1   │AclSize│AceCnt │ Sbz2  │
//! └────────┴────────┴───────┴───────┴───────┘
//! ┌──────────┬──────────┬─────────────┐
//! │  ACE 0   │  ACE 1   │   ACE N     │  N = AceCount
//! └──────────┴──────────┴─────────────┘
//! ```
//!
//! - AclRevision: 1 byte (2 for NT4, 4 for object ACEs)
//! - Sbz1: 1 byte padding
//! - AclSize: 2 bytes total ACL length including header
//! - AceCount: 2 bytes
//! - Sbz2: 2 bytes padding
//! - Followed by AceCount ACEs back-to-back

use super::ace::Ace;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Acl {
    pub revision: u8,
    pub size: u16,
    pub ace_count: u16,
    pub aces: Vec<Ace>,
}

impl Acl {
    /// Parse an ACL from the start of `bytes`. Returns the ACL and the
    /// number of bytes consumed.
    pub fn parse(bytes: &[u8]) -> Option<(Self, usize)> {
        if bytes.len() < 8 {
            return None;
        }
        let revision = bytes[0];
        // bytes[1] is Sbz1 (padding) — ignore
        let size = u16::from_le_bytes([bytes[2], bytes[3]]) as usize;
        let ace_count = u16::from_le_bytes([bytes[4], bytes[5]]);
        // bytes[6..8] is Sbz2 — ignore

        if size < 8 || bytes.len() < size {
            return None;
        }

        let mut aces = Vec::with_capacity(ace_count as usize);
        let mut offset = 8;
        for _ in 0..ace_count {
            if offset >= size {
                return None;
            }
            let (ace, consumed) = Ace::parse(&bytes[offset..size])?;
            aces.push(ace);
            offset += consumed;
        }

        Some((
            Acl {
                revision,
                size: size as u16,
                ace_count,
                aces,
            },
            size,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build an ACL containing one ACCESS_ALLOWED ACE granting
    /// FILE_READ_DATA to S-1-1-0 (Everyone).
    fn make_simple_acl() -> Vec<u8> {
        // ACE: 8 bytes header + 12 bytes SID (S-1-1-0) = 20 bytes
        // ACL: 8 bytes header + 20 bytes ACE = 28 bytes
        let mut bytes = Vec::new();
        bytes.push(0x02); // revision
        bytes.push(0x00); // sbz1
        bytes.extend_from_slice(&28u16.to_le_bytes()); // size
        bytes.extend_from_slice(&1u16.to_le_bytes()); // ace count
        bytes.extend_from_slice(&0u16.to_le_bytes()); // sbz2
        // ACE
        bytes.push(0x00); // ACCESS_ALLOWED
        bytes.push(0x00); // flags
        bytes.extend_from_slice(&20u16.to_le_bytes()); // ace size
        bytes.extend_from_slice(&0x00000001u32.to_le_bytes()); // FILE_READ_DATA
        bytes.push(0x01); // SID rev
        bytes.push(0x01); // sub-auth count
        bytes.extend_from_slice(&[0, 0, 0, 0, 0, 1]); // authority
        bytes.extend_from_slice(&[0, 0, 0, 0]); // sub-auth
        bytes
    }

    /// Build an ACL with two ACEs: deny-write to Everyone, allow-read to Everyone.
    fn make_two_ace_acl() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.push(0x02);
        bytes.push(0x00);
        bytes.extend_from_slice(&48u16.to_le_bytes()); // 8 + 20 + 20
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());

        // ACE 0: ACCESS_DENIED FILE_WRITE_DATA to Everyone
        bytes.push(0x01);
        bytes.push(0x00);
        bytes.extend_from_slice(&20u16.to_le_bytes());
        bytes.extend_from_slice(&0x00000002u32.to_le_bytes());
        bytes.push(0x01);
        bytes.push(0x01);
        bytes.extend_from_slice(&[0, 0, 0, 0, 0, 1]);
        bytes.extend_from_slice(&[0, 0, 0, 0]);

        // ACE 1: ACCESS_ALLOWED FILE_READ_DATA to Everyone
        bytes.push(0x00);
        bytes.push(0x00);
        bytes.extend_from_slice(&20u16.to_le_bytes());
        bytes.extend_from_slice(&0x00000001u32.to_le_bytes());
        bytes.push(0x01);
        bytes.push(0x01);
        bytes.extend_from_slice(&[0, 0, 0, 0, 0, 1]);
        bytes.extend_from_slice(&[0, 0, 0, 0]);

        bytes
    }

    #[test]
    fn parse_single_ace_acl() {
        let bytes = make_simple_acl();
        let (acl, consumed) = Acl::parse(&bytes).expect("parse");
        assert_eq!(consumed, 28);
        assert_eq!(acl.revision, 2);
        assert_eq!(acl.size, 28);
        assert_eq!(acl.ace_count, 1);
        assert_eq!(acl.aces.len(), 1);
        assert_eq!(acl.aces[0].sid_string, "S-1-1-0");
    }

    #[test]
    fn parse_two_ace_acl() {
        let bytes = make_two_ace_acl();
        let (acl, _) = Acl::parse(&bytes).expect("parse");
        assert_eq!(acl.aces.len(), 2);
        // First should be the deny ACE
        assert_eq!(acl.aces[0].ace_type, crate::nt::ace::AceType::AccessDenied);
        assert_eq!(acl.aces[1].ace_type, crate::nt::ace::AceType::AccessAllowed);
    }

    #[test]
    fn rejects_too_short_header() {
        assert!(Acl::parse(&[0x02, 0x00, 0x10, 0x00]).is_none());
    }

    #[test]
    fn rejects_size_smaller_than_header() {
        let bytes = vec![0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00];
        assert!(Acl::parse(&bytes).is_none());
    }

    #[test]
    fn rejects_truncated_acl() {
        let mut bytes = make_simple_acl();
        bytes.truncate(20); // chop off the middle of the ACE
        assert!(Acl::parse(&bytes).is_none());
    }
}
