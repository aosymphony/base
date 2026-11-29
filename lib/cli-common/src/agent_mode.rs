//! # Agent-mode CLI plumbing
//!
//! This module implements the AO agent-mode model documented in the
//! crate README. Summary:
//!
//! - **Three top-level modes**: Auto (default), Agent (force JSON +
//!   structured), Human (force text + ornaments).
//! - **Four independent knobs**: stdout format, stderr error format,
//!   `--help` format, ornaments (color / spinner / progress).
//! - **Precedence** (high to low): CLI flag > AO-specific env var >
//!   agent-framework env var (`AI_AGENT`, `CLAUDE_CODE`, `CURSOR`,
//!   `AIDER`) > pipe detection > interactive TTY → human default.
//! - **The caller's terminal**: a typed command the router hands to the
//!   workflow engine runs with its stdout read through the engine's pipe;
//!   that call answers for the caller's terminal ([`stdout_is_terminal`]).
//!
//! ## Typical use
//!
//! ```no_run
//! use base_cli_common::agent_mode::{AgentMode, StructuredError, emit};
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mode = AgentMode::detect();                 // one call at startup
//! let data = serde_json::json!({"x": 1});
//! emit(&mode, &data)?;                             // renders based on mode
//! # Ok(()) }
//! ```
//!
//! ## Chained invocations
//!
//! Plugins and dispatchers honour the same env vars, so once agent
//! mode is active in a shell it stays active across `aoex → plugin`
//! calls. The dispatcher forwards the whole `env` through, and each
//! plugin calls [`AgentMode::detect`] independently. No manual state
//! passing required.

#![allow(clippy::needless_doctest_main)]

use std::io::{self, IsTerminal, Write};

use serde::{Deserialize, Serialize};

// ═══════════════════════════════════════════════════════════════════
// Modes and knobs
// ═══════════════════════════════════════════════════════════════════

/// The four independent behaviour knobs that together define
/// "agent mode" vs "human mode". Any of them can be set individually.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentMode {
    pub output: OutputFormat,
    pub errors: ErrorFormat,
    pub help: HelpFormat,
    pub ornaments: OrnamentPolicy,
}

/// stdout data format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat { Text, Json, Yaml }

/// stderr error format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorFormat { Text, Json }

/// `--help` format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpFormat { Text, Json }

/// Whether to emit colors, spinners, progress bars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrnamentPolicy { On, Off }

impl AgentMode {
    /// The two canonical presets.
    pub const HUMAN: AgentMode = AgentMode {
        output: OutputFormat::Text,
        errors: ErrorFormat::Text,
        help: HelpFormat::Text,
        ornaments: OrnamentPolicy::On,
    };
    pub const AGENT: AgentMode = AgentMode {
        output: OutputFormat::Json,
        errors: ErrorFormat::Json,
        help: HelpFormat::Json,
        ornaments: OrnamentPolicy::Off,
    };

    /// True iff this mode sets stdout to a machine-readable format.
    pub fn is_agent(&self) -> bool {
        !matches!(self.output, OutputFormat::Text)
            || matches!(self.errors, ErrorFormat::Json)
    }

    // ------------------------------------------------------------
    // Detection
    // ------------------------------------------------------------

    /// Detect the active agent mode from the environment. Reads env
    /// vars via [`std::env::var`] and probes stdout for TTY status.
    /// The result is a full `AgentMode` — all four knobs decided.
    pub fn detect() -> AgentMode {
        Self::detect_from(&EnvProbe::real())
    }

