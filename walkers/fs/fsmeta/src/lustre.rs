//! Lustre file-layout parsing — the `trusted.lov` / `lustre.lov`
//! extended attribute (the LOV — Logical Object Volume — EA).
//!
//! Lustre stripes each file's data across Object Storage Targets
//! (OSTs); the striping layout is stored per-file (or per-directory,
//! as a default) in the LOV EA.
//!
//! ## Binary format (little-endian)
//!
//! ```text
//! v1 (magic 0x0BD10BD0) — 32-byte header:
//!   u32 magic | u32 pattern | 16-byte lmm_oi | u32 stripe_size
//!   u16 stripe_count | u16 stripe_offset
//!   then stripe_count × 24-byte object entries
//!     { 16-byte ost_oi | u32 gen | u32 ost_idx }
//!
//! v3 (magic 0x0BD30BD0) — 48-byte header:
//!   v1 header + 16-byte pool name (NUL-padded)
//!
//! composite / PFL (magic 0x0BD60BD0):
//!   u32 magic | u32 size | u32 layout_gen | u16 flags | u16 entry_count
//!   then a component map — the per-component sub-layouts are not
//!   decoded here beyond `entry_count`.
//! ```

use serde::{Deserialize, Serialize};

pub const LOV_MAGIC_V1: u32 = 0x0BD1_0BD0;
pub const LOV_MAGIC_V3: u32 = 0x0BD3_0BD0;
pub const LOV_MAGIC_COMP_V1: u32 = 0x0BD6_0BD0;

/// A parsed Lustre LOV layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LustreLayout {
    pub version: LustreLayoutVersion,
    /// Stripe size in bytes.
    pub stripe_size: u32,
    /// Number of stripes (OST objects) the file is spread over.
    /// `0xFFFF` on a directory default means "all OSTs".
    pub stripe_count: u16,
    /// Starting OST index — or the layout generation when the slot
    /// is reused for that.
    pub stripe_offset: u16,
    /// Raw `lmm_pattern` — RAID0 = `0x1`, Data-on-MDT = `0x100`,
    /// overstriping = `0x40000`.
    pub pattern: u32,
    /// OST pool name — v3 layouts only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool_name: Option<String>,
    /// OST indices this file is striped over — simple (v1 / v3)
    /// layouts only; may be partial if the EA is truncated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ost_indices: Vec<u32>,
    /// Component count for a composite (PFL / FLR) layout. The
    /// per-component sub-layouts are not decoded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component_count: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LustreLayoutVersion {
    V1,
    V3,
    /// A composite (Progressive File Layout / File Level Redundancy)
    /// layout — only the component count is decoded.
    Composite,
}

/// Parse a LOV extended-attribute value.
pub fn parse_lov_ea(bytes: &[u8]) -> Option<LustreLayout> {
    match le_u32(bytes, 0)? {
        LOV_MAGIC_V1 => parse_lov_simple(bytes, LustreLayoutVersion::V1),
        LOV_MAGIC_V3 => parse_lov_simple(bytes, LustreLayoutVersion::V3),
        LOV_MAGIC_COMP_V1 => Some(LustreLayout {
            version: LustreLayoutVersion::Composite,
            stripe_size: 0,
            stripe_count: 0,
            stripe_offset: 0,
            pattern: 0,
            pool_name: None,
            ost_indices: Vec::new(),
            // lov_comp_md_v1: magic(4) size(4) layout_gen(4) flags(2)
            // entry_count(2) — entry_count at offset 14.
            component_count: Some(le_u16(bytes, 14)?),
        }),
        _ => None,
    }
}

fn parse_lov_simple(bytes: &[u8], version: LustreLayoutVersion) -> Option<LustreLayout> {
    let pattern = le_u32(bytes, 4)?;
    // magic(4) pattern(4) lmm_oi(16) → stripe_size at 24.
    let stripe_size = le_u32(bytes, 24)?;
    let stripe_count = le_u16(bytes, 28)?;
    let stripe_offset = le_u16(bytes, 30)?;

    let (header_len, pool_name) = if version == LustreLayoutVersion::V3 {
        let pool = bytes.get(32..48).and_then(|b| {
            let s = String::from_utf8_lossy(b).trim_end_matches('\0').to_string();
            (!s.is_empty()).then_some(s)
        });
        (48usize, pool)
    } else {
        (32usize, None)
    };

    // Object table — stripe_count × 24 bytes; OST index at +20.
    let mut ost_indices = Vec::new();
    for i in 0..stripe_count as usize {
        match le_u32(bytes, header_len + i * 24 + 20) {
            Some(idx) => ost_indices.push(idx),
            None => break, // truncated / default layout — keep what parsed
        }
    }

    Some(LustreLayout {
        version,
        stripe_size,
        stripe_count,
        stripe_offset,
        pattern,
        pool_name,
        ost_indices,
        component_count: None,
    })
}

