//! Log level — canonical RFC 5424 syslog severity scale, plus a
//! `Trace` extension for finer-grained debug logging.
//!
//! Replaces three independent log-level enums that lived in
//! cli-common (5-level Rust log style), vector adapter (8-level
//! RFC 5424), and dsc/dsc-lib-core-core (3-level walk warning).
//! Consolidated as the canonical scale in the round-2 severity
//! audit.
//!
//! Ordered most-severe → least-severe so `>` / `<` reads naturally
//! as "more / less urgent". `Default = Info` per industry
//! convention.
//!
//! ## Vendor / consumer mapping
//!
//! | Canonical | RFC 5424     | Rust `log` | cli-common | vector | dsc-lib-core-core |
//! |-----------|--------------|------------|------------|--------|---------------|
//! | Emergency | Emergency(0) | —          | —          | ✓      | —             |
//! | Alert     | Alert(1)     | —          | —          | ✓      | —             |
//! | Critical  | Critical(2)  | —          | —          | ✓      | —             |
//! | Error     | Error(3)     | Error      | Error      | Error  | Error         |
//! | Warn      | Warning(4)   | Warn       | Warn       | Warn   | Warn          |
//! | Notice    | Notice(5)    | —          | —          | ✓      | —             |
//! | Info      | Informational(6) | Info   | Info       | Info   | Info          |
//! | Debug     | Debug(7)     | Debug      | Debug      | Debug  | —             |
//! | Trace     | (extension)  | Trace      | Trace      | —      | —             |

use serde::{Deserialize, Serialize};

/// Canonical log-level / syslog-severity scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    /// RFC 5424 level 0 — system is unusable.
    Emergency,
    /// RFC 5424 level 1 — action must be taken immediately.
    Alert,
    /// RFC 5424 level 2 — critical conditions.
    Critical,
    /// RFC 5424 level 3 — error conditions.
    Error,
    /// RFC 5424 level 4 — warning conditions.
    Warn,
    /// RFC 5424 level 5 — normal but significant.
    Notice,
    /// RFC 5424 level 6 — informational. Default.
    #[default]
    Info,
    /// RFC 5424 level 7 — debug-level messages.
    Debug,
    /// AO extension (below RFC 5424) — fine-grained tracing.
    Trace,
}

impl LogLevel {
    /// Stable string id (matches serde-snake-case).
    pub fn id(&self) -> &'static str {
        match self {
            Self::Emergency => "emergency",
            Self::Alert => "alert",
            Self::Critical => "critical",
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Notice => "notice",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }

    /// RFC 5424 numeric severity. `Trace` returns 8 (one past the
    /// Debug=7 spec maximum).
    pub fn syslog_severity(&self) -> u8 {
        match self {
            Self::Emergency => 0,
            Self::Alert => 1,
            Self::Critical => 2,
            Self::Error => 3,
            Self::Warn => 4,
            Self::Notice => 5,
            Self::Info => 6,
            Self::Debug => 7,
            Self::Trace => 8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ord_emergency_lowest_trace_highest() {
        assert!(LogLevel::Emergency < LogLevel::Alert);
        assert!(LogLevel::Alert < LogLevel::Critical);
        assert!(LogLevel::Critical < LogLevel::Error);
        assert!(LogLevel::Error < LogLevel::Warn);
        assert!(LogLevel::Warn < LogLevel::Notice);
        assert!(LogLevel::Notice < LogLevel::Info);
        assert!(LogLevel::Info < LogLevel::Debug);
        assert!(LogLevel::Debug < LogLevel::Trace);
    }

    #[test]
    fn default_is_info() {
        assert_eq!(LogLevel::default(), LogLevel::Info);
    }

    #[test]
    fn syslog_severities_match_rfc_5424() {
        assert_eq!(LogLevel::Emergency.syslog_severity(), 0);
        assert_eq!(LogLevel::Critical.syslog_severity(), 2);
        assert_eq!(LogLevel::Info.syslog_severity(), 6);
        assert_eq!(LogLevel::Debug.syslog_severity(), 7);
        assert_eq!(LogLevel::Trace.syslog_severity(), 8);
    }

    #[test]
    fn id_is_snake_case() {
        assert_eq!(LogLevel::Emergency.id(), "emergency");
        assert_eq!(LogLevel::Warn.id(), "warn");
        assert_eq!(LogLevel::Trace.id(), "trace");
    }

    #[test]
    fn serde_round_trip() {
        for l in [
            LogLevel::Emergency, LogLevel::Alert, LogLevel::Critical,
            LogLevel::Error, LogLevel::Warn, LogLevel::Notice,
            LogLevel::Info, LogLevel::Debug, LogLevel::Trace,
        ] {
            let j = serde_json::to_string(&l).unwrap();
            let back: LogLevel = serde_json::from_str(&j).unwrap();
            assert_eq!(back, l);
        }
    }
}
