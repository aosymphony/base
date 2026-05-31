//! # walkers-fs-core — the `Walker` contract for the `fs` walker family.
//!
//! A [`Walker`] is one composable stage of an enumeration pipeline:
//! `Input -> Stream<Item>`. **Source** walkers take a target (a
//! [`Filesystem`], [`Server`], [`Storage`], [`ObjectStorage`]);
//! **enrichment** walkers take the upstream [`ItemStream`] as input.
//!
//! `dsc` and `etr` are *compositions* of these stages, e.g.:
//!
//! ```text
//! dsc.discover(filesystem) = walker-files-dtype-of-filesystem
//!                          | walker-files-metadata-of-files-dtype
//! etr.extract(filesystem)  = walker-files-dtype-of-filesystem
//!                          | walker-files-content-of-files-dtype
//! ```
//!
//! The trait is uniformly async (`Stream`-based) — a cheap serial
//! walker just emits a plain stream; walkers that fan out drive
//! their stream with `buffer_unordered`. One trait → stages chain
//! without sync/async bridging.
#![forbid(unsafe_code)]

use futures::Stream;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::pin::Pin;
use thiserror::Error;
use tokio::io::AsyncRead;
use walkers_fs_acl::Acl;
use walkers_fs_fsmeta::FsSpecific;

/// A boxed, owned item stream — what every walker yields, and the
/// `Input` type of enrichment walkers (the carrier between stages).
pub type ItemStream<T> = Pin<Box<dyn Stream<Item = Result<T, WalkError>> + Send>>;

/// One stage of an enumeration pipeline: `Input -> Stream<Item>`.
///
/// For a **source** walker `Input` is a target ([`Filesystem`], …);
/// for an **enrichment** walker `Input` is an [`ItemStream`] of the
/// upstream stage's items.
pub trait Walker {
    /// A target (source walkers) or an upstream `ItemStream`
    /// (enrichment walkers).
    type Input;
    /// What this stage yields.
    type Item;
    /// Run the stage.
    fn walk(&self, input: Self::Input) -> ItemStream<Self::Item>;
}

/// The 7 POSIX directory-entry types (`d_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dtype {
    Regular,
    Dir,
    Symlink,
    BlockDevice,
    CharDevice,
    Fifo,
    Socket,
}

// ─── targets — the `Input` of source walkers ────────────────────

/// A server / host to enumerate filesystems on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Server {
    pub host: String,
}

/// A storage array / appliance to enumerate filesystems on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Storage {
    pub id: String,
}

/// A mounted filesystem to enumerate files on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Filesystem {
    pub mount_point: PathBuf,
}

/// An object-storage endpoint + bucket to enumerate objects on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectStorage {
    pub endpoint: String,
    pub bucket: String,
}

// ─── items — stage outputs ──────────────────────────────────────

/// A discovered filesystem — output of the server / storage walkers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilesystemEntry {
    pub mount_point: PathBuf,
    pub fs_type: String,
}

/// A directory entry: path + `d_type` + depth. Output of the
/// readdir walker; `stat` is deliberately *not* done at this stage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileDtype {
    pub path: PathBuf,
    pub dtype: Dtype,
    /// Depth below the walk root — the root itself is `0`.
    pub depth: usize,
}

/// A file entry enriched with full `stat` + extended-attribute
/// metadata — output of the metadata walker; this is what `dsc`
/// discovers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileMetadata {
    pub entry: FileDtype,
    // ── POSIX `stat` baseline ──
    pub size: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub nlink: u64,
    pub dev: u64,
    pub inode: u64,
    pub accessed_unix: i64,
    pub modified_unix: i64,
    /// ctime — inode change time.
    pub changed_unix: i64,
    /// btime — creation / birth time, when the filesystem records
    /// it (`statx`-backed). `None` when unsupported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_unix: Option<i64>,
    /// Symlink target — set only when `entry.dtype` is `Symlink`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symlink_target: Option<String>,
    /// Raw extended attributes (name → value).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub xattrs: BTreeMap<String, Vec<u8>>,
    /// Access-control lists — POSIX / NFSv4 / NT, whichever model the
    /// filesystem exposes. Empty when the file carries only mode bits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acls: Vec<Acl>,
    /// Filesystem-specific per-file metadata — parallel-fs layout /
    /// pool / stats, when the filesystem exposes it via xattrs
    /// (Lustre, CephFS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs_specific: Option<FsSpecific>,
    /// Linux file capabilities — parsed from `security.capability`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<FileCapabilities>,
    /// SELinux context — from the `security.selinux` xattr.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selinux_context: Option<String>,
}

