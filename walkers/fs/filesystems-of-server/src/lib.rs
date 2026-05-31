//! `walker-filesystems-of-server` — enumerates the filesystems
//! (mounts) present on a server.
//!
//! Phase 2: the **local host**, parsed from `/proc/mounts`.
//! `Server.host` is not yet consulted — remote-host enumeration
//! needs a transport (SSH / agent) and is a follow-up.
#![forbid(unsafe_code)]

use futures::StreamExt;
use walkers_fs_core::{FilesystemEntry, ItemStream, Server, WalkError, Walker};

/// Walks a [`Server`], yielding its [`FilesystemEntry`] mounts.
#[derive(Debug, Default, Clone, Copy)]
pub struct FilesystemsOfServer;

impl Walker for FilesystemsOfServer {
    type Input = Server;
    type Item = FilesystemEntry;

    fn walk(&self, _input: Server) -> ItemStream<FilesystemEntry> {
        let items: Vec<Result<FilesystemEntry, WalkError>> =
            match std::fs::read_to_string("/proc/mounts") {
                Ok(content) => content.lines().filter_map(parse_mount_line).map(Ok).collect(),
                Err(e) => vec![Err(WalkError::Io(e.to_string()))],
            };
        futures::stream::iter(items).boxed()
    }
}

/// Parse one `/proc/mounts` line — `device mountpoint fstype opts 0 0`.
fn parse_mount_line(line: &str) -> Option<FilesystemEntry> {
    let mut f = line.split_whitespace();
    let _device = f.next()?;
    let mount_point = f.next()?;
    let fs_type = f.next()?;
    Some(FilesystemEntry {
        // /proc/mounts octal-escapes spaces as `\040`.
        mount_point: mount_point.replace("\\040", " ").into(),
        fs_type: fs_type.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn enumerates_local_mounts() {
        let items: Vec<_> = FilesystemsOfServer
            .walk(Server { host: "localhost".into() })
            .collect()
            .await;
        // A Linux host always has at least the root mount.
        assert!(!items.is_empty());
        assert!(items.iter().all(|r| r.is_ok()));
        assert!(items.iter().any(|r| matches!(r, Ok(fe) if fe.mount_point.as_os_str() == "/")));
    }
}
