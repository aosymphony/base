//! # XDG-aware path resolution
//!
//! Helpers each CLI uses to resolve file-backend paths (the
//! `Backend::File / Sqlite / Redb / RocksDb` variants and their
//! per-package XDG defaults) consistently.
//!
//! ## XDG Base Directory specification (summarised)
//!
//! - `$XDG_CONFIG_HOME` (default: `$HOME/.config`) — user-specific
//!   configuration files.
//! - `$XDG_DATA_HOME`   (default: `$HOME/.local/share`) — user-
//!   specific data files (state that survives reboots).
//! - `$XDG_CACHE_HOME`  (default: `$HOME/.cache`) — user-specific
//!   cache (regenerable, may be deleted).
//!
//! AO platform convention:
//!
//! - **Config-style stores** (policy YAMLs, plan YAMLs, profile
//!   manifests, dashboards) → `$XDG_CONFIG_HOME/aomation/<package>/<sub>`
//! - **Data-style stores** (asset graphs, PACM packages, KV files)
//!   → `$XDG_DATA_HOME/aomation/<package>/<sub>` would be more
//!   correct per the spec, but the current AO convention is to put
//!   data under `$XDG_CONFIG_HOME` too. This module preserves
//!   that convention; if the policy changes, [`xdg_data_path`] is
//!   ready for the future.
//!
//! ## What this module IS
//!
//! - [`xdg_config_path(package, sub)`] — resolves
//!   `$XDG_CONFIG_HOME/aomation/<package>/<sub>` (or the spec'd
//!   fallback `$HOME/.config/...`).
//! - [`xdg_data_path(package, sub)`] — resolves
//!   `$XDG_DATA_HOME/aomation/<package>/<sub>` (or the spec'd
//!   fallback `$HOME/.local/share/...`).
//! - [`resolve_backend_path(backend, package, sub)`] — given an
//!   already-resolved [`Backend`] config value, fills in any
//!   relative path with the package-XDG default. Idempotent:
//!   absolute paths pass through unchanged.
//!
//! ## What this module is NOT
//!
//! - Not a directory creator. The helpers return `PathBuf` —
//!   callers are responsible for `std::fs::create_dir_all` when
//!   they're ready to write.
//! - Not a Windows-specific resolver. XDG is the spec; Windows
//!   gets the same `$HOME/.config/...` fallback shape (this
//!   matches what `directories-rs` does for cross-platform
//!   AppData).

use crate::{Backend, PackageId};
use std::path::PathBuf;
#[cfg(test)]
use std::path::Path;

/// Resolve the XDG-config-home directory for a given package and
/// optional sub-path. Returns
/// `$XDG_CONFIG_HOME/aomation/<package>/<sub>` when set; falls back
/// to `$HOME/.config/aomation/<package>/<sub>`; final fallback is
/// `./aomation/<package>/<sub>` (CWD-relative — for environments
/// without HOME, mostly tests).
///
/// `package` is rendered as the snake_case form of the variant
/// (e.g. `PackageId::Prot` → "prot").
///
/// Examples
///
/// ```
/// # use base_persistence::{PackageId, xdg::xdg_config_path};
/// // $XDG_CONFIG_HOME=/home/op/.config + Prot + "policies"
/// // → /home/op/.config/aomation/prot/policies
/// let p = xdg_config_path(PackageId::Prot, Some("policies"));
/// # let _ = p;
/// ```
pub fn xdg_config_path(package: PackageId, sub: Option<&str>) -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    let mut p = base.join("aomation").join(package_dir(package));
    if let Some(s) = sub {
        p = p.join(s);
    }
    p
}

