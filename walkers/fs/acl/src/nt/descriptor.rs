//! NT Security Descriptor parser per MS-DTYP §2.4.6 (self-relative form).
//!
//! Self-relative SD binary format:
//!
//! ```text
//!  0       1       2       4
//! ┌────────┬────────┬───────┐
//! │Revision│ Sbz1   │Control│  Control = 16-bit flags
//! └────────┴────────┴───────┘
//! ┌──────────────┐
//! │ OffsetOwner  │  4 bytes — offset to Owner SID, or 0
//! ├──────────────┤
//! │ OffsetGroup  │  4 bytes
//! ├──────────────┤
//! │ OffsetSacl   │  4 bytes
//! ├──────────────┤
//! │ OffsetDacl   │  4 bytes
//! └──────────────┘
//! ... Owner SID, Group SID, SACL, DACL stored at the offsets above ...
//! ```
//!
//! Total header is 20 bytes. The four offsets are absolute byte offsets
//! into the descriptor blob (zero means absent).
//!
//! This is the format the Linux CIFS client surfaces in the
//! `system.cifs_acl` xattr when mounted with the `cifsacl` option.

use super::acl::Acl;
use super::sid::Sid;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityDescriptor {
    pub revision: u8,
    pub control: ControlFlags,
    pub owner: Option<SidInfo>,
    pub group: Option<SidInfo>,
    pub dacl: Option<Acl>,
    pub sacl: Option<Acl>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidInfo {
    pub sid: Sid,
    pub sid_string: String,
    pub well_known: Option<String>,
}

bitflags::bitflags! {
    /// Security descriptor control flags per MS-DTYP §2.4.6.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ControlFlags: u16 {
        const OWNER_DEFAULTED      = 0x0001;
        const GROUP_DEFAULTED      = 0x0002;
        const DACL_PRESENT         = 0x0004;
        const DACL_DEFAULTED       = 0x0008;
        const SACL_PRESENT         = 0x0010;
        const SACL_DEFAULTED       = 0x0020;
        const DACL_AUTO_INHERIT_REQ = 0x0100;
        const SACL_AUTO_INHERIT_REQ = 0x0200;
        const DACL_AUTO_INHERIT    = 0x0400;
        const SACL_AUTO_INHERIT    = 0x0800;
        const DACL_PROTECTED       = 0x1000;
        const SACL_PROTECTED       = 0x2000;
        const RM_CONTROL_VALID     = 0x4000;
        /// Self-relative form (offsets are absolute within the blob).
        const SELF_RELATIVE        = 0x8000;
    }
}

impl ControlFlags {
    pub fn label_list(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.contains(Self::OWNER_DEFAULTED) { out.push("OWNER_DEFAULTED"); }
        if self.contains(Self::GROUP_DEFAULTED) { out.push("GROUP_DEFAULTED"); }
        if self.contains(Self::DACL_PRESENT) { out.push("DACL_PRESENT"); }
        if self.contains(Self::DACL_DEFAULTED) { out.push("DACL_DEFAULTED"); }
        if self.contains(Self::SACL_PRESENT) { out.push("SACL_PRESENT"); }
        if self.contains(Self::SACL_DEFAULTED) { out.push("SACL_DEFAULTED"); }
        if self.contains(Self::DACL_AUTO_INHERIT_REQ) { out.push("DACL_AUTO_INHERIT_REQ"); }
        if self.contains(Self::SACL_AUTO_INHERIT_REQ) { out.push("SACL_AUTO_INHERIT_REQ"); }
        if self.contains(Self::DACL_AUTO_INHERIT) { out.push("DACL_AUTO_INHERIT"); }
        if self.contains(Self::SACL_AUTO_INHERIT) { out.push("SACL_AUTO_INHERIT"); }
        if self.contains(Self::DACL_PROTECTED) { out.push("DACL_PROTECTED"); }
        if self.contains(Self::SACL_PROTECTED) { out.push("SACL_PROTECTED"); }
        if self.contains(Self::RM_CONTROL_VALID) { out.push("RM_CONTROL_VALID"); }
        if self.contains(Self::SELF_RELATIVE) { out.push("SELF_RELATIVE"); }
        out
    }
}

impl SecurityDescriptor {
    /// Parse a self-relative security descriptor from `bytes`.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 20 {
            return None;
        }
        let revision = bytes[0];
        // bytes[1] is Sbz1
        let control = ControlFlags::from_bits_truncate(u16::from_le_bytes([bytes[2], bytes[3]]));
        let off_owner = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        let off_group = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        let off_sacl = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        let off_dacl = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as usize;

        let owner = if off_owner != 0 && off_owner < bytes.len() {
            parse_sid_at(bytes, off_owner)
        } else {
            None
        };

        let group = if off_group != 0 && off_group < bytes.len() {
            parse_sid_at(bytes, off_group)
        } else {
            None
        };

        let dacl = if control.contains(ControlFlags::DACL_PRESENT)
            && off_dacl != 0
            && off_dacl < bytes.len()
        {
            Acl::parse(&bytes[off_dacl..]).map(|(a, _)| a)
        } else {
            None
        };

        let sacl = if control.contains(ControlFlags::SACL_PRESENT)
            && off_sacl != 0
            && off_sacl < bytes.len()
        {
            Acl::parse(&bytes[off_sacl..]).map(|(a, _)| a)
        } else {
            None
        };

        Some(SecurityDescriptor {
            revision,
            control,
            owner,
            group,
            dacl,
            sacl,
        })
    }
}

