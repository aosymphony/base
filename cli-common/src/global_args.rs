//! Global arguments shared across every AO CLI.

use clap::Args;

/// Effective log level resolved from `--verbose`/`--quiet` flags.
///
/// Ordered from least to most verbose. Convert to the string
/// representation expected by common logging crates (e.g.
/// `tracing_subscriber::EnvFilter`) via [`LogLevel::as_str`] or
/// the [`Display`] impl.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    /// Lowercase string form matching `tracing` / `log` level names.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }
}

impl std::fmt::Display for LogLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Global arguments shared across every AO CLI.
///
/// Flatten into your top-level `Cli` struct:
/// ```ignore
/// #[command(flatten)]
/// globals: GlobalArgs,
/// ```
#[derive(Debug, Clone, Default, Args)]
pub struct GlobalArgs {
    /// Print elapsed wall-clock time to stderr when the command finishes.
    #[arg(short = 'e', long, global = true)]
    pub elapsed: bool,

    /// Increase log verbosity (repeatable: -v, -vv, -vvv).
    #[arg(short = 'v', long, action = clap::ArgAction::Count, global = true)]
    pub verbose: u8,

    /// Suppress all non-error output.
    #[arg(short = 'q', long, global = true)]
    pub quiet: bool,
}

impl GlobalArgs {
    /// Resolve the effective log level given the verbose/quiet flags.
    /// `-q` forces Error regardless of `-v`; otherwise 0→Warn, 1→Info,
    /// 2→Debug, 3+→Trace.
    ///
    /// Call `.as_str()` on the result for the string form expected
    /// by `tracing_subscriber::EnvFilter::new(...)` and similar APIs.
    pub fn log_level(&self) -> LogLevel {
        if self.quiet {
            LogLevel::Error
        } else {
            match self.verbose {
                0 => LogLevel::Warn,
                1 => LogLevel::Info,
                2 => LogLevel::Debug,
                _ => LogLevel::Trace,
            }
        }
    }
}
