//! # asset-graph — Asset graph with many-to-many relationships
//!
//! The asset tree (`asset`) models a strict hierarchy: each asset
//! has exactly one parent. The asset **graph** extends this with
//! many-to-many relationships:
//!
//! ```text
//! Asset Tree (strict hierarchy):     Asset Graph (rich relationships):
//!
//! Datacenter                         Datacenter
//!   └── Cluster                        ├── Cluster ──depends──→ SAN
//!       └── Host                       │     ├── Host ──runs──→ VM
//!           └── VM                     │     │     └── VM ──uses──→ DB
//!                                      │     └── Host ──mounts──→ NFS
//!                                      ├── SAN ──replicates──→ DR-SAN
//!                                      └── NFS ──backed_by──→ SAN
//! ```
//!
//! ## Edge types (relationships)
//!
//! | Relation | Meaning | Example |
//! |----------|---------|---------|
//! | `Contains` | Parent-child (tree edge) | Cluster contains Host |
//! | `DependsOn` | Functional dependency | App depends on DB |
//! | `Runs` | Execution relationship | Host runs VM |
//! | `Uses` | Data/service consumption | VM uses Storage |
//! | `Mounts` | Filesystem attachment | Host mounts NFS |
//! | `ReplicatesTo` | Data replication | SAN replicates to DR-SAN |
//! | `BackedBy` | Backup relationship | VM backed by AIP |
//! | `Protects` | Protection coverage | Policy protects Host |
//! | `MigratesTo` | Migration path | Oracle migrates to PG |
//! | `MonitoredBy` | Observability | Host monitored by Prometheus |
//! | `ManagedBy` | Management tool | Host managed by Ansible |
//! | `ConnectsTo` | Network connectivity | App connects to DB:5432 |
//! | `Authenticates` | Auth relationship | App authenticates via LDAP |
//! | `OwnedBy` | Ownership | App owned by Team |
//! | `Custom` | User-defined | Any label |

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A node in the asset graph.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GraphNode {
    pub id: String,
    pub name: String,
    pub asset_type: String,
    #[serde(default)]
    pub properties: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub tags: BTreeSet<String>,
}

impl GraphNode {
    pub fn new(id: impl Into<String>, name: impl Into<String>, asset_type: impl Into<String>) -> Self {
        Self { id: id.into(), name: name.into(), asset_type: asset_type.into(),
               properties: BTreeMap::new(), tags: BTreeSet::new() }
    }
}

/// A directed edge in the asset graph.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    pub relation: Relation,
    #[serde(default)]
    pub properties: BTreeMap<String, String>,
}

/// Relationship types between assets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Contains,
    DependsOn,
    Runs,
    Uses,
    Mounts,
    ReplicatesTo,
    BackedBy,
    Protects,
    MigratesTo,
    MonitoredBy,
    ManagedBy,
    ConnectsTo,
    Authenticates,
    OwnedBy,
    Custom(String),
}

/// The asset graph.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssetGraph {
    nodes: BTreeMap<String, GraphNode>,
    edges: Vec<GraphEdge>,
}

impl AssetGraph {
    pub fn new() -> Self { Self::default() }

    pub fn add_node(&mut self, node: GraphNode) { self.nodes.insert(node.id.clone(), node); }
    pub fn get_node(&self, id: &str) -> Option<&GraphNode> { self.nodes.get(id) }
    pub fn node_count(&self) -> usize { self.nodes.len() }
    pub fn edge_count(&self) -> usize { self.edges.len() }

    pub fn add_edge(&mut self, from: &str, to: &str, relation: Relation) {
        self.edges.push(GraphEdge { from: from.into(), to: to.into(), relation, properties: BTreeMap::new() });
    }

    pub fn add_edge_with_props(&mut self, from: &str, to: &str, relation: Relation, props: BTreeMap<String, String>) {
        self.edges.push(GraphEdge { from: from.into(), to: to.into(), relation, properties: props });
    }

    /// All outgoing edges from a node.
    pub fn outgoing(&self, node_id: &str) -> Vec<&GraphEdge> {
        self.edges.iter().filter(|e| e.from == node_id).collect()
    }

    /// All incoming edges to a node.
    pub fn incoming(&self, node_id: &str) -> Vec<&GraphEdge> {
        self.edges.iter().filter(|e| e.to == node_id).collect()
    }

    /// Neighbors reachable via a specific relation.
    pub fn neighbors_by_relation(&self, node_id: &str, relation: &Relation) -> Vec<&GraphNode> {
        self.edges.iter()
            .filter(|e| e.from == node_id && &e.relation == relation)
            .filter_map(|e| self.nodes.get(&e.to))
            .collect()
    }

    /// All nodes of a given asset type.
    pub fn nodes_by_type(&self, asset_type: &str) -> Vec<&GraphNode> {
        self.nodes.values().filter(|n| n.asset_type == asset_type).collect()
    }

    /// Transitive closure: all nodes reachable from a start node.
    pub fn reachable(&self, start: &str) -> BTreeSet<String> {
        let mut visited = BTreeSet::new();
        let mut stack = vec![start.to_string()];
        while let Some(node) = stack.pop() {
            if visited.insert(node.clone()) {
                for edge in self.outgoing(&node) {
                    stack.push(edge.to.clone());
                }
            }
        }
        visited
    }