/// Resolve the XDG-data-home directory for a given package and
/// optional sub-path. Returns
/// `$XDG_DATA_HOME/aomation/<package>/<sub>` when set; falls back
/// to `$HOME/.local/share/aomation/<package>/<sub>`; final fallback
/// is `./aomation/<package>/<sub>` (CWD-relative).
///
/// Use for stateful data that survives reboots (KV files, asset
/// stores, PACM packages) per the strict XDG spec. The current AO
/// convention puts most stores under `$XDG_CONFIG_HOME` instead;
/// this helper exists for when that convention is revisited.
pub fn xdg_data_path(package: PackageId, sub: Option<&str>) -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("."));
    let mut p = base.join("aomation").join(package_dir(package));
    if let Some(s) = sub {
        p = p.join(s);
    }
    p
}

/// Resolve a [`Backend`] config value's path field — for the four
/// path-bearing variants (`File`, `Sqlite`, `Redb`, `RocksDb`) —
/// against the given package's XDG default if the operator-supplied
/// path is empty or relative.
///
/// Behaviour per variant:
///
/// - `Backend::File { path }` — if `path` is empty or relative,
///   substitute `xdg_config_path(package, sub)`. Absolute paths
///   pass through unchanged.
/// - `Backend::Sqlite / Redb / RocksDb` — same shape.
/// - All other variants pass through unchanged (no path field).
///
/// Returns a new [`Backend`] (the function does not mutate).
pub fn resolve_backend_path(backend: Backend, package: PackageId, sub: Option<&str>) -> Backend {
    fn resolve_one(p: PathBuf, package: PackageId, sub: Option<&str>) -> PathBuf {
        if p.as_os_str().is_empty() || !p.is_absolute() {
            xdg_config_path(package, sub)
        } else {
            p
        }
    }
    match backend {
        Backend::File { path } => Backend::File { path: resolve_one(path, package, sub) },
        Backend::Sqlite { path } => Backend::Sqlite { path: resolve_one(path, package, sub) },
        Backend::Redb { path } => Backend::Redb { path: resolve_one(path, package, sub) },
        Backend::RocksDb { path } => Backend::RocksDb { path: resolve_one(path, package, sub) },
        // Backends without a `path` field pass through.
        other => other,
    }
}

/// Convenience helper: resolve a possibly-empty `Option<PathBuf>`
/// against the package's XDG default. Used by CLIs that want to
/// fill in their own per-store path when the operator hasn't set
/// it explicitly.
///
/// ```
/// # use std::path::PathBuf;
/// # use base_persistence::{PackageId, xdg::xdg_config_path_or};
/// // Operator set `--policy-store /srv/foo` → /srv/foo
/// // Operator did NOT set it → XDG default for prot/policies
/// let p = xdg_config_path_or(Some(PathBuf::from("/srv/foo")), PackageId::Prot, Some("policies"));
/// assert_eq!(p, PathBuf::from("/srv/foo"));
/// ```
pub fn xdg_config_path_or(
    explicit: Option<PathBuf>,
    package: PackageId,
    sub: Option<&str>,
) -> PathBuf {
    explicit.unwrap_or_else(|| xdg_config_path(package, sub))
}

/// Render a `PackageId` as its directory-segment string. snake_case;
/// matches the package-name convention in the workspace.
fn package_dir(p: PackageId) -> &'static str {
    match p {
        PackageId::Disc => "disc",
        PackageId::Mftr => "mftr",
        PackageId::Migr => "migr",
        PackageId::Obsv => "obsv",
        PackageId::Prot => "prot",
        PackageId::Wfen => "wfen",
        PackageId::Pacm => "pacm",
        PackageId::Emit => "emit",
        PackageId::Extr => "extr",
        PackageId::Exec => "exec",
        PackageId::Fndn => "fndn",
        PackageId::Objstor => "objstor",
        PackageId::Orc => "orc",
        PackageId::Snap => "snap",
    }
}

