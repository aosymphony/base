//! # base-ids — the fleet's identifiers, as pure names
//!
//! PackageId, ContainerId, FilesystemId, RunId, OperatorId appear in the
//! outputs of almost every operation (user-approved 2026-10-08: "a tiny ids
//! crate in base"). If each producer owned its ids, every operation would
//! import its peers; here they are names only — no logic, no format.


use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! id_newtype {
    ($name:ident, $doc:expr) => {
        #[doc = $doc]
        #[derive(
            Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub String);

        id_newtype!(@common $name);
    };
    (@common $name:ident) => {
        impl $name {
            pub fn new(s: impl Into<String>) -> Self {
                Self(s.into())
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<String> for $name {
            fn from(s: String) -> Self {
                Self(s)
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                Self(s.to_string())
            }
        }
    };
}

/// Identifier for one package in a chain — ITS NUMBER (user-ruled
/// 2026-10-30: "the package names are numbers: 1,2,3,..."): `1`, `2`, `3`, …
/// in the package's metadata, its directory (`packages/<m>`), every message,
/// table and input. Two other spellings are refused by name
/// ([`PackageId::parse`]): the one before that ruling (`pkg-000003`) and a
/// timestamp id (`pkg-20261024T101500123456Z`) — no pack writes one.
///
/// Ids ORDER BY NUMBER (`9` before `10`); an id without a number sorts
/// after every numbered one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PackageId(pub String);

id_newtype!(@common PackageId);

/// The number a package id IS: `3` → 3; `None` for anything else (0,
/// a sign, a prefix — the old `pkg-000003` included).
pub fn package_number(id: &str) -> Option<u64> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    id.parse::<u64>().ok().filter(|n| *n > 0)
}

impl PackageId {
    /// The id of package number `n`: `n` itself.
    pub fn from_number(n: u64) -> Self {
        Self(n.to_string())
    }
    /// Its number ([`package_number`]).
    pub fn number(&self) -> Option<u64> {
        package_number(&self.0)
    }
    /// A package id as an INPUT names it (`--package-id 3`): a number,
    /// written as its number (`03` → `3`). The spelling before the numbers
    /// (`pkg-000003`) and a timestamp id (`pkg-20261024T101500123456Z`) are
    /// refused by name. Any other id that is no number is taken as written.
    pub fn parse(s: &str) -> Result<Self, String> {
        let t = s.trim();
        if t.is_empty() {
            return Err("package id: empty — expected a package number (1, 2, 3, …)".into());
        }
        if let Some(n) = package_number(t) {
            return Ok(Self::from_number(n));
        }
        if let Some(n) = legacy_sequence_number(t) {
            return Err(format!("package id {t:?}: a package is named by its number — {n}, not {t}"));
        }
        if is_timestamp_package_id(t) {
            return Err(timestamp_package_id_refusal(t));
        }
        Ok(Self(t.to_string()))
    }
}

/// A TIMESTAMP package id (`pkg-20261024T101500123456Z`) — only to REFUSE it
/// by name: package ids are numbers, and no pack writes a timestamp id.
pub fn is_timestamp_package_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("pkg-").and_then(|r| r.strip_suffix('Z')) else { return false };
    let Some((date, time)) = rest.split_once('T') else { return false };
    date.len() == 8
        && time.len() >= 6
        && date.bytes().all(|b| b.is_ascii_digit())
        && time.bytes().all(|b| b.is_ascii_digit())
}

/// The refusal of a timestamp package id — the same words wherever one is met.
pub fn timestamp_package_id_refusal(id: &str) -> String {
    format!(
        "package id {id:?}: a timestamp package id — package ids are numbers (1, 2, 3, …); no reader knows a timestamp id: pack the source into a new chain"
    )
}

/// The OLD sequence spelling `pkg-000003` (→ 3) — only to REFUSE it by
/// name ([`PackageId::parse`]); never read as a package.
pub fn legacy_sequence_number(id: &str) -> Option<u64> {
    package_number(id.strip_prefix("pkg-")?)
}

