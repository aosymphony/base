//! `walker-files-dtype-of-filesystem` — walks a filesystem and
//! yields directory entries (path + one of 7 `d_type`s + depth).
//! Stage 1 of the fs discover/extract pipeline.
//!
//! Before walking it acquires a **consistent view** of the filesystem
//! using the snapshot providers it was given via [`FilesDtypeOfFilesystem::with_providers`]
//! — tried in order, first that can snapshot wins, else the live
//! filesystem. Providers are **injected**, so this crate depends only on
//! the `foundation_snapshot` abstraction, never on a concrete snapshot
//! implementation (the zfs / btrfs / lvm / ro-lock / live providers live
//! in `snap` and are supplied by the composing layer). The view is held
//! for the whole walk and released when it completes.
//!
//! Honors [`WalkOptions`] — `exclude` substrings, `skip_hidden`,
//! `max_depth`, `one_filesystem` — applied at **descent time** via
//! `walkdir`'s `filter_entry`, so excluded / hidden subtrees are
//! pruned rather than walked then discarded.
//!
//! Traversal is `walkdir` on a `spawn_blocking` task feeding a
//! bounded channel — lazy and backpressure-aware.
#![forbid(unsafe_code)]

use foundation_snapshot::{SnapshotHandle, SnapshotProvider};
use futures::StreamExt;
use std::fs::FileType;
use std::path::{Path, PathBuf};
use walkers_fs_core::{Dtype, FileDtype, Filesystem, ItemStream, WalkError, Walker};

/// Descent options for the filesystem walk.
#[derive(Debug, Default, Clone)]
pub struct WalkOptions {
    /// Path substrings; an entry whose path contains any is skipped
    /// — and, if a directory, its whole subtree is not descended.
    pub exclude: Vec<String>,
    /// Skip dotfiles and dot-directories (and their subtrees).
    pub skip_hidden: bool,
    /// Maximum descent depth — the root is `0`. `None` = unlimited.
    pub max_depth: Option<usize>,
    /// Do not cross filesystem (mount-point) boundaries.
    pub one_filesystem: bool,
    /// Follow symbolic links during descent. Off by default —
    /// following them risks traversal loops.
    pub follow_symlinks: bool,
    /// Skip consistent-view acquisition (snapshot / RO-lock) and
    /// walk the live filesystem directly. Discovery sets this:
    /// asset identity must key on real paths, not snapshot paths.
    pub live_only: bool,
}

/// Walks a [`Filesystem`], yielding [`FileDtype`] entries.
///
/// Snapshot providers are injected via [`with_providers`](Self::with_providers)
/// rather than hardcoded, so this walker stays decoupled from any
/// concrete snapshot implementation. With none (the default), the walk
/// runs on the live filesystem.
#[derive(Clone)]
pub struct FilesDtypeOfFilesystem {
    pub options: WalkOptions,
    providers: std::sync::Arc<[Box<dyn SnapshotProvider>]>,
}

impl Default for FilesDtypeOfFilesystem {
    fn default() -> Self {
        Self {
            options: WalkOptions::default(),
            providers: std::sync::Arc::from(Vec::<Box<dyn SnapshotProvider>>::new()),
        }
    }
}

impl std::fmt::Debug for FilesDtypeOfFilesystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilesDtypeOfFilesystem")
            .field("options", &self.options)
            .field("provider_count", &self.providers.len())
            .finish()
    }
}

impl FilesDtypeOfFilesystem {
    /// A walker with default options — walk everything, live (no
    /// snapshot providers injected).
    pub fn new() -> Self {
        Self::default()
    }

    /// A walker with the given descent options.
    pub fn with_options(options: WalkOptions) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    /// Inject the snapshot providers to try (in order) for a consistent
    /// view before walking. Concrete providers (zfs / btrfs / lvm /
    /// ro-lock / live) live in the `snap` crates; the composing layer
    /// supplies them here so this walker depends only on the
    /// `foundation_snapshot` abstraction. With none, the walk runs on
    /// the live filesystem.
    pub fn with_providers(mut self, providers: Vec<Box<dyn SnapshotProvider>>) -> Self {
        self.providers = providers.into();
        self
    }
}

impl Walker for FilesDtypeOfFilesystem {
    type Input = Filesystem;
    type Item = FileDtype;