/// Test helper: resolve relative to a temp HOME so tests can run
/// without polluting the real `$XDG_CONFIG_HOME`.
#[cfg(test)]
pub(crate) fn xdg_config_path_with_env(
    home: &Path,
    xdg_config_home: Option<&Path>,
    package: PackageId,
    sub: Option<&str>,
) -> PathBuf {
    let base = match xdg_config_home {
        Some(p) => p.to_path_buf(),
        None => home.join(".config"),
    };
    let mut p = base.join("aomation").join(package_dir(package));
    if let Some(s) = sub {
        p = p.join(s);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_config_path_uses_xdg_config_home_when_set() {
        let p = xdg_config_path_with_env(
            Path::new("/home/op"),
            Some(Path::new("/etc/ao-config")),
            PackageId::Prot,
            Some("policies"),
        );
        assert_eq!(p, PathBuf::from("/etc/ao-config/aomation/prot/policies"));
    }

    #[test]
    fn xdg_config_path_falls_back_to_home_dot_config() {
        let p = xdg_config_path_with_env(
            Path::new("/home/op"),
            None,
            PackageId::Migr,
            Some("plans"),
        );
        assert_eq!(p, PathBuf::from("/home/op/.config/aomation/migr/plans"));
    }

    #[test]
    fn xdg_config_path_with_no_sub_returns_package_dir_only() {
        let p = xdg_config_path_with_env(
            Path::new("/home/op"),
            None,
            PackageId::Mftr,
            None,
        );
        assert_eq!(p, PathBuf::from("/home/op/.config/aomation/mftr"));
    }

    #[test]
    fn package_dir_for_all_14_packages() {
        for p in PackageId::all() {
            let d = package_dir(p);
            assert!(!d.is_empty(), "{p:?} package_dir should be non-empty");
            assert!(d.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{p:?} package_dir should be snake_case lowercase: {d}");
        }
    }

    #[test]
    fn resolve_backend_path_substitutes_empty_file_path() {
        let b = Backend::File { path: PathBuf::new() };
        let resolved = resolve_backend_path(b, PackageId::Prot, Some("policies"));
        match resolved {
            Backend::File { path } => {
                assert!(path.ends_with("aomation/prot/policies"),
                    "expected XDG default, got {}", path.display());
            }
            other => panic!("expected File, got {other:?}"),
        }
    }

    #[test]
    fn resolve_backend_path_substitutes_relative_path() {
        let b = Backend::Redb { path: PathBuf::from("relative/path.redb") };
        let resolved = resolve_backend_path(b, PackageId::Mftr, None);
        match resolved {
            Backend::Redb { path } => {
                assert!(path.is_absolute() || path.starts_with(".") ||
                    path.to_string_lossy().contains("aomation/mftr"),
                    "expected XDG default, got {}", path.display());
            }
            other => panic!("expected Redb, got {other:?}"),
        }
    }

    #[test]
    fn resolve_backend_path_preserves_absolute_paths() {
        let b = Backend::File { path: PathBuf::from("/srv/explicit/store") };
        let resolved = resolve_backend_path(b, PackageId::Prot, Some("policies"));
        match resolved {
            Backend::File { path } => {
                assert_eq!(path, PathBuf::from("/srv/explicit/store"));
            }
            other => panic!("expected File, got {other:?}"),
        }
    }

    #[test]
    fn resolve_backend_path_preserves_non_path_backends() {
        let b = Backend::Postgres { url: "postgresql://x@h/d".into() };
        let resolved = resolve_backend_path(b.clone(), PackageId::Wfen, None);
        assert_eq!(resolved, b);
    }

    #[test]
    fn xdg_config_path_or_explicit_wins() {
        let p = xdg_config_path_or(
            Some(PathBuf::from("/explicit/path")),
            PackageId::Prot,
            Some("policies"),
        );
        assert_eq!(p, PathBuf::from("/explicit/path"));
    }

    #[test]
    fn xdg_config_path_or_uses_xdg_when_unset() {
        let p = xdg_config_path_or(None, PackageId::Prot, Some("policies"));
        // Just verify the path ends correctly; the absolute prefix
        // depends on the test env.
        assert!(p.ends_with("aomation/prot/policies"),
            "expected XDG default, got {}", p.display());
    }
}
