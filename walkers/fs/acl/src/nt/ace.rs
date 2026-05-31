//! Access Control Entry (ACE) parser per MS-DTYP §2.4.4.
//!
//! ACE binary format (the common variants — Access Allowed/Denied/Audit/Alarm):
//!
//! ```text
//!  0       1       2          4
//! ┌────────┬────────┬──────────┐
//! │AceType │AceFlags│ AceSize  │
//! └────────┴────────┴──────────┘
//! ┌──────────────────┐
//! │   AccessMask     │  4 bytes
//! └──────────────────┘
//! ┌─────────────────────┐
//! │       SID           │  variable
//! └─────────────────────┘
//! ```
//!
//! Total ACE length = AceSize bytes (includes header + access mask + SID).

use super::sid::Sid;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ace {
    pub ace_type: AceType,
    pub flags: AceFlags,
    pub access_mask: u32,
    pub access_rights: Vec<String>,
    pub sid: Sid,
    pub sid_string: String,
    pub sid_well_known: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AceType {
    AccessAllowed,
    AccessDenied,
    SystemAudit,
    SystemAlarm,
    /// Object-specific allowed (used by AD object ACLs).
    AccessAllowedObject,
    /// Object-specific denied.
    AccessDeniedObject,
    SystemAuditObject,
    SystemAlarmObject,
    /// Mandatory integrity label (MS-DTYP §2.4.4.13).
    SystemMandatoryLabel,
    /// Other / unknown — value preserved as raw byte.
    Other(u8),
}

impl AceType {
    fn from_byte(b: u8) -> Self {
        match b {
            0x00 => AceType::AccessAllowed,
            0x01 => AceType::AccessDenied,
            0x02 => AceType::SystemAudit,
            0x03 => AceType::SystemAlarm,
            0x05 => AceType::AccessAllowedObject,
            0x06 => AceType::AccessDeniedObject,
            0x07 => AceType::SystemAuditObject,
            0x08 => AceType::SystemAlarmObject,
            0x11 => AceType::SystemMandatoryLabel,
            other => AceType::Other(other),
        }
    }

    pub fn label(&self) -> String {
        match self {
            AceType::AccessAllowed => "ACCESS_ALLOWED".into(),
            AceType::AccessDenied => "ACCESS_DENIED".into(),
            AceType::SystemAudit => "SYSTEM_AUDIT".into(),
            AceType::SystemAlarm => "SYSTEM_ALARM".into(),
            AceType::AccessAllowedObject => "ACCESS_ALLOWED_OBJECT".into(),
            AceType::AccessDeniedObject => "ACCESS_DENIED_OBJECT".into(),
            AceType::SystemAuditObject => "SYSTEM_AUDIT_OBJECT".into(),
            AceType::SystemAlarmObject => "SYSTEM_ALARM_OBJECT".into(),
            AceType::SystemMandatoryLabel => "SYSTEM_MANDATORY_LABEL".into(),
            AceType::Other(b) => format!("UNKNOWN_0x{:02X}", b),
        }
    }
}

bitflags::bitflags! {
    /// ACE flags per MS-DTYP §2.4.4.1.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub struct AceFlags: u8 {
        /// Object inherits this ACE.
        const OBJECT_INHERIT      = 0x01;
        /// Container (subdir) inherits this ACE.
        const CONTAINER_INHERIT   = 0x02;
        /// Don't propagate further than direct children.
        const NO_PROPAGATE_INHERIT = 0x04;
        /// ACE applies only to inherited entries, not to the object itself.
        const INHERIT_ONLY        = 0x08;
        /// This ACE was inherited from a parent (not set explicitly).
        const INHERITED           = 0x10;
        /// Audit on successful access (audit ACEs only).
        const SUCCESSFUL_ACCESS   = 0x40;
        /// Audit on failed access (audit ACEs only).
        const FAILED_ACCESS       = 0x80;
    }
}

impl AceFlags {
    pub fn label_list(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.contains(Self::OBJECT_INHERIT) { out.push("OBJECT_INHERIT"); }
        if self.contains(Self::CONTAINER_INHERIT) { out.push("CONTAINER_INHERIT"); }
        if self.contains(Self::NO_PROPAGATE_INHERIT) { out.push("NO_PROPAGATE_INHERIT"); }
        if self.contains(Self::INHERIT_ONLY) { out.push("INHERIT_ONLY"); }
        if self.contains(Self::INHERITED) { out.push("INHERITED"); }
        if self.contains(Self::SUCCESSFUL_ACCESS) { out.push("SUCCESSFUL_ACCESS"); }
        if self.contains(Self::FAILED_ACCESS) { out.push("FAILED_ACCESS"); }
        out
    }
}

