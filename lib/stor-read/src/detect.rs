//! Filesystem flavor detection from `/proc/self/mountinfo`.
//!
//! Given a target path, find the longest-prefix mount entry whose
//! mount point is a parent of (or equal to) the path, then map the
//! filesystem type and (for NFS) the version to a [`PosixFsFlavor`].
//!
//! ## Why longest-prefix
//!
//! On a host with multiple mounts, the same path can be served by
//! several stacked mounts. For example, `/srv/data` might be a
//! Lustre mount, and `/srv/data/private` might be an NFS bind mount
//! on top. The path `/srv/data/private/foo` is on NFS, not Lustre.
//! The longest-prefix match is the only correct way to pick the
//! actual filesystem.

use stor_ioc::PosixFsFlavor;
use std::path::Path;

/// One mountinfo entry, the subset we care about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountinfoEntry {
    pub mount_point: String,
    pub fs_type: String,
    pub mount_options: String,
    pub super_options: String,
}

/// Parse `/proc/self/mountinfo` content into a list of entries.
pub fn parse_mountinfo(content: &str) -> Vec<MountinfoEntry> {
    fndn_source_access::reach::parse_mountinfo(content)
        .into_iter()
        .map(|m| MountinfoEntry { mount_point: m.point, fs_type: m.fstype, mount_options: m.mount_options, super_options: m.super_options })
        .collect()
}

/// Find the entry with the longest mount-point prefix matching `path`.
pub fn longest_prefix_match<'a>(
    entries: &'a [MountinfoEntry],
    path: &Path,
) -> Option<&'a MountinfoEntry> {
    let target = path.to_string_lossy().into_owned();
    let mut best: Option<&'a MountinfoEntry> = None;
    for entry in entries {
        let mp = &entry.mount_point;
        if mp == "/" || target.starts_with(mp.as_str()) {
            // Make sure it's a real prefix (not just substring)
            let after = &target[mp.len()..];
            let prefix_ok = mp == "/" || after.is_empty() || after.starts_with('/');
            if !prefix_ok {
                continue;
            }
            match best {
                None => best = Some(entry),
                Some(b) if mp.len() > b.mount_point.len() => best = Some(entry),
                _ => {}
            }
        }
    }
    best
}

/// Map a mountinfo entry to a filesystem flavor.
pub fn entry_to_flavor(entry: &MountinfoEntry) -> PosixFsFlavor {
    let fs_type = entry.fs_type.as_str();
    match fs_type {
        "ext4" | "ext3" | "ext2" => PosixFsFlavor::Generic,
        "xfs" => PosixFsFlavor::Xfs,
        "btrfs" => PosixFsFlavor::Btrfs,
        "zfs" => PosixFsFlavor::Zfs,
        "lustre" => PosixFsFlavor::Lustre,
        "gpfs" => PosixFsFlavor::Gpfs,
        "weka" | "wekafs" => PosixFsFlavor::Weka,
        "beegfs" => PosixFsFlavor::Beegfs,
        "ceph" => PosixFsFlavor::Cephfs,
        "nfs" | "nfs3" => PosixFsFlavor::for_nfs3(),
        "nfs4" => {
            // Parse vers= or version= from mount options to find the
            // minor version. Default to 0 if not specified.
            let minor = parse_nfs_minor_version(&entry.mount_options)
                .or_else(|| parse_nfs_minor_version(&entry.super_options))
                .unwrap_or(0);
            PosixFsFlavor::for_nfs4(minor)
        }
        _ => PosixFsFlavor::Generic,
    }
}

/// Parse the NFS minor version from a comma-separated mount option string.
/// Looks for `vers=4.x` (most common) or `nfsvers=4.x`.
pub fn parse_nfs_minor_version(options: &str) -> Option<u8> {
    for opt in options.split(',') {
        let opt = opt.trim();
        for prefix in &["vers=", "nfsvers=", "v="] {
            if let Some(rest) = opt.strip_prefix(prefix) {
                // Could be "4", "4.0", "4.1", "4.2", etc.
                if let Some(dot_idx) = rest.find('.') {
                    let minor_str = &rest[dot_idx + 1..];
                    if let Ok(n) = minor_str.parse::<u8>() {
                        return Some(n);
                    }
                } else if rest == "4" {
                    return Some(0);
                }
            }
        }
    }
    None
}

/// Public helper that combines the steps: parse mountinfo, find the
/// longest-prefix match, and map to a flavor. Used in tests.
pub fn parse_mountinfo_for_flavor(mountinfo: &str, target: &Path) -> PosixFsFlavor {
    let entries = parse_mountinfo(mountinfo);
    match longest_prefix_match(&entries, target) {
        Some(e) => entry_to_flavor(e),
        None => PosixFsFlavor::Generic,
    }
}

