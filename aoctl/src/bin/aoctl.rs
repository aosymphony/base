//! `aoctl` dispatcher binary.
//!
//! See crate docs in `lib.rs` for the design model.

use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use aoctl::{list_plugins, resolve, Env, Source, WELL_KNOWN_PLUGINS};

const EXIT_PLUGIN_NOT_FOUND: u8 = 127;
const EXIT_USAGE: u8 = 2;

fn main() -> ExitCode {
    // Hand-parsed instead of using clap's subcommand machinery —
    // kubectl-style dispatch needs `aoctl <plugin> <args...>` to
    // pass every arg after <plugin> through verbatim, including
    // flags that would otherwise be consumed by clap. Clap's
    // `allow_external_subcommands` works but mixes uncomfortably
    // with a real `plugin list` subcommand of our own. Doing it by
    // hand keeps the two modes cleanly separated.
    let argv: Vec<String> = std::env::args().collect();
    let elapsed_start = Instant::now();

    // argv[0] is our own name; drop it.
    let args: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();

    // Extract global --elapsed/-e if present anywhere before the
    // plugin name. kubectl convention is that the dispatcher's
    // flags come first, before the subcommand. We only look at
    // leading args; once we hit a non-flag, everything else is
    // plugin-bound.
    let (elapsed, rest) = extract_elapsed(&args);

    let result = run(&rest, elapsed, elapsed_start);
    ExitCode::from(result)
}

/// Extract the `--elapsed`/`-e` flag from leading args. Returns
/// `(flag, remaining_args)` where `flag` is true iff the flag was
/// present in a leading-position (before the plugin name).
fn extract_elapsed<'a>(args: &[&'a str]) -> (bool, Vec<&'a str>) {
    let mut elapsed = false;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--elapsed" | "-e" => {
                elapsed = true;
                i += 1;
            }
            _ => break,
        }
    }
    (elapsed, args[i..].to_vec())
}

