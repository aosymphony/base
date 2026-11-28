//! # Installation paths — config and state roots, never an account's home
//!
//! Helpers each CLI uses to resolve file-backend paths (the
//! `Backend::File / Sqlite / Redb / RocksDb` variants) and per-package
//! config directories consistently.
//!
//! AO places nothing in an account's `~/.config` or `~/.local/share`
//! (user-ruled 2026-10-19: AO configs and secrets live under the
//! installation's config area, never the application owner's home).
//! Everything derives from the two roots of the deployment layout:
//!
//! - **Config** (operator-written settings) →
//!   `$AO_HOME/config/<package>/<sub>`; `AO_HOME` defaults to `/appl/ao`.
//! - **State** (stores, plans, anything the platform writes) →
//!   `$AO_DATA/state/<package>/<sub>` (user-ruled 2026-10-20).
//!
//! Both roots are the fleet's one resolution, `fndn_prim::place`: AO_DATA is
//! the variable, else the `AO_DATA=` line of `$AO_HOME/config/ao.env` (where
//! the installation sets it), else the documented `/dat/ao`; under a test
//! (a cargo variable, or a binary inside a cargo target directory) never the
//! live estate, but the scratch `ao-data-unset-<uid>`. The environment is
//! read at each call.
//!
//! ## What this module IS
//!
//! - [`config_path(package, sub)`] — `$AO_HOME/config/<package>/<sub>`.
//! - [`state_path(package, sub)`] — `$AO_DATA/state/<package>/<sub>`.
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

/// The roots now (`fndn_prim::place`, see the module).
fn roots() -> fndn_prim::Roots {
    fndn_prim::Roots::resolve(&|k| std::env::var(k).ok(), &|p| std::fs::read_to_string(p).ok(), std::env::current_exe().ok().as_deref())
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
    join_package(&roots().home().join("config"), package, sub)
}

/// `$AO_DATA/state/<package>/<sub>` (AO_DATA resolved as the module says;
/// it no longer fails: an unset AO_DATA takes ao.env's, else the default).
pub fn state_path(package: PackageId, sub: Option<&str>) -> Result<PathBuf, String> {
    Ok(join_package(&roots().data().join("state"), package, sub))
}

/// Resolve a [`Backend`] config value's path field — for the four
/// path-bearing variants (`File`, `Sqlite`, `Redb`, `RocksDb`) —
/// against the package's state default (`$AO_DATA/state/<package>/<sub>`)
/// when the operator-supplied path is empty or relative. Absolute
/// paths and the variants without a path pass through unchanged.
pub fn resolve_backend_path(backend: Backend, package: PackageId, sub: Option<&str>) -> Result<Backend, String> {
    let resolve_one = |p: PathBuf| -> Result<PathBuf, String> {
        if p.as_os_str().is_empty() || !p.is_absolute() {
            state_path(package, sub)
        } else {
            Ok(p)
        }
    };
    Ok(match backend {
        Backend::File { path } => Backend::File { path: resolve_one(path)? },
        Backend::Sqlite { path } => Backend::Sqlite { path: resolve_one(path)? },
        Backend::Redb { path } => Backend::Redb { path: resolve_one(path)? },
        Backend::RocksDb { path } => Backend::RocksDb { path: resolve_one(path)? },
        other => other,
    })
}

