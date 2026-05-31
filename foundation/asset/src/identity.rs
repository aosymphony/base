//! Asset identity — cross-fabric identity primitives.
//!
//! Every asset has a deterministic [`AssetId`] derived from a canonical
//! [`IdentityKey`]. Same physical thing → same AssetId, no coordination.
//! This is the `MAC ↔ IP ↔ FQDN ↔ WWN ↔ GUID` identity primitive from
//! the ao-ai-discover architecture paper.

use crate::error::{AssetError, AssetResult};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

// ═════════════════════════════════════════════════════════════════
// AssetId — content-addressed 256-bit identifier
// ═════════════════════════════════════════════════════════════════

/// Content-addressed 32-byte asset identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AssetId(pub [u8; 32]);

impl AssetId {
    pub fn from_identity(key: &IdentityKey) -> Self {
        let hash = blake3::hash(key.canonical().as_bytes());
        AssetId(*hash.as_bytes())
    }
    pub fn from_bytes(bytes: &[u8]) -> Self {
        AssetId(*blake3::hash(bytes).as_bytes())
    }
    pub fn to_hex(&self) -> String {
        hex_encode(&self.0)
    }
    pub fn short(&self) -> String {
        hex_encode(&self.0[..8])
    }
}

impl fmt::Display for AssetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_hex())
    }
}

impl FromStr for AssetId {
    type Err = AssetError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bytes = hex_decode(s)
            .map_err(|e| AssetError::InvalidIdentity(format!("bad AssetId '{}': {}", s, e)))?;
        if bytes.len() != 32 {
            return Err(AssetError::InvalidIdentity(format!(
                "AssetId must be 32 bytes, got {}",
                bytes.len()
            )));
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&bytes);
        Ok(AssetId(arr))
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err(format!("odd length: {}", s.len()));
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        out.push(u8::from_str_radix(&s[i..i + 2], 16)
            .map_err(|_| format!("bad hex at {}", i))?);
    }
    Ok(out)
}