    /// Impact analysis: what is affected if this node fails?
    pub fn impact(&self, node_id: &str) -> Vec<&GraphNode> {
        let affected = self.reachable(node_id);
        self.nodes.values()
            .filter(|n| affected.contains(&n.id) && n.id != node_id)
            .collect()
    }

    /// Find all paths between two nodes (BFS, max depth).
    pub fn paths(&self, from: &str, to: &str, max_depth: usize) -> Vec<Vec<String>> {
        let mut results = Vec::new();
        let mut queue: Vec<Vec<String>> = vec![vec![from.into()]];
        while let Some(path) = queue.pop() {
            if path.len() > max_depth { continue; }
            let last = path.last().unwrap();
            if last == to { results.push(path); continue; }
            for edge in self.outgoing(last) {
                if !path.contains(&edge.to) {
                    let mut new_path = path.clone();
                    new_path.push(edge.to.clone());
                    queue.push(new_path);
                }
            }
        }
        results
    }

    /// Merge another graph into this one.
    pub fn merge(&mut self, other: &AssetGraph) {
        for (_, node) in &other.nodes { self.add_node(node.clone()); }
        for edge in &other.edges { self.edges.push(edge.clone()); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_graph() -> AssetGraph {
        let mut g = AssetGraph::new();
        g.add_node(GraphNode::new("dc1", "Datacenter 1", "datacenter"));
        g.add_node(GraphNode::new("cl1", "Cluster 1", "cluster"));
        g.add_node(GraphNode::new("h1", "Host 1", "host"));
        g.add_node(GraphNode::new("vm1", "VM 1", "virtual_machine"));
        g.add_node(GraphNode::new("db1", "Oracle DB", "database"));
        g.add_node(GraphNode::new("san1", "SAN", "storage"));
        g.add_edge("dc1", "cl1", Relation::Contains);
        g.add_edge("cl1", "h1", Relation::Contains);
        g.add_edge("h1", "vm1", Relation::Runs);
        g.add_edge("vm1", "db1", Relation::Uses);
        g.add_edge("vm1", "san1", Relation::Mounts);
        g.add_edge("san1", "db1", Relation::BackedBy);
        g
    }

    #[test]
    fn graph_basic() {
        let g = sample_graph();
        assert_eq!(g.node_count(), 6);
        assert_eq!(g.edge_count(), 6);
    }

    #[test]
    fn outgoing_edges() {
        let g = sample_graph();
        assert_eq!(g.outgoing("h1").len(), 1);
        assert_eq!(g.outgoing("vm1").len(), 2);
    }

    #[test]
    fn incoming_edges() {
        let g = sample_graph();
        assert_eq!(g.incoming("db1").len(), 2); // vm1→Uses, san1→BackedBy
    }

    #[test]
    fn neighbors_by_relation() {
        let g = sample_graph();
        let runs = g.neighbors_by_relation("h1", &Relation::Runs);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].name, "VM 1");
    }

    #[test]
    fn nodes_by_type() {
        let g = sample_graph();
        assert_eq!(g.nodes_by_type("host").len(), 1);
        assert_eq!(g.nodes_by_type("nonexistent").len(), 0);
    }

    #[test]
    fn reachable_from() {
        let g = sample_graph();
        let r = g.reachable("dc1");
        assert!(r.contains("dc1"));
        assert!(r.contains("cl1"));
        assert!(r.contains("h1"));
        assert!(r.contains("vm1"));
        assert!(r.contains("db1"));
        assert!(r.contains("san1"));
    }

    #[test]
    fn impact_analysis() {
        let g = sample_graph();
        let affected = g.impact("h1");
        assert!(affected.iter().any(|n| n.name == "VM 1"));
        assert!(affected.iter().any(|n| n.name == "Oracle DB"));
    }

    #[test]
    fn paths_between() {
        let g = sample_graph();
        let paths = g.paths("dc1", "db1", 10);
        assert!(!paths.is_empty());
        assert!(paths.iter().any(|p| p.contains(&"vm1".to_string())));
    }

    #[test]
    fn merge_graphs() {
        let mut g1 = AssetGraph::new();
        g1.add_node(GraphNode::new("a", "A", "x"));
        let mut g2 = AssetGraph::new();
        g2.add_node(GraphNode::new("b", "B", "y"));
        g2.add_edge("a", "b", Relation::DependsOn);
        g1.merge(&g2);
        assert_eq!(g1.node_count(), 2);
        assert_eq!(g1.edge_count(), 1);
    }

    #[test]
    fn custom_relation() {
        let mut g = AssetGraph::new();
        g.add_node(GraphNode::new("a", "A", "x"));
        g.add_node(GraphNode::new("b", "B", "y"));
        g.add_edge("a", "b", Relation::Custom("deployed_on".into()));
        assert_eq!(g.outgoing("a")[0].relation, Relation::Custom("deployed_on".into()));
    }

    #[test]
    fn graph_serializes() {
        let g = sample_graph();
        let json = serde_json::to_string(&g).unwrap();
        let back: AssetGraph = serde_json::from_str(&json).unwrap();
        assert_eq!(back.node_count(), 6);
        assert_eq!(back.edge_count(), 6);
    }
}