impl std::str::FromStr for PackageId {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Self::parse(s)
    }
}

impl PartialOrd for PackageId {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for PackageId {
    /// By number (`9` before `10`); an id without one after every number.
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self.number(), other.number()) {
            (Some(a), Some(b)) => a.cmp(&b).then_with(|| self.0.cmp(&other.0)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => self.0.cmp(&other.0),
        }
    }
}
id_newtype!(FilesystemId, "Identifier for one filesystem within a package.");
id_newtype!(ContainerId, "Identifier for one container within a filesystem package.");
id_newtype!(OperatorId, "Identifier for the operator who initiated the run.");

// Arc 1 session 6: `SetId` was retired in favor of `PackageId`.
// Earlier versions of this file defined `id_newtype!(SetId, ...)`
// followed by `pub type PackageId = SetId;` as a migration
// bridge. With every consumer now writing `PackageId`, the
// underlying newtype itself was renamed and the alias removed.
//
// If a consumer still needs the legacy name (e.g., for a slow
// migration in an out-of-tree crate), they can add their own
// alias: `type SetId = types::PackageId;`.

/// Unique identifier for an archive run (one initial pack or
/// one incremental update). Newtype wrapping a string so we
/// have a distinct type from other identifiers.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RunId(pub String);

impl RunId {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for RunId {
    fn from(s: &str) -> Self {
        Self(s.into())
    }
}

impl From<String> for RunId {
    fn from(s: String) -> Self {
        Self(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_id_is_its_number() {
        assert_eq!(package_number("3"), Some(3));
        for none in ["pkg-000003", "pkg-3", "0", "", "-1", "3a", " 3"] {
            assert_eq!(package_number(none), None, "{none}");
        }
        assert_eq!(PackageId::from_number(3).as_str(), "3");
        assert_eq!(PackageId::parse(" 03 ").unwrap(), PackageId::from_number(3));
        let e = PackageId::parse("pkg-000003").unwrap_err();
        assert!(e.contains("3, not pkg-000003"), "{e}");
        assert!(PackageId::parse("pkg-3").is_err());
        assert!(PackageId::parse("").is_err());
        let e = PackageId::parse("pkg-20261024T101500123456Z").unwrap_err();
        assert!(e.contains("a timestamp package id"), "{e}");
        assert!(is_timestamp_package_id("pkg-20261024T101500123456Z"));
        assert!(!is_timestamp_package_id("pkg-000003") && !is_timestamp_package_id("3"));
        let mut v = vec![PackageId::new("10"), PackageId::new("x"), PackageId::new("9"), PackageId::new("1")];
        v.sort();
        assert_eq!(v.iter().map(|p| p.as_str()).collect::<Vec<_>>(), ["1", "9", "10", "x"]);
    }

    #[test]
    fn package_id_basic() {
        let id = PackageId::new("run-2026-04-08");
        assert_eq!(id.as_str(), "run-2026-04-08");
        assert_eq!(format!("{}", id), "run-2026-04-08");
    }

    #[test]
    fn ids_serde_transparent() {
        let id = ContainerId::new("c-001");
        let json = serde_json::to_string(&id).unwrap();
        // Should be a bare string, not a wrapper object
        assert_eq!(json, r#""c-001""#);
        let back: ContainerId = serde_json::from_str(&json).unwrap();
        assert_eq!(id, back);
    }

    #[test]
    fn ids_orderable() {
        let mut v = [
            FilesystemId::new("fs-c"),
            FilesystemId::new("fs-a"),
            FilesystemId::new("fs-b"),
        ];
        v.sort();
        assert_eq!(v[0].as_str(), "fs-a");
        assert_eq!(v[2].as_str(), "fs-c");
    }

    #[test]
    fn from_string_and_str() {
        let _: PackageId = "x".into();
        let _: PackageId = String::from("y").into();
    }
}