    /// Test-friendly detection over a pluggable environment probe.
    pub fn detect_from(env: &dyn EnvProbeTrait) -> AgentMode {
        // Start with the auto-detected baseline, then apply overrides
        // in increasing precedence: agent-framework env → pipe → AO
        // env → (caller applies flag-level overrides later).
        let mut mode = if env.stdout_is_tty() {
            AgentMode::HUMAN
        } else {
            // Piped stdout → agent by default; caller can force human
            // with --human if they're piping to `less` for reading.
            AgentMode::AGENT
        };

        // Agent-framework markers — any one flips to full agent mode.
        const AGENT_ENV_VARS: &[&str] = &[
            "AI_AGENT", "CLAUDE_CODE", "CURSOR", "AIDER", "CONTINUE_AGENT",
        ];
        for v in AGENT_ENV_VARS {
            if matches_truthy(env.get(v).as_deref()) {
                mode = AgentMode::AGENT;
                break;
            }
        }

        // CI signal — weaker, only flips ornaments off, not output format.
        if matches_truthy(env.get("CI").as_deref()) {
            mode.ornaments = OrnamentPolicy::Off;
        }

        // NO_COLOR convention (https://no-color.org/)
        if env.get("NO_COLOR").map(|v| !v.is_empty()).unwrap_or(false) {
            mode.ornaments = OrnamentPolicy::Off;
        }

        // AO-specific top-level override.
        if let Some(v) = env.get("AO_MODE") {
            match v.as_str() {
                "agent" => mode = AgentMode::AGENT,
                "human" => mode = AgentMode::HUMAN,
                "auto" => {} // keep auto-detected
                _ => {}      // unknown — ignore silently
            }
        }

        // AO-specific per-knob overrides.
        if let Some(v) = env.get("AO_OUTPUT") {
            if let Some(f) = parse_output(&v) { mode.output = f; }
        }
        if let Some(v) = env.get("AO_ERRORS") {
            if let Some(f) = parse_errors(&v) { mode.errors = f; }
        }
        if let Some(v) = env.get("AO_ORNAMENTS") {
            mode.ornaments = match v.as_str() {
                "0" | "false" | "off" | "no" => OrnamentPolicy::Off,
                "1" | "true" | "on" | "yes" => OrnamentPolicy::On,
                _ => mode.ornaments,
            };
        }

        mode
    }

    /// Apply CLI-flag overrides on top of an existing mode. CLI flags
    /// have the highest precedence — they override env vars.
    pub fn apply_flags(
        mut self,
        top: Option<TopFlag>,
        output: Option<OutputFormat>,
        errors: Option<ErrorFormat>,
        help: Option<HelpFormat>,
        ornaments: Option<OrnamentPolicy>,
    ) -> AgentMode {
        if let Some(t) = top {
            self = match t {
                TopFlag::Agent => AgentMode::AGENT,
                TopFlag::Human => AgentMode::HUMAN,
            };
        }
        if let Some(o) = output { self.output = o; }
        if let Some(e) = errors { self.errors = e; }
        if let Some(h) = help { self.help = h; }
        if let Some(orn) = ornaments { self.ornaments = orn; }
        self
    }
}

/// Top-level flag shorthand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopFlag { Agent, Human }

fn matches_truthy(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true" | "yes" | "on"))
}

fn parse_output(s: &str) -> Option<OutputFormat> {
    match s {
        "text" | "human" => Some(OutputFormat::Text),
        "json" => Some(OutputFormat::Json),
        "yaml" => Some(OutputFormat::Yaml),
        _ => None,
    }
}

fn parse_errors(s: &str) -> Option<ErrorFormat> {
    match s {
        "text" | "human" => Some(ErrorFormat::Text),
        "json" => Some(ErrorFormat::Json),
        _ => None,
    }
}

// ═══════════════════════════════════════════════════════════════════
// Environment probe (testable)
// ═══════════════════════════════════════════════════════════════════

/// Trait for injecting a stub environment in tests.
pub trait EnvProbeTrait {
    fn get(&self, key: &str) -> Option<String>;
    fn stdout_is_tty(&self) -> bool;
}

/// Real environment probe using `std::env` and TTY detection on fd 1.
pub struct EnvProbe;

impl EnvProbe {
    pub fn real() -> EnvProbe { EnvProbe }
}

impl EnvProbeTrait for EnvProbe {
    fn get(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }
    fn stdout_is_tty(&self) -> bool {
        stdout_is_terminal()
    }
}

// ═══════════════════════════════════════════════════════════════════
// The caller's terminal through the engine's hand-over
// ═══════════════════════════════════════════════════════════════════

/// Set by the family router when it hands a typed call to the workflow
/// engine: `1` when the router's own standard output is a terminal.
pub const CALLER_TTY_ENV: &str = "AO_STDOUT_TTY";

/// The call the router handed to the engine, its arguments joined by
/// `\x1f` (the router's own mark of the call it hands over).
pub const HANDOVER_CALL_ENV: &str = "AO_WF_HANDOVER_CALL";

