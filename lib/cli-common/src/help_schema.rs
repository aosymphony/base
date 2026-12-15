//! # help_schema — machine-readable CLI help
//!
//! Walks a [`clap::Command`] tree via clap's reflection API and
//! emits a JSON schema suitable for AI agents and tooling that
//! want to discover what a CLI can do without scraping prose.
//!
//! Used by the machine help path: when `--help` is invoked AND the
//! caller ASKED for machine-readable help ([`wants_json_help`]:
//! `--output json`, `--agent`, or `AO_MODE=agent`), the CLI emits this
//! schema instead of clap's textual output. A piped stdout or an
//! agent-framework variable (`AI_AGENT`, `CLAUDE_CODE`, …) alone no
//! longer turns help into JSON: help is text unless asked for.
//!
//! ## Output shape
//!
//! ```json
//! {
//!   "name": "aoex-obsv",
//!   "version": "0.2.0",
//!   "description": "AO Platform — observability manifest CLI",
//!   "commands": {
//!     "": {
//!       "path": [],
//!       "description": "...",
//!       "flags": [
//!         { "name": "profile", "long": "profile", "type": "string",
//!           "takes_value": true, "required": false, "env": "AO_PROFILE" }
//!       ],
//!       "subcommands": ["dashboards", "rules", "views", "manifests",
//!                       "apply", "capacity"]
//!     },
//!     "dashboards": {
//!       "path": ["dashboards"],
//!       "description": "Manage dashboards (the Dashboard kind of obsv manifest).",
//!       "flags": [],
//!       "subcommands": ["list", "get", "apply", "validate", "delete",
//!                       "import", "export"]
//!     },
//!     "dashboards.apply": {
//!       "path": ["dashboards", "apply"],
//!       "description": "Apply (create or update) a dashboard from a YAML file.",
//!       "flags": [
//!         { "name": "file", "long": "file", "short": "f", "type": "path",
//!           "takes_value": true, "required": true, "env": null },
//!         { "name": "dry-run", "long": "dry-run", "type": "bool",
//!           "takes_value": false, "required": false, "env": null }
//!       ],
//!       "subcommands": []
//!     }
//!   }
//! }
//! ```
//!
//! ## Stable identifiers
//!
//! Each command has a dot-path identifier that agents can branch on.
//! Top-level is `""` (empty), first-level is `"dashboards"`, nested
//! is `"dashboards.apply"`. These are stable across versions unless
//! the command is renamed (which itself is a breaking API change).

use std::collections::BTreeMap;

use clap::{Arg, Command};
use serde::{Deserialize, Serialize};

// ═══════════════════════════════════════════════════════════════════
// Schema types
// ═══════════════════════════════════════════════════════════════════

