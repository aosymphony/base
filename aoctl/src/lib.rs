//! `aoctl` dispatcher — kubectl-style plugin-on-PATH routing.
//!
//! # Model
//!
//! Memory #13/#14: `aoctl <name> <args>` execs the first found
//! `aoctl-<name>` binary with `<args>` as argv[1..]. Search order:
//!
//! 1. `$AO_PLUGIN_DIR/aoctl-<name>` — env override, primarily for
//!    dev/test setups where plugins aren't installed system-wide.
//! 2. Platform install dir: `/opt/ao/bin/aoctl-<name>` on Linux /
//!    macOS, `%ProgramFiles%\AOmation\AO\bin\aoctl-<name>.exe` on
//!    Windows. This is where DEB/RPM/MSI packages drop the binaries.
//! 3. `$PATH/aoctl-<name>` — for custom / user-installed plugins
//!    outside the packaged set.
//!
//! The dispatcher has zero domain knowledge. It doesn't know the 9
//! well-known plugin names (dsc, pct, arc, rep, mig, rec, ass, aud,
//! prg) except to enumerate them in `aoctl --help`; they're not
//! hardcoded anywhere that matters for dispatch.
//!
//! # Out of scope for Phase 5.0
//!
//! * Windows-specific integration tests. The discovery logic
//!   compiles for Windows (see [`install_dir`]); end-to-end tests
//!   are Linux-only this phase.
//! * Alternative invocation surfaces (`aopct` direct binaries,
//!   `aoctl archive` long-form plugin names) — deferred.
//! * Packaging scripts. The `install_dir` constant is advisory
//!   for DEB/RPM/MSI authors; creating those packages isn't part
//!   of this crate.

#![forbid(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The 9 well-known AO plugin names, in canonical order for help
/// output. Each corresponds to one product in the AO taxonomy.
///
/// The dispatcher doesn't *require* any of these to exist — it
/// will happily exec `aoctl-anything` if `anything` is the first
/// arg. These are listed for `aoctl --help` output only.
/// Maturity of a well-known plugin. A plugin's maturity is a
/// static property of the AO platform — distinct from whether the
/// plugin binary happens to be installed on *this* machine (that's
/// the `installed: bool` field reported at resolution time).
///
/// The three tiers carry commercial meaning:
///
/// - `Shipped` — a real crate exists in the AO workspace with
///   passing tests; customers can install and use the plugin today.
/// - `Planned` — the backing product has substantial crates in the
///   workspace, and the plugin is a concrete near-term roadmap item;
///   the short code is guaranteed not to be repurposed.
/// - `Reserved` — the short code is reserved in the dispatcher for
///   a future product, but no product design or backing crates
///   exist yet. Reserving avoids collision if AO later decides to
///   ship such a product, but makes no commitment about when or
///   whether.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginMaturity {
    Shipped,
    Planned,
    Reserved,
}

impl PluginMaturity {
    pub fn as_str(self) -> &'static str {
        match self {
            PluginMaturity::Shipped => "shipped",
            PluginMaturity::Planned => "planned",
            PluginMaturity::Reserved => "reserved",
        }
    }
}

/// Metadata for a well-known plugin.
#[derive(Debug, Clone, Copy)]
pub struct WellKnownPlugin {
    pub short: &'static str,
    pub long: &'static str,
    pub maturity: PluginMaturity,
}