/// IS A PERSON WATCHING THIS PROCESS'S STANDARD OUTPUT? A terminal on fd 1,
/// or the handed-over call of a caller at a terminal: the router hands a
/// typed command to the workflow engine, which runs it as its step with
/// stdout read through a pipe and relayed line by line to the caller's
/// terminal. That process is the call itself (its arguments are the
/// router's [`HANDOVER_CALL_ENV`]) and [`CALLER_TTY_ENV`] says whether the
/// caller's stdout is a terminal, so it answers as it would have answered
/// the caller. Every other process under it — a step of a composition, a
/// command whose output another one parses — has other arguments and keeps
/// the pipe's answer.
pub fn stdout_is_terminal() -> bool {
    if io::stdout().is_terminal() {
        return true;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    caller_terminal(&|k| std::env::var(k).ok(), &args)
}

/// The pure rule of [`stdout_is_terminal`] past fd 1: the caller's terminal
/// is this process's when it is the handed-over call.
pub fn caller_terminal(env: &dyn Fn(&str) -> Option<String>, args: &[String]) -> bool {
    env(CALLER_TTY_ENV).is_some_and(|v| v.trim() == "1")
        && !args.is_empty()
        && env(HANDOVER_CALL_ENV).is_some_and(|k| k == args.join("\x1f"))
}

/// Hash-map-backed probe for unit tests.
pub struct StubProbe {
    pub vars: std::collections::HashMap<String, String>,
    pub tty: bool,
}

impl StubProbe {
    pub fn new() -> Self {
        Self { vars: Default::default(), tty: true }
    }
    pub fn with(mut self, k: &str, v: &str) -> Self {
        self.vars.insert(k.into(), v.into()); self
    }
    pub fn tty(mut self, b: bool) -> Self { self.tty = b; self }
}

impl Default for StubProbe {
    fn default() -> Self { Self::new() }
}

impl EnvProbeTrait for StubProbe {
    fn get(&self, key: &str) -> Option<String> {
        self.vars.get(key).cloned()
    }
    fn stdout_is_tty(&self) -> bool { self.tty }
}

// ═══════════════════════════════════════════════════════════════════
// Structured errors
// ═══════════════════════════════════════════════════════════════════

/// An error with both a machine-readable identifier and human-readable
/// text. Always emitted on stderr; format (JSON vs prose) depends on
/// the active `AgentMode`.
///
/// The four fields are:
/// - `error`: **stable identifier** agents can branch on (e.g.
///   `"dashboard_not_found"`). Never change for a given condition.
/// - `message`: free-form human text describing the condition.
/// - `hint`: optional one-line suggestion for what to try next.
/// - `code`: optional stable code (e.g. `"E404"`) for documentation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredError {
    pub error: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl StructuredError {
    pub fn new(error: impl Into<String>, message: impl Into<String>) -> Self {
        Self { error: error.into(), message: message.into(), hint: None, code: None }
    }
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into()); self
    }
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into()); self
    }
}

impl std::fmt::Display for StructuredError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for StructuredError {}

// ═══════════════════════════════════════════════════════════════════
// Emission helpers
// ═══════════════════════════════════════════════════════════════════

/// Emit a successful result to stdout in the active format.
/// Returns the underlying I/O error if writing fails.
pub fn emit<T: Serialize>(mode: &AgentMode, value: &T) -> io::Result<()> {
    let mut out = io::stdout().lock();
    emit_to(&mut out, mode, value)
}

/// Version of [`emit`] with an explicit writer (for tests).
pub fn emit_to<W: Write, T: Serialize>(
    w: &mut W, mode: &AgentMode, value: &T,
) -> io::Result<()> {
    match mode.output {
        OutputFormat::Text => {
            // For Text mode we expect callers to have already formatted
            // their output. If a raw `T` reaches here, fall back to
            // pretty-JSON so the human still gets something legible.
            // Callers that own their rendering should use their own
            // `println!` and only use `emit` for Json/Yaml paths.
            let s = serde_json::to_string_pretty(value)
                .map_err(io::Error::other)?;
            writeln!(w, "{s}")
        }
        OutputFormat::Json => {
            let s = serde_json::to_string(value).map_err(io::Error::other)?;
            writeln!(w, "{s}")
        }
        OutputFormat::Yaml => {
            let s = serde_yaml::to_string(value).map_err(io::Error::other)?;
            write!(w, "{s}")
        }
    }
}

/// THE MESSAGE CATALOG OF THE CLI BASE LAYER (specs/msgs/messages.yaml,
/// msgh doctrine): the structured error is a message with an id.
const MSG_CATALOG: &str = include_str!("../../../specs/msgs/messages.yaml");