/// An explicit path (`--plan-store /srv/foo`), else the package's state
/// default `$AO_DATA/state/<package>/<sub>`.
///
/// ```
/// # use std::path::PathBuf;
/// # use base_persistence::{PackageId, paths::state_path_or};
/// let p = state_path_or(Some(PathBuf::from("/srv/foo")), PackageId::Prot, Some("policies"));
/// assert_eq!(p.unwrap(), PathBuf::from("/srv/foo"));
/// ```
pub fn state_path_or(explicit: Option<PathBuf>, package: PackageId, sub: Option<&str>) -> Result<PathBuf, String> {
    match explicit {
        Some(p) => Ok(p),
        None => state_path(package, sub),
    }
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
        PackageId::Pkmg => "pkmg",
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

    fn resolve(vars: &[(&str, &str)], ao_env: Option<&str>, exe: Option<&str>) -> fndn_prim::Roots {
        let env = |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        let read = |p: &Path| ao_env.filter(|_| p.ends_with("config/ao.env")).map(str::to_string);
        fndn_prim::Roots::resolve(&env, &read, exe.map(Path::new))
    }

    #[test]
    fn ao_home_defaults_to_appl_ao() {
        let installed = Some("/appl/ao/bin/aoex-prot");
        assert_eq!(resolve(&[], None, installed).home(), Path::new("/appl/ao"));
        assert_eq!(resolve(&[("AO_HOME", "")], None, installed).home(), Path::new("/appl/ao"));
        assert_eq!(resolve(&[("AO_HOME", "/opt/ao")], None, installed).home(), Path::new("/opt/ao"));
    }

    #[test]
    fn config_lives_under_ao_home_config() {
        let p = join_package(&resolve(&[("AO_HOME", "/opt/ao")], None, None).home().join("config"), PackageId::Migr, Some("plans"));
        assert_eq!(p, PathBuf::from("/opt/ao/config/migr/plans"));
    }

    #[test]
    fn state_lives_under_ao_data_state() {
        let p = join_package(&resolve(&[("AO_DATA", "/dat/ao")], None, None).data().join("state"), PackageId::Migr, Some("plans"));
        assert_eq!(p, PathBuf::from("/dat/ao/state/migr/plans"));
    }

    /// AO_DATA unset: the installation's ao.env, else the documented
    /// default — and under a test never the live estate.
    #[test]
    fn ao_data_unset_takes_ao_env_then_the_default_never_the_live_estate_under_test() {
        let installed = Some("/appl/ao/bin/aoex-prot");
        assert_eq!(resolve(&[], Some("AO_DATA=/srv/ao"), installed).data(), Path::new("/srv/ao"));
        assert_eq!(resolve(&[], None, installed).data(), Path::new("/dat/ao"));
        let t = resolve(&[("CARGO_MANIFEST_DIR", "/w")], Some("AO_DATA=/srv/ao"), installed);
        assert!(t.under_test() && t.data() != Path::new("/dat/ao") && t.data() != Path::new("/srv/ao"), "{}", t.data().display());
        // this process is a cargo test: state_path never lands on the estate
        if std::env::var("AO_DATA").map_or(true, |d| d.trim().is_empty()) {
            let p = state_path(PackageId::Prot, None).unwrap();
            assert!(!p.starts_with("/dat/ao"), "{}", p.display());
        }
    }

    #[test]
    fn nothing_resolves_into_an_account_home() {
        let p = join_package(&resolve(&[], None, None).home().join("config"), PackageId::Mftr, None);
        assert!(!p.to_string_lossy().contains(".config") && !p.to_string_lossy().contains(".local"), "{}", p.display());
    }

    /// THE OLD RESOLVERS (the variables only; AO_DATA unset an error), kept
    /// for the differential test of the migration to `fndn_prim::place`.
    fn legacy(vars: &[(&str, &str)]) -> (PathBuf, Result<PathBuf, String>) {
        let get = |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        let home = PathBuf::from(get("AO_HOME").filter(|h| !h.is_empty()).unwrap_or_else(|| "/appl/ao".to_string()));
        let data = get("AO_DATA").filter(|d| !d.is_empty()).map(PathBuf::from).ok_or_else(|| "AO_DATA is not set".to_string());
        (home, data)
    }

    /// OLD VERSUS NEW over the roots matrix (env × ao.env × under test or
    /// not): every difference is an expected divergence (fndn-prim fixtures
    /// expected-divergences.tsv) — AO_DATA unset is no error (ao.env, then
    /// the default; under a test the scratch directory); a blank variable is
    /// not given.
    #[test]
    fn differential_old_and_new_roots() {
        let envs: &[&[(&str, &str)]] = &[&[], &[("AO_DATA", "/d")], &[("AO_DATA", " ")], &[("AO_HOME", "/h")], &[("AO_HOME", "/h"), ("AO_DATA", "/d")], &[("AO_HOME", " ")], &[("AO_HOME", "/h"), ("CARGO_MANIFEST_DIR", "/w")], &[("CARGO_MANIFEST_DIR", "/w")]];
        let files = [None, Some("AO_DATA=/e"), Some("export AO_DATA=\"/q\"\nAO_DATA=/last")];
        let exes = [Some("/appl/ao/bin/aoex-prot"), Some("/w/op/prot/target/debug/aoex-prot"), None];
        let mut n = 0;
        for vars in envs {
            for f in files {
                for exe in exes {
                    let new = resolve(vars, f, exe);
                    let (old_home, old_data) = legacy(vars);
                    let blank = |k: &str| vars.iter().any(|(n, v)| *n == k && !v.is_empty() && v.trim().is_empty());
                    if old_home != new.home() {
                        assert!(blank("AO_HOME"), "{vars:?} {f:?} {exe:?}: home {} → {}", old_home.display(), new.home().display());
                    }
                    match old_data {
                        Ok(d) if d == new.data() => {}
                        Ok(d) => assert!(blank("AO_DATA"), "{vars:?} {f:?} {exe:?}: data {} → {}", d.display(), new.data().display()),
                        Err(_) => {
                            n += 1;
                            assert!(matches!(new.data_from(), fndn_prim::place::DataFrom::AoEnv(_) | fndn_prim::place::DataFrom::Default | fndn_prim::place::DataFrom::Scratch), "{vars:?}");
                            if new.under_test() {
                                assert_ne!(new.data(), Path::new("/dat/ao"), "{vars:?} {f:?} {exe:?}");
                            }
                        }
                    }
                }
            }
        }
        assert!(n > 0);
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
        match resolve_backend_path(b, PackageId::Prot, Some("policies")).unwrap() {
            Backend::File { path } => assert_eq!(path, PathBuf::from("/srv/explicit/store")),
            other => panic!("expected File, got {other:?}"),
        }
    }

    #[test]
    fn resolve_backend_path_preserves_non_path_backends() {
        let b = Backend::Postgres { url: "postgresql://x@h/d".into() };
        assert_eq!(resolve_backend_path(b.clone(), PackageId::Wfen, None).unwrap(), b);
    }

    #[test]
    fn state_path_or_explicit_wins() {
        let p = state_path_or(Some(PathBuf::from("/explicit/path")), PackageId::Prot, Some("policies"));
        assert_eq!(p.unwrap(), PathBuf::from("/explicit/path"));
    }
}