/// File-system access mask bits (MS-DTYP §2.4.4.4 and §5.1.4 of MS-FSCC).
/// File-specific bits (low 16 bits) plus the standard access bits (16-23)
/// plus the generic bits (high 4).
pub fn decode_access_mask(mask: u32) -> Vec<&'static str> {
    let mut out = Vec::new();
    // File-specific (low bits, MS-FSCC §5.1.4)
    if mask & 0x0001 != 0 { out.push("FILE_READ_DATA"); }
    if mask & 0x0002 != 0 { out.push("FILE_WRITE_DATA"); }
    if mask & 0x0004 != 0 { out.push("FILE_APPEND_DATA"); }
    if mask & 0x0008 != 0 { out.push("FILE_READ_EA"); }
    if mask & 0x0010 != 0 { out.push("FILE_WRITE_EA"); }
    if mask & 0x0020 != 0 { out.push("FILE_EXECUTE"); }
    if mask & 0x0040 != 0 { out.push("FILE_DELETE_CHILD"); }
    if mask & 0x0080 != 0 { out.push("FILE_READ_ATTRIBUTES"); }
    if mask & 0x0100 != 0 { out.push("FILE_WRITE_ATTRIBUTES"); }
    // Standard access (MS-DTYP §2.4.3)
    if mask & 0x00010000 != 0 { out.push("DELETE"); }
    if mask & 0x00020000 != 0 { out.push("READ_CONTROL"); }
    if mask & 0x00040000 != 0 { out.push("WRITE_DAC"); }
    if mask & 0x00080000 != 0 { out.push("WRITE_OWNER"); }
    if mask & 0x00100000 != 0 { out.push("SYNCHRONIZE"); }
    // Maximum allowed
    if mask & 0x02000000 != 0 { out.push("MAXIMUM_ALLOWED"); }
    if mask & 0x01000000 != 0 { out.push("ACCESS_SYSTEM_SECURITY"); }
    // Generic (high bits, get mapped by the kernel — but worth surfacing if present)
    if mask & 0x10000000 != 0 { out.push("GENERIC_ALL"); }
    if mask & 0x20000000 != 0 { out.push("GENERIC_EXECUTE"); }
    if mask & 0x40000000 != 0 { out.push("GENERIC_WRITE"); }
    if mask & 0x80000000 != 0 { out.push("GENERIC_READ"); }
    out
}

impl Ace {
    /// Parse a single ACE from the start of `bytes`. Returns the ACE and
    /// the number of bytes consumed (== AceSize).
    pub fn parse(bytes: &[u8]) -> Option<(Self, usize)> {
        if bytes.len() < 8 {
            return None;
        }
        let ace_type = AceType::from_byte(bytes[0]);
        let flags = AceFlags::from_bits_truncate(bytes[1]);
        let ace_size = u16::from_le_bytes([bytes[2], bytes[3]]) as usize;
        if ace_size < 8 || bytes.len() < ace_size {
            return None;
        }
        let access_mask = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);

        // SID starts at offset 8 (for non-object ACEs). Object ACEs (types
        // 5/6/7/8) have an extra 36-byte header before the SID — we
        // recognise them but don't parse the object header in v1.
        let sid_offset = match ace_type {
            AceType::AccessAllowedObject
            | AceType::AccessDeniedObject
            | AceType::SystemAuditObject
            | AceType::SystemAlarmObject => {
                // Skip Flags(4) + ObjectType(16) + InheritedObjectType(16) = 36 bytes
                if ace_size < 8 + 36 {
                    return None;
                }
                8 + 36
            }
            _ => 8,
        };

        let sid_bytes = &bytes[sid_offset..ace_size];
        let (sid, _) = Sid::parse(sid_bytes)?;
        let sid_string = sid.to_string_form();
        let sid_well_known = sid.well_known_name();