/// Emit a structured error to stderr in the active error format.
/// Returns the I/O result; callers typically map this into a
/// process exit code.
///
/// EVERY LINE HAS AN ID (user-ruled 2026-09-19: "route the error
/// envelope through msgh at the source"): the error goes through the
/// fleet message handler, so a failure line carries `BASE0001E` on a
/// terminal as in a run — not only where a relay stamps it. Text mode
/// writes the message (`BASE0001E <time> <verb>: <message>`), then the
/// hint (BASE0002I) and the code (BASE0003I) where given; JSON mode
/// writes the same id and the text IS the envelope
/// (`{"error":…,"message":…}`) — a caller takes the text after the id
/// and the time. The sinks are msgh's: the family message file
/// (`$AO_DATA/base/msgs/<node>.jsonl`, or `AO_MSG_FILE`) and stderr.
pub fn emit_error(mode: &AgentMode, err: &StructuredError) -> io::Result<()> {
    // IN AGENT MODE THE ENVELOPE IS ONE JSON OBJECT ON STDERR (2026-09-20:
    // the scenarios and every machine consumer read it as JSON — the
    // stamped text line `BASE0001E 00:36:45 asset apply: {…}` broke them
    // the day the envelope went through msgh). The record still carries
    // its id: the sink folds id, time, command and sub INTO the object.
    // The file sink keeps the record as every other message.
    let h = match mode.errors {
        ErrorFormat::Json => msgh_lib::Handler::from_env_sinks("base", Some(Box::new(JsonStderrSink)))
            .unwrap_or_else(|_| msgh_lib::Handler::with_sinks("base", vec![Box::new(JsonStderrSink)])),
        ErrorFormat::Text => msgh_lib::Handler::from_env("base")
            .unwrap_or_else(|_| msgh_lib::Handler::with_sinks("base", vec![Box::new(msgh_lib::StderrSink)])),
    };
    emit_error_via(h, mode, err)
}

/// The agent-mode stderr sink: the record's text is the JSON envelope;
/// the line written is that object with `id`, `ts`, `command` and `sub`
/// folded in — one JSON object per line, id and all. A text that is not
/// a JSON object goes out as the record itself (msgh's JSONL form).
struct JsonStderrSink;
impl msgh_lib::Sink for JsonStderrSink {
    fn write(&mut self, r: &msgh_lib::MsgRecord) -> msgh_lib::Result<()> {
        let line = match serde_json::from_str::<serde_json::Value>(&r.text) {
            Ok(serde_json::Value::Object(mut m)) => {
                m.insert("id".into(), serde_json::Value::String(r.id.clone()));
                m.insert("ts".into(), serde_json::Value::String(r.ts.clone()));
                if let Some(c) = &r.command {
                    m.insert("command".into(), serde_json::Value::String(c.clone()));
                }
                if let Some(sub) = &r.sub {
                    m.insert("sub".into(), serde_json::Value::String(sub.clone()));
                }
                serde_json::Value::Object(m).to_string()
            }
            _ => serde_json::to_string(r).unwrap_or_else(|_| r.line()),
        };
        eprintln!("{line}");
        Ok(())
    }
}

/// Version of [`emit_error`] with an explicit writer: the message lines
/// go to `w` instead of msgh's sinks (the same id, time and text).
pub fn emit_error_to<W: Write>(
    w: &mut W, mode: &AgentMode, err: &StructuredError,
) -> io::Result<()> {
    let lines: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let h = msgh_lib::Handler::with_sinks("base", vec![Box::new(CaptureSink(lines.clone()))]);
    emit_error_via(h, mode, err)?;
    for l in lines.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        writeln!(w, "{l}")?;
    }
    Ok(())
}

/// A sink that keeps the rendered lines — for [`emit_error_to`].
struct CaptureSink(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
impl msgh_lib::Sink for CaptureSink {
    fn write(&mut self, r: &msgh_lib::MsgRecord) -> msgh_lib::Result<()> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(r.line());
        Ok(())
    }
}

