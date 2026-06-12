//! # Agent-mode `--help-json` — structured command schema emission
//!
//! Walks a `clap::Command` tree and emits a machine-readable JSON
//! description so AI agents can discover the CLI's command surface
//! without scraping prose `--help` text.
//!
//! ## Triggers
//!
//! A CLI plugin wires this up by:
//! 1. Checking for `--help-json` as a short-circuit at the top of
//!    `main()` (before clap parses normally). If seen, walk the
//!    command tree and emit the schema.
//! 2. Checking for `--help` under auto-detected agent mode. Same
//!    emission; treat agent-mode `--help` as implicit `--help-json`.
//!
//! ## Schema shape
//!
//! A bespoke simple JSON (not JSON Schema). The goal is that any
//! language with basic JSON parsing can consume it. Shape:
//!
//! ```json
//! {
//!   "name": "aoctl-obsy",
//!   "description": "Manage observability manifests: dashboards, rules, views.",
//!   "flags": [
//!     {"name": "kv-path", "type": "path", "required": false,
//!      "default": null, "env": "AO_KV_PATH",
//!      "description": "Path to the KV store (redb file location)."}
//!   ],
//!   "subcommands": [
//!     {"name": "dashboards", "description": "Manage dashboards.",
//!      "flags": [...], "subcommands": [...]}
//!   ]
//! }
//! ```
//!
//! Flag `type` is one of: `"bool"`, `"string"`, `"path"`, `"number"`,
//! `"list"`. Derived from `ArgAction` and heuristic inspection of
//! value names. For enum-valued flags the `type` remains `"string"`
//! with an additional `"choices"` array.

use clap::builder::ValueRange;
use clap::{Arg, ArgAction, Command};
use serde::Serialize;

