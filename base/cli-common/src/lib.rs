//! # cli-common
//!
//! Shared CLI helpers for AO platform binaries.
//!
//! Every CLI in the AO workspace uses this crate for three things:
//!
//! 1. **kubectl/docker-style nested subcommands** — noun-first
//!    (`asset asset get`, `ao-discover-fs walk run`), with full
//!    `--help` support at every level and example blocks rendered
//!    via [`example_block`].
//! 2. **Global `--elapsed` / `-e` flag** — captures wall-clock time
//!    around the command and prints it to stderr after the command
//!    completes, success or failure. Use [`Timer`] in `main()`.
//! 3. **Standard global args** — [`GlobalArgs`] provides `--elapsed`,
//!    `--verbose`, and `--quiet` so every CLI inherits the same shape.
//!
//! ## Example
//!
//! ```no_run
//! use base_cli_common::{GlobalArgs, Timer};
//! use clap::Parser;
//!
//! #[derive(Parser)]
//! #[command(name = "asset", version, about = "AO Asset Engine CLI")]
//! struct Cli {
//!     #[command(flatten)]
//!     globals: GlobalArgs,
//!     // ... subcommands ...
//! }
//!
//! fn main() {
//!     let cli = Cli::parse();
//!     let _timer = Timer::start_if(cli.globals.elapsed);
//!     // ... do work ...
//! }
//! ```
//!
//! ## Module layout
//!
//! - [`global_args`] — [`GlobalArgs`] (clap flags, log-level mapping)
//! - [`timer`] — [`Timer`] (wall-clock RAII timer)
//! - [`help`] — [`example_block`], [`examples!`] macro, [`KUBECTL_HELP_TEMPLATE`]
//! - [`time`] — [`now_unix`], [`unix_to_ymdhms`], [`now_rfc3339`], [`expiry_rfc3339`]

pub mod agent_mode;
pub mod deep_link;
pub mod global_args;
pub mod help;
pub mod help_schema;
pub mod help_json;
pub mod registry_args;
pub mod time;
pub mod timer;

// Re-exports: preserve the flat `cli_common::Name` API exactly
// as it was before the module split.
pub use global_args::{GlobalArgs, LogLevel};
pub use help::{example_block, KUBECTL_HELP_TEMPLATE};
pub use registry_args::{GateError, RegistryArgs, RegistrySet};
pub use time::{expiry_rfc3339, now_rfc3339, now_unix};
pub use timer::Timer;