fn emit_error_via(h: msgh_lib::Handler, mode: &AgentMode, err: &StructuredError) -> io::Result<()> {
    // EVERY MESSAGE IS PREFIXED BY THE COMMAND AND ITS SUB-COMMAND (the
    // fleet rule, as every family CLI does it): the verb this process
    // was called with, and the word after it where it is a word and not
    // a flag — `pack diff: …`.
    let word = |n: usize| std::env::args().nth(n).filter(|a| !a.starts_with('-')).unwrap_or_default();
    let mut h = h.with_command(&word(1)).with_sub(&word(2));
    if let Ok(cat) = msgh_lib::Catalog::from_yaml(MSG_CATALOG) {
        h = h.with_catalog(cat);
    }
    let as_io = |e: msgh_lib::Error| io::Error::other(e.to_string());
    match mode.errors {
        ErrorFormat::Text => {
            h.emitc(1, &[("message", &err.message)]).map_err(as_io)?;
            if let Some(hint) = &err.hint {
                h.emitc(2, &[("hint", hint)]).map_err(as_io)?;
            }
            if let Some(code) = &err.code {
                h.emitc(3, &[("code", code)]).map_err(as_io)?;
            }
            Ok(())
        }
        ErrorFormat::Json => {
            let s = serde_json::to_string(err).map_err(io::Error::other)?;
            h.emitc(1, &[("message", &s)]).map_err(as_io)
        }
    }
}

// ═══════════════════════════════════════════════════════════════════
// Clap integration
// ═══════════════════════════════════════════════════════════════════

/// Standard set of CLI flags for agent-mode control. Compose into
/// your plugin's top-level clap struct by flattening:
///
/// ```ignore
/// #[derive(Parser)]
/// struct Cli {
///     #[command(flatten)]
///     agent: AgentFlags,
///     // ... your flags ...
/// }
/// ```
#[derive(Debug, Clone, clap::Args)]
pub struct AgentFlags {
    /// Force agent mode (JSON output, structured errors, no ornaments).
    #[arg(long, global = true, conflicts_with = "human")]
    pub agent: bool,

    /// Force human mode (text output, prose errors, ornaments on).
    #[arg(long, global = true, conflicts_with = "agent")]
    pub human: bool,

    /// Output format for stdout results.
    #[arg(long, global = true, value_enum)]
    pub output: Option<OutputFormatArg>,

    /// Stderr error format.
    #[arg(long, global = true, value_enum)]
    pub errors: Option<ErrorFormatArg>,

    /// true = colours, spinners and progress bars; false = none; empty =
    /// the detected mode's (`on`/`off` are the old values: rewritten with a
    /// warning by the router for one release).
    #[arg(long, global = true, value_enum, value_name = "ORNAMENTS")]
    pub ornaments: Option<OrnamentPolicyArg>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum OutputFormatArg { Text, Json, Yaml }

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum ErrorFormatArg { Text, Json }

/// The fleet switch form (`true | false`); `on | off` stay readable as
/// hidden aliases while the router's one-release rewrite warns about them.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum OrnamentPolicyArg {
    #[value(name = "true", alias = "on")]
    On,
    #[value(name = "false", alias = "off")]
    Off,
}

impl AgentFlags {
    /// Resolve these flags against a detected baseline.
    pub fn resolve(&self, base: AgentMode) -> AgentMode {
        let top = match (self.agent, self.human) {
            (true, false) => Some(TopFlag::Agent),
            (false, true) => Some(TopFlag::Human),
            _ => None,
        };
        let output = self.output.map(|o| match o {
            OutputFormatArg::Text => OutputFormat::Text,
            OutputFormatArg::Json => OutputFormat::Json,
            OutputFormatArg::Yaml => OutputFormat::Yaml,
        });
        let errors = self.errors.map(|e| match e {
            ErrorFormatArg::Text => ErrorFormat::Text,
            ErrorFormatArg::Json => ErrorFormat::Json,
        });
        let ornaments = self.ornaments.map(|o| match o {
            OrnamentPolicyArg::On => OrnamentPolicy::On,
            OrnamentPolicyArg::Off => OrnamentPolicy::Off,
        });
        base.apply_flags(top, output, errors, None, ornaments)
    }
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ── the caller's terminal through the hand-over ──────────────
    #[test]
    fn the_handed_over_call_answers_for_the_callers_terminal() {
        let args: Vec<String> = ["list", "metrics"].iter().map(|s| s.to_string()).collect();
        let env = |tty: &'static str, call: &'static str| {
            move |k: &str| match k {
                CALLER_TTY_ENV if !tty.is_empty() => Some(tty.to_string()),
                HANDOVER_CALL_ENV if !call.is_empty() => Some(call.to_string()),
                _ => None,
            }
        };
        assert!(caller_terminal(&env("1", "list\x1fmetrics"), &args), "the call of a caller at a terminal");
        assert!(!caller_terminal(&env("0", "list\x1fmetrics"), &args), "a caller whose stdout is a pipe");
        assert!(!caller_terminal(&env("", "list\x1fmetrics"), &args), "no mark: the pipe's answer");
        assert!(!caller_terminal(&env("1", "backup\x1f--source\x1f/s"), &args), "a process under another call (a step, a parsed command)");
        assert!(!caller_terminal(&env("1", ""), &args), "no hand-over");
        assert!(!caller_terminal(&env("1", ""), &[]), "no arguments");
    }

