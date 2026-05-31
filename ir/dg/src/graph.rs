//! Unified workflow graph data model.
//!
//! [`WorkflowGraph`] is the single abstraction the CLI and API expose to
//! users. Under the hood it carries one of three topology-specific
//! definitions (Petri / DAG / DGS); executors dispatch on the variant and
//! consume the matching definition.
//!
//! DAG and DGS share the same node/edge structure — they differ only in
//! whether cycles are permitted and whether nodes carry explicit state.
//! Petri delegates entirely to [`ir_petri::PetriNetDef`].

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use ir_petri::PetriNetDef;

pub type NodeId = String;

// ═════════════════════════════════════════════════════════════════
// Top-level unified graph
// ═════════════════════════════════════════════════════════════════

/// Topology discriminator as it appears in YAML (`kind:` field).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkflowKind {
    Petri,
    Dag,
    Dgs,
}

impl std::fmt::Display for WorkflowKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorkflowKind::Petri => write!(f, "petri"),
            WorkflowKind::Dag => write!(f, "dag"),
            WorkflowKind::Dgs => write!(f, "dgs"),
        }
    }
}

/// A complete workflow, carrying one of three topology definitions.
/// Serialized with a `wfkind:` discriminator at the YAML root.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "wfkind", rename_all = "lowercase")]
pub enum WorkflowGraph {
    Petri(Box<PetriNetDef>),
    Dag(DagDef),
    Dgs(DgsDef),
}

impl WorkflowGraph {
    pub fn name(&self) -> &str {
        match self {
            WorkflowGraph::Petri(p) => &p.name,
            WorkflowGraph::Dag(d) => &d.name,
            WorkflowGraph::Dgs(d) => &d.name,
        }
    }

    pub fn kind(&self) -> WorkflowKind {
        match self {
            WorkflowGraph::Petri(_) => WorkflowKind::Petri,
            WorkflowGraph::Dag(_) => WorkflowKind::Dag,
            WorkflowGraph::Dgs(_) => WorkflowKind::Dgs,
        }
    }

    /// Default runner string declared on the workflow, if any.
    pub fn default_runner(&self) -> Option<&str> {
        match self {
            WorkflowGraph::Petri(p) => p.runner.as_deref(),
            WorkflowGraph::Dag(d) => d.runner.as_deref(),
            WorkflowGraph::Dgs(d) => d.runner.as_deref(),
        }
    }
}

// ═════════════════════════════════════════════════════════════════
// DAG definition
// ═════════════════════════════════════════════════════════════════

/// A directed acyclic graph. Edges express dependency: `from` must complete
/// before `to` can start.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DagDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub runner: Option<String>,
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default)]
    pub params: HashMap<String, ParamDef>,
    /// Shared resource pools for workload-level admission control.
    #[serde(default)]
    pub resource_pools: Vec<crate::workload::ResourcePool>,
    /// Source vendor identifier (e.g. `"controlm"`, `"automic"`,
    /// `"airflow"`). Empty when the producer doesn't tag it.
    /// Filled by tfm lift adapters; preserved through round-trip.
    #[serde(default)]
    pub source_platform: String,
    /// Workflow-level vendor-extension keys that don't fit into
    /// per-node `vendor_extensions`. Lift adapters use this to
    /// preserve folder-level metadata (Control-M's ControlmServer
    /// / OrderMethod / DataCenter / Defaults) so lower can
    /// reproduce the original document faithfully.
    #[serde(default)]
    pub vendor_extensions: BTreeMap<String, String>,
}

impl DagDef {
    pub fn find_node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// Nodes that have no incoming edges.
    pub fn start_nodes(&self) -> Vec<&Node> {
        let has_incoming: std::collections::HashSet<&str> =
            self.edges.iter().map(|e| e.to.as_str()).collect();
        self.nodes
            .iter()
            .filter(|n| !has_incoming.contains(n.id.as_str()))
            .collect()
    }

    /// Nodes that have no outgoing edges.
    pub fn terminal_nodes(&self) -> Vec<&Node> {
        let has_outgoing: std::collections::HashSet<&str> =
            self.edges.iter().map(|e| e.from.as_str()).collect();
        self.nodes
            .iter()
            .filter(|n| !has_outgoing.contains(n.id.as_str()))
            .collect()
    }
}

// ═════════════════════════════════════════════════════════════════
// DGS definition (Directed Graph with State)
// ═════════════════════════════════════════════════════════════════

/// A directed graph where cycles are permitted and every node carries an
/// explicit [`NodeState`]. Used for retry loops, DR orchestration, and
/// long-running stateful workflows that cannot be expressed as a DAG.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DgsDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub runner: Option<String>,
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default)]
    pub params: HashMap<String, ParamDef>,
    /// Nodes listed here mark workflow termination. When any terminal node
    /// enters [`NodeState::Succeeded`] or [`NodeState::Failed`], the
    /// execution loop stops.
    #[serde(default)]
    pub terminal_nodes: Vec<NodeId>,
    /// Maximum wall-clock runtime in seconds. 0 = unlimited.
    #[serde(default)]
    pub max_runtime_secs: u64,
    /// Shared resource pools for workload-level admission control.
    #[serde(default)]
    pub resource_pools: Vec<crate::workload::ResourcePool>,
}

