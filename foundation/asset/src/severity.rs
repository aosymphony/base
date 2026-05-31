//! Severity scales — shared vocabulary for risk classification and
//! alert prioritisation.
//!
//! Two distinct enums live here because they capture two different
//! axes:
//!
//! * [`Severity`] — **risk classification** for governance findings,
//!   audit issues, validation gaps. Four levels: Low / Medium / High
//!   / Critical. Used by every governance crate (`dsc/lib/governance`,
//!   `mft/lib/engine/governance`, `mig/lib/governance`,
//!   `obs/lib/engine/governance`) — previously declared four
//!   independent times; consolidated here in the asset-unification
//!   arc to eliminate drift risk.
//!
//! * [`AlertSeverity`] — **alert prioritisation** for runtime
//!   notifications and event triage. Four levels: Info / Warning /
//!   Error / Critical. Used by workflow-discovery crates
//!   (`dsc-intn-app-workflow-{ca-wla,activebatch,tidal}`) —
//!   previously three identical copies.
//!
//! The two enums share the `Critical` upper bound but differ in
//! their lower-end semantics (Low/Medium = "not yet a problem" vs
//! Info/Warning = "operator should know").

use serde::{Deserialize, Serialize};

/// Risk classification for governance findings, audit issues, and
/// validation gaps. Used across every governance crate in the
/// workspace as the standard scale.
///
/// `None` is included so consumers like `dsc-lib-core-graph::Conflict`
/// (which previously had its own `ConflictSeverity` with a `None`
/// variant for "merge candidate that turned out OK") can use the
/// canonical scale rather than re-declaring.
///
/// Default = `Low` — findings without explicit severity
/// classification default to the least urgent NON-ZERO level.
/// Use `None` explicitly when the finding represents an absence
/// of risk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Explicit "no risk" — discriminates from "default Low".
    None,
    #[default]
    Low,
    Medium,
    High,
    Critical,
}

/// Alert prioritisation for runtime notifications and event triage.
/// Operator-facing severity scale used by workflow-engine
/// discoverers when reporting per-job / per-run alerts.
///
/// Default = `Info` — alerts without explicit prioritisation default
/// to the most informational level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertSeverity {
    #[default]
    Info,
    Warning,
    Error,
    Critical,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severity_orders_low_to_critical() {
        assert!(Severity::Low < Severity::Medium);
        assert!(Severity::Medium < Severity::High);
        assert!(Severity::High < Severity::Critical);
    }

    #[test]
    fn alert_severity_orders_info_to_critical() {
        assert!(AlertSeverity::Info < AlertSeverity::Warning);
        assert!(AlertSeverity::Warning < AlertSeverity::Error);
        assert!(AlertSeverity::Error < AlertSeverity::Critical);
    }

    #[test]
    fn severity_serde_round_trip() {
        let s = Severity::High;
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(j, "\"high\"");
        let back: Severity = serde_json::from_str(&j).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn alert_severity_serde_round_trip() {
        let s = AlertSeverity::Warning;
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(j, "\"warning\"");
        let back: AlertSeverity = serde_json::from_str(&j).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn defaults_are_lowest() {
        assert_eq!(Severity::default(), Severity::Low);
        assert_eq!(AlertSeverity::default(), AlertSeverity::Info);
    }
}