// ═══════════════════════════════════════════════════════════════════
// Schema types
// ═══════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Serialize)]
pub struct CommandSchema {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<FlagSchema>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub positional: Vec<PositionalSchema>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subcommands: Vec<CommandSchema>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FlagSchema {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short: Option<String>,
    #[serde(rename = "type")]
    pub flag_type: String,
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PositionalSchema {
    pub name: String,
    #[serde(rename = "type")]
    pub arg_type: String,
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

// ═══════════════════════════════════════════════════════════════════
// Walk
// ═══════════════════════════════════════════════════════════════════

/// Walk a clap `Command` into a JSON-serialisable [`CommandSchema`].
/// Recursive on subcommands.
pub fn command_to_schema(cmd: &Command) -> CommandSchema {
    let mut flags = Vec::new();
    let mut positional = Vec::new();

    for arg in cmd.get_arguments() {
        // Clap's help-flag (`--help`) is present on every command by
        // default; skip it since agents know about it and it adds noise.
        if arg.get_id() == "help" || arg.get_id() == "version" {
            continue;
        }
        if arg.is_positional() {
            positional.push(arg_to_positional(arg));
        } else {
            flags.push(arg_to_flag(arg));
        }
    }

    let subcommands: Vec<CommandSchema> = cmd.get_subcommands()
        .filter(|s| !s.is_hide_set())
        .map(command_to_schema)
        .collect();

    let description = cmd.get_about().map(|s| strip_styled(s));

    CommandSchema {
        name: cmd.get_name().to_string(),
        description,
        flags,
        positional,
        subcommands,
    }
}

fn arg_to_flag(arg: &Arg) -> FlagSchema {
    let flag_type = infer_flag_type(arg);
    let default = arg.get_default_values()
        .iter().next()
        .map(|os| os.to_string_lossy().to_string());
    let env = arg.get_env()
        .map(|os| os.to_string_lossy().to_string());
    let description = arg.get_help().map(|s| strip_styled(s));
    let choices: Vec<String> = arg.get_possible_values()
        .iter()
        .map(|pv| pv.get_name().to_string())
        .collect();

    FlagSchema {
        name: arg.get_long().unwrap_or_else(|| arg.get_id().as_str()).to_string(),
        short: arg.get_short().map(|c| c.to_string()),
        flag_type,
        required: arg.is_required_set(),
        default,
        env,
        description,
        choices,
    }
}

fn arg_to_positional(arg: &Arg) -> PositionalSchema {
    PositionalSchema {
        name: arg.get_id().as_str().to_string(),
        arg_type: infer_positional_type(arg),
        required: arg.is_required_set(),
        description: arg.get_help().map(|s| strip_styled(s)),
    }
}

/// Determine the schema `type` for a flag from its clap action +
/// value hints.
fn infer_flag_type(arg: &Arg) -> String {
    match arg.get_action() {
        ArgAction::SetTrue | ArgAction::SetFalse => "bool".into(),
        ArgAction::Count => "number".into(),
        ArgAction::Append => "list".into(),
        _ => {
            // Value-taking flag. Inspect value names for hints.
            let names: Vec<_> = arg.get_value_names()
                .map(|v| v.to_vec())
                .unwrap_or_default();
            if let Some(hint) = names.first() {
                let lower = hint.to_ascii_lowercase();
                if lower.contains("path") || lower.contains("file") || lower.contains("dir") {
                    return "path".into();
                }
                if lower.contains("num") || lower.contains("count") || lower.contains("size") {
                    return "number".into();
                }
            }
            // Could be multi-valued
            if matches!(arg.get_num_args(), Some(r) if r != ValueRange::SINGLE) {
                return "list".into();
            }
            "string".into()
        }
    }
}

fn infer_positional_type(arg: &Arg) -> String {
    let names: Vec<_> = arg.get_value_names()
        .map(|v| v.to_vec())
        .unwrap_or_default();
    if let Some(hint) = names.first() {
        let lower = hint.to_ascii_lowercase();
        if lower.contains("path") || lower.contains("file") || lower.contains("dir") {
            return "path".into();
        }
        if lower.contains("num") || lower.contains("count") {
            return "number".into();
        }
    }
    if matches!(arg.get_num_args(), Some(r) if r != ValueRange::SINGLE) {
        return "list".into();
    }
    "string".into()
}

/// Strip ANSI style codes from a clap `StyledStr` and return the
/// resulting plain text. Clap's `StyledStr: Display` honours the
/// detected terminal, but for agent consumption we always want plain
/// text.
fn strip_styled<S: std::fmt::Display>(s: S) -> String {
    s.to_string()
}

// ═══════════════════════════════════════════════════════════════════
// Argv pre-parsing — detect --help-json
// ═══════════════════════════════════════════════════════════════════

/// Scan argv for `--help-json` (or equivalent). Returns true if
/// found. Callers invoke this at the very top of `main()` before
/// clap parses normally, so an unknown-subcommand error from clap
/// doesn't swallow the flag.
///
/// Also scans for `--help-json` following a subcommand name. When
/// found after a subcommand path, returns true but the caller is
/// responsible for walking to the right subtree.
pub fn wants_help_json(argv: &[String]) -> bool {
    argv.iter().any(|a| a == "--help-json" || a == "--help=json")
}

/// Extract the subcommand path from argv (the sequence of
/// non-flag words up to the first flag or the end). Used with
/// [`wants_help_json`] to locate the subtree to emit.
pub fn subcommand_path(argv: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    // Skip argv[0] (the binary name)
    for arg in argv.iter().skip(1) {
        if arg.starts_with('-') {
            // Stop at the first flag — subcommand words come before flags
            // in clap's parse model.
            break;
        }
        out.push(arg.clone());
    }
    out
}

/// Walk from `cmd` to the subcommand identified by `path`. Returns
/// `None` if any path segment doesn't match a subcommand of the
/// current node. Used by `handle_help_json` to emit a subtree.
pub fn find_subcommand<'a>(cmd: &'a Command, path: &[String]) -> Option<&'a Command> {
    let mut cur = cmd;
    for seg in path {
        cur = cur.find_subcommand(seg)?;
    }
    Some(cur)
}

// ═══════════════════════════════════════════════════════════════════
// Emission helper
// ═══════════════════════════════════════════════════════════════════

/// One-call convenience: given the argv and a clap `Command`, if
/// `--help-json` was requested, walk to the right subtree, emit the
/// JSON to stdout, and return `Ok(true)` (caller should exit). If
/// no help-json was requested, returns `Ok(false)` and the caller
/// continues with normal clap parsing.
pub fn handle_help_json(
    argv: &[String],
    cmd: &Command,
) -> std::io::Result<bool> {
    if !wants_help_json(argv) {
        return Ok(false);
    }
    let path = subcommand_path(argv);
    let target = find_subcommand(cmd, &path).unwrap_or(cmd);
    let schema = command_to_schema(target);
    let json = serde_json::to_string_pretty(&schema)
        .map_err(std::io::Error::other)?;
    println!("{json}");
    Ok(true)
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{Arg, Command};

    fn sample_cmd() -> Command {
        Command::new("aoctl-obsy")
            .about("Manage observability manifests")
            .arg(Arg::new("kv-path")
                .long("kv-path")
                .env("AO_KV_PATH")
                .help("Path to the KV store")
                .value_name("PATH"))
            .arg(Arg::new("verbose")
                .long("verbose")
                .short('v')
                .action(ArgAction::SetTrue)
                .help("Enable verbose output"))
            .arg(Arg::new("namespace")
                .long("namespace")
                .short('n')
                .default_value("default")
                .help("Default namespace"))
            .subcommand(
                Command::new("dashboards")
                    .about("Manage dashboards")
                    .subcommand(
                        Command::new("list")
                            .about("List dashboards")
                            .arg(Arg::new("selector")
                                .short('l')
                                .long("selector")
                                .help("Label selector")),
                    )
                    .subcommand(
                        Command::new("get")
                            .about("Get a dashboard by name")
                            .arg(Arg::new("name")
                                .required(true)
                                .help("Dashboard name")),
                    ),
            )
    }

    // ── schema walk ─────────────────────────────────────────────

    #[test]
    fn walks_top_level_command() {
        let schema = command_to_schema(&sample_cmd());
        assert_eq!(schema.name, "aoctl-obsy");
        assert_eq!(schema.description.as_deref(), Some("Manage observability manifests"));
    }

    #[test]
    fn walks_flags_with_env_default_and_description() {
        let schema = command_to_schema(&sample_cmd());
        let kv = schema.flags.iter().find(|f| f.name == "kv-path").unwrap();
        assert_eq!(kv.env.as_deref(), Some("AO_KV_PATH"));
        assert_eq!(kv.flag_type, "path");
        assert!(!kv.required);
        let ns = schema.flags.iter().find(|f| f.name == "namespace").unwrap();
        assert_eq!(ns.default.as_deref(), Some("default"));
        assert_eq!(ns.short.as_deref(), Some("n"));
    }

    #[test]
    fn detects_bool_flag() {
        let schema = command_to_schema(&sample_cmd());
        let v = schema.flags.iter().find(|f| f.name == "verbose").unwrap();
        assert_eq!(v.flag_type, "bool");
    }

    #[test]
    fn strips_help_and_version_flags() {
        let schema = command_to_schema(&sample_cmd());
        assert!(schema.flags.iter().all(|f| f.name != "help"));
        assert!(schema.flags.iter().all(|f| f.name != "version"));
    }

    #[test]
    fn walks_subcommands_recursively() {
        let schema = command_to_schema(&sample_cmd());
        assert_eq!(schema.subcommands.len(), 1);
        let dash = &schema.subcommands[0];
        assert_eq!(dash.name, "dashboards");
        assert_eq!(dash.subcommands.len(), 2);
        let names: Vec<_> = dash.subcommands.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"list"));
        assert!(names.contains(&"get"));
    }

    #[test]
    fn positional_arg_captured_separately_from_flags() {
        let schema = command_to_schema(&sample_cmd());
        let dash = &schema.subcommands[0];
        let get = dash.subcommands.iter().find(|s| s.name == "get").unwrap();
        // Positional `name` should be in positional[], not flags[]
        assert_eq!(get.positional.len(), 1);
        assert_eq!(get.positional[0].name, "name");
        assert!(get.positional[0].required);
    }

    // ── argv introspection ─────────────────────────────────────

    #[test]
    fn wants_help_json_detects_flag() {
        let argv = vec!["aoctl-obsy".into(), "--help-json".into()];
        assert!(wants_help_json(&argv));
    }

    #[test]
    fn wants_help_json_detects_equals_form() {
        let argv = vec!["aoctl-obsy".into(), "--help=json".into()];
        assert!(wants_help_json(&argv));
    }

    #[test]
    fn wants_help_json_false_when_absent() {
        let argv = vec!["aoctl-obsy".into(), "dashboards".into(), "list".into()];
        assert!(!wants_help_json(&argv));
    }

    #[test]
    fn subcommand_path_extracts_leading_words() {
        let argv = vec!["aoctl-obsy".into(), "dashboards".into(), "list".into(),
                        "--help-json".into()];
        assert_eq!(subcommand_path(&argv), vec!["dashboards", "list"]);
    }

    #[test]
    fn subcommand_path_stops_at_flag() {
        let argv = vec!["aoctl-obsy".into(), "dashboards".into(), "-v".into(),
                        "list".into()];
        assert_eq!(subcommand_path(&argv), vec!["dashboards"]);
    }

    #[test]
    fn subcommand_path_empty_for_top_level_only() {
        let argv = vec!["aoctl-obsy".into(), "--help-json".into()];
        assert_eq!(subcommand_path(&argv), Vec::<String>::new());
    }

    // ── find_subcommand ─────────────────────────────────────────

    #[test]
    fn find_subcommand_walks_valid_path() {
        let cmd = sample_cmd();
        let target = find_subcommand(&cmd,
            &["dashboards".to_string(), "list".to_string()]);
        assert!(target.is_some());
        assert_eq!(target.unwrap().get_name(), "list");
    }

    #[test]
    fn find_subcommand_returns_none_for_unknown_path() {
        let cmd = sample_cmd();
        let target = find_subcommand(&cmd, &["nonexistent".to_string()]);
        assert!(target.is_none());
    }

    #[test]
    fn find_subcommand_returns_root_for_empty_path() {
        let cmd = sample_cmd();
        let target = find_subcommand(&cmd, &[]);
        assert_eq!(target.unwrap().get_name(), "aoctl-obsy");
    }

    // ── JSON serialisation ─────────────────────────────────────

    #[test]
    fn schema_serialises_as_stable_json() {
        let schema = command_to_schema(&sample_cmd());
        let json = serde_json::to_string(&schema).unwrap();
        // Basic structural spot-checks
        assert!(json.contains("\"name\":\"aoctl-obsy\""));
        assert!(json.contains("\"subcommands\""));
        assert!(json.contains("\"dashboards\""));
    }

    #[test]
    fn schema_omits_empty_arrays_for_compact_output() {
        // A leaf command with only `--help` should end up with
        // empty flags[], empty subcommands[], empty positional[]
        // — all should be omitted thanks to skip_serializing_if.
        let leaf = Command::new("leaf").about("leafy");
        let schema = command_to_schema(&leaf);
        let json = serde_json::to_string(&schema).unwrap();
        assert!(!json.contains("\"flags\""));
        assert!(!json.contains("\"subcommands\""));
        assert!(!json.contains("\"positional\""));
    }

    // ── handle_help_json integration ───────────────────────────

    #[test]
    fn handle_help_json_returns_false_when_not_requested() {
        let argv = vec!["aoctl-obsy".into(), "dashboards".into(), "list".into()];
        let cmd = sample_cmd();
        let handled = handle_help_json(&argv, &cmd).unwrap();
        assert!(!handled);
    }

    // Note: a test that asserts the actual stdout would require
    // capturing println!; skipped here because the emission
    // behaviour is exercised via integration tests at the
    // aoctl-obsy binary level.
}
