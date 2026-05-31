//! Integration tests for the `aoctl` dispatcher.
//!
//! Strategy: for each test, build a tempdir with fake `aoctl-*`
//! shell scripts in various positions (env override dir, fake
//! install dir, a dir that will be added to `$PATH`), then spawn
//! the real `aoctl` binary with a controlled environment and
//! assert on its stdout / stderr / exit code.
//!
//! Linux/macOS only for now. Windows plugins need to be real `.exe`
//! files (cmd scripts won't satisfy the executable check), and
//! compiling a helper binary per test is overhead we're skipping
//! in Phase 5.0. The library logic is cross-platform; these tests
//! prove the Unix flow end-to-end.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

/// Path to the compiled `aoctl` binary. Cargo sets this for us.
fn aoctl_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_aoctl"))
}

/// Write a minimal executable shell script at `path` that prints
/// its argv (prefixed with an identifier) and exits with the given
/// code. Used as a stand-in for real plugin binaries.
fn write_plugin(path: &Path, marker: &str, exit_code: u8) {
    let body = format!(
        "#!/bin/sh\necho '{marker}' \"$@\"\nexit {exit_code}\n",
    );
    fs::write(path, body).expect("write plugin");
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).unwrap();
}

/// Helper: run `aoctl` with a fully controlled env. The test
/// always clears `AO_PLUGIN_DIR` and `PATH` before setting only
/// what the test supplies, so the real host env doesn't leak in.
fn run_aoctl(
    args: &[&str],
    plugin_dir: Option<&Path>,
    install_dir: Option<&Path>,
    path_dirs: &[&Path],
) -> std::process::Output {
    let mut cmd = Command::new(aoctl_bin());
    cmd.args(args);
    cmd.env_clear();
    // assert_cmd-style tests capture stdout via a pipe, which AO's
    // agent-mode auto-detection reads as "piped → agent mode → JSON".
    // Our existing text-help assertions expect the prose form, so
    // force human mode explicitly. Tests that want to exercise the
    // JSON path override with AO_MODE=agent / AI_AGENT=1.
    cmd.env("AO_MODE", "human");
    if let Some(p) = plugin_dir {
        cmd.env("AO_PLUGIN_DIR", p);
    }
    // The install-dir override isn't a public env var — the
    // dispatcher reads the hardcoded constant. For tests, we force
    // PATH to contain the install dir so Source::Path catches what
    // Source::Install can't, THEN rely on a separate test for the
    // env-override precedence. A true install-dir test would need
    // a compile-time override hook we haven't built; deferred.
    // So: these tests exercise $AO_PLUGIN_DIR precedence and $PATH
    // fallback; the install-dir precedence is covered by the lib
    // unit tests via `Env::install_dir_override`.
    let _ = install_dir; // documented above
    if !path_dirs.is_empty() {
        let joined: Vec<String> = path_dirs
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        cmd.env("PATH", joined.join(":"));
    }
    cmd.output().expect("spawn aoctl")
}

#[test]
fn bare_invocation_prints_help() {
    let out = run_aoctl(&[], None, None, &[]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("aoctl"));
    // The new help layout groups plugins by maturity — SHIPPED,
    // PLANNED, RESERVED — instead of listing a flat "WELL-KNOWN
    // PLUGINS" table. The customer-facing signal about which
    // plugins are usable today is now an explicit heading.
    assert!(stdout.contains("SHIPPED"));
    assert!(stdout.contains("RESERVED"));
    assert!(stdout.contains("dsc"));  // still listed (under Planned)
    assert!(stdout.contains("prg"));  // still listed (under Reserved)
}

#[test]
fn version_flag_prints_version() {
    let out = run_aoctl(&["--version"], None, None, &[]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.starts_with("aoctl "),
        "expected 'aoctl <version>' line, got {stdout:?}",
    );
}

#[test]
fn missing_plugin_exits_127() {
    let out = run_aoctl(&["nonexistent"], None, None, &[]);
    assert_eq!(out.status.code(), Some(127));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("plugin not found"));
    assert!(stderr.contains("aoctl-nonexistent"));
}

#[test]
fn env_dir_plugin_wins_and_args_pass_through() {
    let tmp = TempDir::new().unwrap();
    let plugin = tmp.path().join("aoctl-foo");
    write_plugin(&plugin, "from-env", 0);

    let out = run_aoctl(
        &["foo", "bar", "baz", "--qux"],
        Some(tmp.path()),
        None,
        &[],
    );

    assert!(out.status.success(), "exit = {:?}", out.status.code());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.trim(), "from-env bar baz --qux");
}