// ═════════════════════════════════════════════════════════════════
// IdentityKey — canonical cross-fabric identifiers
// ═════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IdentityKey {
    /// IEEE 802 MAC address (globally unique).
    Mac { address: String },
    /// IPv4 or IPv6 address.
    Ip { address: String, family: IpFamily },
    /// Fully-qualified domain name.
    Fqdn { name: String },
    /// Fibre Channel World-Wide Name.
    Wwn { wwn: String },
    /// InfiniBand GUID (64-bit).
    Guid { guid: String },
    /// Cloud resource identifier — AWS ARN, GCP resource name, Azure ID.
    CloudResource { provider: String, urn: String },
    /// Kubernetes resource reference.
    K8sRef {
        cluster: String,
        namespace: String,
        kind: String,
        name: String,
    },
    /// Host-qualified filesystem path.
    HostPath { host: String, path: String },
    /// Composite — multiple keys fused into one (emitted by merge).
    Composite { keys: Vec<IdentityKey> },
    /// User-defined escape hatch.
    Opaque { namespace: String, value: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IpFamily {
    V4,
    V6,
}

impl IdentityKey {
    /// Canonical string form — two equivalent keys MUST produce identical output.
    /// This feeds the content-addressed AssetId hash, so stability matters.
    pub fn canonical(&self) -> String {
        match self {
            IdentityKey::Mac { address } => format!("mac:{}", normalize_hex_id(address)),
            IdentityKey::Ip { address, family } => {
                let fam = match family {
                    IpFamily::V4 => "v4",
                    IpFamily::V6 => "v6",
                };
                format!("ip:{}:{}", fam, address.to_lowercase())
            }
            IdentityKey::Fqdn { name } => {
                let mut n = name.to_lowercase();
                while n.ends_with('.') {
                    n.pop();
                }
                format!("fqdn:{}", n)
            }
            IdentityKey::Wwn { wwn } => format!("wwn:{}", normalize_hex_id(wwn)),
            IdentityKey::Guid { guid } => format!("guid:{}", normalize_hex_id(guid)),
            IdentityKey::CloudResource { provider, urn } => {
                format!("cloud:{}:{}", provider.to_lowercase(), urn)
            }
            IdentityKey::K8sRef {
                cluster,
                namespace,
                kind,
                name,
            } => format!(
                "k8s:{}/{}/{}/{}",
                cluster.to_lowercase(),
                namespace.to_lowercase(),
                kind.to_lowercase(),
                name
            ),
            IdentityKey::HostPath { host, path } => {
                format!("path:{}:{}", host.to_lowercase(), path)
            }
            IdentityKey::Composite { keys } => {
                let mut parts: Vec<String> = keys.iter().map(|k| k.canonical()).collect();
                parts.sort();
                parts.dedup();
                format!("composite:[{}]", parts.join(","))
            }
            IdentityKey::Opaque { namespace, value } => {
                format!("opaque:{}:{}", namespace.to_lowercase(), value)
            }
        }
    }

    /// Short human label for logs and CLI output.
    pub fn label(&self) -> String {
        match self {
            IdentityKey::Mac { address } => format!("mac:{}", address),
            IdentityKey::Ip { address, .. } => format!("ip:{}", address),
            IdentityKey::Fqdn { name } => format!("fqdn:{}", name),
            IdentityKey::Wwn { wwn } => format!("wwn:{}", wwn),
            IdentityKey::Guid { guid } => format!("guid:{}", guid),
            IdentityKey::CloudResource { urn, .. } => format!("cloud:{}", truncate(urn, 40)),
            IdentityKey::K8sRef { kind, name, .. } => format!("k8s:{}/{}", kind, name),
            IdentityKey::HostPath { host, path } => format!("{}:{}", host, truncate(path, 30)),
            IdentityKey::Composite { keys } => format!("composite[{}]", keys.len()),
            IdentityKey::Opaque { namespace, value } => {
                format!("{}:{}", namespace, truncate(value, 30))
            }
        }
    }

    pub fn validate(&self) -> AssetResult<()> {
        match self {
            IdentityKey::Mac { address } => validate_hex_id(address, 6, "MAC"),
            IdentityKey::Wwn { wwn } => validate_hex_id(wwn, 8, "WWN"),
            IdentityKey::Guid { guid } => {
                if guid.is_empty() {
                    Err(AssetError::InvalidIdentity("empty GUID".into()))
                } else {
                    Ok(())
                }
            }
            IdentityKey::Ip { address, .. } => {
                if address.is_empty() {
                    Err(AssetError::InvalidIdentity("empty IP address".into()))
                } else {
                    Ok(())
                }
            }
            IdentityKey::Fqdn { name } => {
                if name.is_empty() || !name.contains('.') {
                    Err(AssetError::InvalidIdentity(format!("bad FQDN: {}", name)))
                } else {
                    Ok(())
                }
            }
            IdentityKey::CloudResource { provider, urn } => {
                if provider.is_empty() || urn.is_empty() {
                    Err(AssetError::InvalidIdentity("empty cloud resource".into()))
                } else {
                    Ok(())
                }
            }
            IdentityKey::K8sRef {
                cluster,
                namespace,
                kind,
                name,
            } => {
                if cluster.is_empty() || namespace.is_empty() || kind.is_empty() || name.is_empty()
                {
                    Err(AssetError::InvalidIdentity("incomplete K8s ref".into()))
                } else {
                    Ok(())
                }
            }
            IdentityKey::HostPath { host, path } => {
                if host.is_empty() || path.is_empty() {
                    Err(AssetError::InvalidIdentity("empty host/path".into()))
                } else {
                    Ok(())
                }
            }
            IdentityKey::Composite { keys } => {
                if keys.is_empty() {
                    return Err(AssetError::InvalidIdentity("empty composite".into()));
                }
                for k in keys {
                    k.validate()?;
                }
                Ok(())
            }
            IdentityKey::Opaque { namespace, value } => {
                if namespace.is_empty() || value.is_empty() {
                    Err(AssetError::InvalidIdentity("empty opaque key".into()))
                } else {
                    Ok(())
                }
            }
        }
    }

    pub fn asset_id(&self) -> AssetId {
        AssetId::from_identity(self)
    }
}

/// Normalize a hex identifier (MAC, WWN, GUID) to lowercase colon-separated form.
/// Strips separators, lowercases, then re-inserts colons every 2 chars.
pub(crate) fn normalize_hex_id(s: &str) -> String {
    let hex: String = s
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let mut out = String::with_capacity(hex.len() + hex.len() / 2);
    for (i, c) in hex.chars().enumerate() {
        if i > 0 && i % 2 == 0 {
            out.push(':');
        }
        out.push(c);
    }
    out
}

fn validate_hex_id(s: &str, expected_bytes: usize, kind: &str) -> AssetResult<()> {
    let hex_chars: Vec<char> = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex_chars.len() != expected_bytes * 2 {
        return Err(AssetError::InvalidIdentity(format!(
            "{} must have {} hex chars, got {}",
            kind,
            expected_bytes * 2,
            hex_chars.len()
        )));
    }
    Ok(())
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(n - 1).collect();
        out.push('…');
        out
    }
}