impl DgsDef {
    pub fn find_node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn start_nodes(&self) -> Vec<&Node> {
        // In DGS, "start" is explicit via the `start: true` node flag.
        // Fall back to nodes with no incoming edges if nothing is flagged.
        let explicit: Vec<&Node> = self.nodes.iter().filter(|n| n.start).collect();
        if !explicit.is_empty() {
            return explicit;
        }
        let has_incoming: std::collections::HashSet<&str> =
            self.edges.iter().map(|e| e.to.as_str()).collect();
        self.nodes
            .iter()
            .filter(|n| !has_incoming.contains(n.id.as_str()))
            .collect()
    }
}

// ═════════════════════════════════════════════════════════════════
// Node
// ═════════════════════════════════════════════════════════════════

/// A single unit of work in a DAG or DGS.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    #[serde(default)]
    pub name: Option<String>,

    pub action: NodeAction,

    /// Explicit runner override (beats workflow default).
    #[serde(default)]
    pub runner: Option<String>,

    /// Maximum number of retries on failure.
    #[serde(default)]
    pub retries: u32,

    /// Delay between retries in seconds.
    #[serde(default)]
    pub retry_delay_secs: u64,

    /// Hard timeout for a single execution attempt (seconds).
    #[serde(default)]
    pub timeout_secs: Option<u64>,

    /// Marks this node as a starting point for a DGS workflow.
    /// Ignored for DAG (start nodes are inferred from incoming-edge count).
    #[serde(default)]
    pub start: bool,

    /// Workflow-level resource requirements evaluated by the workload
    /// gate. Outer key = pool name, inner map = dimension → amount.
    /// Nodes with empty requirements are always admitted.
    #[serde(default)]
    pub pool_requirements: crate::workload::PoolRequirements,

    /// Runner-specific resource declarations passed through verbatim
    /// to the runner's job submission (sbatch flags, ClassAds, etc.).
    /// Not evaluated by the WGE workload gate.
    #[serde(default)]
    pub runner_resources: crate::workload::RunnerResources,
    /// Per-node vendor-extension keys for lossless round-trip of
    /// vendor-specific job metadata (Control-M's `__ctm.Type`,
    /// `__ctm.Application`, `__ctm.NodeId`, etc.). Filled by tfm
    /// lift adapters; written back by lower. By convention keys
    /// are prefixed with `__<vendor>.<orig-key>` for the same
    /// reason BPMN's `properties` uses `<vendor>.<key>`.
    #[serde(default)]
    pub vendor_extensions: BTreeMap<String, String>,
}

/// What a node does when it fires. Kept deliberately close to
/// `wge_lib_engine_petri::TransitionAction` for adapter compatibility.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeAction {
    /// No-op marker (start / end / sync points).
    #[default]
    Pass,
    /// Execute a shell command.
    Command {
        image: Option<String>,
        command: String,
        #[serde(default)]
        env: HashMap<String, String>,
        #[serde(default)]
        timeout_secs: Option<u64>,
    },

    /// Execute an HTTP request (webhook-style action).
    Http {
        method: String,
        url: String,
        #[serde(default)]
        headers: HashMap<String, String>,
        body: Option<String>,
        #[serde(default)]
        timeout_secs: Option<u64>,
    },

    /// Conditional branch node. The scheduler inspects node outputs and
    /// picks outgoing edges whose guard matches.
    Branch {
        /// Name of the output field whose value selects the branch.
        condition_field: String,
    },

    /// Execute a nested workflow as if it were a single node. The
    /// sub-workflow can itself be a Petri net, DAG, or DGS. Its outcome
    /// (success/failure and any terminal outputs) becomes this node's
    /// outcome. Used to model reusable pipeline fragments and to group
    /// related nodes for drill-down in UIs.
    ///
    /// Exactly one of `workflow_ref` or `inline` must be set.
    ///
    /// **Executor support status:** the Petri topology handles nested
    /// sub-workflows via its own `TransitionAction::Subworkflow` variant.
    /// The DAG and DGS executors recognize this variant at the schema
    /// layer but currently return an `Unsupported` error when asked to
    /// execute one — the recursive-execution implementation is pending.
    /// For introspection and UI drill-down, the variant is first-class.
    Subworkflow {
        /// Named reference to a workflow in the registry.
        #[serde(default)]
        workflow_ref: Option<String>,
        /// Inline sub-workflow definition.
        #[serde(default)]
        inline: Option<Box<crate::graph::WorkflowGraph>>,
        /// Parameter mapping from parent scope to sub-workflow inputs.
        #[serde(default)]
        input_mapping: HashMap<String, String>,
        /// Output mapping from sub-workflow outputs back to parent scope.
        #[serde(default)]
        output_mapping: HashMap<String, String>,
    },
}

