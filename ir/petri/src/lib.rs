//! # ir-petri — Petri-net workflow IR.
//!
//! Execution-free Petri net definition types — places, transitions,
//! arcs, tokens, ports — plus `PetriNetDef`, the root document.
//! Split out of `wge-lib-engine-petri` (which re-exports these under
//! its `types` path) so `tfm` / `emt` / `dsc` adapters depend on the
//! definitions without the engine. Sibling of `ir-dg`.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use thiserror::Error;

// ════════════════════════════════════════════════════════
// Errors
// ════════════════════════════════════════════════════════

#[derive(Error, Debug)]
pub enum PetriNetError {
    #[error("Place not found: {0}")]
    PlaceNotFound(String),
    #[error("Transition not found: {0}")]
    TransitionNotFound(String),
    #[error("Subworkflow not found: {0}")]
    SubworkflowNotFound(String),
    #[error("Cycle depth limit exceeded (max {0})")]
    DepthLimitExceeded(usize),
    #[error("Invalid arc: {0}")]
    InvalidArc(String),
    #[error("Duplicate ID: {0}")]
    DuplicateId(String),
    #[error("Port not found: {0}.{1}")]
    PortNotFound(String, String),
    #[error("YAML parse error: {0}")]
    YamlError(#[from] serde_yaml::Error),
    #[error("JSON parse error: {0}")]
    JsonError(#[from] serde_json::Error),
    #[error("Task execution failed: {0}")]
    ExecutionFailed(String),
    #[error("Runner not found: {0}")]
    RunnerNotFound(String),
}

// ════════════════════════════════════════════════════════
// Token
// ════════════════════════════════════════════════════════

/// Tokens carry data through the net. They can be colored (carry payloads).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Token {
    pub id: String,
    /// Arbitrary data payload (env vars, outputs, etc.)
    pub data: HashMap<String, serde_json::Value>,
    /// Which condition/outcome produced this token
    pub condition: Option<String>,
}

impl Token {
    pub fn new() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            data: HashMap::new(),
            condition: None,
        }
    }

    pub fn with_data(mut self, key: impl Into<String>, value: serde_json::Value) -> Self {
        self.data.insert(key.into(), value);
        self
    }

    pub fn with_condition(mut self, condition: impl Into<String>) -> Self {
        self.condition = Some(condition.into());
        self
    }
}

impl Default for Token {
    fn default() -> Self {
        Self::new()
    }
}

// ════════════════════════════════════════════════════════
// Place
// ════════════════════════════════════════════════════════

/// A place in the Petri net holds tokens.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Place {
    pub id: String,
    pub name: Option<String>,
    /// Initial token count when the net starts
    #[serde(default)]
    pub initial_tokens: usize,
    /// Capacity limit (0 = unlimited)
    #[serde(default)]
    pub capacity: usize,
}

// ════════════════════════════════════════════════════════
// Transition types
// ════════════════════════════════════════════════════════

/// What a transition does when it fires.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TransitionAction {
    /// Execute a shell command on a worker
    Command {
        image: Option<String>,
        command: String,
        #[serde(default)]
        env: HashMap<String, String>,
        #[serde(default)]
        timeout_secs: Option<u64>,
    },

    /// Execute a nested Petri net (subworkflow)
    Subworkflow {
        /// Reference to a named workflow (resolved from the registry)
        workflow_ref: Option<String>,
        /// Or inline definition
        inline: Option<Box<PetriNetDef>>,
        /// Map outer place data → inner input ports
        #[serde(default)]
        input_mapping: HashMap<String, String>,
        /// Map inner output ports → outer place data
        #[serde(default)]
        output_mapping: HashMap<String, String>,
        /// Override the runner for the sub-workflow's transitions.
        /// If not set, inherits from the parent workflow's runner context.
        #[serde(default)]
        runner_override: Option<String>,
    },

    /// Route tokens based on conditions (no execution, just routing)
    Router {
        /// Condition field to inspect on incoming tokens
        condition_field: String,
    },

    /// No-op, just pass tokens through (useful for synchronization points)
    Pass,
}

/// A transition consumes tokens from input places and produces tokens on output places.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transition {
    pub id: String,
    pub name: Option<String>,
    pub action: TransitionAction,
    /// How many times this transition can fire (0 = unlimited)
    #[serde(default)]
    pub max_fires: usize,
    /// Retry configuration
    #[serde(default)]
    pub retries: usize,
    #[serde(default)]
    pub retry_delay_secs: u64,
    /// Which runner should execute this transition.
    /// Highest priority in the resolution cascade.
    #[serde(default)]
    pub runner: Option<String>,
}

// ════════════════════════════════════════════════════════
// Arc
// ════════════════════════════════════════════════════════

/// Direction of an arc (always between a place and a transition).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "direction", rename_all = "snake_case")]
pub enum ArcKind {
    /// Place → Transition (input arc, consumes tokens)
    PlaceToTransition {
        place: String,
        transition: String,
    },
    /// Transition → Place (output arc, produces tokens)
    TransitionToPlace {
        transition: String,
        place: String,
    },
    /// Inhibitor arc: transition can fire only if place is EMPTY
    Inhibitor {
        place: String,
        transition: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Arc {
    pub kind: ArcKind,
    /// Token weight (how many tokens consumed/produced)
    #[serde(default = "default_weight")]
    pub weight: usize,
    /// Only consume/produce tokens matching this condition
    pub condition: Option<String>,
}

fn default_weight() -> usize {
    1
}

// ════════════════════════════════════════════════════════
// Ports (interface for nested nets)
// ════════════════════════════════════════════════════════

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Port {
    pub name: String,
    /// Which internal place this port maps to
    pub place: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Ports {
    #[serde(default)]
    pub inputs: Vec<Port>,
    #[serde(default)]
    pub outputs: Vec<Port>,
}

// ════════════════════════════════════════════════════════
// Petri Net Definition
// ════════════════════════════════════════════════════════

/// A complete Petri net definition, which can be nested inside another.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PetriNetDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub schedule: Option<String>,

    /// Interface ports for when this net is used as a subworkflow
    #[serde(default)]
    pub ports: Ports,

    pub places: Vec<Place>,
    pub transitions: Vec<Transition>,
    pub arcs: Vec<Arc>,

    /// Named parameters this net accepts
    #[serde(default)]
    pub params: HashMap<String, ParamDef>,

    /// Default runner for all transitions in this workflow.
    /// Overrides the global default but can be overridden per-transition.
    #[serde(default)]
    pub runner: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParamDef {
    pub description: Option<String>,
    pub default: Option<serde_json::Value>,
    pub required: bool,
}