    fn walk(&self, input: Filesystem) -> ItemStream<FileDtype> {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<FileDtype, WalkError>>(1024);
        let opts = self.options.clone();
        let providers = self.providers.clone();
        tokio::task::spawn_blocking(move || {
            // Acquire the strongest available consistent view; the
            // handle is held for the whole walk and released (its
            // `Drop`) when this task ends. `live_only` skips it.
            let (walk_root, _view) = if opts.live_only {
                (input.mount_point.clone(), None)
            } else {
                acquire_consistent_view(&providers, &input.mount_point)
            };

            let mut wd = walkdir::WalkDir::new(&walk_root);
            if let Some(d) = opts.max_depth {
                wd = wd.max_depth(d);
            }
            if opts.one_filesystem {
                wd = wd.same_file_system(true);
            }
            wd = wd.follow_links(opts.follow_symlinks);
            let exclude = opts.exclude.clone();
            let skip_hidden = opts.skip_hidden;
            let iter = wd
                .into_iter()
                .filter_entry(move |e| keep_entry(e, &exclude, skip_hidden));

            for entry in iter {
                let item = match entry {
                    Ok(e) => Ok(FileDtype {
                        path: e.path().to_path_buf(),
                        dtype: dtype_of(e.file_type()),
                        depth: e.depth(),
                    }),
                    Err(e) => Err(WalkError::Io(e.to_string())),
                };
                if tx.blocking_send(item).is_err() {
                    break; // receiver dropped — stop walking
                }
            }
        });
        tokio_stream::wrappers::ReceiverStream::new(rx).boxed()
    }
}

/// Descent-time predicate for `walkdir::filter_entry`. Returning
/// `false` for a directory prunes its whole subtree; the walk root
/// (depth 0) is never pruned.
fn keep_entry(e: &walkdir::DirEntry, exclude: &[String], skip_hidden: bool) -> bool {
    if e.depth() == 0 {
        return true;
    }
    if skip_hidden {
        if let Some(name) = e.file_name().to_str() {
            if name.starts_with('.') {
                return false;
            }
        }
    }
    if !exclude.is_empty() {
        let p = e.path().to_string_lossy();
        if exclude.iter().any(|x| p.contains(x.as_str())) {
            return false;
        }
    }
    true
}

/// Acquire the strongest consistent view of `source` from the injected
/// `providers` (tried in order); falls back to the live `source` if none
/// can snapshot it.
fn acquire_consistent_view(
    providers: &[Box<dyn SnapshotProvider>],
    source: &Path,
) -> (PathBuf, Option<Box<dyn SnapshotHandle>>) {
    for p in providers {
        if p.can_snapshot(source) {
            if let Ok(handle) = p.create_snapshot(source) {
                let path = handle.path().to_path_buf();
                return (path, Some(handle));
            }
        }
    }
    (source.to_path_buf(), None)
}