/// Lifecycle state of a node. DAG executors still carry this; for DAG the
/// valid transitions are strictly forward. For DGS all transitions are valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeState {
    Pending,
    Ready,
    Running,
    Succeeded,
    Failed,
    Skipped,
    Retrying,
}

impl NodeState {
    pub fn is_terminal(self) -> bool {
        matches!(self, NodeState::Succeeded | NodeState::Failed | NodeState::Skipped)
    }
    pub fn is_active(self) -> bool {
        matches!(self, NodeState::Ready | NodeState::Running | NodeState::Retrying)
    }
}

// ═════════════════════════════════════════════════════════════════
// Edge
// ═════════════════════════════════════════════════════════════════

/// A directed edge between two nodes. Carries an optional guard that
/// decides whether the edge activates when the source completes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edge {
    pub from: NodeId,
    pub to: NodeId,
    #[serde(default)]
    pub guard: EdgeGuard,
}

/// Edge guard — decides whether an edge fires when its source completes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EdgeGuard {
    /// Edge fires unconditionally (default).
    #[default]
    Always,
    /// Edge fires only if the source node succeeded.
    OnSuccess,
    /// Edge fires only if the source node failed (branching error path).
    OnFailure,
    /// Edge fires only if the source node's output contains `field = value`.
    OnCondition { field: String, value: String },
    /// Edge fires only if the source state matches (DGS retry loops).
    OnState { state: NodeState },
}

impl EdgeGuard {
    /// Evaluate this guard against a completed node's outcome.
    pub fn matches(&self, outcome: &crate::outcome::NodeOutcome) -> bool {
        match self {
            EdgeGuard::Always => true,
            EdgeGuard::OnSuccess => outcome.success,
            EdgeGuard::OnFailure => !outcome.success,
            EdgeGuard::OnCondition { field, value } => outcome
                .output
                .get(field)
                .and_then(|v| v.as_str().map(|s| s.to_string()).or_else(|| Some(v.to_string())))
                .map(|v| v == *value)
                .unwrap_or(false),
            EdgeGuard::OnState { state } => outcome.final_state == *state,
        }
    }
}

// ═════════════════════════════════════════════════════════════════
// Parameters
// ═════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParamDef {
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub required: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple_dag() -> DagDef {
        DagDef {
            name: "test".into(),
            description: String::new(),
            runner: None,
            nodes: vec![
                Node {
                    id: "a".into(),
                    name: None,
                    action: NodeAction::Pass,
                    runner: None,
                    retries: 0,
                    retry_delay_secs: 0,
                    timeout_secs: None,
                    start: false,
                pool_requirements: Default::default(),
                runner_resources: Default::default(),
                vendor_extensions: Default::default(),
                },
                Node {
                    id: "b".into(),
                    name: None,
                    action: NodeAction::Pass,
                    runner: None,
                    retries: 0,
                    retry_delay_secs: 0,
                    timeout_secs: None,
                    start: false,
                pool_requirements: Default::default(),
                runner_resources: Default::default(),
                vendor_extensions: Default::default(),
                },
                Node {
                    id: "c".into(),
                    name: None,
                    action: NodeAction::Pass,
                    runner: None,
                    retries: 0,
                    retry_delay_secs: 0,
                    timeout_secs: None,
                    start: false,
                pool_requirements: Default::default(),
                runner_resources: Default::default(),
                vendor_extensions: Default::default(),
                },
            ],
            edges: vec![
                Edge { from: "a".into(), to: "b".into(), guard: EdgeGuard::Always },
                Edge { from: "b".into(), to: "c".into(), guard: EdgeGuard::Always },
            ],
            params: HashMap::new(),
            resource_pools: Vec::new(),
            ..Default::default()
        }
    }

    #[test]
    fn start_and_terminal_nodes() {
        let d = simple_dag();
        let starts: Vec<&str> = d.start_nodes().iter().map(|n| n.id.as_str()).collect();
        assert_eq!(starts, vec!["a"]);
        let terms: Vec<&str> = d.terminal_nodes().iter().map(|n| n.id.as_str()).collect();
        assert_eq!(terms, vec!["c"]);
    }

    #[test]
    fn workflow_graph_dispatch() {
        let g = WorkflowGraph::Dag(simple_dag());
        assert_eq!(g.kind(), WorkflowKind::Dag);
        assert_eq!(g.name(), "test");
    }

    #[test]
    fn node_state_terminal_check() {
        assert!(NodeState::Succeeded.is_terminal());
        assert!(NodeState::Failed.is_terminal());
        assert!(NodeState::Skipped.is_terminal());
        assert!(!NodeState::Running.is_terminal());
        assert!(!NodeState::Pending.is_terminal());
    }
}