fn le_u32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn le_u16(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a v1 / v3 LOV EA with the given OST indices.
    fn make_lov(version: LustreLayoutVersion, pool: Option<&str>, osts: &[u32]) -> Vec<u8> {
        let mut b = Vec::new();
        let magic = match version {
            LustreLayoutVersion::V1 => LOV_MAGIC_V1,
            LustreLayoutVersion::V3 => LOV_MAGIC_V3,
            LustreLayoutVersion::Composite => unreachable!(),
        };
        b.extend_from_slice(&magic.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes()); // pattern RAID0
        b.extend_from_slice(&[0u8; 16]); // lmm_oi
        b.extend_from_slice(&0x0010_0000u32.to_le_bytes()); // stripe_size 1 MiB
        b.extend_from_slice(&(osts.len() as u16).to_le_bytes()); // stripe_count
        b.extend_from_slice(&0u16.to_le_bytes()); // stripe_offset
        if version == LustreLayoutVersion::V3 {
            let mut name = [0u8; 16];
            if let Some(p) = pool {
                let n = p.len().min(15);
                name[..n].copy_from_slice(&p.as_bytes()[..n]);
            }
            b.extend_from_slice(&name);
        }
        for &idx in osts {
            b.extend_from_slice(&[0u8; 16]); // ost_oi
            b.extend_from_slice(&0u32.to_le_bytes()); // gen
            b.extend_from_slice(&idx.to_le_bytes()); // ost_idx
        }
        b
    }

    #[test]
    fn parse_v1_two_stripes() {
        let ea = make_lov(LustreLayoutVersion::V1, None, &[3, 7]);
        let l = parse_lov_ea(&ea).expect("v1 parse");
        assert_eq!(l.version, LustreLayoutVersion::V1);
        assert_eq!(l.stripe_size, 1024 * 1024);
        assert_eq!(l.stripe_count, 2);
        assert_eq!(l.ost_indices, vec![3, 7]);
        assert!(l.pool_name.is_none());
    }

    #[test]
    fn parse_v3_with_pool() {
        let ea = make_lov(LustreLayoutVersion::V3, Some("flash"), &[1]);
        let l = parse_lov_ea(&ea).expect("v3 parse");
        assert_eq!(l.version, LustreLayoutVersion::V3);
        assert_eq!(l.pool_name.as_deref(), Some("flash"));
        assert_eq!(l.ost_indices, vec![1]);
    }

    #[test]
    fn parse_composite_reports_component_count() {
        let mut b = Vec::new();
        b.extend_from_slice(&LOV_MAGIC_COMP_V1.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes()); // size
        b.extend_from_slice(&0u32.to_le_bytes()); // layout_gen
        b.extend_from_slice(&0u16.to_le_bytes()); // flags
        b.extend_from_slice(&3u16.to_le_bytes()); // entry_count
        let l = parse_lov_ea(&b).expect("composite parse");
        assert_eq!(l.version, LustreLayoutVersion::Composite);
        assert_eq!(l.component_count, Some(3));
    }

    #[test]
    fn truncated_object_table_keeps_partial() {
        // stripe_count says 4 but only one object follows.
        let mut ea = make_lov(LustreLayoutVersion::V1, None, &[9]);
        ea[28..30].copy_from_slice(&4u16.to_le_bytes());
        let l = parse_lov_ea(&ea).expect("parse");
        assert_eq!(l.stripe_count, 4);
        assert_eq!(l.ost_indices, vec![9]); // only the present object
    }

    #[test]
    fn rejects_bad_magic() {
        assert!(parse_lov_ea(&[0, 0, 0, 0]).is_none());
        assert!(parse_lov_ea(&[0xAB]).is_none());
    }
}