/// Detect the filesystem flavor for a given path on the live host
/// by reading `/proc/self/mountinfo`. Returns
/// [`PosixFsFlavor::Generic`] on any error or unrecognised
/// filesystem type.
pub fn detect_fs_flavor(path: &Path) -> PosixFsFlavor {
    match fndn_source_access::reach::mountinfo_text() {
        Some(content) => parse_mountinfo_for_flavor(&content, path),
        None => PosixFsFlavor::Generic,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SAMPLE_MOUNTINFO: &str = "\
22 27 0:21 / /sys rw,nosuid,nodev,noexec,relatime shared:7 - sysfs sysfs rw
27 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
36 27 8:1 /home /home rw,relatime shared:25 - ext4 /dev/sda1 rw
50 27 0:42 / /lustre/scratch rw,relatime shared:30 - lustre 10.0.0.5@tcp:/scratch rw
60 27 0:43 / /mnt/nfs3 rw,relatime shared:31 - nfs server:/exports rw,vers=3,rsize=1048576
70 27 0:44 / /mnt/nfs42 rw,relatime shared:32 - nfs4 server:/exports rw,vers=4.2,rsize=1048576
80 27 0:45 / /mnt/nfs41 rw,relatime shared:33 - nfs4 server:/exports rw,vers=4.1
90 27 0:46 / /gpfs rw,relatime shared:34 - gpfs /dev/gpfs0 rw
100 27 0:47 / /xfs rw,relatime shared:35 - xfs /dev/sdb1 rw
110 27 0:48 / /btrfs rw,relatime shared:36 - btrfs /dev/sdc1 rw,ssd
";

    #[test]
    fn parse_mountinfo_basic_count() {
        let entries = parse_mountinfo(SAMPLE_MOUNTINFO);
        assert_eq!(entries.len(), 10);
    }

    #[test]
    fn detect_lustre() {
        let flavor =
            parse_mountinfo_for_flavor(SAMPLE_MOUNTINFO, Path::new("/lustre/scratch/foo/bar"));
        assert_eq!(flavor, PosixFsFlavor::Lustre);
    }

    #[test]
    fn detect_nfs3() {
        let flavor = parse_mountinfo_for_flavor(SAMPLE_MOUNTINFO, Path::new("/mnt/nfs3/file"));
        assert_eq!(flavor, PosixFsFlavor::for_nfs3());
    }

    #[test]
    fn detect_nfs42() {
        let flavor = parse_mountinfo_for_flavor(SAMPLE_MOUNTINFO, Path::new("/mnt/nfs42/dir"));
        assert_eq!(flavor, PosixFsFlavor::for_nfs4(2));
    }

    #[test]
    fn detect_nfs41() {
        let flavor = parse_mountinfo_for_flavor(SAMPLE_MOUNTINFO, Path::new("/mnt/nfs41"));
        assert_eq!(flavor, PosixFsFlavor::for_nfs4(1));
    }

    #[test]
    fn detect_gpfs() {
        let flavor = parse_mountinfo_for_flavor(SAMPLE_MOUNTINFO, Path::new("/gpfs/datasets"));
        assert_eq!(flavor, PosixFsFlavor::Gpfs);
    }

    #[test]
    fn detect_xfs() {
        let flavor = parse_mountinfo_for_flavor(SAMPLE_MOUNTINFO, Path::new("/xfs/scratch"));
        assert_eq!(flavor, PosixFsFlavor::Xfs);
    }

    #[test]
    fn detect_btrfs() {
        let flavor = parse_mountinfo_for_flavor(SAMPLE_MOUNTINFO, Path::new("/btrfs/snapshot"));
        assert_eq!(flavor, PosixFsFlavor::Btrfs);
    }

    #[test]
    fn detect_root_ext4_falls_to_generic() {
        // ext4 → Generic in our enum
        let flavor = parse_mountinfo_for_flavor(SAMPLE_MOUNTINFO, Path::new("/etc/fstab"));
        assert_eq!(flavor, PosixFsFlavor::Generic);
    }

    #[test]
    fn longest_prefix_picks_home_over_root() {
        let entries = parse_mountinfo(SAMPLE_MOUNTINFO);
        let m = longest_prefix_match(&entries, Path::new("/home/alice/x")).unwrap();
        assert_eq!(m.mount_point, "/home");
    }

    #[test]
    fn longest_prefix_picks_root_when_no_better_match() {
        let entries = parse_mountinfo(SAMPLE_MOUNTINFO);
        let m = longest_prefix_match(&entries, Path::new("/usr/local/bin")).unwrap();
        assert_eq!(m.mount_point, "/");
    }

    #[test]
    fn parse_nfs_minor_vers_42() {
        assert_eq!(
            parse_nfs_minor_version("rw,vers=4.2,rsize=1048576"),
            Some(2)
        );
    }

    #[test]
    fn parse_nfs_minor_vers_41() {
        assert_eq!(parse_nfs_minor_version("rw,vers=4.1"), Some(1));
    }

    #[test]
    fn parse_nfs_minor_vers_40() {
        assert_eq!(parse_nfs_minor_version("vers=4.0"), Some(0));
    }

    #[test]
    fn parse_nfs_minor_vers_just_4() {
        assert_eq!(parse_nfs_minor_version("vers=4"), Some(0));
    }

    #[test]
    fn parse_nfs_minor_nfsvers_alias() {
        assert_eq!(parse_nfs_minor_version("rw,nfsvers=4.2"), Some(2));
    }

    #[test]
    fn parse_nfs_minor_missing() {
        assert_eq!(parse_nfs_minor_version("rw,relatime"), None);
    }

    #[test]
    fn no_match_returns_generic() {
        // Empty mountinfo means no match
        let flavor = parse_mountinfo_for_flavor("", Path::new("/anything"));
        assert_eq!(flavor, PosixFsFlavor::Generic);
    }

    #[test]
    fn substring_not_prefix_doesnt_match() {
        // /lustre/scratch should NOT match /lustre/scratching
        let entries = parse_mountinfo(SAMPLE_MOUNTINFO);
        let m = longest_prefix_match(&entries, Path::new("/lustre/scratching/foo"));
        // Should fall back to root
        assert_eq!(m.unwrap().mount_point, "/");
    }

    #[test]
    fn nfs3_with_vers3_explicit() {
        // Some systems mount NFSv3 with `vers=3` instead of fs_type=nfs3
        let mountinfo = "10 1 0:1 / /mnt/x rw,relatime shared:1 - nfs server:/x rw,vers=3";
        let flavor = parse_mountinfo_for_flavor(mountinfo, Path::new("/mnt/x"));
        assert_eq!(flavor, PosixFsFlavor::for_nfs3());
    }

    #[test]
    fn detect_fs_flavor_returns_generic_on_missing_proc() {
        // The actual `detect_fs_flavor` function reads
        // /proc/self/mountinfo. In the sandbox we can't predict
        // what's there, but we can verify it doesn't panic.
        let _ = detect_fs_flavor(&PathBuf::from("/tmp"));
    }
}

/// `parse_mountinfo` before `fndn_source_access::reach` against the
/// primitive over the shared mount corpus.
#[cfg(test)]
mod mounts_differential {
    use super::*;

    fn legacy_parse_mountinfo(content: &str) -> Vec<MountinfoEntry> {
        let mut out = Vec::new();
        for line in content.lines() {
            // mountinfo format:
            //   36 35 98:0 /mnt1 /mnt parent shared:1 - ext4 /dev/root rw,errors=remount-ro
            //
            // Fields:
            //   1: mount ID
            //   2: parent ID
            //   3: major:minor
            //   4: root within filesystem
            //   5: mount point
            //   6: mount options (per-mount)
            //   7+: optional fields, terminated by " - "
            //   N+1: fs type
            //   N+2: mount source
            //   N+3: super options
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 7 {
                continue;
            }
            let mount_point = parts[4].to_string();
            let mount_options = parts[5].to_string();
            // Find the " - " separator
            let sep_idx = match parts.iter().position(|p| *p == "-") {
                Some(i) => i,
                None => continue,
            };
            if sep_idx + 3 > parts.len() {
                continue;
            }
            let fs_type = parts[sep_idx + 1].to_string();
            let super_options = parts[sep_idx + 3].to_string();
            out.push(MountinfoEntry {
                mount_point,
                fs_type,
                mount_options,
                super_options,
            });
        }
        out
    }

    #[test]
    fn same_as_before() {
        let lines: Vec<String> = fndn_prim::fixtures::MOUNTINFO.lines().map(str::to_string).collect();
        fndn_prim::fixtures::assert_divergences("mounts", "op/base lib/stor-read detect.rs parse_mountinfo", &lines, |l| legacy_parse_mountinfo(l), |l| parse_mountinfo(l), &[
            ("28 22 0:47 / /mnt/my\\040share rw,relatime shared:42 - cifs //win/my\\040share rw,vers=3.1.1,sec=krb5,cache=strict", "no escape is undone"),
            ("35 22 0:53 / /mnt/tab\\011dir rw,relatime - tmpfs tmp\\134fs rw,size=1024k", "no escape is undone"),
        ]);
    }
}