#[test]
fn plugin_exit_code_propagates() {
    let tmp = TempDir::new().unwrap();
    let plugin = tmp.path().join("aoctl-foo");
    write_plugin(&plugin, "marker", 42);

    let out = run_aoctl(&["foo"], Some(tmp.path()), None, &[]);
    assert_eq!(out.status.code(), Some(42));
}

#[test]
fn path_fallback_finds_plugin_when_env_unset() {
    let tmp = TempDir::new().unwrap();
    let plugin = tmp.path().join("aoctl-foo");
    write_plugin(&plugin, "from-path", 0);

    let out = run_aoctl(&["foo", "hi"], None, None, &[tmp.path()]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.trim(), "from-path hi");
}

#[test]
fn env_dir_beats_path_when_both_have_the_plugin() {
    let env_dir = TempDir::new().unwrap();
    let path_dir = TempDir::new().unwrap();
    write_plugin(&env_dir.path().join("aoctl-foo"), "winner-env", 0);
    write_plugin(&path_dir.path().join("aoctl-foo"), "loser-path", 0);

    let out = run_aoctl(
        &["foo"],
        Some(env_dir.path()),
        None,
        &[path_dir.path()],
    );
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.trim(), "winner-env");
}

#[test]
fn plugin_list_enumerates_binaries_across_sources() {
    let env_dir = TempDir::new().unwrap();
    let path_dir = TempDir::new().unwrap();
    write_plugin(&env_dir.path().join("aoctl-alpha"), "a", 0);
    write_plugin(&path_dir.path().join("aoctl-beta"), "b", 0);
    // A plugin in PATH that shadows one in env — only env-source
    // should win in the output.
    write_plugin(&env_dir.path().join("aoctl-gamma"), "g-env", 0);
    write_plugin(&path_dir.path().join("aoctl-gamma"), "g-path", 0);

    // Isolate the aoctl binary so its `self_dir` doesn't pick up
    // the 20+ aoctl-* sibling binaries cargo builds into
    // target/debug. Without this, the kubectl-style "look next to
    // me" fallback enumerates every workspace plugin and the
    // assertion that exactly 3 plugins were found fails.
    // Hard-link (not copy) to avoid `ExecutableFileBusy` (ETXTBSY)
    // race when other tests in this binary spawn the same source
    // binary concurrently.
    let isolated = TempDir::new().unwrap();
    let aoctl_copy = isolated.path().join("aoctl");
    // Hard-link to dodge the ETXTBSY race; but fall back to copy when the
    // temp dir is on a different filesystem than the build tree (hard links
    // can't cross devices). A copy is a separate inode, so no busy race.
    if let Err(e) = fs::hard_link(aoctl_bin(), &aoctl_copy) {
        if e.kind() == std::io::ErrorKind::CrossesDevices {
            fs::copy(aoctl_bin(), &aoctl_copy).expect("copy aoctl (cross-device fallback)");
        } else {
            panic!("hard-link aoctl: {e}");
        }
    }

    let out = run_aoctl_at(
        &aoctl_copy,
        &["plugin", "list"],
        Some(env_dir.path()),
        None,
        &[path_dir.path()],
    );
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);

    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "expected 3 plugins, got {lines:?}");

    // Each line: `<short>\t<source>\t<abspath>`
    let names_and_sources: Vec<(&str, &str)> = lines
        .iter()
        .map(|l| {
            let mut parts = l.split('\t');
            (parts.next().unwrap(), parts.next().unwrap())
        })
        .collect();
    assert!(names_and_sources.contains(&("alpha", "env")));
    assert!(names_and_sources.contains(&("beta", "path")));
    // Gamma resolved via env, not shadowed by path copy.
    assert!(names_and_sources.contains(&("gamma", "env")));
}

/// Like `run_aoctl` but invokes a specific aoctl binary path,
/// useful for tests that need an isolated `self_dir` (no sibling
/// `aoctl-*` plugins next to the running binary).
fn run_aoctl_at(
    aoctl_path: &Path,
    args: &[&str],
    plugin_dir: Option<&Path>,
    install_dir: Option<&Path>,
    path_dirs: &[&Path],
) -> std::process::Output {
    let mut cmd = Command::new(aoctl_path);
    cmd.args(args);
    cmd.env_clear();
    cmd.env("AO_MODE", "human");
    if let Some(p) = plugin_dir {
        cmd.env("AO_PLUGIN_DIR", p);
    }
    let _ = install_dir;
    if !path_dirs.is_empty() {
        let joined: Vec<String> = path_dirs
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        cmd.env("PATH", joined.join(":"));
    }
    cmd.output().expect("spawn aoctl")
}

