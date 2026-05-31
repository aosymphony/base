//! `walker-files-metadata-of-files-dtype` — the `stat` + xattr pass:
//! consumes directory entries and yields them enriched with full
//! POSIX metadata, extended attributes, ACLs (POSIX / NFSv4 / NT),
//! filesystem-specific metadata (Lustre / CephFS), Linux file
//! capabilities and SELinux context. This is `dsc`'s discover stage
//! for the fs path.
//!
//! An enrichment walker — `Input` is the upstream `ItemStream`.
//! Per-entry extraction (`lstat` + xattr syscalls) is synchronous,
//! so it runs on `spawn_blocking`; entries fan out concurrently via
//! `buffer_unordered`.
//!
//! Extended attributes are read with the safe `xattr` crate so the
//! crate keeps `#![forbid(unsafe_code)]` — `dsc/lib/systems/fs/fs`
//! did the equivalent with raw `libc::llistxattr`/`lgetxattr`.
//! `with_xattrs(false)` skips the xattr syscalls entirely — a plain
//! `stat` pass.
#![forbid(unsafe_code)]

use futures::StreamExt;
use std::collections::BTreeMap;
use std::path::Path;
use walkers_fs_acl::{nt::SecurityDescriptor, parse_nfs4_acl, parse_posix_acl, Acl, PosixAcl};
use walkers_fs_fsmeta::{ceph, lustre, FsSpecific};
use walkers_fs_core::{
    Dtype, FileCapabilities, FileDtype, FileMetadata, ItemStream, WalkError, Walker,
};

/// Per-entry extraction concurrency when not set explicitly.
const DEFAULT_CONCURRENCY: usize = 64;

/// Enriches [`FileDtype`] entries with [`FileMetadata`].
#[derive(Debug, Clone, Copy)]
pub struct FilesMetadataOfFilesDtype {
    read_xattrs: bool,
    concurrency: usize,
}

impl Default for FilesMetadataOfFilesDtype {
    fn default() -> Self {
        Self {
            read_xattrs: true,
            concurrency: DEFAULT_CONCURRENCY,
        }
    }
}

impl FilesMetadataOfFilesDtype {
    /// A walker with defaults — reads xattrs, default concurrency.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set whether extended attributes — and the POSIX ACLs, Linux
    /// capabilities and SELinux context parsed from them — are read.
    /// `false` skips the xattr syscalls: a plain `stat` pass.
    pub fn with_xattrs(mut self, read_xattrs: bool) -> Self {
        self.read_xattrs = read_xattrs;
        self
    }

    /// Set how many per-entry extractions run concurrently. Clamped
    /// to at least 1.
    pub fn with_concurrency(mut self, concurrency: usize) -> Self {
        self.concurrency = concurrency.max(1);
        self
    }
}

impl Walker for FilesMetadataOfFilesDtype {
    type Input = ItemStream<FileDtype>;
    type Item = FileMetadata;

    fn walk(&self, input: ItemStream<FileDtype>) -> ItemStream<FileMetadata> {
        let read_xattrs = self.read_xattrs;
        input
            .map(move |res| async move {
                let fd = res?;
                tokio::task::spawn_blocking(move || extract(fd, read_xattrs))
                    .await
                    .map_err(|e| WalkError::Backend(format!("join: {e}")))?
            })
            .buffer_unordered(self.concurrency)
            .boxed()
    }
}