/// The canonical set of well-known plugins carried by the dispatcher.
///
/// Ordering is deliberate: shipped first, then planned, then
/// reserved. This mirrors how `aoctl --help` should read — the
/// plugins a customer can actually use come first.
///
/// The dispatcher doesn't *require* any of these to exist — it
/// will happily exec `aoctl-anything` if `anything` is the first
/// arg. These are listed for `aoctl --help` output only, to help
/// customers discover what's shipped and what's planned.
pub const WELL_KNOWN_PLUGINS: &[WellKnownPlugin] = &[
    // ── Shipped — usable today ──────────────────────────────
    WellKnownPlugin { short: "obs", long: "Observability",         maturity: PluginMaturity::Shipped },
    WellKnownPlugin { short: "mft", long: "Managed File Transfer", maturity: PluginMaturity::Shipped },
    WellKnownPlugin { short: "wge", long: "Unified Compute Graph", maturity: PluginMaturity::Shipped },
    WellKnownPlugin { short: "pct", long: "Protect",               maturity: PluginMaturity::Shipped },
    WellKnownPlugin { short: "dsc", long: "Discover",              maturity: PluginMaturity::Shipped },
    WellKnownPlugin { short: "etr", long: "Extract (bytes)",       maturity: PluginMaturity::Shipped },
    WellKnownPlugin { short: "snap", long: "Snapshot",             maturity: PluginMaturity::Shipped },
    WellKnownPlugin { short: "mig", long: "Migrate",               maturity: PluginMaturity::Shipped },

    // ── Reserved — short code only; no product design yet ────
    WellKnownPlugin { short: "arc", long: "Archive",   maturity: PluginMaturity::Reserved },
    WellKnownPlugin { short: "rep", long: "Replicate", maturity: PluginMaturity::Reserved },
    WellKnownPlugin { short: "rec", long: "Recover",   maturity: PluginMaturity::Reserved },
    WellKnownPlugin { short: "ass", long: "Assess",    maturity: PluginMaturity::Reserved },
    WellKnownPlugin { short: "aud", long: "Audit",     maturity: PluginMaturity::Reserved },
    WellKnownPlugin { short: "prg", long: "Programme", maturity: PluginMaturity::Reserved },
];

/// Environment variable whose value (when set) is treated as the
/// first-priority search directory for plugin binaries.
pub const AO_PLUGIN_DIR_ENV: &str = "AO_PLUGIN_DIR";

/// Platform-specific install directory where DEB/RPM/MSI packages
/// drop their binaries. Returns a borrowed `&'static Path` so the
/// caller can join it with a plugin filename without allocating.
pub fn install_dir() -> &'static Path {
    #[cfg(windows)]
    {
        // On Windows, %ProgramFiles% is fixed at compile time for
        // 64-bit Windows installs — the runtime value matches the
        // build-time constant because a 64-bit binary always sees
        // the same `C:\Program Files` location. For the rare 32-bit
        // on 64-bit WoW64 case, the binary lands in
        // `C:\Program Files (x86)` and this constant is wrong; that
        // edge case is deliberately out of scope for Phase 5.0.
        Path::new(r"C:\Program Files\AOmation\AO\bin")
    }
    #[cfg(not(windows))]
    {
        Path::new("/opt/ao/bin")
    }
}

/// Prefix under which plugin filenames live: `aoctl-<name>`.
pub const PLUGIN_PREFIX: &str = "aoctl-";

/// Platform-specific executable extension. Empty on Unix, `.exe`
/// on Windows.
pub fn exe_suffix() -> &'static str {
    if cfg!(windows) { ".exe" } else { "" }
}

/// Given a plugin short name (e.g. `"dsc"`), produce the binary
/// filename (`"aoctl-dsc-dispatch"` on Unix, `"aoctl-dsc-dispatch.exe"` on Windows).
pub fn plugin_filename(name: &str) -> String {
    format!("{PLUGIN_PREFIX}{name}{}", exe_suffix())
}

/// An entry in the dispatcher's plugin-path search.
/// Order: `Env` → `Install` → `SelfDir` → `Path` — first match wins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Matched in `$AO_PLUGIN_DIR`.
    Env,
    /// Matched in the platform install dir.
    Install,
    /// Matched in the running `aoctl` binary's own directory
    /// (kubectl-style "look next to me"). Lets `./target/debug/aoctl pct`
    /// pick up `./target/debug/aoctl-pct` without operator-side env
    /// setup. Mirrors kubectl's plugin-discovery semantics.
    SelfDir,
    /// Matched somewhere on `$PATH`.
    Path,
}

/// Outcome of resolving a plugin short name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// Absolute path of the binary to exec.
    pub path: PathBuf,
    /// Which search source located it.
    pub source: Source,
}

/// Environment context for resolution. Kept as a struct rather
/// than reading globals directly so tests can inject fake env
/// without mutating the real process environment.
#[derive(Debug, Clone, Default)]
pub struct Env {
    /// Value of `$AO_PLUGIN_DIR`, if set.
    pub plugin_dir: Option<OsString>,
    /// Overrides the platform install dir. Tests use this to point
    /// the "install" search step at a tempdir instead of `/opt`.
    /// Production: `None` (use [`install_dir`]).
    pub install_dir_override: Option<PathBuf>,
    /// Directory containing the running `aoctl` binary. When set,
    /// the resolver searches it after the platform install dir and
    /// before `$PATH` — kubectl-style "look next to me" behavior so
    /// `./target/debug/aoctl pct` finds `./target/debug/aoctl-pct`
    /// without `$AO_PLUGIN_DIR` set. Populated from
    /// `std::env::current_exe().parent()` in `Env::from_process()`.
    pub self_dir: Option<PathBuf>,
    /// Value of `$PATH`, split into entries.
    pub path_entries: Vec<PathBuf>,
}