#[test]
fn plugin_path_resolves_without_execing() {
    let tmp = TempDir::new().unwrap();
    let plugin_path = tmp.path().join("aoctl-foo");
    // Note: write a plugin that would fail if actually run — proof
    // that `aoctl plugin path` does not exec it.
    write_plugin(&plugin_path, "should-not-run", 99);

    let out = run_aoctl(
        &["plugin", "path", "foo"],
        Some(tmp.path()),
        None,
        &[],
    );
    assert!(out.status.success(), "exit = {:?}", out.status.code());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.trim(), plugin_path.display().to_string());
}

#[test]
fn plugin_path_for_missing_plugin_is_127() {
    let out = run_aoctl(&["plugin", "path", "nope"], None, None, &[]);
    assert_eq!(out.status.code(), Some(127));
}

#[test]
fn non_executable_file_is_not_a_plugin() {
    let tmp = TempDir::new().unwrap();
    let not_exec = tmp.path().join("aoctl-foo");
    fs::write(&not_exec, "#!/bin/sh\necho nope\n").unwrap();
    // Deliberately leave without execute bit.

    let out = run_aoctl(&["foo"], Some(tmp.path()), None, &[]);
    assert_eq!(out.status.code(), Some(127));
}

#[test]
fn elapsed_flag_prints_timing_to_stderr() {
    let tmp = TempDir::new().unwrap();
    write_plugin(&tmp.path().join("aoctl-foo"), "ok", 0);

    let out = run_aoctl(&["--elapsed", "foo"], Some(tmp.path()), None, &[]);
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("elapsed"),
        "expected 'elapsed' in stderr, got {stderr:?}",
    );
}

// ═══════════════════════════════════════════════════════════════════
// Agent-mode JSON help
// ═══════════════════════════════════════════════════════════════════

/// Same as run_aoctl but forces agent mode via AI_AGENT=1 so the
/// dispatcher emits the JSON help schema.
fn run_aoctl_agent(
    args: &[&str],
    plugin_dir: Option<&Path>,
    path_dirs: &[&Path],
) -> std::process::Output {
    let mut cmd = Command::new(aoctl_bin());
    cmd.args(args);
    cmd.env_clear();
    cmd.env("AI_AGENT", "1");
    if let Some(p) = plugin_dir {
        cmd.env("AO_PLUGIN_DIR", p);
    }
    if !path_dirs.is_empty() {
        let joined: Vec<String> = path_dirs
            .iter().map(|p| p.to_string_lossy().into_owned()).collect();
        cmd.env("PATH", joined.join(":"));
    }
    cmd.output().expect("spawn aoctl")
}

