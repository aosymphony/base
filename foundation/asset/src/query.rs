//! Query API — filter, traverse, aggregate.

use crate::asset::RelationshipKind;
use crate::identity::AssetId;
use crate::kind::AssetKind;
use serde::{Deserialize, Serialize};

/// A filter over assets. Empty filter matches everything.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssetQuery {
    /// If set, only assets with this category match.
    pub category: Option<String>,
    /// If set, only assets with this full kind match.
    pub kind: Option<AssetKind>,
    /// All named tags must be present.
    #[serde(default)]
    pub tags_all: Vec<String>,
    /// At least one of these tags must be present.
    #[serde(default)]
    pub tags_any: Vec<String>,
    /// Substring match on asset name (case-insensitive).
    pub name_contains: Option<String>,
    /// Only assets with at least this confidence.
    pub min_confidence: Option<f32>,
    /// Maximum results to return. None = unlimited.
    pub limit: Option<usize>,
}

impl AssetQuery {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn category(mut self, c: impl Into<String>) -> Self {
        self.category = Some(c.into());
        self
    }
    pub fn kind(mut self, k: AssetKind) -> Self {
        self.kind = Some(k);
        self
    }
    pub fn tag(mut self, t: impl Into<String>) -> Self {
        self.tags_all.push(t.into());
        self
    }
    pub fn name_contains(mut self, s: impl Into<String>) -> Self {
        self.name_contains = Some(s.into());
        self
    }
    pub fn min_confidence(mut self, c: f32) -> Self {
        self.min_confidence = Some(c);
        self
    }
    pub fn limit(mut self, n: usize) -> Self {
        self.limit = Some(n);
        self
    }
}

/// Parameters for N-hop relationship traversal starting at a root asset.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraversalQuery {
    pub root: AssetId,
    /// Maximum depth from the root. 0 = root only.
    pub max_depth: usize,
    /// If set, only follow these relationship kinds.
    pub allowed_kinds: Option<Vec<RelationshipKind>>,
    /// IoDirection — outgoing edges, incoming edges, or both.
    pub direction: IoDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IoDirection {
    Outgoing,
    Incoming,
    Both,
}

/// Aggregate statistics for a store.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreStats {
    pub asset_count: usize,
    pub relationship_count: usize,
    pub identity_alias_count: usize,
    pub by_category: std::collections::HashMap<String, usize>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kind::ComputeKind;

    #[test]
    fn builder_api() {
        let q = AssetQuery::new()
            .category("compute")
            .tag("prod")
            .name_contains("db")
            .min_confidence(0.8)
            .limit(10);
        assert_eq!(q.category.as_deref(), Some("compute"));
        assert_eq!(q.tags_all, vec!["prod"]);
        assert_eq!(q.name_contains.as_deref(), Some("db"));
        assert_eq!(q.min_confidence, Some(0.8));
        assert_eq!(q.limit, Some(10));
    }

    #[test]
    fn kind_filter() {
        let q = AssetQuery::new().kind(AssetKind::Compute(ComputeKind::VirtualMachine));
        assert!(matches!(
            q.kind,
            Some(AssetKind::Compute(ComputeKind::VirtualMachine))
        ));
    }
}