/// Parsed `security.capability` xattr — Linux file capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileCapabilities {
    pub version: u8,
    pub permitted: u64,
    pub inheritable: u64,
    pub effective: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rootid: Option<u32>,
}

impl FileCapabilities {
    /// Parse a `security.capability` xattr value. Returns `None`
    /// when the format is unrecognised.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 4 {
            return None;
        }
        let magic_etc = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let version = ((magic_etc >> 24) & 0xff) as u8;
        let effective = (magic_etc & 0x000001) != 0;
        match version {
            1 if bytes.len() >= 12 => {
                let permitted =
                    u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as u64;
                let inheritable =
                    u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as u64;
                Some(Self { version, permitted, inheritable, effective, rootid: None })
            }
            2 if bytes.len() >= 20 => {
                let p_lo = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as u64;
                let i_lo = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as u64;
                let p_hi = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as u64;
                let i_hi = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as u64;
                Some(Self {
                    version,
                    permitted: p_lo | (p_hi << 32),
                    inheritable: i_lo | (i_hi << 32),
                    effective,
                    rootid: None,
                })
            }
            3 if bytes.len() >= 24 => {
                let p_lo = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as u64;
                let i_lo = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as u64;
                let p_hi = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as u64;
                let i_hi = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as u64;
                let rootid = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
                Some(Self {
                    version,
                    permitted: p_lo | (p_hi << 32),
                    inheritable: i_lo | (i_hi << 32),
                    effective,
                    rootid: Some(rootid),
                })
            }
            _ => None,
        }
    }
}

/// A file entry enriched with its content, buffered inline — output
/// of the buffered content walker. Simple and `Serialize`-able, but
/// holds the whole file in memory; use [`FileContentStream`] when
/// extracting filesystems with large files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileContent {
    pub entry: FileDtype,
    pub content: Vec<u8>,
}

/// A boxed, owned async reader — the carrier for streamed file
/// content. `Pin<Box<_>>` is always `Unpin`, so a consumer can
/// drive it with `AsyncReadExt` directly.
pub type ContentReader = Pin<Box<dyn AsyncRead + Send>>;

/// A file entry paired with an open async reader over its content —
/// output of the *streaming* content walker. Unlike [`FileContent`]
/// it never buffers the whole file; the consumer drains `reader` to
/// copy bytes straight to its destination. It carries a live handle,
/// so it is neither `Serialize` nor `Clone`.
pub struct FileContentStream {
    pub entry: FileDtype,
    /// File size in bytes at open time — lets the consumer report
    /// progress or pre-size its destination.
    pub size: u64,
    /// Open reader positioned at the start of the file. An empty
    /// reader (yields zero bytes) for non-regular `d_type`s.
    pub reader: ContentReader,
}

impl std::fmt::Debug for FileContentStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileContentStream")
            .field("entry", &self.entry)
            .field("size", &self.size)
            .field("reader", &"<dyn AsyncRead>")
            .finish()
    }
}

#[cfg(test)]
mod parser_tests {
    use super::*;

    #[test]
    fn parse_capability_v2() {
        let bytes: Vec<u8> = vec![
            0x01, 0x00, 0x00, 0x02, // magic: effective=1, version=2
            0xff, 0x00, 0x00, 0x00, // permitted lo
            0x00, 0x00, 0x00, 0x00, // inheritable lo
            0x00, 0x00, 0x00, 0x00, // permitted hi
            0x00, 0x00, 0x00, 0x00, // inheritable hi
        ];
        let caps = FileCapabilities::parse(&bytes).expect("v2 parse");
        assert_eq!(caps.version, 2);
        assert!(caps.effective);
        assert_eq!(caps.permitted, 0xff);
        assert_eq!(caps.inheritable, 0);
    }

    #[test]
    fn parse_capability_rejects_short() {
        assert!(FileCapabilities::parse(&[0x00, 0x00]).is_none());
    }
}

/// An object-storage object — output of the object-storage walker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectEntry {
    pub key: String,
    pub size: u64,
    pub last_modified_unix: i64,
}

/// Failure of a walk stage.
#[derive(Debug, Error)]
pub enum WalkError {
    #[error("not yet implemented")]
    NotImplemented,
    #[error("I/O error: {0}")]
    Io(String),
    #[error("backend error: {0}")]
    Backend(String),
}