#[test]
fn help_in_agent_mode_emits_valid_json() {
    let out = run_aoctl_agent(&[], None, &[]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let _parsed: serde_json::Value = serde_json::from_str(&stdout)
        .expect("stdout should be valid JSON");
}

#[test]
fn json_help_reports_installed_plugins() {
    let tmp = TempDir::new().unwrap();
    write_plugin(&tmp.path().join("aoctl-obs"), "ok", 0);
    write_plugin(&tmp.path().join("aoctl-mft"), "ok", 0);

    let out = run_aoctl_agent(&["--help"], Some(tmp.path()), &[]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    let installed = parsed["installed_plugins"]
        .as_array().expect("installed_plugins array");
    let names: Vec<&str> = installed.iter()
        .filter_map(|p| p["name"].as_str()).collect();
    assert!(names.contains(&"obs"), "expected obs in {names:?}");
    assert!(names.contains(&"mft"), "expected mft in {names:?}");
}

#[test]
fn json_help_describes_plugin_subcommand_tree() {
    let out = run_aoctl_agent(&[], None, &[]);
    let parsed: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    // Dispatcher's own command tree is present
    assert!(parsed["commands"][""].is_object());
    assert!(parsed["commands"]["plugin"].is_object());
    assert!(parsed["commands"]["plugin.list"].is_object());
    assert!(parsed["commands"]["plugin.path"].is_object());
    // --elapsed flag is documented
    let root_flags = parsed["commands"][""]["flags"]
        .as_array().expect("root flags");
    assert!(root_flags.iter().any(|f| f["name"] == "elapsed"));
}

#[test]
fn json_help_includes_well_known_plugins_with_install_status() {
    let tmp = TempDir::new().unwrap();
    write_plugin(&tmp.path().join("aoctl-mft"), "ok", 0);

    let out = run_aoctl_agent(&["--help"], Some(tmp.path()), &[]);
    let parsed: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    let well_known = parsed["well_known_plugins"]
        .as_array().expect("well_known_plugins array");

    let mft = well_known.iter().find(|p| p["short"] == "mft")
        .expect("mft in well-known plugins");
    assert_eq!(mft["installed"], true);
}

#[test]
fn json_help_includes_maturity_per_plugin() {
    let out = run_aoctl_agent(&[], None, &[]);
    let parsed: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    let well_known = parsed["well_known_plugins"].as_array().unwrap();

    // Every plugin entry carries a maturity tier.
    for p in well_known {
        let maturity = p["maturity"].as_str()
            .unwrap_or_else(|| panic!("missing maturity on {:?}", p));
        assert!(matches!(maturity, "shipped" | "planned" | "reserved"),
            "unexpected maturity {maturity} on plugin {:?}", p["short"]);
    }

    // Concrete commitments customers rely on:
    let find = |short: &str| well_known.iter()
        .find(|p| p["short"] == short)
        .unwrap_or_else(|| panic!("short {short:?} not in JSON help"));
    assert_eq!(find("obs")["maturity"], "shipped");
    assert_eq!(find("mft")["maturity"], "shipped");
    assert_eq!(find("wge")["maturity"], "shipped");
    assert_eq!(find("pct")["maturity"], "shipped");
    assert_eq!(find("dsc")["maturity"], "shipped");
    assert_eq!(find("mig")["maturity"], "shipped");
    assert_eq!(find("rec")["maturity"], "reserved");
    assert_eq!(find("prg")["maturity"], "reserved");
}

#[test]
fn json_help_carries_search_order_metadata() {
    let out = run_aoctl_agent(&[], None, &[]);
    let parsed: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    let search = parsed["search_order"].as_array().expect("search_order array");
    assert_eq!(search.len(), 3);
    assert_eq!(search[0]["source"], "env");
    assert_eq!(search[1]["source"], "install");
    assert_eq!(search[2]["source"], "path");
}

// ═══════════════════════════════════════════════════════════════════
// End-to-end — dispatch to real aoctl-obs and aoctl-mft binaries
// ═══════════════════════════════════════════════════════════════════

/// Locate a sibling cargo-built binary from the aoctl target dir.
/// Cargo puts `aoctl-obs`, `aoctl-mft`, etc. in the same target dir
/// as our `aoctl` test binary, so the parent of CARGO_BIN_EXE_aoctl
/// contains them.
fn sibling_bin(name: &str) -> Option<PathBuf> {
    let me = aoctl_bin();
    let parent = me.parent()?;
    let candidate = parent.join(name);
    if candidate.exists() { Some(candidate) } else { None }
}

#[test]
fn dispatcher_can_invoke_real_aoctl_obs() {
    // Locate the real aoctl-obs binary in the same target dir.
    let obs = match sibling_bin("aoctl-obs") {
        Some(p) => p,
        None => {
            eprintln!("aoctl-obs not built alongside aoctl; skipping");
            return;
        }
    };
    // Place it in a tempdir as AO_PLUGIN_DIR.
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("aoctl-obs");
    fs::copy(&obs, &dest).unwrap();
    let mut perms = fs::metadata(&dest).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&dest, perms).unwrap();

    // Ask the real aoctl-obs binary via the dispatcher for its help schema.
    let mut cmd = Command::new(aoctl_bin());
    cmd.args(["obs", "--help"]);
    cmd.env_clear();
    cmd.env("AI_AGENT", "1");
    cmd.env("AO_PLUGIN_DIR", tmp.path());
    let out = cmd.output().expect("spawn");

    assert!(out.status.success(),
        "aoctl obs --help failed: stderr={:?}",
        String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout)
        .expect("aoctl-obs should emit JSON help in agent mode");
    assert_eq!(parsed["name"], "aoctl-obs");
}

#[test]
fn dispatcher_can_invoke_real_aoctl_mft() {
    let mft = match sibling_bin("aoctl-mft") {
        Some(p) => p,
        None => {
            eprintln!("aoctl-mft not built alongside aoctl; skipping");
            return;
        }
    };
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("aoctl-mft");
    fs::copy(&mft, &dest).unwrap();
    let mut perms = fs::metadata(&dest).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&dest, perms).unwrap();

    let mut cmd = Command::new(aoctl_bin());
    cmd.args(["mft", "--help"]);
    cmd.env_clear();
    cmd.env("AI_AGENT", "1");
    cmd.env("AO_PLUGIN_DIR", tmp.path());
    let out = cmd.output().expect("spawn");

    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout)
        .expect("aoctl-mft should emit JSON help in agent mode");
    assert_eq!(parsed["name"], "aoctl-mft");
}

#[test]
fn exit_code_from_plugin_is_forwarded() {
    let tmp = TempDir::new().unwrap();
    write_plugin(&tmp.path().join("aoctl-fail"), "boom", 7);
    let out = run_aoctl(&["fail"], Some(tmp.path()), None, &[]);
    assert_eq!(out.status.code(), Some(7),
        "expected dispatcher to forward exit 7 from plugin");
}
