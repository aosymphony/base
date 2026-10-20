//! # Installation paths — under AO_HOME, never an account's home
//!
//! Helpers each CLI uses to resolve file-backend paths (the
//! `Backend::File / Sqlite / Redb / RocksDb` variants) and per-package
//! config directories consistently.
//!
//! AO places nothing in an account's `~/.config` or `~/.local/share`
//! (user-ruled 2026-10-19: AO configs and secrets live under the
//! installation's config area, never the application owner's home).
//! Everything derives from the installation home `AO_HOME` (default
//! `/appl/ao`):
//!
//! - **Config** (operator-written settings) →
//!   `$AO_HOME/config/<package>/<sub>`.
//! - **State** (stores, plans, anything the platform writes) →
//!   `$AO_HOME/state/<package>/<sub>` (user-ruled 2026-10-20).
//!
//! ## What this module IS
//!
//! - [`config_path(package, sub)`] — `$AO_HOME/config/<package>/<sub>`.
//! - [`state_path(package, sub)`] — `$AO_HOME/state/<package>/<sub>`.
//! - [`resolve_backend_path(backend, package, sub)`] — fills an empty
//!   or relative path of a path-bearing [`Backend`] with the package's
//!   state default. Absolute paths pass through unchanged.
//! - [`state_path_or`] — an explicit path, else the state default.
//!
//! ## What this module is NOT
//!
//! Not a directory creator: the helpers return `PathBuf`; callers
//! `create_dir_all` when they are ready to write.

use crate::{Backend, PackageId};
use std::path::{Path, PathBuf};

/// The default installation home when `AO_HOME` is unset.
pub const DEFAULT_AO_HOME: &str = "/appl/ao";

/// `$AO_HOME` (default [`DEFAULT_AO_HOME`]).
pub fn ao_home() -> PathBuf {
    ao_home_from(std::env::var("AO_HOME").ok())
}

/// `$AO_HOME/config/<package>/<sub>`.
///
/// ```
/// # use base_persistence::{PackageId, paths::config_path};
/// // AO_HOME=/appl/ao + Prot + "policies" → /appl/ao/config/prot/policies
/// let p = config_path(PackageId::Prot, Some("policies"));
/// assert!(p.ends_with("config/prot/policies"));
/// ```
pub fn config_path(package: PackageId, sub: Option<&str>) -> PathBuf {
    join_package(&ao_home().join("config"), package, sub)
}

/// `$AO_HOME/state/<package>/<sub>`.
pub fn state_path(package: PackageId, sub: Option<&str>) -> PathBuf {
    join_package(&ao_home().join("state"), package, sub)
}

/// Resolve a [`Backend`] config value's path field — for the four
/// path-bearing variants (`File`, `Sqlite`, `Redb`, `RocksDb`) —
/// against the package's state default (`$AO_HOME/state/<package>/<sub>`)
/// when the operator-supplied path is empty or relative. Absolute
/// paths and the variants without a path pass through unchanged.
pub fn resolve_backend_path(backend: Backend, package: PackageId, sub: Option<&str>) -> Backend {
    let resolve_one = |p: PathBuf| -> PathBuf {
        if p.as_os_str().is_empty() || !p.is_absolute() {
            state_path(package, sub)
        } else {
            p
        }
    };
    match backend {
        Backend::File { path } => Backend::File { path: resolve_one(path) },
        Backend::Sqlite { path } => Backend::Sqlite { path: resolve_one(path) },
        Backend::Redb { path } => Backend::Redb { path: resolve_one(path) },
        Backend::RocksDb { path } => Backend::RocksDb { path: resolve_one(path) },
        other => other,
    }
}

/// An explicit path (`--plan-store /srv/foo`), else the package's state
/// default `$AO_HOME/state/<package>/<sub>`.
///
/// ```
/// # use std::path::PathBuf;
/// # use base_persistence::{PackageId, paths::state_path_or};
/// let p = state_path_or(Some(PathBuf::from("/srv/foo")), PackageId::Prot, Some("policies"));
/// assert_eq!(p, PathBuf::from("/srv/foo"));
/// ```
pub fn state_path_or(explicit: Option<PathBuf>, package: PackageId, sub: Option<&str>) -> PathBuf {
    explicit.unwrap_or_else(|| state_path(package, sub))
}

fn ao_home_from(v: Option<String>) -> PathBuf {
    PathBuf::from(v.filter(|h| !h.is_empty()).unwrap_or_else(|| DEFAULT_AO_HOME.to_string()))
}

fn join_package(root: &Path, package: PackageId, sub: Option<&str>) -> PathBuf {
    let p = root.join(package_dir(package));
    match sub {
        Some(s) => p.join(s),
        None => p,
    }
}

/// Render a `PackageId` as its directory-segment string (snake_case,
/// the package-name convention in the workspace).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ao_home_defaults_to_appl_ao() {
        assert_eq!(ao_home_from(None), PathBuf::from("/appl/ao"));
        assert_eq!(ao_home_from(Some(String::new())), PathBuf::from("/appl/ao"));
        assert_eq!(ao_home_from(Some("/opt/ao".into())), PathBuf::from("/opt/ao"));
    }

    #[test]
    fn config_lives_under_ao_home_config() {
        let p = join_package(&ao_home_from(Some("/opt/ao".into())).join("config"), PackageId::Migr, Some("plans"));
        assert_eq!(p, PathBuf::from("/opt/ao/config/migr/plans"));
    }

    #[test]
    fn state_lives_under_ao_home_state() {
        let p = join_package(&ao_home_from(None).join("state"), PackageId::Migr, Some("plans"));
        assert_eq!(p, PathBuf::from("/appl/ao/state/migr/plans"));
        let p = join_package(&ao_home_from(Some("/opt/ao".into())).join("state"), PackageId::Disc, Some("assets"));
        assert_eq!(p, PathBuf::from("/opt/ao/state/disc/assets"));
    }

    #[test]
    fn nothing_resolves_into_an_account_home() {
        let p = join_package(&ao_home_from(None).join("config"), PackageId::Mftr, None);
        assert!(!p.to_string_lossy().contains(".config") && !p.to_string_lossy().contains(".local"), "{}", p.display());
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
    fn resolve_backend_path_preserves_absolute_paths() {
        let b = Backend::File { path: PathBuf::from("/srv/explicit/store") };
        match resolve_backend_path(b, PackageId::Prot, Some("policies")) {
            Backend::File { path } => assert_eq!(path, PathBuf::from("/srv/explicit/store")),
            other => panic!("expected File, got {other:?}"),
        }
    }

    #[test]
    fn resolve_backend_path_preserves_non_path_backends() {
        let b = Backend::Postgres { url: "postgresql://x@h/d".into() };
        assert_eq!(resolve_backend_path(b.clone(), PackageId::Wfen, None), b);
    }

    #[test]
    fn state_path_or_explicit_wins() {
        let p = state_path_or(Some(PathBuf::from("/explicit/path")), PackageId::Prot, Some("policies"));
        assert_eq!(p, PathBuf::from("/explicit/path"));
    }
}