/// Extract full metadata for one entry — `lstat` (never follows the
/// link) plus, when `read_xattrs`, extended attributes and the
/// ACLs / capabilities / SELinux context parsed out of them.
fn extract(fd: FileDtype, read_xattrs: bool) -> Result<FileMetadata, WalkError> {
    use std::os::unix::fs::MetadataExt;

    let md = std::fs::symlink_metadata(&fd.path).map_err(|e| WalkError::Io(e.to_string()))?;

    let symlink_target = if fd.dtype == Dtype::Symlink {
        std::fs::read_link(&fd.path)
            .ok()
            .map(|t| t.to_string_lossy().into_owned())
    } else {
        None
    };

    // btime — `Metadata::created()` is statx-backed on Linux and
    // returns Err when the filesystem doesn't record birth time.
    let created_unix = md
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);

    let xattrs = if read_xattrs {
        collect_xattrs(&fd.path)
    } else {
        BTreeMap::new()
    };
    let acls = collect_acls(&xattrs);
    let fs_specific = if read_xattrs {
        collect_fs_specific(&fd.path, fd.dtype, &xattrs)
    } else {
        None
    };
    let capabilities = xattrs
        .get("security.capability")
        .and_then(|b| FileCapabilities::parse(b));
    let selinux_context = xattrs.get("security.selinux").and_then(|b| {
        std::str::from_utf8(b)
            .ok()
            .map(|s| s.trim_end_matches('\0').to_string())
            .filter(|s| !s.is_empty())
    });

    Ok(FileMetadata {
        entry: fd,
        size: md.size(),
        mode: md.mode(),
        uid: md.uid(),
        gid: md.gid(),
        nlink: md.nlink(),
        dev: md.dev(),
        inode: md.ino(),
        accessed_unix: md.atime(),
        modified_unix: md.mtime(),
        changed_unix: md.ctime(),
        created_unix,
        symlink_target,
        xattrs,
        acls,
        fs_specific,
        capabilities,
        selinux_context,
    })
}

/// Detect filesystem-specific per-file metadata. Lustre's LOV EA is
/// an ordinary (listable) xattr already in `xattrs`; CephFS exposes
/// its metadata through *virtual* xattrs that `listxattr` does not
/// enumerate, so those are probed by explicit name.
fn collect_fs_specific(
    path: &Path,
    dtype: Dtype,
    xattrs: &BTreeMap<String, Vec<u8>>,
) -> Option<FsSpecific> {
    for name in ["trusted.lov", "lustre.lov"] {
        if let Some(layout) = xattrs.get(name).and_then(|b| lustre::parse_lov_ea(b)) {
            return Some(FsSpecific::Lustre(layout));
        }
    }
    let ceph = probe_ceph(path, dtype);
    if !ceph.is_empty() {
        return Some(FsSpecific::Ceph(ceph));
    }
    None
}

/// Probe the CephFS virtual xattrs of one entry. The layout xattr is
/// the gate — absent ⇒ not CephFS ⇒ skip the rest (one syscall).
/// Recursive stats and quota are directory-only.
fn probe_ceph(path: &Path, dtype: Dtype) -> ceph::CephMeta {
    let get = |name: &str| -> Option<String> {
        xattr::get(path, name)
            .ok()
            .flatten()
            .and_then(|b| String::from_utf8(b).ok())
    };
    let is_dir = dtype == Dtype::Dir;
    let layout_xattr = if is_dir { "ceph.dir.layout" } else { "ceph.file.layout" };
    let Some(layout_str) = get(layout_xattr) else {
        return ceph::CephMeta::default();
    };
    let layout = ceph::parse_ceph_layout(&layout_str);

    let (recursive, quota) = if is_dir {
        let num = |name: &str| get(name).and_then(|s| s.trim().parse::<u64>().ok());
        let recursive = match (
            num("ceph.dir.rbytes"),
            num("ceph.dir.rfiles"),
            num("ceph.dir.rsubdirs"),
        ) {
            (Some(bytes), Some(files), Some(subdirs)) => {
                Some(ceph::CephRecursive { bytes, files, subdirs })
            }
            _ => None,
        };
        let quota = match (
            num("ceph.quota.max_bytes"),
            num("ceph.quota.max_files"),
        ) {
            (Some(max_bytes), Some(max_files)) => {
                Some(ceph::CephQuota { max_bytes, max_files })
            }
            _ => None,
        };
        (recursive, quota)
    } else {
        (None, None)
    };

    ceph::CephMeta { layout, recursive, quota }
}