impl Env {
    /// Build an `Env` from the current process environment.
    pub fn from_process() -> Self {
        let plugin_dir = std::env::var_os(AO_PLUGIN_DIR_ENV);
        let self_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let path_entries = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        Self {
            plugin_dir,
            install_dir_override: None,
            self_dir,
            path_entries,
        }
    }

    /// Effective install directory — the override if set, else the
    /// platform default.
    pub fn effective_install_dir(&self) -> &Path {
        match &self.install_dir_override {
            Some(p) => p.as_path(),
            None => install_dir(),
        }
    }
}

/// Look up a plugin by short name. Returns the first matching
/// binary in search order, or `None` if none found.
///
/// Only files that pass [`is_executable`] are considered. On Unix
/// this means the user-executable bit is set; on Windows it's a
/// filename-extension check (`.exe`).
pub fn resolve(env: &Env, name: &str) -> Option<Resolved> {
    let filename = plugin_filename(name);

    // 1. $AO_PLUGIN_DIR
    if let Some(dir) = env.plugin_dir.as_ref() {
        let candidate = Path::new(dir).join(&filename);
        if is_executable(&candidate) {
            return Some(Resolved {
                path: candidate,
                source: Source::Env,
            });
        }
    }

    // 2. Platform install dir (or override).
    let candidate = env.effective_install_dir().join(&filename);
    if is_executable(&candidate) {
        return Some(Resolved {
            path: candidate,
            source: Source::Install,
        });
    }

    // 3. Directory of the running aoctl binary (kubectl-style
    //    "look next to me"). Lets dev workflows like
    //    `./target/debug/aoctl pct` work without env setup.
    if let Some(dir) = env.self_dir.as_ref() {
        let candidate = dir.join(&filename);
        if is_executable(&candidate) {
            return Some(Resolved {
                path: candidate,
                source: Source::SelfDir,
            });
        }
    }

    // 4. $PATH.
    for entry in &env.path_entries {
        let candidate = entry.join(&filename);
        if is_executable(&candidate) {
            return Some(Resolved {
                path: candidate,
                source: Source::Path,
            });
        }
    }

    None
}

/// True if `path` is a readable file with execute permission (Unix)
/// or the correct extension (Windows).
pub fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        path.is_file()
            && path
                .extension()
                .and_then(OsStr::to_str)
                .map(|e| e.eq_ignore_ascii_case("exe"))
                .unwrap_or(false)
    }
    #[cfg(not(any(unix, windows)))]
    {
        path.is_file()
    }
}

/// Enumerate every `aoctl-*` binary reachable via this `Env`, in
/// search-source order. Used by `aoctl plugin list`.
///
/// Deduplicates by resolved filename (short name): if `aoctl-dsc-dispatch`
/// appears in both the install dir and on `$PATH`, only the
/// earlier-winning source shows up. Canonical-path deduplication
/// (symlinks pointing to the same binary) is *not* done; that
/// matters when we add the `aopct → aoctl-pct` symlink story in a
/// future phase.
pub fn list_plugins(env: &Env) -> Vec<DiscoveredPlugin> {
    use std::collections::HashSet;

    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();

    let push_from = |dir: &Path, source: Source, seen: &mut HashSet<String>, out: &mut Vec<DiscoveredPlugin>| {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_executable(&path) {
                continue;
            }
            let Some(fname) = path.file_name().and_then(OsStr::to_str) else {
                continue;
            };
            let Some(stripped) = fname.strip_prefix(PLUGIN_PREFIX) else {
                continue;
            };
            // On Windows, strip .exe
            let short = stripped
                .strip_suffix(exe_suffix())
                .unwrap_or(stripped)
                .to_string();
            if short.is_empty() {
                continue;
            }
            if seen.insert(short.clone()) {
                out.push(DiscoveredPlugin {
                    name: short,
                    path: path.clone(),
                    source: source.clone(),
                });
            }
        }
    };

    if let Some(dir) = env.plugin_dir.as_ref() {
        push_from(Path::new(dir), Source::Env, &mut seen, &mut out);
    }
    push_from(env.effective_install_dir(), Source::Install, &mut seen, &mut out);
    if let Some(dir) = env.self_dir.as_ref() {
        push_from(dir, Source::SelfDir, &mut seen, &mut out);
    }
    for entry in &env.path_entries {
        push_from(entry, Source::Path, &mut seen, &mut out);
    }

    out
}