        Some((
            Ace {
                ace_type,
                flags,
                access_mask,
                access_rights: decode_access_mask(access_mask)
                    .into_iter()
                    .map(String::from)
                    .collect(),
                sid,
                sid_string,
                sid_well_known: sid_well_known.map(String::from),
            },
            ace_size,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal ACCESS_ALLOWED ACE granting FILE_READ_DATA to S-1-1-0.
    fn make_world_read_ace() -> Vec<u8> {
        let mut bytes = Vec::new();
        // Header
        bytes.push(0x00); // type ACCESS_ALLOWED
        bytes.push(0x00); // flags none
        // Size: 8 (header) + 12 (S-1-1-0) = 20
        bytes.extend_from_slice(&20u16.to_le_bytes());
        // Access mask: FILE_READ_DATA
        bytes.extend_from_slice(&0x00000001u32.to_le_bytes());
        // SID S-1-1-0
        bytes.push(0x01);
        bytes.push(0x01);
        bytes.extend_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x00, 0x01]);
        bytes.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);
        bytes
    }

    #[test]
    fn parse_world_read_ace() {
        let bytes = make_world_read_ace();
        let (ace, consumed) = Ace::parse(&bytes).expect("parse");
        assert_eq!(consumed, 20);
        assert_eq!(ace.ace_type, AceType::AccessAllowed);
        assert_eq!(ace.access_mask, 0x00000001);
        assert_eq!(ace.access_rights, vec!["FILE_READ_DATA".to_string()]);
        assert_eq!(ace.sid_string, "S-1-1-0");
        assert_eq!(ace.sid_well_known.as_deref(), Some("World (Everyone)"));
    }

    #[test]
    fn ace_type_labels() {
        assert_eq!(AceType::AccessAllowed.label(), "ACCESS_ALLOWED");
        assert_eq!(AceType::AccessDenied.label(), "ACCESS_DENIED");
        assert_eq!(AceType::SystemAudit.label(), "SYSTEM_AUDIT");
        assert_eq!(AceType::Other(0x99).label(), "UNKNOWN_0x99");
    }

    #[test]
    fn decode_modify_access_mask() {
        // FILE_READ_DATA | FILE_WRITE_DATA | FILE_APPEND_DATA |
        // FILE_READ_EA | FILE_WRITE_EA | FILE_EXECUTE | FILE_READ_ATTRIBUTES |
        // FILE_WRITE_ATTRIBUTES | DELETE | READ_CONTROL | SYNCHRONIZE
        let modify = 0x001301BF;
        let rights = decode_access_mask(modify);
        assert!(rights.contains(&"FILE_READ_DATA"));
        assert!(rights.contains(&"FILE_WRITE_DATA"));
        assert!(rights.contains(&"DELETE"));
        assert!(rights.contains(&"READ_CONTROL"));
        assert!(rights.contains(&"SYNCHRONIZE"));
    }

    #[test]
    fn decode_full_control() {
        // GENERIC_ALL alone, plus all standard
        let full = 0x10000000 | 0x001F01FF;
        let rights = decode_access_mask(full);
        assert!(rights.contains(&"GENERIC_ALL"));
        assert!(rights.contains(&"FILE_DELETE_CHILD"));
        assert!(rights.contains(&"WRITE_DAC"));
        assert!(rights.contains(&"WRITE_OWNER"));
    }

    #[test]
    fn ace_flags_inherited() {
        let flags = AceFlags::INHERITED | AceFlags::OBJECT_INHERIT;
        let labels = flags.label_list();
        assert!(labels.contains(&"INHERITED"));
        assert!(labels.contains(&"OBJECT_INHERIT"));
        assert_eq!(labels.len(), 2);
    }

    #[test]
    fn parse_rejects_short_ace() {
        assert!(Ace::parse(&[0x00, 0x00, 0x05, 0x00]).is_none());
    }

    #[test]
    fn parse_rejects_undersize_field() {
        // size field says 4 — too small for even the header
        let bytes = vec![0x00, 0x00, 0x04, 0x00, 0, 0, 0, 0];
        assert!(Ace::parse(&bytes).is_none());
    }

    #[test]
    fn parse_deny_ace() {
        let mut bytes = Vec::new();
        bytes.push(0x01); // ACCESS_DENIED
        bytes.push(0x00);
        bytes.extend_from_slice(&20u16.to_le_bytes());
        bytes.extend_from_slice(&0x00100000u32.to_le_bytes()); // SYNCHRONIZE
        bytes.push(0x01);
        bytes.push(0x01);
        bytes.extend_from_slice(&[0, 0, 0, 0, 0, 1]);
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        let (ace, _) = Ace::parse(&bytes).expect("parse");
        assert_eq!(ace.ace_type, AceType::AccessDenied);
        assert!(ace.access_rights.contains(&"SYNCHRONIZE".to_string()));
    }
}