// ═════════════════════════════════════════════════════════════════
// Tests
// ═════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_canonicalization_is_stable() {
        let a = IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() };
        let b = IdentityKey::Mac { address: "00-1B-21-3C-4D-5E".into() };
        let c = IdentityKey::Mac { address: "001b213c4d5e".into() };
        assert_eq!(a.canonical(), b.canonical());
        assert_eq!(a.canonical(), c.canonical());
        assert_eq!(a.asset_id(), b.asset_id());
        assert_eq!(a.asset_id(), c.asset_id());
    }

    #[test]
    fn different_macs_produce_different_ids() {
        let a = IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() };
        let b = IdentityKey::Mac { address: "00:1b:21:3c:4d:5f".into() };
        assert_ne!(a.asset_id(), b.asset_id());
    }

    #[test]
    fn fqdn_lowercase_and_trailing_dot() {
        let a = IdentityKey::Fqdn { name: "Server01.example.COM".into() };
        let b = IdentityKey::Fqdn { name: "server01.example.com.".into() };
        assert_eq!(a.canonical(), b.canonical());
        assert_eq!(a.asset_id(), b.asset_id());
    }

    #[test]
    fn composite_is_order_independent() {
        let mac = IdentityKey::Mac { address: "aa:bb:cc:dd:ee:ff".into() };
        let fqdn = IdentityKey::Fqdn { name: "host.example.com".into() };
        let a = IdentityKey::Composite { keys: vec![mac.clone(), fqdn.clone()] };
        let b = IdentityKey::Composite { keys: vec![fqdn, mac] };
        assert_eq!(a.canonical(), b.canonical());
        assert_eq!(a.asset_id(), b.asset_id());
    }

    #[test]
    fn asset_id_roundtrip() {
        let key = IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() };
        let id = key.asset_id();
        let hex = id.to_hex();
        let back: AssetId = hex.parse().unwrap();
        assert_eq!(id, back);
    }

    #[test]
    fn validation_rejects_malformed() {
        assert!(IdentityKey::Mac { address: "not a mac".into() }.validate().is_err());
        assert!(IdentityKey::Fqdn { name: "nodot".into() }.validate().is_err());
        assert!(IdentityKey::Guid { guid: "".into() }.validate().is_err());
    }

    #[test]
    fn validation_accepts_good() {
        IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() }.validate().unwrap();
        IdentityKey::Fqdn { name: "host.example.com".into() }.validate().unwrap();
        IdentityKey::Wwn { wwn: "50:06:01:60:c0:20:12:34".into() }.validate().unwrap();
    }
}
