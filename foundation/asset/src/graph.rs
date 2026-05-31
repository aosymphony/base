//! # Asset graph queries
//!
//! The asset model is a **graph**, not a tree — assets have
//! many-to-many relationships via `Relationship` edges.
//! This module provides graph algorithms on the asset store.
//!
//! ## Why graph, not tree
//!
//! ```text
//! Tree (old model):              Graph (current model):
//!
//! Datacenter                     Datacenter
//!   └── Cluster                    ├── Cluster ──depends──→ SAN
//!       └── Host                   │     ├── Host ──runs──→ VM
//!           └── VM                 │     │     └── VM ──uses──→ DB
//!                                  │     └── Host ──mounts──→ NFS
//!                                  ├── SAN ──replicates──→ DR-SAN
//!                                  └── NFS ──backed_by──→ SAN
//! ```
//!
//! Assets can have multiple parents, cycles, and diamonds.
//! Every `Relationship` is a directed edge with a typed `RelationshipKind`.

use crate::asset::{Relationship, RelationshipKind};
use crate::identity::AssetId;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Result of a graph traversal.
#[derive(Debug, Clone)]
pub struct TraversalResult {
    /// All reachable asset IDs (including start).
    pub reachable: BTreeSet<AssetId>,
    /// Edges traversed during the walk.
    pub edges_traversed: Vec<(AssetId, AssetId, RelationshipKind)>,
    /// Depth of each node from start.
    pub depths: BTreeMap<AssetId, usize>,
}

/// Compute all assets reachable from `start` following outgoing edges.
pub fn reachable_from(store: &InMemoryAssetGraph, start: &AssetId) -> TraversalResult {
    let mut visited = BTreeSet::new();
    let mut edges = Vec::new();
    let mut depths = BTreeMap::new();
    let mut queue = VecDeque::new();

    queue.push_back((start.clone(), 0usize));
    visited.insert(start.clone());
    depths.insert(start.clone(), 0);

    while let Some((node, depth)) = queue.pop_front() {
        for rel in store.outgoing(&node) {
            edges.push((rel.from.clone(), rel.to.clone(), rel.kind.clone()));
            if visited.insert(rel.to.clone()) {
                depths.insert(rel.to.clone(), depth + 1);
                queue.push_back((rel.to.clone(), depth + 1));
            }
        }
    }

    TraversalResult { reachable: visited, edges_traversed: edges, depths }
}

/// Impact analysis: what assets are affected if `node` fails?
/// Follows outgoing DependsOn, HostedOn, PartOf, ConnectedTo edges.
pub fn impact_analysis(store: &InMemoryAssetGraph, node: &AssetId) -> Vec<AssetId> {
    let result = reachable_from(store, node);
    result.reachable.into_iter().filter(|id| id != node).collect()
}

/// Find all paths between two assets (BFS, bounded by max_depth).
pub fn find_paths(
    store: &InMemoryAssetGraph,
    from: &AssetId,
    to: &AssetId,
    max_depth: usize,
) -> Vec<Vec<AssetId>> {
    let mut results = Vec::new();
    let mut queue: VecDeque<Vec<AssetId>> = VecDeque::new();
    queue.push_back(vec![from.clone()]);

    while let Some(path) = queue.pop_front() {
        if path.len() > max_depth + 1 { continue; }
        let last = path.last().unwrap();
        if last == to { results.push(path); continue; }
        for rel in store.outgoing(last) {
            if !path.contains(&rel.to) {
                let mut new_path = path.clone();
                new_path.push(rel.to.clone());
                queue.push_back(new_path);
            }
        }
    }

    results
}

/// Find root nodes (no incoming edges).
pub fn find_roots(store: &InMemoryAssetGraph) -> Vec<AssetId> {
    let all_ids: BTreeSet<AssetId> = store.all_asset_ids();
    let has_incoming: BTreeSet<AssetId> = store.all_relationships()
        .iter().map(|r| r.to.clone()).collect();
    all_ids.difference(&has_incoming).cloned().collect()
}

