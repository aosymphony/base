//! `NodeOutcome` — the result of running a single workflow node.
//!
//! A runtime-result type rather than a pure definition, but it lives
//! here because `graph::EdgeGuard::matches()` evaluates a guard
//! against it. `wge-lib-engine-orc` re-exports it from `executor`.

use crate::graph::{NodeId, NodeState};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Result of running a single node to completion (success or failure).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeOutcome {
    pub node_id: NodeId,
    pub success: bool,
    pub final_state: NodeState,
    pub attempts: u32,
    pub duration_ms: u64,
    #[serde(default)]
    pub output: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub error: Option<String>,
    /// Which runner ran this node.
    #[serde(default)]
    pub runner: Option<String>,
    /// Backend-specific job identifier from the runner, used by the
    /// observability subsystem to key `TaskRunner::accounting()`
    /// lookups after workflow completion. `None` for nodes where no
    /// runner was invoked (Pass/Router/Subworkflow) or for runners
    /// that don't track a job id.
    #[serde(default)]
    pub job_id: Option<String>,
}
