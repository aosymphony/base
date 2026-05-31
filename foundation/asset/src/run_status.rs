//! Workflow / job run status — canonical state machine vocabulary.
//!
//! Replaces three vendor-specific copies of similar `RunStatus`
//! enums that differed only in cosmetic variant naming
//! (`Waiting`/`Queued`, `Active`/`Running`, `Held`/`Paused`,
//! `Cancelled`/`Aborted`, …). Consolidated as the canonical
//! 8-variant set in the asset-unification arc:
//!
//! ```text
//!                              terminal?    semantics
//!   Queued    (was Waiting)    no           created, not yet started
//!   Running   (was Active)     no           executing
//!   Paused    (was Held)       no           suspended (operator or system)
//!   Completed                  yes (success) finished cleanly
//!   Failed                     yes (error)   errored
//!   Cancelled (was Aborted)    yes (cancel)  operator/system stopped
//!   Timeout                    yes (error)   exceeded duration limit
//!   Skipped                    yes           didn't run (condition not met)
//! ```
//!
//! ## Vendor mapping (from the dropped vendor copies)
//!
//! | Canonical | CA WLA  | Flux    | Tidal     |
//! |-----------|---------|---------|-----------|
//! | Queued    | Waiting | Queued  | Waiting   |
//! | Running   | Active  | Running | Active    |
//! | Paused    | Held    | Paused  | —         |
//! | Completed | Completed | Completed | Completed |
//! | Failed    | Failed  | Failed  | Failed    |
//! | Cancelled | Cancelled | Aborted | Cancelled |
//! | Timeout   | —       | —       | Timeout   |
//! | Skipped   | —       | —       | Skipped   |
//!
//! Vendors that don't natively distinguish a state (CA WLA + Flux
//! have no `Timeout` / `Skipped`) just never produce that variant
//! — the discoverer maps the vendor's actual status onto whichever
//! canonical state is closest. If a vendor has a status with no
//! canonical equivalent, the discoverer should map to the closest
//! and record the original in the asset's `additional_props`.

use serde::{Deserialize, Serialize};

/// Canonical workflow / job run status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Created, not yet started executing.
    Queued,
    /// Currently executing.
    Running,
    /// Suspended (operator-paused or system-paused). Can resume.
    Paused,
    /// Finished cleanly. Terminal success state.
    Completed,
    /// Errored during execution. Terminal error state.
    Failed,
    /// Stopped by operator or system (not an error). Terminal.
    Cancelled,
    /// Exceeded the configured duration limit. Terminal error.
    Timeout,
    /// Did not run (condition not met, upstream failed/skipped).
    /// Terminal.
    Skipped,
}

impl RunStatus {
    /// True if the status is terminal (no further state transitions
    /// without a re-run).
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            RunStatus::Completed
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::Timeout
                | RunStatus::Skipped
        )
    }

    /// True if the status indicates a successful outcome.
    /// Distinct from `is_terminal()`: `Failed`, `Cancelled`,
    /// `Timeout`, `Skipped` are all terminal but not successful.
    pub fn is_success(self) -> bool {
        matches!(self, RunStatus::Completed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_classification() {
        assert!(!RunStatus::Queued.is_terminal());
        assert!(!RunStatus::Running.is_terminal());
        assert!(!RunStatus::Paused.is_terminal());
        assert!(RunStatus::Completed.is_terminal());
        assert!(RunStatus::Failed.is_terminal());
        assert!(RunStatus::Cancelled.is_terminal());
        assert!(RunStatus::Timeout.is_terminal());
        assert!(RunStatus::Skipped.is_terminal());
    }

    #[test]
    fn success_only_for_completed() {
        assert!(RunStatus::Completed.is_success());
        for non_success in [
            RunStatus::Queued, RunStatus::Running, RunStatus::Paused,
            RunStatus::Failed, RunStatus::Cancelled, RunStatus::Timeout,
            RunStatus::Skipped,
        ] {
            assert!(!non_success.is_success(), "{non_success:?} should not be success");
        }
    }

    #[test]
    fn run_status_serde_round_trip() {
        for s in [
            RunStatus::Queued, RunStatus::Running, RunStatus::Paused,
            RunStatus::Completed, RunStatus::Failed, RunStatus::Cancelled,
            RunStatus::Timeout, RunStatus::Skipped,
        ] {
            let j = serde_json::to_string(&s).unwrap();
            let back: RunStatus = serde_json::from_str(&j).unwrap();
            assert_eq!(back, s);
        }
    }

    #[test]
    fn snake_case_serde_form() {
        assert_eq!(serde_json::to_string(&RunStatus::Queued).unwrap(), "\"queued\"");
        assert_eq!(serde_json::to_string(&RunStatus::Running).unwrap(), "\"running\"");
        assert_eq!(serde_json::to_string(&RunStatus::Paused).unwrap(), "\"paused\"");
    }
}