/// The root schema emitted for a full CLI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelpSchema {
    pub name: String,
    pub version: Option<String>,
    pub description: Option<String>,
    /// Flat map of dot-path → command. Agents can navigate via the
    /// `subcommands` list on each entry and then look up the children
    /// by joining `path` with `.`.
    pub commands: BTreeMap<String, CommandEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandEntry {
    /// Segments from the root (exclusive) down to this command.
    pub path: Vec<String>,
    pub description: Option<String>,
    pub flags: Vec<FlagEntry>,
    /// Immediate child subcommand names (not dot-paths).
    pub subcommands: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlagEntry {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short: Option<String>,
    /// `"bool"`, `"string"`, `"path"`, `"enum"`, `"unknown"`.
    #[serde(rename = "type")]
    pub flag_type: String,
    /// True if the flag takes a value (i.e. `--file <PATH>`).
    pub takes_value: bool,
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub possible_values: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
}

// ═══════════════════════════════════════════════════════════════════
// Schema construction
// ═══════════════════════════════════════════════════════════════════

/// Build a full [`HelpSchema`] from a clap `Command`.
///
/// The command is typically built by calling
/// `<MyCli as clap::CommandFactory>::command()` — clap generates
/// this from the `#[derive(Parser)]` on the top-level struct.
pub fn build_schema(root: &Command) -> HelpSchema {
    let mut commands = BTreeMap::new();
    walk_command(root, &[], &mut commands);
    HelpSchema {
        name: root.get_name().to_string(),
        version: root.get_version().map(String::from),
        description: root
            .get_about()
            .map(|a| a.to_string())
            .or_else(|| root.get_long_about().map(|a| a.to_string())),
        commands,
    }
}

/// Recursively walk the command tree, populating `commands` keyed by
/// dot-path. `path` accumulates segments.
fn walk_command(
    cmd: &Command,
    path: &[String],
    commands: &mut BTreeMap<String, CommandEntry>,
) {
    let key = path.join(".");

    // Collect flag entries — skip help/version, those are clap-injected.
    let flags: Vec<FlagEntry> = cmd
        .get_arguments()
        .filter(|a| a.get_id() != "help" && a.get_id() != "version")
        .filter(|a| !a.is_positional())
        .map(flag_from_arg)
        .collect();

    // A HIDDEN SUBCOMMAND is no command of this listing (ao-ao
    // docs/md/steps.md): a build tool (`gen-man`), or a micro command the
    // caller holds no right to — the caller passes the tree shaped by the
    // right (ao-clap `command_spec::micro::shaped`), which hides those
    let subcommand_names: Vec<String> = cmd
        .get_subcommands()
        .filter(|s| s.get_name() != "help" && !s.is_hide_set())
        .map(|s| s.get_name().to_string())
        .collect();

    commands.insert(
        key,
        CommandEntry {
            path: path.to_vec(),
            description: cmd
                .get_about()
                .map(|a| a.to_string())
                .or_else(|| cmd.get_long_about().map(|a| a.to_string())),
            flags,
            subcommands: subcommand_names,
        },
    );

    for sub in cmd.get_subcommands() {
        if sub.get_name() == "help" || sub.is_hide_set() {
            continue;
        }
        let mut child_path = path.to_vec();
        child_path.push(sub.get_name().to_string());
        walk_command(sub, &child_path, commands);
    }
}

fn flag_from_arg(arg: &Arg) -> FlagEntry {
    let takes_value = matches!(
        arg.get_action(),
        clap::ArgAction::Set | clap::ArgAction::Append | clap::ArgAction::Count
    );
    // clap doesn't expose a rich type for a flag's value — we infer.
    let flag_type = if !takes_value {
        "bool"
    } else if !arg.get_possible_values().is_empty() {
        "enum"
    } else {
        // Peek at the value name — paths are a convention, not a type.
        let name_hint = arg
            .get_value_names()
            .and_then(|ns| ns.first())
            .map(|n| n.to_string().to_ascii_uppercase())
            .unwrap_or_default();
        if name_hint.contains("PATH") || name_hint.contains("FILE") {
            "path"
        } else {
            "string"
        }
    };

    let possible_values: Vec<String> = arg
        .get_possible_values()
        .iter()
        .map(|v| v.get_name().to_string())
        .collect();

    FlagEntry {
        name: arg.get_id().to_string(),
        long: arg.get_long().map(String::from),
        short: arg.get_short().map(|c| c.to_string()),
        flag_type: flag_type.to_string(),
        takes_value,
        required: arg.is_required_set(),
        env: arg
            .get_env()
            .and_then(|os| os.to_str())
            .map(String::from),
        possible_values,
        help: arg.get_help().map(|h| h.to_string()),
    }
}

// ═══════════════════════════════════════════════════════════════════
// Emission
// ═══════════════════════════════════════════════════════════════════

/// Serialize a schema as pretty JSON (newline-terminated).
pub fn to_json(schema: &HelpSchema) -> Result<String, serde_json::Error> {
    let mut s = serde_json::to_string_pretty(schema)?;
    s.push('\n');
    Ok(s)
}

/// Emit the schema on stdout. Callers typically gate this on
/// [`crate::agent_mode::AgentMode::help`] == `HelpFormat::Json`.
pub fn emit_json_help(schema: &HelpSchema) -> std::io::Result<()> {
    use std::io::Write;
    let s = to_json(schema)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    std::io::stdout().lock().write_all(s.as_bytes())
}

/// True when this process's `--help` must answer the JSON schema —
/// ONLY when the caller asked for it: `--output json` (or
/// `--output=json`), `--agent`, or `AO_MODE=agent`; `--human` /
/// `--output text|yaml` after them ask for text again (the last word
/// wins). The AUTO-DETECTED agent mode (a piped stdout, `AI_AGENT`,
/// `CLAUDE_CODE`, …) does NOT turn help into JSON: `aoex <family>
/// --help` printed the schema to every pipe and every agent shell,
/// and the router's `help` (which reads `--help` through a pipe)
/// printed it even at a terminal. `mode` is kept for the callers'
/// signature; the detected mode is not consulted.
pub fn wants_json_help(_mode: &crate::agent_mode::AgentMode) -> bool {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    asks_json_help(&argv, std::env::var("AO_MODE").ok().as_deref())
}

/// The rule of [`wants_json_help`] over an explicit argv (without the
/// program name) and the value of `AO_MODE`.
pub fn asks_json_help(argv: &[String], ao_mode: Option<&str>) -> bool {
    let mut json = ao_mode == Some("agent");
    let mut words = argv.iter().map(String::as_str);
    while let Some(w) = words.next() {
        match w {
            "--" => break,
            "--agent" | "--output=json" => json = true,
            "--human" | "--output=text" | "--output=yaml" => json = false,
            "--output" => match words.next() {
                Some("json") => json = true,
                Some(_) => json = false,
                None => {}
            },
            _ => {}
        }
    }
    json
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{Arg, ArgAction, Command};

    fn sample_cli() -> Command {
        Command::new("demo")
            .version("1.0")
            .about("A demo CLI for testing")
            .arg(
                Arg::new("profile")
                    .long("profile")
                    .short('p')
                    .env("DEMO_PROFILE")
                    .action(ArgAction::Set)
                    .help("Profile name"),
            )
            .arg(
                Arg::new("verbose")
                    .long("verbose")
                    .short('v')
                    .action(ArgAction::SetTrue)
                    .help("Enable verbose output"),
            )
            .subcommand(
                Command::new("dashboards")
                    .about("Manage dashboards")
                    .subcommand(
                        Command::new("list")
                            .about("List dashboards")
                            .arg(
                                Arg::new("selector")
                                    .long("selector")
                                    .short('l')
                                    .action(ArgAction::Set),
                            ),
                    )
                    .subcommand(
                        Command::new("apply")
                            .about("Apply a dashboard from a YAML file")
                            .arg(
                                Arg::new("file")
                                    .long("file")
                                    .short('f')
                                    .value_name("PATH")
                                    .required(true)
                                    .action(ArgAction::Set),
                            )
                            .arg(
                                Arg::new("dry-run")
                                    .long("dry-run")
                                    .action(ArgAction::SetTrue),
                            ),
                    ),
            )
            .subcommand(
                Command::new("mode-enum")
                    .about("Demo of enum values")
                    .arg(
                        Arg::new("fmt")
                            .long("fmt")
                            .action(ArgAction::Set)
                            .value_parser(["json", "text", "yaml"]),
                    ),
            )
    }

    #[test]
    fn schema_root_carries_name_and_version() {
        let schema = build_schema(&sample_cli());
        assert_eq!(schema.name, "demo");
        assert_eq!(schema.version.as_deref(), Some("1.0"));
        assert_eq!(schema.description.as_deref(), Some("A demo CLI for testing"));
    }

    #[test]
    fn root_command_entry_is_keyed_by_empty_string() {
        let schema = build_schema(&sample_cli());
        let root = schema.commands.get("").expect("root entry present");
        assert_eq!(root.path, Vec::<String>::new());
        assert!(root.subcommands.contains(&"dashboards".to_string()));
    }

    #[test]
    fn nested_subcommand_uses_dot_path() {
        let schema = build_schema(&sample_cli());
        assert!(schema.commands.contains_key("dashboards"));
        assert!(schema.commands.contains_key("dashboards.apply"));
        assert!(schema.commands.contains_key("dashboards.list"));
    }

    #[test]
    fn help_subcommand_is_filtered_out() {
        // clap auto-adds a `help` subcommand; we exclude it from the schema.
        let schema = build_schema(&sample_cli());
        assert!(!schema.commands.contains_key("help"));
        let root = schema.commands.get("").unwrap();
        assert!(!root.subcommands.contains(&"help".to_string()));
    }

    #[test]
    fn flag_with_env_var_records_env_name() {
        let schema = build_schema(&sample_cli());
        let root = schema.commands.get("").unwrap();
        let profile = root.flags.iter().find(|f| f.name == "profile")
            .expect("profile flag present");
        assert_eq!(profile.env.as_deref(), Some("DEMO_PROFILE"));
        assert_eq!(profile.long.as_deref(), Some("profile"));
        assert_eq!(profile.short.as_deref(), Some("p"));
        assert!(profile.takes_value);
    }

    #[test]
    fn boolean_flag_is_typed_bool() {
        let schema = build_schema(&sample_cli());
        let root = schema.commands.get("").unwrap();
        let verbose = root.flags.iter().find(|f| f.name == "verbose").unwrap();
        assert_eq!(verbose.flag_type, "bool");
        assert!(!verbose.takes_value);
    }

    #[test]
    fn path_flag_detected_via_value_name() {
        let schema = build_schema(&sample_cli());
        let apply = schema.commands.get("dashboards.apply").unwrap();
        let file = apply.flags.iter().find(|f| f.name == "file").unwrap();
        assert_eq!(file.flag_type, "path");
        assert!(file.required);
        assert!(file.takes_value);
    }

    #[test]
    fn enum_flag_records_possible_values() {
        let schema = build_schema(&sample_cli());
        let me = schema.commands.get("mode-enum").unwrap();
        let fmt = me.flags.iter().find(|f| f.name == "fmt").unwrap();
        assert_eq!(fmt.flag_type, "enum");
        assert_eq!(fmt.possible_values, vec!["json", "text", "yaml"]);
    }

    #[test]
    fn flags_inherit_help_text() {
        let schema = build_schema(&sample_cli());
        let root = schema.commands.get("").unwrap();
        let profile = root.flags.iter().find(|f| f.name == "profile").unwrap();
        assert_eq!(profile.help.as_deref(), Some("Profile name"));
    }

    #[test]
    fn flag_without_env_has_none() {
        let schema = build_schema(&sample_cli());
        let root = schema.commands.get("").unwrap();
        let verbose = root.flags.iter().find(|f| f.name == "verbose").unwrap();
        assert!(verbose.env.is_none());
    }

    #[test]
    fn to_json_is_valid_json() {
        let schema = build_schema(&sample_cli());
        let s = to_json(&schema).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(parsed["name"], "demo");
        assert_eq!(parsed["version"], "1.0");
        assert!(parsed["commands"].is_object());
    }

    #[test]
    fn json_omits_none_fields() {
        let schema = build_schema(&sample_cli());
        let s = to_json(&schema).unwrap();
        // verbose has no env — it shouldn't appear in the serialized form
        // Find the verbose entry and check its JSON doesn't include "env".
        let parsed: serde_json::Value = serde_json::from_str(&s).unwrap();
        let flags = parsed["commands"][""]["flags"].as_array().unwrap();
        let verbose = flags.iter().find(|f| f["name"] == "verbose").unwrap();
        assert!(verbose.get("env").is_none() || !verbose["env"].is_null(),
            "verbose.env should be omitted, got {:?}", verbose.get("env"));
    }

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn help_is_text_unless_json_is_asked_for() {
        // a plain --help (piped or under an agent: the argv is all there
        // is) is text
        assert!(!asks_json_help(&words("--help"), None));
        assert!(!asks_json_help(&words("help"), None));
        assert!(!asks_json_help(&words("--help"), Some("auto")));
        assert!(!asks_json_help(&words("--help"), Some("human")));
        // asked for: --output json, --agent, AO_MODE=agent
        assert!(asks_json_help(&words("--help --output json"), None));
        assert!(asks_json_help(&words("--output=json --help"), None));
        assert!(asks_json_help(&words("--agent --help"), None));
        assert!(asks_json_help(&words("--help"), Some("agent")));
        // the last word wins; text asked for again
        assert!(!asks_json_help(&words("--help --output text"), Some("agent")));
        assert!(!asks_json_help(&words("--agent --human --help"), None));
        assert!(!asks_json_help(&words("--output json --output yaml --help"), None));
        // after `--` nothing is an option
        assert!(!asks_json_help(&words("--help -- --output json"), None));
    }

    #[test]
    fn subcommands_list_is_sorted_stably() {
        // We rely on clap iteration order. Stability isn't guaranteed
        // by clap but is de facto insertion order; this test locks in
        // the current contract so a clap upgrade that changes the order
        // surfaces as a test failure rather than silent reshuffling.
        let schema = build_schema(&sample_cli());
        let root = schema.commands.get("").unwrap();
        assert_eq!(root.subcommands, vec!["dashboards", "mode-enum"]);
    }

    #[test]
    fn a_hidden_subcommand_is_no_command_of_the_listing() {
        let cmd = Command::new("aoex-x")
            .subcommand(Command::new("list"))
            .subcommand(Command::new("gen-man").hide(true))
            .subcommand(Command::new("restore").subcommand(Command::new("execute").hide(true)).subcommand(Command::new("db")));
        let s = build_schema(&cmd);
        assert_eq!(s.commands[""].subcommands, vec!["list".to_string(), "restore".to_string()]);
        assert_eq!(s.commands["restore"].subcommands, vec!["db".to_string()]);
        assert!(!s.commands.contains_key("gen-man") && !s.commands.contains_key("restore.execute"));
    }

    #[test]
        fn deep_nesting_walks_all_levels() {
        // A three-level nested command tree should produce three entries:
        // "", "a", "a.b", "a.b.c".
        let cli = Command::new("test")
            .subcommand(
                Command::new("a").subcommand(
                    Command::new("b").subcommand(Command::new("c")),
                ),
            );
        let schema = build_schema(&cli);
        assert!(schema.commands.contains_key(""));
        assert!(schema.commands.contains_key("a"));
        assert!(schema.commands.contains_key("a.b"));
        assert!(schema.commands.contains_key("a.b.c"));
    }

    #[test]
    fn positional_args_are_excluded_from_flags() {
        // Positional args (e.g. `aoex obsv dashboards get <NAME>`) are
        // distinct from flags in agent-mode schema; we only list flags.
        let cli = Command::new("t").arg(
            Arg::new("name").help("the name").required(true),
        );
        let schema = build_schema(&cli);
        let root = schema.commands.get("").unwrap();
        assert_eq!(root.flags.len(), 0,
            "positional `name` should not appear in flags");
    }
}