/// Map a `std::fs::FileType` to one of the 7 POSIX `Dtype`s.
fn dtype_of(ft: FileType) -> Dtype {
    use std::os::unix::fs::FileTypeExt;
    if ft.is_dir() {
        Dtype::Dir
    } else if ft.is_symlink() {
        Dtype::Symlink
    } else if ft.is_file() {
        Dtype::Regular
    } else if ft.is_block_device() {
        Dtype::BlockDevice
    } else if ft.is_char_device() {
        Dtype::CharDevice
    } else if ft.is_fifo() {
        Dtype::Fifo
    } else if ft.is_socket() {
        Dtype::Socket
    } else {
        Dtype::Regular
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An injected provider whose snapshot path is what gets walked —
    /// proves the walker uses injected providers (decoupled from `snap`).
    #[tokio::test]
    async fn injected_provider_supplies_the_walk_root() {
        use foundation_snapshot::SnapshotError;

        // A "snapshot" dir with distinct content, in a DIFFERENT place
        // from the source the walker is asked to walk.
        let snapshot = tempfile::tempdir().unwrap();
        std::fs::write(snapshot.path().join("from-snapshot.txt"), b"x").unwrap();

        struct MockProvider(PathBuf);
        struct MockHandle(PathBuf);
        impl SnapshotHandle for MockHandle {
            fn path(&self) -> &Path {
                &self.0
            }
            fn provider_name(&self) -> &'static str {
                "mock"
            }
            fn snapshot_id(&self) -> &str {
                "mock-id"
            }
        }
        impl SnapshotProvider for MockProvider {
            fn name(&self) -> &'static str {
                "mock"
            }
            fn can_snapshot(&self, _source: &Path) -> bool {
                true
            }
            fn create_snapshot(
                &self,
                _source: &Path,
            ) -> Result<Box<dyn SnapshotHandle>, SnapshotError> {
                Ok(Box::new(MockHandle(self.0.clone())))
            }
        }

        // Source is an empty dir; the provider redirects the walk to the
        // snapshot dir (live_only defaults to false ⇒ providers run).
        let source = tempfile::tempdir().unwrap();
        let fs = Filesystem {
            mount_point: source.path().to_path_buf(),
        };
        let walker = FilesDtypeOfFilesystem::new()
            .with_providers(vec![Box::new(MockProvider(snapshot.path().to_path_buf()))]);
        let items: Vec<_> = walker.walk(fs).collect().await;

        // We see the SNAPSHOT's content, not the (empty) source.
        assert!(items
            .iter()
            .any(|r| matches!(r, Ok(fd) if fd.path.ends_with("from-snapshot.txt"))));
    }

    #[tokio::test]
    async fn walks_a_tempdir() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.txt"), b"x").unwrap();
        std::fs::create_dir(tmp.path().join("sub")).unwrap();

        let fs = Filesystem { mount_point: tmp.path().to_path_buf() };
        let items: Vec<_> = FilesDtypeOfFilesystem::new().walk(fs).collect().await;

        assert_eq!(items.len(), 3); // root + a.txt + sub
        assert!(items.iter().any(|r| matches!(r, Ok(fd) if fd.dtype == Dtype::Regular)));
        assert_eq!(items.iter().filter(|r| matches!(r, Ok(fd) if fd.dtype == Dtype::Dir)).count(), 2);
        assert!(items.iter().any(|r| matches!(r, Ok(fd) if fd.depth == 0)));
    }

    #[tokio::test]
    async fn skip_hidden_prunes_dotfiles_and_dotdirs() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("visible.txt"), b"x").unwrap();
        std::fs::write(tmp.path().join(".hidden"), b"x").unwrap();
        std::fs::create_dir(tmp.path().join(".git")).unwrap();
        std::fs::write(tmp.path().join(".git/config"), b"x").unwrap();

        let fs = Filesystem { mount_point: tmp.path().to_path_buf() };
        let opts = WalkOptions { skip_hidden: true, ..Default::default() };
        let items: Vec<_> = FilesDtypeOfFilesystem::with_options(opts).walk(fs).collect().await;

        // root + visible.txt only — .hidden / .git / .git/config pruned.
        assert_eq!(items.len(), 2);
        // no non-root entry has a dotfile / dot-directory name
        // (the tempdir root itself is `/tmp/.tmpXXXX` — exempt at depth 0).
        assert!(items.iter().all(|r| match r {
            Ok(fd) => {
                fd.depth == 0
                    || !fd
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().starts_with('.'))
                        .unwrap_or(false)
            }
            Err(_) => false,
        }));
    }

    #[tokio::test]
    async fn max_depth_limits_descent() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("a/b/c")).unwrap();

        let fs = Filesystem { mount_point: tmp.path().to_path_buf() };
        let opts = WalkOptions { max_depth: Some(1), ..Default::default() };
        let items: Vec<_> = FilesDtypeOfFilesystem::with_options(opts).walk(fs).collect().await;

        // depth 0 (root) + depth 1 (a) only.
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|r| matches!(r, Ok(fd) if fd.depth <= 1)));
    }

    #[tokio::test]
    async fn exclude_prunes_matching_subtrees() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("keep.txt"), b"x").unwrap();
        std::fs::create_dir(tmp.path().join("target")).unwrap();
        std::fs::write(tmp.path().join("target/build.o"), b"x").unwrap();

        let fs = Filesystem { mount_point: tmp.path().to_path_buf() };
        let opts = WalkOptions { exclude: vec!["target".into()], ..Default::default() };
        let items: Vec<_> = FilesDtypeOfFilesystem::with_options(opts).walk(fs).collect().await;

        // root + keep.txt only — the `target` subtree is pruned.
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|r| match r {
            Ok(fd) => !fd.path.to_string_lossy().contains("target"),
            Err(_) => false,
        }));
    }
}