    // ── detection ────────────────────────────────────────────────
    #[test]
    fn tty_with_no_env_yields_human_mode() {
        let env = StubProbe::new().tty(true);
        assert_eq!(AgentMode::detect_from(&env), AgentMode::HUMAN);
    }

    #[test]
    fn piped_stdout_yields_agent_mode() {
        let env = StubProbe::new().tty(false);
        assert_eq!(AgentMode::detect_from(&env), AgentMode::AGENT);
    }

    #[test]
    fn ai_agent_env_overrides_tty() {
        let env = StubProbe::new().tty(true).with("AI_AGENT", "1");
        assert_eq!(AgentMode::detect_from(&env), AgentMode::AGENT);
    }

    #[test]
    fn claude_code_env_is_honoured() {
        let env = StubProbe::new().tty(true).with("CLAUDE_CODE", "1");
        assert_eq!(AgentMode::detect_from(&env), AgentMode::AGENT);
    }

    #[test]
    fn cursor_env_is_honoured() {
        let env = StubProbe::new().tty(true).with("CURSOR", "1");
        assert_eq!(AgentMode::detect_from(&env), AgentMode::AGENT);
    }

    #[test]
    fn aider_env_is_honoured() {
        let env = StubProbe::new().tty(true).with("AIDER", "1");
        assert_eq!(AgentMode::detect_from(&env), AgentMode::AGENT);
    }

    #[test]
    fn ci_env_only_turns_off_ornaments_not_full_agent() {
        let env = StubProbe::new().tty(true).with("CI", "1");
        let m = AgentMode::detect_from(&env);
        assert_eq!(m.output, OutputFormat::Text);
        assert_eq!(m.ornaments, OrnamentPolicy::Off);
    }

    #[test]
    fn no_color_env_turns_off_ornaments() {
        let env = StubProbe::new().tty(true).with("NO_COLOR", "1");
        let m = AgentMode::detect_from(&env);
        assert_eq!(m.ornaments, OrnamentPolicy::Off);
    }

    #[test]
    fn ao_mode_agent_forces_agent_mode_over_tty() {
        let env = StubProbe::new().tty(true).with("AO_MODE", "agent");
        assert_eq!(AgentMode::detect_from(&env), AgentMode::AGENT);
    }

    #[test]
    fn ao_mode_human_forces_human_mode_over_pipe_and_agent_markers() {
        let env = StubProbe::new()
            .tty(false)
            .with("CLAUDE_CODE", "1")
            .with("AO_MODE", "human");
        assert_eq!(AgentMode::detect_from(&env), AgentMode::HUMAN);
    }

    #[test]
    fn individual_ao_output_knob_overrides_per_axis() {
        let env = StubProbe::new().tty(true).with("AO_OUTPUT", "yaml");
        let m = AgentMode::detect_from(&env);
        assert_eq!(m.output, OutputFormat::Yaml);
        // Other knobs remain at human defaults
        assert_eq!(m.errors, ErrorFormat::Text);
    }

    #[test]
    fn ao_errors_knob_flips_just_the_error_format() {
        let env = StubProbe::new().tty(true).with("AO_ERRORS", "json");
        let m = AgentMode::detect_from(&env);
        assert_eq!(m.output, OutputFormat::Text);
        assert_eq!(m.errors, ErrorFormat::Json);
    }

    // ── flag precedence ─────────────────────────────────────────
    #[test]
    fn cli_agent_flag_overrides_human_env() {
        let env = StubProbe::new().tty(true).with("AO_MODE", "human");
        let base = AgentMode::detect_from(&env);
        let flags = AgentFlags {
            agent: true, human: false,
            output: None, errors: None, ornaments: None,
        };
        let resolved = flags.resolve(base);
        assert_eq!(resolved, AgentMode::AGENT);
    }