/// Build the unified ACL list from the entry's xattrs — POSIX
/// (`system.posix_acl_*`), NFSv4 (`system.nfs4_acl`) and NT
/// (`system.cifs_acl` / `system.ntfs_acl` / `security.NTACL`).
fn collect_acls(xattrs: &BTreeMap<String, Vec<u8>>) -> Vec<Acl> {
    let mut acls = Vec::new();

    let posix_access = xattrs
        .get("system.posix_acl_access")
        .and_then(|b| parse_posix_acl(b));
    let posix_default = xattrs
        .get("system.posix_acl_default")
        .and_then(|b| parse_posix_acl(b));
    if posix_access.is_some() || posix_default.is_some() {
        acls.push(Acl::Posix(PosixAcl {
            access: posix_access.unwrap_or_default(),
            default: posix_default.unwrap_or_default(),
        }));
    }

    if let Some(nfs4) = xattrs.get("system.nfs4_acl").and_then(|b| parse_nfs4_acl(b)) {
        acls.push(Acl::Nfs4(nfs4));
    }

    // The NT security-descriptor format appears under three xattr
    // names depending on the mount (Samba vfs_acl_xattr / CIFS /
    // NTFS); take the first that parses.
    for name in ["security.NTACL", "system.cifs_acl", "system.ntfs_acl"] {
        if let Some(sd) = xattrs.get(name).and_then(|b| SecurityDescriptor::parse(b)) {
            acls.push(Acl::Nt(sd));
            break;
        }
    }

    acls
}

/// List + read every extended attribute of `path`. Attributes the
/// caller lacks permission to read are quietly skipped, and a
/// filesystem with no xattr support yields an empty map.
fn collect_xattrs(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    if let Ok(names) = xattr::list(path) {
        for name in names {
            if let Ok(Some(val)) = xattr::get(path, &name) {
                out.insert(name.to_string_lossy().into_owned(), val);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stats_a_real_file() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("a.txt");
        std::fs::write(&p, b"hello").unwrap();

        let input: ItemStream<FileDtype> = futures::stream::iter(vec![Ok(FileDtype {
            path: p,
            dtype: Dtype::Regular,
            depth: 1,
        })])
        .boxed();

        let out: Vec<_> = FilesMetadataOfFilesDtype::new().walk(input).collect().await;
        assert_eq!(out.len(), 1);
        let md = out[0].as_ref().unwrap();
        assert_eq!(md.size, 5);
        assert!(md.inode > 0);
        assert!(md.nlink >= 1);
        assert!(md.modified_unix > 0);
        // A plain tempfile is neither Lustre nor CephFS.
        assert!(md.fs_specific.is_none());
    }

    #[tokio::test]
    async fn resolves_symlink_target() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target.txt");
        std::fs::write(&target, b"x").unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let input: ItemStream<FileDtype> = futures::stream::iter(vec![Ok(FileDtype {
            path: link,
            dtype: Dtype::Symlink,
            depth: 1,
        })])
        .boxed();

        let out: Vec<_> = FilesMetadataOfFilesDtype::new().walk(input).collect().await;
        let md = out[0].as_ref().unwrap();
        assert!(md.symlink_target.as_deref().unwrap().contains("target.txt"));
    }

    #[tokio::test]
    async fn without_xattrs_skips_extraction() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("a.txt");
        std::fs::write(&p, b"hello").unwrap();

        let input: ItemStream<FileDtype> = futures::stream::iter(vec![Ok(FileDtype {
            path: p,
            dtype: Dtype::Regular,
            depth: 1,
        })])
        .boxed();

        let out: Vec<_> = FilesMetadataOfFilesDtype::new()
            .with_xattrs(false)
            .walk(input)
            .collect()
            .await;
        let md = out[0].as_ref().unwrap();
        assert!(md.xattrs.is_empty());
        assert!(md.acls.is_empty());
        assert_eq!(md.size, 5);
    }
}