// ═════════════════════════════════════════════════════════════════
// Tests
// ═════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_disabled_does_not_panic_on_drop() {
        let t = Timer::start_if(false);
        drop(t);
    }

    #[test]
    fn timer_enabled_drops_cleanly() {
        let t = Timer::start_if(true);
        // We can't assert on stderr easily here, but we can verify
        // the Drop impl doesn't panic on a quick lifetime.
        drop(t);
    }

    #[test]
    fn timer_elapsed_monotonic() {
        let t = Timer::start();
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert!(t.elapsed().as_millis() >= 1);
    }

    #[test]
    fn timer_progress_does_not_arm_print_once() {
        // progress() must be safe to call repeatedly without
        // disabling the later Drop-time print, and must be a
        // no-op when the timer is disabled. We can't capture
        // stderr here, so we exercise both paths for panic-safety
        // and confirm report() still fires after progress().
        let t = Timer::start_if(false);
        t.progress();
        t.progress();
        drop(t);
        let t = Timer::start_if(true);
        t.progress(); // mid-run tick
        t.progress(); // another tick — still not armed
        t.report();   // arms the print-once
        drop(t);      // no-op: report already armed it
    }

    #[test]
    fn timer_report_then_drop_no_panic() {
        // Behavioural check for cleanup arc C: once `report()`
        // fires, the Drop impl must not print a second time. We
        // can't capture stderr here, but we exercise the path
        // to confirm the internal flag flips without panicking
        // and that repeat `report()` is a no-op.
        let t = Timer::start_if(true);
        t.report();
        t.report();
        drop(t);
    }

    #[test]
    fn example_block_renders() {
        let s = example_block(&[
            ("List all assets", "asset asset list"),
            ("Filter by category", "asset asset list --category compute"),
        ]);
        assert!(s.starts_with("Examples:\n"));
        assert!(s.contains("# List all assets"));
        assert!(s.contains("$ asset asset list"));
        assert!(s.contains("# Filter by category"));
    }

    #[test]
    fn example_block_empty() {
        let s = example_block(&[]);
        assert_eq!(s, "Examples:\n");
    }

    #[test]
    fn examples_macro_compiles_and_renders() {
        let s = examples! {
            "Demo" => "asset demo run",
            "Stats" => "asset store stats",
        };
        assert!(s.contains("# Demo"));
        assert!(s.contains("# Stats"));
    }

    #[test]
    fn global_args_log_level() {
        let g = GlobalArgs { elapsed: false, verbose: 0, quiet: false };
        assert_eq!(g.log_level(), LogLevel::Warn);
        let g = GlobalArgs { elapsed: false, verbose: 1, quiet: false };
        assert_eq!(g.log_level(), LogLevel::Info);
        let g = GlobalArgs { elapsed: false, verbose: 2, quiet: false };
        assert_eq!(g.log_level(), LogLevel::Debug);
        let g = GlobalArgs { elapsed: false, verbose: 5, quiet: false };
        assert_eq!(g.log_level(), LogLevel::Trace);
        let g = GlobalArgs { elapsed: false, verbose: 0, quiet: true };
        assert_eq!(g.log_level(), LogLevel::Error);
    }

    #[test]
    fn log_level_as_str_and_display() {
        assert_eq!(LogLevel::Warn.as_str(), "warn");
        assert_eq!(LogLevel::Error.as_str(), "error");
        assert_eq!(LogLevel::Trace.as_str(), "trace");
        // Display delegates to as_str.
        assert_eq!(format!("{}", LogLevel::Info), "info");
        assert_eq!(format!("{}", LogLevel::Debug), "debug");
    }

    #[test]
    fn log_level_ordering() {
        // Error < Warn < Info < Debug < Trace (less-to-more verbose).
        assert!(LogLevel::Error < LogLevel::Warn);
        assert!(LogLevel::Warn < LogLevel::Info);
        assert!(LogLevel::Info < LogLevel::Debug);
        assert!(LogLevel::Debug < LogLevel::Trace);
    }

    #[test]
    fn unix_to_ymdhms_epoch() {
        assert_eq!(time::unix_to_ymdhms(0), (1970, 1, 1, 0, 0, 0));
    }

    #[test]
    fn unix_to_ymdhms_known_dates() {
        // 2026-04-09T12:00:00Z = 1775736000
        assert_eq!(time::unix_to_ymdhms(1775736000), (2026, 4, 9, 12, 0, 0));
        // 2000-02-29T00:00:00Z (leap day) = 951782400
        assert_eq!(time::unix_to_ymdhms(951782400), (2000, 2, 29, 0, 0, 0));
        // 2001-01-01T00:00:00Z = 978307200
        assert_eq!(time::unix_to_ymdhms(978307200), (2001, 1, 1, 0, 0, 0));
    }

    #[test]
    fn now_rfc3339_has_valid_shape() {
        let s = now_rfc3339();
        // Format: YYYY-MM-DDTHH:MM:SSZ (20 chars)
        assert_eq!(s.len(), 20);
        assert_eq!(&s[4..5], "-");
        assert_eq!(&s[7..8], "-");
        assert_eq!(&s[10..11], "T");
        assert_eq!(&s[13..14], ":");
        assert_eq!(&s[16..17], ":");
        assert_eq!(&s[19..], "Z");
        assert!(s.starts_with("20"));
    }

    #[test]
    fn expiry_rfc3339_is_in_future() {
        let now = now_rfc3339();
        let later = expiry_rfc3339(30);
        // Lexicographic compare works on RFC3339
        assert!(later > now);
    }
}