fn run(args: &[&str], elapsed: bool, started: Instant) -> u8 {
    // Bare `aoctl` or `aoctl --help`: print help.
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" || args[0] == "help" {
        print_help();
        return 0;
    }

    // `aoctl --version` / `-V`.
    if args[0] == "--version" || args[0] == "-V" {
        println!("aoctl {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }

    // `aoctl plugin list` / `aoctl plugin path <n>`.
    if args[0] == "plugin" {
        return plugin_subcommand(&args[1..], elapsed, started);
    }

    // Everything else: dispatch to a plugin.
    let plugin_name = args[0];
    let plugin_args = &args[1..];

    let env = Env::from_process();
    let Some(resolved) = resolve(&env, plugin_name) else {
        eprintln!(
            "aoctl: plugin not found: aoctl-{plugin_name}\n\
             searched: ${envvar} (unset or no match), {install}, $PATH",
            envvar = aoctl::AO_PLUGIN_DIR_ENV,
            install = env.effective_install_dir().display(),
        );
        return EXIT_PLUGIN_NOT_FOUND;
    };

    let status = Command::new(&resolved.path)
        .args(plugin_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();

    let code = match status {
        Ok(s) => s.code().unwrap_or(1) as u8,
        Err(e) => {
            eprintln!(
                "aoctl: failed to exec {}: {}",
                resolved.path.display(),
                e
            );
            return 1;
        }
    };

    if elapsed {
        eprintln!("aoctl: elapsed {:.3?}", started.elapsed());
    }
    code
}

fn plugin_subcommand(args: &[&str], elapsed: bool, started: Instant) -> u8 {
    let env = Env::from_process();

    match args.first().copied() {
        None | Some("list") => {
            for p in list_plugins(&env) {
                let source_label = match p.source {
                    Source::Env => "env",
                    Source::Install => "install",
                    Source::SelfDir => "self",
                    Source::Path => "path",
                };
                println!("{}\t{}\t{}", p.name, source_label, p.path.display());
            }
            if elapsed {
                eprintln!("aoctl: elapsed {:.3?}", started.elapsed());
            }
            0
        }
        Some("path") => {
            let Some(name) = args.get(1) else {
                eprintln!("aoctl: usage: aoctl plugin path <n>");
                return EXIT_USAGE;
            };
            match resolve(&env, name) {
                Some(r) => {
                    println!("{}", r.path.display());
                    0
                }
                None => {
                    eprintln!("aoctl: plugin not found: aoctl-{name}");
                    EXIT_PLUGIN_NOT_FOUND
                }
            }
        }
        Some(other) => {
            eprintln!(
                "aoctl: unknown 'plugin' subcommand: {other}\n\
                 usage: aoctl plugin [list|path <n>]",
            );
            EXIT_USAGE
        }
    }
}

fn print_help() {
    let env = Env::from_process();
    let mode = base_cli_common::agent_mode::AgentMode::detect_from(
        &base_cli_common::agent_mode::EnvProbe::real(),
    );
    if base_cli_common::help_schema::wants_json_help(&mode) {
        print_help_json(&env);
        return;
    }
    print_help_text(&env);
}

/// Human-readable `aoctl --help` output — the original shape, kept
/// intact for TTY / `--human` / piped-but-not-agent-signalled cases.
fn print_help_text(env: &Env) {
    println!("aoctl {} — AO Platform dispatcher", env!("CARGO_PKG_VERSION"));
    println!();
    println!("USAGE:");
    println!("    aoctl [-e|--elapsed] <plugin> [plugin-args...]");
    println!("    aoctl plugin list");
    println!("    aoctl plugin path <n>");
    println!("    aoctl --version");
    println!();
    println!("PLUGINS:");
    println!();
    println!("  SHIPPED (usable today):");
    print_plugin_group(env, aoctl::PluginMaturity::Shipped);
    println!();
    println!("  PLANNED (on the roadmap; backing crates exist):");
    print_plugin_group(env, aoctl::PluginMaturity::Planned);
    println!();
    println!("  RESERVED (short code reserved; no product design yet):");
    print_plugin_group(env, aoctl::PluginMaturity::Reserved);

    println!();
    println!("SEARCH ORDER:");
    println!(
        "    1. ${} = {}",
        aoctl::AO_PLUGIN_DIR_ENV,
        env.plugin_dir
            .as_ref()
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_else(|| "(unset)".to_string()),
    );
    println!("    2. {}", env.effective_install_dir().display());
    println!("    3. $PATH");
}

/// Agent-mode `aoctl --help` — a JSON schema that aggregates the
/// dispatcher's own capabilities with a list of installed plugins.
/// Plugins' own `--help-json` output is NOT recursively fetched
/// here (that would launch a subprocess per plugin per help call,
/// which is unnecessarily expensive); agents can follow up with
/// `AI_AGENT=1 aoctl <plugin> --help` to get each plugin's schema.
fn print_help_json(env: &Env) {
    let plugins: Vec<serde_json::Value> = list_plugins(env)
        .into_iter()
        .map(|p| {
            serde_json::json!({
                "name": p.name,
                "path": p.path.display().to_string(),
                "source": match p.source {
                    Source::Env => "env",
                    Source::Install => "install",
                    Source::SelfDir => "self",
                    Source::Path => "path",
                },
            })
        })
        .collect();

    let well_known: Vec<serde_json::Value> = WELL_KNOWN_PLUGINS
        .iter()
        .map(|p| {
            let resolved = resolve(env, p.short);
            serde_json::json!({
                "short": p.short,
                "long": p.long,
                "maturity": p.maturity.as_str(),
                "installed": resolved.is_some(),
                "path": resolved.as_ref().map(|r| r.path.display().to_string()),
            })
        })
        .collect();

    let schema = serde_json::json!({
        "name": "aoctl",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "AO Platform — kubectl-style plugin dispatcher",
        "commands": {
            "": {
                "path": [],
                "description": "Dispatch to `aoctl-<plugin>` binaries on PATH or the install dir.",
                "flags": [
                    {
                        "name": "elapsed",
                        "long": "elapsed",
                        "short": "e",
                        "type": "bool",
                        "takes_value": false,
                        "required": false,
                        "help": "Print wall-clock elapsed time at the end."
                    }
                ],
                "subcommands": ["plugin"]
            },
            "plugin": {
                "path": ["plugin"],
                "description": "Introspect installed plugins.",
                "flags": [],
                "subcommands": ["list", "path"]
            },
            "plugin.list": {
                "path": ["plugin", "list"],
                "description": "List every discovered aoctl-* plugin on PATH and in the install dir.",
                "flags": [],
                "subcommands": []
            },
            "plugin.path": {
                "path": ["plugin", "path"],
                "description": "Print the filesystem path where a named plugin resolves.",
                "flags": [],
                "subcommands": []
            }
        },
        "well_known_plugins": well_known,
        "installed_plugins": plugins,
        "search_order": [
            {
                "step": 1,
                "source": "env",
                "env_var": aoctl::AO_PLUGIN_DIR_ENV,
                "value": env.plugin_dir.as_ref().map(|v| v.to_string_lossy().into_owned()),
            },
            {
                "step": 2,
                "source": "install",
                "path": env.effective_install_dir().display().to_string(),
            },
            {
                "step": 3,
                "source": "path",
            }
        ]
    });
    let s = serde_json::to_string_pretty(&schema).unwrap_or_else(|_| "{}".into());
    println!("{s}");
}

fn source_tag(s: &Source) -> &'static str {
    match s {
        Source::Env => "env",
        Source::Install => "install",
        Source::SelfDir => "self",
        Source::Path => "path",
    }
}

/// Print the subset of well-known plugins matching a given maturity
/// tier in the human `aoctl --help` output. Each line reports
/// install status ([path] / [install] / [env] if present,
/// [not installed] otherwise).
fn print_plugin_group(env: &Env, maturity: aoctl::PluginMaturity) {
    for p in WELL_KNOWN_PLUGINS.iter().filter(|p| p.maturity == maturity) {
        let status = match resolve(env, p.short) {
            Some(r) => format!("[{}]", source_tag(&r.source)),
            None => "[not installed]".to_string(),
        };
        println!("    {:<5} {:<22} {}", p.short, p.long, status);
    }
}