/// One row of `aoctl plugin list` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPlugin {
    /// Plugin short name, e.g. `"dsc"`.
    pub name: String,
    /// Absolute path of the binary.
    pub path: PathBuf,
    /// Where in the search order it was found.
    pub source: Source,
}

#[cfg(test)]
mod tests {
    //! Pure-library tests. Integration tests (which actually
    //! construct fake plugin binaries and spawn `aoctl`) live in
    //! `tests/dispatch.rs` so they run in their own process.

    use super::*;

    #[test]
    fn plugin_filename_unix() {
        if !cfg!(windows) {
            assert_eq!(plugin_filename("dsc"), "aoctl-dsc");
            assert_eq!(plugin_filename("prg"), "aoctl-prg");
        }
    }

    #[test]
    fn plugin_filename_windows() {
        if cfg!(windows) {
            assert_eq!(plugin_filename("dsc"), "aoctl-dsc-dispatch.exe");
        }
    }

    #[test]
    fn well_known_has_expected_short_codes() {
        let shorts: Vec<_> = WELL_KNOWN_PLUGINS.iter().map(|p| p.short).collect();
        assert_eq!(
            shorts,
            vec![
                // Shipped
                "obs", "mft", "wge", "pct", "dsc", "etr", "snap", "mig",
                // Reserved
                "arc", "rep", "rec", "ass", "aud", "prg",
            ],
        );
    }

    #[test]
    fn well_known_short_codes_are_three_or_four_chars() {
        // Most plugins are 3-char; `snap` is 4. The dispatcher
        // doesn't enforce a length — this just sanity-checks
        // that codes stay short.
        for p in WELL_KNOWN_PLUGINS {
            let len = p.short.len();
            assert!(
                (3..=4).contains(&len),
                "{} short code length {} out of expected 3..=4 range",
                p.short, len,
            );
        }
    }

    #[test]
    fn well_known_maturity_matches_declared_tier() {
        // Lock in the maturity assignments so a future edit that
        // promotes (e.g.) "pct" from Planned to Shipped is a
        // deliberate, reviewable change — not an accident.
        let find = |short| WELL_KNOWN_PLUGINS
            .iter().find(|p| p.short == short)
            .unwrap_or_else(|| panic!("short code {short:?} not in WELL_KNOWN_PLUGINS"));

        assert_eq!(find("obs").maturity, PluginMaturity::Shipped);
        assert_eq!(find("mft").maturity, PluginMaturity::Shipped);
        assert_eq!(find("wge").maturity, PluginMaturity::Shipped);

        assert_eq!(find("pct").maturity, PluginMaturity::Shipped);
        assert_eq!(find("dsc").maturity, PluginMaturity::Shipped);
        assert_eq!(find("mig").maturity, PluginMaturity::Shipped);

        assert_eq!(find("arc").maturity, PluginMaturity::Reserved);
        assert_eq!(find("rep").maturity, PluginMaturity::Reserved);
        assert_eq!(find("rec").maturity, PluginMaturity::Reserved);
        assert_eq!(find("ass").maturity, PluginMaturity::Reserved);
        assert_eq!(find("aud").maturity, PluginMaturity::Reserved);
        assert_eq!(find("prg").maturity, PluginMaturity::Reserved);
    }

    #[test]
    fn plugin_maturity_as_str_stable() {
        // The serialized form is part of the JSON help contract.
        assert_eq!(PluginMaturity::Shipped.as_str(), "shipped");
        assert_eq!(PluginMaturity::Planned.as_str(), "planned");
        assert_eq!(PluginMaturity::Reserved.as_str(), "reserved");
    }

    #[test]
    fn resolve_returns_none_when_no_plugin_anywhere() {
        let env = Env {
            plugin_dir: None,
            install_dir_override: Some(PathBuf::from("/definitely/not/a/dir")),
            self_dir: None,
            path_entries: vec![],
        };
        assert!(resolve(&env, "dsc").is_none());
    }
}