    #[test]
    fn cli_output_json_on_human_base() {
        let env = StubProbe::new().tty(true);
        let base = AgentMode::detect_from(&env);
        let flags = AgentFlags {
            agent: false, human: false,
            output: Some(OutputFormatArg::Json),
            errors: None, ornaments: None,
        };
        let resolved = flags.resolve(base);
        assert_eq!(resolved.output, OutputFormat::Json);
        // Errors stay as text (human default); this is the
        // "partial agent" case: JSON stdout, prose stderr.
        assert_eq!(resolved.errors, ErrorFormat::Text);
    }

    // ── emit ──────────────────────────────────────────────────────
    #[test]
    fn emit_json_on_agent_mode() {
        let mut buf = Vec::new();
        let data = serde_json::json!({"x": 1});
        emit_to(&mut buf, &AgentMode::AGENT, &data).unwrap();
        assert_eq!(String::from_utf8(buf).unwrap().trim(), r#"{"x":1}"#);
    }

    #[test]
    fn emit_yaml_when_yaml_requested() {
        let mut buf = Vec::new();
        let mut m = AgentMode::HUMAN;
        m.output = OutputFormat::Yaml;
        emit_to(&mut buf, &m, &serde_json::json!({"x": 1})).unwrap();
        let out = String::from_utf8(buf).unwrap();
        assert!(out.contains("x: 1"));
    }

    // ── structured errors ────────────────────────────────────────
    #[test]
    fn error_emits_prose_on_human() {
        let mut buf = Vec::new();
        let err = StructuredError::new("dashboard_not_found", "no dashboard X")
            .with_hint("try aoex obsv dashboards list")
            .with_code("E404");
        emit_error_to(&mut buf, &AgentMode::HUMAN, &err).unwrap();
        let s = String::from_utf8(buf).unwrap();
        // every line has an id (user-ruled 2026-09-19): the message, the
        // hint and the code are three message lines of the base catalog
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), 3, "{s}");
        assert!(lines[0].starts_with("BASE0001E ") && lines[0].ends_with("no dashboard X"), "{s}");
        assert!(lines[1].starts_with("BASE0002I ") && lines[1].ends_with("hint: try aoex obsv dashboards list"), "{s}");
        assert!(lines[2].starts_with("BASE0003I ") && lines[2].ends_with("code: E404"), "{s}");
    }

    #[test]
    fn error_emits_json_on_agent() {
        let mut buf = Vec::new();
        let err = StructuredError::new("dashboard_not_found", "no dashboard X")
            .with_hint("try aoex obsv dashboards list");
        emit_error_to(&mut buf, &AgentMode::AGENT, &err).unwrap();
        let s = String::from_utf8(buf).unwrap();
        // the one line carries the id, and its text IS the envelope
        assert!(s.starts_with("BASE0001E "), "{s}");
        let json = &s[s.find('{').unwrap()..];
        let parsed: serde_json::Value = serde_json::from_str(json.trim()).unwrap();
        assert_eq!(parsed["error"], "dashboard_not_found");
        assert_eq!(parsed["hint"], "try aoex obsv dashboards list");
        // code is None → omitted in JSON due to skip_serializing_if
        assert!(parsed.get("code").is_none());
    }

    #[test]
    fn error_is_displayable_as_message() {
        let err = StructuredError::new("x", "hello world");
        assert_eq!(format!("{err}"), "hello world");
    }

    // ── sanity ───────────────────────────────────────────────────
    #[test]
    fn human_and_agent_presets_are_distinct() {
        assert_ne!(AgentMode::HUMAN, AgentMode::AGENT);
    }

    #[test]
    fn is_agent_detects_mixed_modes() {
        let mut m = AgentMode::HUMAN;
        m.output = OutputFormat::Json;
        assert!(m.is_agent());
    }

    #[test]
    fn precedence_cli_over_env() {
        // env says agent, flag says human → human wins
        let env = StubProbe::new().tty(true).with("AI_AGENT", "1");
        let base = AgentMode::detect_from(&env);
        assert_eq!(base, AgentMode::AGENT);
        let flags = AgentFlags {
            agent: false, human: true,
            output: None, errors: None, ornaments: None,
        };
        assert_eq!(flags.resolve(base), AgentMode::HUMAN);
    }
}