fn parse_sid_at(bytes: &[u8], offset: usize) -> Option<SidInfo> {
    let (sid, _) = Sid::parse(&bytes[offset..])?;
    let sid_string = sid.to_string_form();
    let well_known = sid.well_known_name().map(String::from);
    Some(SidInfo {
        sid,
        sid_string,
        well_known,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal self-relative SD with:
    /// - Owner = Local System (S-1-5-18)
    /// - Group = Administrators (S-1-5-32-544)
    /// - DACL with one ACE: Allow Everyone FILE_READ_DATA
    /// - No SACL
    fn make_test_sd() -> Vec<u8> {
        // Layout:
        //   bytes 0..20  : header
        //   bytes 20..32 : Owner SID (S-1-5-18, 12 bytes)
        //   bytes 32..48 : Group SID (S-1-5-32-544, 16 bytes)
        //   bytes 48..76 : DACL (8 + 20 = 28 bytes)
        let mut bytes = vec![0u8; 20];
        bytes[0] = 0x01; // revision
        bytes[1] = 0x00; // sbz1
        let control = ControlFlags::SELF_RELATIVE | ControlFlags::DACL_PRESENT;
        bytes[2..4].copy_from_slice(&control.bits().to_le_bytes());
        bytes[4..8].copy_from_slice(&20u32.to_le_bytes()); // off_owner
        bytes[8..12].copy_from_slice(&32u32.to_le_bytes()); // off_group
        bytes[12..16].copy_from_slice(&0u32.to_le_bytes()); // off_sacl (none)
        bytes[16..20].copy_from_slice(&48u32.to_le_bytes()); // off_dacl

        // Owner SID — S-1-5-18 (Local System), 12 bytes
        bytes.extend_from_slice(&[
            0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x12, 0x00, 0x00, 0x00,
        ]);

        // Group SID — S-1-5-32-544 (Administrators), 16 bytes
        bytes.extend_from_slice(&[
            0x01, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x20, 0x00, 0x00, 0x00, 0x20, 0x02,
            0x00, 0x00,
        ]);

        // DACL: 8 bytes header + 20 byte ACE
        // Header: rev=2, sbz1=0, size=28, ace_count=1, sbz2=0
        bytes.extend_from_slice(&[0x02, 0x00, 0x1c, 0x00, 0x01, 0x00, 0x00, 0x00]);
        // ACE: ACCESS_ALLOWED, no flags, size=20, mask=FILE_READ_DATA, S-1-1-0
        bytes.extend_from_slice(&[0x00, 0x00, 0x14, 0x00, 0x01, 0x00, 0x00, 0x00]);
        bytes.extend_from_slice(&[
            0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
        ]);

        bytes
    }

    #[test]
    fn parse_test_sd() {
        let bytes = make_test_sd();
        let sd = SecurityDescriptor::parse(&bytes).expect("parse");
        assert_eq!(sd.revision, 1);
        assert!(sd.control.contains(ControlFlags::SELF_RELATIVE));
        assert!(sd.control.contains(ControlFlags::DACL_PRESENT));
        assert!(!sd.control.contains(ControlFlags::SACL_PRESENT));
    }

    #[test]
    fn parse_test_sd_owner() {
        let bytes = make_test_sd();
        let sd = SecurityDescriptor::parse(&bytes).expect("parse");
        let owner = sd.owner.expect("owner");
        assert_eq!(owner.sid_string, "S-1-5-18");
        assert_eq!(owner.well_known.as_deref(), Some("Local System"));
    }

    #[test]
    fn parse_test_sd_group() {
        let bytes = make_test_sd();
        let sd = SecurityDescriptor::parse(&bytes).expect("parse");
        let group = sd.group.expect("group");
        assert_eq!(group.sid_string, "S-1-5-32-544");
        assert_eq!(group.well_known.as_deref(), Some("Administrators"));
    }

    #[test]
    fn parse_test_sd_dacl() {
        let bytes = make_test_sd();
        let sd = SecurityDescriptor::parse(&bytes).expect("parse");
        let dacl = sd.dacl.expect("dacl");
        assert_eq!(dacl.ace_count, 1);
        assert_eq!(dacl.aces[0].sid_string, "S-1-1-0");
        assert!(dacl.aces[0].access_rights.contains(&"FILE_READ_DATA".to_string()));
    }

    #[test]
    fn parse_test_sd_no_sacl() {
        let bytes = make_test_sd();
        let sd = SecurityDescriptor::parse(&bytes).expect("parse");
        assert!(sd.sacl.is_none());
    }

    #[test]
    fn rejects_too_short_header() {
        let bytes = vec![0x01, 0x00, 0x80, 0x80];
        assert!(SecurityDescriptor::parse(&bytes).is_none());
    }

    #[test]
    fn handles_zero_offsets_gracefully() {
        // SD with all four offsets zero — no owner, group, DACL or SACL
        let mut bytes = vec![0u8; 20];
        bytes[0] = 0x01;
        bytes[2..4].copy_from_slice(&ControlFlags::SELF_RELATIVE.bits().to_le_bytes());
        let sd = SecurityDescriptor::parse(&bytes).expect("parse");
        assert!(sd.owner.is_none());
        assert!(sd.group.is_none());
        assert!(sd.dacl.is_none());
        assert!(sd.sacl.is_none());
    }

    #[test]
    fn control_flag_labels() {
        let flags = ControlFlags::SELF_RELATIVE | ControlFlags::DACL_PRESENT;
        let labels = flags.label_list();
        assert!(labels.contains(&"SELF_RELATIVE"));
        assert!(labels.contains(&"DACL_PRESENT"));
    }
}
