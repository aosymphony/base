//! Windows Security Identifier (SID) parser.
//!
//! Per MS-DTYP §2.4.2: a SID is a variable-length binary blob:
//!
//! ```text
//!  0       1                                7
//! ┌────────┬──────────┬───────────────────────┐
//! │Revision│SubAuthCnt│  IdentifierAuthority  │
//! └────────┴──────────┴───────────────────────┘
//! ┌─────────────┬─────────────┬─────────────┐
//! │ SubAuth[0]  │ SubAuth[1]  │ SubAuth[N]  │  N = SubAuthCnt
//! └─────────────┴─────────────┴─────────────┘
//! ```
//!
//! - Revision: 1 byte (always 1)
//! - SubAuthorityCount: 1 byte (max 15)
//! - IdentifierAuthority: 6 bytes, big-endian (NOT little-endian!)
//! - SubAuthority: 4 bytes each, little-endian, repeated SubAuthorityCount times
//!
//! Total length = 8 + 4 × SubAuthorityCount bytes.
//!
//! The string form is `S-{Revision}-{Authority}-{Sub0}-{Sub1}-...`,
//! e.g. `S-1-5-21-1004336348-1177238915-682003330-512`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sid {
    pub revision: u8,
    pub identifier_authority: u64,
    pub sub_authorities: Vec<u32>,
}

impl Sid {
    /// Parse a SID from the start of `bytes`. Returns the SID and the
    /// number of bytes consumed.
    pub fn parse(bytes: &[u8]) -> Option<(Self, usize)> {
        if bytes.len() < 8 {
            return None;
        }
        let revision = bytes[0];
        let sub_count = bytes[1] as usize;
        if sub_count > 15 {
            return None;
        }
        let total_len = 8 + 4 * sub_count;
        if bytes.len() < total_len {
            return None;
        }

        // 6-byte big-endian identifier authority
        let mut id_auth: u64 = 0;
        for i in 0..6 {
            id_auth = (id_auth << 8) | bytes[2 + i] as u64;
        }

        let mut sub_authorities = Vec::with_capacity(sub_count);
        for i in 0..sub_count {
            let off = 8 + 4 * i;
            let sub = u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
            sub_authorities.push(sub);
        }

        Some((
            Sid {
                revision,
                identifier_authority: id_auth,
                sub_authorities,
            },
            total_len,
        ))
    }

    /// Render as the canonical string form `S-1-5-21-...`.
    pub fn to_string_form(&self) -> String {
        let mut s = format!("S-{}-{}", self.revision, self.identifier_authority);
        for sub in &self.sub_authorities {
            s.push('-');
            s.push_str(&sub.to_string());
        }
        s
    }