/// Find leaf nodes (no outgoing edges).
pub fn find_leaves(store: &InMemoryAssetGraph) -> Vec<AssetId> {
    let all_ids: BTreeSet<AssetId> = store.all_asset_ids();
    let has_outgoing: BTreeSet<AssetId> = store.all_relationships()
        .iter().map(|r| r.from.clone()).collect();
    all_ids.difference(&has_outgoing).cloned().collect()
}

/// Detect cycles in the graph. Returns first cycle found, or None.
pub fn detect_cycle(store: &InMemoryAssetGraph) -> Option<Vec<AssetId>> {
    let all_ids = store.all_asset_ids();
    let mut visited = BTreeSet::new();
    let mut rec_stack = BTreeSet::new();

    for id in &all_ids {
        if !visited.contains(id) {
            if let Some(cycle) = dfs_cycle(store, id, &mut visited, &mut rec_stack, &mut Vec::new()) {
                return Some(cycle);
            }
        }
    }
    None
}

fn dfs_cycle(
    store: &InMemoryAssetGraph,
    node: &AssetId,
    visited: &mut BTreeSet<AssetId>,
    rec_stack: &mut BTreeSet<AssetId>,
    path: &mut Vec<AssetId>,
) -> Option<Vec<AssetId>> {
    visited.insert(node.clone());
    rec_stack.insert(node.clone());
    path.push(node.clone());

    for rel in store.outgoing(node) {
        if !visited.contains(&rel.to) {
            if let Some(cycle) = dfs_cycle(store, &rel.to, visited, rec_stack, path) {
                return Some(cycle);
            }
        } else if rec_stack.contains(&rel.to) {
            let start = path.iter().position(|id| id == &rel.to).unwrap_or(0);
            let mut cycle = path[start..].to_vec();
            cycle.push(rel.to.clone());
            return Some(cycle);
        }
    }

    rec_stack.remove(node);
    path.pop();
    None
}

/// Count edges by relationship kind.
pub fn edge_statistics(store: &InMemoryAssetGraph) -> BTreeMap<String, usize> {
    let mut stats = BTreeMap::new();
    for rel in store.all_relationships() {
        let key = format!("{:?}", rel.kind);
        *stats.entry(key).or_insert(0) += 1;
    }
    stats
}

// ─── In-memory asset graph (wraps AssetStore) ───────────────────

/// A lightweight in-memory graph for asset relationships.
/// This is the graph layer on top of the existing AssetStore.
#[derive(Debug, Clone, Default)]
pub struct InMemoryAssetGraph {
    asset_ids: BTreeSet<AssetId>,
    relationships: Vec<Relationship>,
}

impl InMemoryAssetGraph {
    pub fn new() -> Self { Self::default() }

    pub fn add_asset(&mut self, id: AssetId) { self.asset_ids.insert(id); }
    pub fn add_relationship(&mut self, rel: Relationship) { self.relationships.push(rel); }

    pub fn all_asset_ids(&self) -> BTreeSet<AssetId> { self.asset_ids.clone() }
    pub fn all_relationships(&self) -> &[Relationship] { &self.relationships }

    pub fn outgoing(&self, node: &AssetId) -> Vec<&Relationship> {
        self.relationships.iter().filter(|r| &r.from == node).collect()
    }

    pub fn incoming(&self, node: &AssetId) -> Vec<&Relationship> {
        self.relationships.iter().filter(|r| &r.to == node).collect()
    }

    pub fn neighbors(&self, node: &AssetId, kind: &RelationshipKind) -> Vec<AssetId> {
        self.outgoing(node).iter()
            .filter(|r| &r.kind == kind)
            .map(|r| r.to.clone())
            .collect()
    }

    pub fn node_count(&self) -> usize { self.asset_ids.len() }
    pub fn edge_count(&self) -> usize { self.relationships.len() }
}

// Re-export for convenience — asset graph IS the asset model now.
