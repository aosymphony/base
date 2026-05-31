//! CephFS metadata parsing — the `ceph.*` virtual extended
//! attributes.
//!
//! CephFS exposes per-file and per-directory metadata through
//! *virtual* xattrs whose values are plain text. Unlike ordinary
//! xattrs they are **not enumerated by `listxattr`** — a caller must
//! fetch each by its explicit name. The walker probes the known
//! names; this module parses the returned strings.
//!
//! Names of interest:
//! - `ceph.file.layout` / `ceph.dir.layout` — striping layout, a
//!   space-separated `key=value` string.
//! - `ceph.dir.rbytes` / `rfiles` / `rsubdirs` — recursive
//!   directory stats, decimal strings.
//! - `ceph.quota.max_bytes` / `max_files` — quota, decimal strings
//!   (`0` means unlimited).

use serde::{Deserialize, Serialize};

/// CephFS metadata gathered from the `ceph.*` xattrs of one entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CephMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<CephLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recursive: Option<CephRecursive>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<CephQuota>,
}

impl CephMeta {
    /// True when no `ceph.*` metadata was found.
    pub fn is_empty(&self) -> bool {
        self.layout.is_none() && self.recursive.is_none() && self.quota.is_none()
    }
}

/// A CephFS striping layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CephLayout {
    pub stripe_unit: u64,
    pub stripe_count: u64,
    pub object_size: u64,
    /// Data pool — a name, or a numeric pool id as a string.
    pub pool: String,
}

/// CephFS recursive directory statistics (`ceph.dir.r*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CephRecursive {
    /// Total bytes under this directory (`ceph.dir.rbytes`).
    pub bytes: u64,
    /// Total files under this directory (`ceph.dir.rfiles`).
    pub files: u64,
    /// Total subdirectories under this directory (`ceph.dir.rsubdirs`).
    pub subdirs: u64,
}

/// A CephFS directory quota (`ceph.quota.*`); `0` means unlimited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CephQuota {
    pub max_bytes: u64,
    pub max_files: u64,
}

/// Parse a `ceph.file.layout` / `ceph.dir.layout` value, e.g.
/// `"stripe_unit=4194304 stripe_count=1 object_size=4194304 pool=cephfs_data"`.
pub fn parse_ceph_layout(s: &str) -> Option<CephLayout> {
    let mut stripe_unit = None;
    let mut stripe_count = None;
    let mut object_size = None;
    let mut pool = None;
    for tok in s.split_whitespace() {
        let Some((k, v)) = tok.split_once('=') else {
            continue;
        };
        match k {
            "stripe_unit" => stripe_unit = v.parse().ok(),
            "stripe_count" => stripe_count = v.parse().ok(),
            "object_size" => object_size = v.parse().ok(),
            "pool" => pool = Some(v.to_string()),
            _ => {}
        }
    }
    Some(CephLayout {
        stripe_unit: stripe_unit?,
        stripe_count: stripe_count?,
        object_size: object_size?,
        pool: pool?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_layout_string() {
        let l = parse_ceph_layout(
            "stripe_unit=4194304 stripe_count=2 object_size=4194304 pool=cephfs_data",
        )
        .expect("layout parse");
        assert_eq!(l.stripe_unit, 4_194_304);
        assert_eq!(l.stripe_count, 2);
        assert_eq!(l.object_size, 4_194_304);
        assert_eq!(l.pool, "cephfs_data");
    }

    #[test]
    fn parse_layout_numeric_pool() {
        let l = parse_ceph_layout(
            "stripe_unit=65536 stripe_count=1 object_size=4194304 pool=3",
        )
        .expect("layout parse");
        assert_eq!(l.pool, "3");
    }

    #[test]
    fn parse_layout_rejects_incomplete() {
        // missing `pool`
        assert!(parse_ceph_layout("stripe_unit=65536 stripe_count=1 object_size=4194304").is_none());
    }

    #[test]
    fn ceph_meta_empty() {
        assert!(CephMeta::default().is_empty());
        let m = CephMeta {
            quota: Some(CephQuota { max_bytes: 0, max_files: 0 }),
            ..Default::default()
        };
        assert!(!m.is_empty());
    }
}
