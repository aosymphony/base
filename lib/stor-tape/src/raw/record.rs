//! THE ON-TAPE FORMAT. Every tape file is ONE RECORD:
//!
//! ```text
//! ┌──────────── header block (HEADER_LEN = 4096 bytes) ─────────────┐
//! │ "AOTAPE01" · u32 LE json length · header JSON · zero padding    │
//! └──────────────────────────────────────────────────────────────────┘
//! payload (header.len bytes) … filemark
//! ```
//!
//! The header makes the cartridge SELF-DESCRIBING: a reader with no catalog
//! learns from the headers alone what every tape file is, so the catalog is
//! derived and can always be rebuilt from the tapes.
//!
//! Kinds:
//! - `label` — tape file 0 of every cartridge: the library, the pool, the
//!   volume, its sequence in the pool. No payload.
//! - `object` — one object (a file of a package, a chain marker): its key,
//!   length, SHA-256, and the transaction it belongs to (`txn`, empty for a
//!   standalone object such as `chain.meta`, visible once it is on tape).
//! - `commit` — the object that closes its transaction (a package's
//!   metadata, written last). Its payload is the object followed by the
//!   MEMBER LIST of the transaction — every member with where it is (volume,
//!   tape file, length, SHA-256), itself included — and the list's length
//!   ([`join_commit`] / [`split_commit`]), so a reader finds a whole package
//!   from its commit record, even one spanning several cartridges. A transaction without its commit record on tape is
//!   NOT there: an interrupted append leaves dead tape, never a package.

use std::io;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The record magic, version 1.
pub const MAGIC: &[u8; 8] = b"AOTAPE01";
/// The header block's length — one tape block of every common block size.
pub const HEADER_LEN: usize = 4096;
/// The format version written into a label.
pub const FORMAT: u32 = 1;

/// What a record is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Label,
    Object,
    Commit,
}

/// Where one committed object is on the pool's cartridges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub key: String,
    pub volume: String,
    /// The tape file on that volume.
    pub file: u64,
    pub len: u64,
    pub sha256: String,
}

/// A record's header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub kind: Kind,
    /// The object key (`label`: empty).
    #[serde(default)]
    pub key: String,
    /// The record payload's length (a commit: object + member trailer).
    #[serde(default)]
    pub len: u64,
    /// The record payload's SHA-256, hex.
    #[serde(default)]
    pub sha256: String,
    /// The transaction (a package: `packages/<m>`); empty = standalone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub txn: String,
    /// When it was written (RFC 3339, UTC).
    #[serde(default)]
    pub written_at: String,
    /// `label`: the library, the pool, the volume, its place in the pool.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub library: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pool: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub volume: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<u32>,
}

impl Header {
    pub fn object(key: &str, payload: &[u8], txn: &str, written_at: &str) -> Self {
        Header {
            kind: Kind::Object,
            key: key.to_string(),
            len: payload.len() as u64,
            sha256: sha256_hex(payload),
            txn: txn.to_string(),
            written_at: written_at.to_string(),
            library: String::new(),
            pool: String::new(),
            volume: String::new(),
            sequence: None,
            format: None,
        }
    }

    pub fn label(library: &str, pool: &str, volume: &str, sequence: u32, written_at: &str) -> Self {
        Header {
            kind: Kind::Label,
            key: String::new(),
            len: 0,
            sha256: sha256_hex(b""),
            txn: String::new(),
            written_at: written_at.to_string(),
            library: library.to_string(),
            pool: pool.to_string(),
            volume: volume.to_string(),
            sequence: Some(sequence),
            format: Some(FORMAT),
        }
    }

    /// The header block: magic, length, JSON, zero padding.
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        let json = serde_json::to_vec(self).map_err(io::Error::other)?;
        if MAGIC.len() + 4 + json.len() > HEADER_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("record header of {} is {} bytes — more than a header block holds ({HEADER_LEN})", self.key, json.len()),
            ));
        }
        let mut b = Vec::with_capacity(HEADER_LEN);
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&(json.len() as u32).to_le_bytes());
        b.extend_from_slice(&json);
        b.resize(HEADER_LEN, 0);
        Ok(b)
    }

    /// Read a header block back; `InvalidData` for a block that is no
    /// record (a foreign tape, a torn header).
    pub fn decode(block: &[u8]) -> io::Result<Self> {
        let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_string());
        if block.len() < MAGIC.len() + 4 || &block[..MAGIC.len()] != MAGIC {
            return Err(bad("not an AO tape record (no AOTAPE01 magic)"));
        }
        let n = u32::from_le_bytes(block[8..12].try_into().unwrap()) as usize;
        let json = block.get(12..12 + n).ok_or_else(|| bad("torn record header"))?;
        serde_json::from_slice(json).map_err(|e| bad(&format!("record header: {e}")))
    }

}

/// `(object bytes, members)` of a commit payload written with a trailer.
pub fn split_commit(payload: &[u8]) -> io::Result<(Vec<u8>, Vec<Placement>)> {
    let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_string());
    if payload.len() < 8 {
        return Err(bad("commit trailer: too short"));
    }
    let n = u64::from_le_bytes(payload[payload.len() - 8..].try_into().unwrap()) as usize;
    let start = payload.len().checked_sub(8 + n).ok_or_else(|| bad("commit trailer: length past the payload"))?;
    let members: Vec<Placement> = serde_json::from_slice(&payload[start..payload.len() - 8]).map_err(|e| bad(&format!("commit trailer: {e}")))?;
    Ok((payload[..start].to_vec(), members))
}

/// A commit payload with its members as trailer.
pub fn join_commit(object: &[u8], members: &[Placement]) -> io::Result<Vec<u8>> {
    let json = serde_json::to_vec(members).map_err(io::Error::other)?;
    let mut out = Vec::with_capacity(object.len() + json.len() + 8);
    out.extend_from_slice(object);
    out.extend_from_slice(&json);
    out.extend_from_slice(&(json.len() as u64).to_le_bytes());
    Ok(out)
}

pub fn sha256_hex(b: &[u8]) -> String {
    let d = Sha256::digest(b);
    d.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_block_round_trips_and_a_foreign_block_is_refused() {
        let h = Header::object("packages/1/package-meta.msgpack", b"abc", "packages/1", "2026-10-25T00:00:00Z");
        let b = h.encode().unwrap();
        assert_eq!(b.len(), HEADER_LEN);
        assert_eq!(Header::decode(&b).unwrap(), h);
        assert_eq!(h.sha256, sha256_hex(b"abc"));
        assert!(Header::decode(&[0u8; HEADER_LEN]).is_err());
        assert!(Header::decode(b"AOTAPE01\xff\xff\x00\x00").is_err(), "torn");
    }

    #[test]
    fn a_commit_carries_its_member_list_as_trailer() {
        let m: Vec<Placement> = (0..200)
            .map(|i| Placement { key: format!("packages/1/containers/{i}/c-{i}.pacm.tar.zst"), volume: "A1".into(), file: i, len: 9, sha256: sha256_hex(b"x") })
            .collect();
        let p = join_commit(b"meta", &m).unwrap();
        let (obj, back) = split_commit(&p).unwrap();
        assert_eq!((obj.as_slice(), back), (&b"meta"[..], m));
    }
}