    /// Recognise well-known SIDs and return their human-readable name
    /// per MS-DTYP §2.4.2.4. Returns `None` if the SID is not well-known.
    pub fn well_known_name(&self) -> Option<&'static str> {
        let s = self.to_string_form();
        match s.as_str() {
            "S-1-0-0" => Some("Null"),
            "S-1-1-0" => Some("World (Everyone)"),
            "S-1-2-0" => Some("Local"),
            "S-1-3-0" => Some("Creator Owner"),
            "S-1-3-1" => Some("Creator Group"),
            "S-1-3-2" => Some("Creator Owner Server"),
            "S-1-3-3" => Some("Creator Group Server"),
            "S-1-3-4" => Some("Owner Rights"),
            "S-1-5-1" => Some("Dialup"),
            "S-1-5-2" => Some("Network"),
            "S-1-5-3" => Some("Batch"),
            "S-1-5-4" => Some("Interactive"),
            "S-1-5-6" => Some("Service"),
            "S-1-5-7" => Some("Anonymous Logon"),
            "S-1-5-8" => Some("Proxy"),
            "S-1-5-9" => Some("Enterprise Domain Controllers"),
            "S-1-5-10" => Some("Principal Self"),
            "S-1-5-11" => Some("Authenticated Users"),
            "S-1-5-12" => Some("Restricted Code"),
            "S-1-5-13" => Some("Terminal Server User"),
            "S-1-5-14" => Some("Remote Interactive Logon"),
            "S-1-5-15" => Some("This Organisation"),
            "S-1-5-17" => Some("IUSR"),
            "S-1-5-18" => Some("Local System"),
            "S-1-5-19" => Some("Local Service"),
            "S-1-5-20" => Some("Network Service"),
            "S-1-5-32-544" => Some("Administrators"),
            "S-1-5-32-545" => Some("Users"),
            "S-1-5-32-546" => Some("Guests"),
            "S-1-5-32-547" => Some("Power Users"),
            "S-1-5-32-548" => Some("Account Operators"),
            "S-1-5-32-549" => Some("Server Operators"),
            "S-1-5-32-550" => Some("Print Operators"),
            "S-1-5-32-551" => Some("Backup Operators"),
            "S-1-5-32-552" => Some("Replicators"),
            "S-1-5-32-554" => Some("Pre-Windows 2000 Compatible Access"),
            "S-1-5-32-555" => Some("Remote Desktop Users"),
            "S-1-5-32-556" => Some("Network Configuration Operators"),
            "S-1-5-32-558" => Some("Performance Monitor Users"),
            "S-1-5-32-559" => Some("Performance Log Users"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_well_known_world_sid() {
        // S-1-1-0 — Everyone
        let bytes = vec![
            0x01, // revision
            0x01, // sub-auth count
            0x00, 0x00, 0x00, 0x00, 0x00, 0x01, // identifier authority (big-endian)
            0x00, 0x00, 0x00, 0x00, // sub-authority 0
        ];
        let (sid, consumed) = Sid::parse(&bytes).expect("parse");
        assert_eq!(consumed, 12);
        assert_eq!(sid.revision, 1);
        assert_eq!(sid.identifier_authority, 1);
        assert_eq!(sid.sub_authorities, vec![0]);
        assert_eq!(sid.to_string_form(), "S-1-1-0");
        assert_eq!(sid.well_known_name(), Some("World (Everyone)"));
    }

    #[test]
    fn parse_local_system_sid() {
        // S-1-5-18
        let bytes = vec![
            0x01, // revision
            0x01, // sub-auth count
            0x00, 0x00, 0x00, 0x00, 0x00, 0x05, // identifier authority
            0x12, 0x00, 0x00, 0x00, // sub-authority 0 = 18
        ];
        let (sid, _) = Sid::parse(&bytes).expect("parse");
        assert_eq!(sid.to_string_form(), "S-1-5-18");
        assert_eq!(sid.well_known_name(), Some("Local System"));
    }

    #[test]
    fn parse_domain_user_sid() {
        // S-1-5-21-X-Y-Z-512 — Domain Admins shape (5 sub-auths)
        let bytes = vec![
            0x01, // revision
            0x05, // sub-auth count
            0x00, 0x00, 0x00, 0x00, 0x00, 0x05, // authority 5
            0x15, 0x00, 0x00, 0x00, // sub-auth 0 = 21
            0xdc, 0x05, 0xdf, 0x3b, // sub-auth 1
            0x83, 0x6d, 0x2c, 0x46, // sub-auth 2
            0xc2, 0x69, 0xa6, 0x28, // sub-auth 3
            0x00, 0x02, 0x00, 0x00, // sub-auth 4 = 512
        ];
        let (sid, consumed) = Sid::parse(&bytes).expect("parse");
        assert_eq!(consumed, 28);
        assert_eq!(sid.sub_authorities.len(), 5);
        assert_eq!(sid.sub_authorities[0], 21);
        assert_eq!(sid.sub_authorities[4], 512);
        // Round-trip via the parser, not by hand-computed expected string
        let s = sid.to_string_form();
        assert!(s.starts_with("S-1-5-21-"));
        assert!(s.ends_with("-512"));
        // Domain SIDs aren't well-known
        assert_eq!(sid.well_known_name(), None);
    }

    #[test]
    fn parse_administrators_group() {
        // S-1-5-32-544
        let bytes = vec![
            0x01, 0x02, // revision, 2 sub-auths
            0x00, 0x00, 0x00, 0x00, 0x00, 0x05, // authority
            0x20, 0x00, 0x00, 0x00, // sub-auth 0 = 32
            0x20, 0x02, 0x00, 0x00, // sub-auth 1 = 544
        ];
        let (sid, _) = Sid::parse(&bytes).expect("parse");
        assert_eq!(sid.to_string_form(), "S-1-5-32-544");
        assert_eq!(sid.well_known_name(), Some("Administrators"));
    }

    #[test]
    fn rejects_too_short() {
        assert!(Sid::parse(&[0x01, 0x01]).is_none());
    }

    #[test]
    fn rejects_excessive_sub_auth_count() {
        // sub_count = 16, larger than max 15
        let mut bytes = vec![0x01, 0x10];
        bytes.extend_from_slice(&[0u8; 100]);
        assert!(Sid::parse(&bytes).is_none());
    }

    #[test]
    fn rejects_truncated_sub_authorities() {
        // sub_count = 5, but only 12 bytes total — not enough for 5 sub-auths
        let bytes = vec![0x01, 0x05, 0, 0, 0, 0, 0, 5, 0x15, 0, 0, 0];
        assert!(Sid::parse(&bytes).is_none());
    }
}
