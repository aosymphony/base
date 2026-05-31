//! Asset store trait and in-memory implementation.
//!
//! `AssetStore` is the public interface every backend implements. The
//! in-memory variant uses `HashMap` and is the primary impl for this
//! crate version; a `RocksDbStore` will slot in later behind the same
//! trait without an API break.

use crate::asset::{Asset, Relationship, RelationshipKind};
use crate::error::{AssetError, AssetResult};
use crate::identity::{AssetId, IdentityKey};
use crate::query::{AssetQuery, IoDirection, StoreStats, TraversalQuery};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, RwLock};

// ═════════════════════════════════════════════════════════════════
// Trait
// ═════════════════════════════════════════════════════════════════

/// The canonical asset store interface.
///
/// Implementations hold the asset graph (nodes + edges) and
/// provide CRUD, query, and traversal operations. The trait is
/// `Send + Sync` so stores can be shared across async tasks.
///
/// # Implementations
///
/// - [`InMemoryStore`] — `HashMap`-backed, suitable for tests
///   and single-process discovery runs.
/// - `RocksDbStore` (planned) — persistent, concurrent, for
///   production deployments.
///
/// # Idempotency
///
/// `put_asset` and `put_relationship` are idempotent: calling
/// them twice with the same identity key updates the existing
/// record (merging provenance) rather than creating a duplicate.
pub trait AssetStore: Send + Sync {
    // ── Asset CRUD ──
    fn put_asset(&self, asset: Asset) -> AssetResult<()>;
    fn get_asset(&self, id: &AssetId) -> AssetResult<Option<Asset>>;
    fn delete_asset(&self, id: &AssetId) -> AssetResult<bool>;
    fn asset_by_identity(&self, key: &IdentityKey) -> AssetResult<Option<Asset>>;

    // ── Relationship CRUD ──
    fn put_relationship(&self, rel: Relationship) -> AssetResult<()>;
    fn get_relationship(
        &self,
        from: &AssetId,
        to: &AssetId,
        kind: RelationshipKind,
    ) -> AssetResult<Option<Relationship>>;
    fn delete_relationship(
        &self,
        from: &AssetId,
        to: &AssetId,
        kind: RelationshipKind,
    ) -> AssetResult<bool>;

    // ── Query & scan ──
    fn query(&self, q: &AssetQuery) -> AssetResult<Vec<Asset>>;
    fn all_assets(&self) -> AssetResult<Vec<Asset>>;
    fn relationships_from(&self, from: &AssetId) -> AssetResult<Vec<Relationship>>;
    fn relationships_to(&self, to: &AssetId) -> AssetResult<Vec<Relationship>>;

    // ── Traversal ──
    fn traverse(&self, q: &TraversalQuery) -> AssetResult<Vec<Asset>>;

    // ── Merge ──
    /// Merge two assets referring to the same physical thing. The winner
    /// (`primary`) absorbs the other's aliases, provenance, and edges;
    /// the loser is deleted from the store. Returns the merged asset.
    fn merge_identities(
        &self,
        primary: &AssetId,
        secondary: &AssetId,
    ) -> AssetResult<Asset>;

    // ── Stats ──
    fn stats(&self) -> AssetResult<StoreStats>;
}

// ═════════════════════════════════════════════════════════════════
// Internal state — what an InMemoryStore actually holds
// ═════════════════════════════════════════════════════════════════

#[derive(Debug, Default)]
struct StoreState {
    /// Primary asset storage.
    assets: HashMap<AssetId, Asset>,
    /// Secondary index: canonical identity string → AssetId. Covers both
    /// primary identities and merged aliases, so `asset_by_identity` is
    /// O(1) regardless of whether the caller knows the primary or an alias.
    identity_index: HashMap<String, AssetId>,
    /// Relationships keyed by (from, to, kind).
    relationships: HashMap<(AssetId, AssetId, RelationshipKind), Relationship>,
    /// Adjacency index: from → list of (to, kind).
    outgoing: HashMap<AssetId, Vec<(AssetId, RelationshipKind)>>,
    /// Adjacency index: to → list of (from, kind).
    incoming: HashMap<AssetId, Vec<(AssetId, RelationshipKind)>>,
}

// ═════════════════════════════════════════════════════════════════
// InMemoryStore
// ═════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Default)]
pub struct InMemoryStore {
    inner: Arc<RwLock<StoreState>>,
}

impl InMemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn read(&self) -> AssetResult<std::sync::RwLockReadGuard<'_, StoreState>> {
        self.inner
            .read()
            .map_err(|e| AssetError::Backend(format!("read lock poisoned: {}", e)))
    }

    fn write(&self) -> AssetResult<std::sync::RwLockWriteGuard<'_, StoreState>> {
        self.inner
            .write()
            .map_err(|e| AssetError::Backend(format!("write lock poisoned: {}", e)))
    }

    /// Rebuild the identity index for a single asset (primary + all aliases).
    fn index_asset_identities(state: &mut StoreState, asset: &Asset) {
        state
            .identity_index
            .insert(asset.primary_identity.canonical(), asset.id);
        for alias in &asset.aliases {
            state.identity_index.insert(alias.canonical(), asset.id);
        }
    }

    /// Remove all identity index entries pointing at `id`.
    fn unindex_asset_identities(state: &mut StoreState, id: &AssetId) {
        state.identity_index.retain(|_, v| v != id);
    }
}

impl AssetStore for InMemoryStore {
    fn put_asset(&self, asset: Asset) -> AssetResult<()> {
        asset.primary_identity.validate()?;
        for alias in &asset.aliases {
            alias.validate()?;
        }

        let mut state = self.write()?;

        // If an asset already exists at this ID, merge the new sightings
        // into the existing record (idempotent upsert).
        if let Some(existing) = state.assets.get_mut(&asset.id) {
            for record in asset.provenance {
                existing.add_sighting(record);
            }
            for alias in asset.aliases {
                existing.add_alias(alias);
            }
            if !asset.name.is_empty() {
                existing.name = asset.name;
            }
            // Re-index in case aliases changed.
            let indexed = existing.clone();
            Self::index_asset_identities(&mut state, &indexed);
            return Ok(());
        }

        Self::index_asset_identities(&mut state, &asset);
        state.assets.insert(asset.id, asset);
        Ok(())
    }

    fn get_asset(&self, id: &AssetId) -> AssetResult<Option<Asset>> {
        let state = self.read()?;
        Ok(state.assets.get(id).cloned())
    }

    fn delete_asset(&self, id: &AssetId) -> AssetResult<bool> {
        let mut state = self.write()?;
        if state.assets.remove(id).is_none() {
            return Ok(false);
        }
        Self::unindex_asset_identities(&mut state, id);

        // Remove all edges touching this asset.
        let to_remove: Vec<_> = state
            .relationships
            .keys()
            .filter(|(f, t, _)| f == id || t == id)
            .cloned()
            .collect();
        for key in to_remove {
            state.relationships.remove(&key);
        }
        state.outgoing.remove(id);
        state.incoming.remove(id);
        for list in state.outgoing.values_mut() {
            list.retain(|(t, _)| t != id);
        }
        for list in state.incoming.values_mut() {
            list.retain(|(f, _)| f != id);
        }
        Ok(true)
    }

    fn asset_by_identity(&self, key: &IdentityKey) -> AssetResult<Option<Asset>> {
        let state = self.read()?;
        let canonical = key.canonical();
        if let Some(id) = state.identity_index.get(&canonical) {
            Ok(state.assets.get(id).cloned())
        } else {
            Ok(None)
        }
    }

    fn put_relationship(&self, rel: Relationship) -> AssetResult<()> {
        let mut state = self.write()?;

        // Both endpoints must exist.
        if !state.assets.contains_key(&rel.from) {
            return Err(AssetError::InvalidRelationship {
                from: rel.from.to_hex(),
                to: rel.to.to_hex(),
                reason: "source asset not found".into(),
            });
        }
        if !state.assets.contains_key(&rel.to) {
            return Err(AssetError::InvalidRelationship {
                from: rel.from.to_hex(),
                to: rel.to.to_hex(),
                reason: "target asset not found".into(),
            });
        }

        let key = rel.edge_key();

        // Idempotent upsert: if an edge already exists, merge sightings.
        if let Some(existing) = state.relationships.get_mut(&key) {
            for sighting in rel.provenance {
                existing.add_sighting(sighting);
            }
            return Ok(());
        }

        // Fresh edge — add adjacency entries.
        state
            .outgoing
            .entry(rel.from)
            .or_default()
            .push((rel.to, rel.kind));
        state
            .incoming
            .entry(rel.to)
            .or_default()
            .push((rel.from, rel.kind));
        state.relationships.insert(key, rel);
        Ok(())
    }

    fn get_relationship(
        &self,
        from: &AssetId,
        to: &AssetId,
        kind: RelationshipKind,
    ) -> AssetResult<Option<Relationship>> {
        let state = self.read()?;
        Ok(state.relationships.get(&(*from, *to, kind)).cloned())
    }

    fn delete_relationship(
        &self,
        from: &AssetId,
        to: &AssetId,
        kind: RelationshipKind,
    ) -> AssetResult<bool> {
        let mut state = self.write()?;
        let key = (*from, *to, kind);
        let removed = state.relationships.remove(&key).is_some();
        if removed {
            if let Some(list) = state.outgoing.get_mut(from) {
                list.retain(|(t, k)| !(t == to && *k == kind));
            }
            if let Some(list) = state.incoming.get_mut(to) {
                list.retain(|(f, k)| !(f == from && *k == kind));
            }
        }
        Ok(removed)
    }

    fn query(&self, q: &AssetQuery) -> AssetResult<Vec<Asset>> {
        let state = self.read()?;
        let mut out: Vec<Asset> = state
            .assets
            .values()
            .filter(|a| matches_query(a, q))
            .cloned()
            .collect();
        // Deterministic ordering by (category, name, id) so tests are stable.
        out.sort_by(|a, b| {
            a.kind
                .category()
                .cmp(b.kind.category())
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.to_hex().cmp(&b.id.to_hex()))
        });
        if let Some(n) = q.limit {
            out.truncate(n);
        }
        Ok(out)
    }

    fn all_assets(&self) -> AssetResult<Vec<Asset>> {
        let state = self.read()?;
        Ok(state.assets.values().cloned().collect())
    }

    fn relationships_from(&self, from: &AssetId) -> AssetResult<Vec<Relationship>> {
        let state = self.read()?;
        let adj = match state.outgoing.get(from) {
            Some(a) => a,
            None => return Ok(Vec::new()),
        };
        let mut out = Vec::with_capacity(adj.len());
        for (to, kind) in adj {
            if let Some(rel) = state.relationships.get(&(*from, *to, *kind)) {
                out.push(rel.clone());
            }
        }
        Ok(out)
    }

    fn relationships_to(&self, to: &AssetId) -> AssetResult<Vec<Relationship>> {
        let state = self.read()?;
        let adj = match state.incoming.get(to) {
            Some(a) => a,
            None => return Ok(Vec::new()),
        };
        let mut out = Vec::with_capacity(adj.len());
        for (from, kind) in adj {
            if let Some(rel) = state.relationships.get(&(*from, *to, *kind)) {
                out.push(rel.clone());
            }
        }
        Ok(out)
    }

    fn traverse(&self, q: &TraversalQuery) -> AssetResult<Vec<Asset>> {
        let state = self.read()?;
        let allowed: Option<HashSet<RelationshipKind>> = q
            .allowed_kinds
            .as_ref()
            .map(|v| v.iter().copied().collect());

        let mut visited: HashSet<AssetId> = HashSet::new();
        let mut queue: VecDeque<(AssetId, usize)> = VecDeque::new();
        queue.push_back((q.root, 0));

        let mut results = Vec::new();
        while let Some((id, depth)) = queue.pop_front() {
            if !visited.insert(id) {
                continue;
            }
            if let Some(a) = state.assets.get(&id) {
                results.push(a.clone());
            } else {
                continue;
            }
            if depth >= q.max_depth {
                continue;
            }

            let mut neighbours: Vec<(AssetId, RelationshipKind)> = Vec::new();
            if matches!(q.direction, IoDirection::Outgoing | IoDirection::Both) {
                if let Some(adj) = state.outgoing.get(&id) {
                    neighbours.extend(adj.iter().copied());
                }
            }
            if matches!(q.direction, IoDirection::Incoming | IoDirection::Both) {
                if let Some(adj) = state.incoming.get(&id) {
                    neighbours.extend(adj.iter().copied());
                }
            }
            for (next, kind) in neighbours {
                if let Some(set) = &allowed {
                    if !set.contains(&kind) {
                        continue;
                    }
                }
                if !visited.contains(&next) {
                    queue.push_back((next, depth + 1));
                }
            }
        }
        Ok(results)
    }

    fn merge_identities(
        &self,
        primary: &AssetId,
        secondary: &AssetId,
    ) -> AssetResult<Asset> {
        if primary == secondary {
            return self
                .get_asset(primary)?
                .ok_or_else(|| AssetError::NotFound(primary.to_hex()));
        }

        let mut state = self.write()?;
        let a = state
            .assets
            .get(primary)
            .cloned()
            .ok_or_else(|| AssetError::NotFound(primary.to_hex()))?;
        let b = state
            .assets
            .get(secondary)
            .cloned()
            .ok_or_else(|| AssetError::NotFound(secondary.to_hex()))?;

        // Build the merged asset: keep `a`'s id/primary, absorb `b`'s
        // primary as an alias, aggregate aliases and provenance.
        let mut merged = a.clone();
        merged.add_alias(b.primary_identity.clone());
        for alias in b.aliases.into_iter() {
            merged.add_alias(alias);
        }
        for sighting in b.provenance.into_iter() {
            merged.add_sighting(sighting);
        }
        merged.tags.extend(b.tags);

        // Re-point every edge that touched `secondary` to land on `primary` instead.
        // (Edges where both endpoints are `secondary` are skipped — they'd form a self-loop.)
        let edges_to_move: Vec<_> = state
            .relationships
            .values()
            .filter(|r| r.from == *secondary || r.to == *secondary)
            .cloned()
            .collect();

        // Drop the secondary first so we don't leave dangling adjacency entries.
        state.assets.remove(secondary);
        Self::unindex_asset_identities(&mut state, secondary);
        state.outgoing.remove(secondary);
        state.incoming.remove(secondary);
        for list in state.outgoing.values_mut() {
            list.retain(|(t, _)| t != secondary);
        }
        for list in state.incoming.values_mut() {
            list.retain(|(f, _)| f != secondary);
        }
        let old_edge_keys: Vec<_> = state
            .relationships
            .keys()
            .filter(|(f, t, _)| f == secondary || t == secondary)
            .cloned()
            .collect();
        for key in old_edge_keys {
            state.relationships.remove(&key);
        }

        // Re-install the merged primary asset.
        state.assets.insert(merged.id, merged.clone());
        Self::index_asset_identities(&mut state, &merged);

        // Drop the state guard before replaying edges so put_relationship can reacquire.
        drop(state);
        for mut rel in edges_to_move {
            if rel.from == *secondary {
                rel.from = *primary;
            }
            if rel.to == *secondary {
                rel.to = *primary;
            }
            if rel.from == rel.to {
                continue;
            }
            // Recompute edge — put_relationship will merge sightings if an equivalent
            // edge already existed on `primary`.
            self.put_relationship(rel)?;
        }

        Ok(merged)
    }

    fn stats(&self) -> AssetResult<StoreStats> {
        let state = self.read()?;
        let mut by_category: HashMap<String, usize> = HashMap::new();
        for a in state.assets.values() {
            *by_category.entry(a.kind.category().to_string()).or_insert(0) += 1;
        }
        Ok(StoreStats {
            asset_count: state.assets.len(),
            relationship_count: state.relationships.len(),
            identity_alias_count: state.identity_index.len(),
            by_category,
        })
    }
}

// ═════════════════════════════════════════════════════════════════
// Query matcher
// ═════════════════════════════════════════════════════════════════

fn matches_query(a: &Asset, q: &AssetQuery) -> bool {
    if let Some(cat) = &q.category {
        if a.kind.category() != cat {
            return false;
        }
    }
    if let Some(kind) = &q.kind {
        if &a.kind != kind {
            return false;
        }
    }
    for t in &q.tags_all {
        if !a.tags.contains(t) {
            return false;
        }
    }
    if !q.tags_any.is_empty() && !q.tags_any.iter().any(|t| a.tags.contains(t)) {
        return false;
    }
    if let Some(s) = &q.name_contains {
        if !a.name.to_lowercase().contains(&s.to_lowercase()) {
            return false;
        }
    }
    if let Some(c) = q.min_confidence {
        if a.max_confidence() < c {
            return false;
        }
    }
    true
}

// ═════════════════════════════════════════════════════════════════
// Tests
// ═════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset::{Asset, Relationship, RelationshipKind};
    use crate::identity::{IdentityKey, IpFamily};
    use crate::kind::{AssetKind, AssetMeta, ComputeKind, ComputeMeta, NetworkKind, NetworkMeta};
    use crate::provenance::{DiscoverySource, Fabric, ProvenanceRecord};

    fn sighting(observer: &str) -> ProvenanceRecord {
        ProvenanceRecord::new(
            DiscoverySource::Snmp,
            Fabric::EthernetL2 { vlan: Some(100) },
            0.9,
            observer,
        )
    }

    fn make_host(name: &str, mac: &str) -> Asset {
        Asset::new(
            IdentityKey::Mac { address: mac.into() },
            AssetKind::Compute(ComputeKind::PhysicalHost),
            name,
            AssetMeta::Compute(ComputeMeta {
                hostname: Some(name.into()),
                ..Default::default()
            }),
            sighting("observer-a"),
        )
    }

    fn make_switch(name: &str, mac: &str) -> Asset {
        Asset::new(
            IdentityKey::Mac { address: mac.into() },
            AssetKind::Network(NetworkKind::Switch),
            name,
            AssetMeta::Network(NetworkMeta {
                vendor: Some("Cisco".into()),
                port_count: Some(48),
                ..Default::default()
            }),
            sighting("observer-a"),
        )
    }

    #[test]
    fn put_and_get_asset() {
        let store = InMemoryStore::new();
        let host = make_host("web-01", "00:1b:21:3c:4d:5e");
        let id = host.id;
        store.put_asset(host.clone()).unwrap();
        let back = store.get_asset(&id).unwrap().unwrap();
        assert_eq!(back.id, id);
        assert_eq!(back.name, "web-01");
    }

    #[test]
    fn asset_by_identity_finds_primary() {
        let store = InMemoryStore::new();
        let key = IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() };
        let host = make_host("web-01", "00:1b:21:3c:4d:5e");
        store.put_asset(host).unwrap();
        let found = store.asset_by_identity(&key).unwrap().unwrap();
        assert_eq!(found.name, "web-01");
    }

    #[test]
    fn put_is_idempotent_and_merges_sightings() {
        let store = InMemoryStore::new();
        let host = make_host("web-01", "00:1b:21:3c:4d:5e");
        let id = host.id;
        store.put_asset(host.clone()).unwrap();
        store.put_asset(host).unwrap();
        let back = store.get_asset(&id).unwrap().unwrap();
        assert_eq!(back.provenance.len(), 2);
    }

    #[test]
    fn delete_asset_removes_edges() {
        let store = InMemoryStore::new();
        let host = make_host("web-01", "00:1b:21:3c:4d:5e");
        let switch = make_switch("sw-01", "aa:bb:cc:dd:ee:ff");
        let host_id = host.id;
        let switch_id = switch.id;
        store.put_asset(host).unwrap();
        store.put_asset(switch).unwrap();
        store
            .put_relationship(Relationship::new(
                host_id,
                switch_id,
                RelationshipKind::ConnectedTo,
                sighting("observer-a"),
            ))
            .unwrap();

        assert!(store.delete_asset(&host_id).unwrap());
        let edges = store.relationships_to(&switch_id).unwrap();
        assert!(edges.is_empty());
    }

    #[test]
    fn query_by_category_and_tag() {
        let store = InMemoryStore::new();
        let mut host = make_host("web-01", "00:1b:21:3c:4d:5e");
        host.tags.insert("prod".into());
        host.tags.insert("web".into());
        store.put_asset(host).unwrap();

        let hit = store
            .query(&AssetQuery::new().category("compute").tag("prod"))
            .unwrap();
        assert_eq!(hit.len(), 1);

        let miss = store
            .query(&AssetQuery::new().category("compute").tag("missing"))
            .unwrap();
        assert!(miss.is_empty());
    }

    #[test]
    fn traversal_2_hops() {
        let store = InMemoryStore::new();
        let host = make_host("web-01", "00:1b:21:3c:4d:5e");
        let switch = make_switch("sw-01", "aa:bb:cc:dd:ee:ff");
        let router = Asset::new(
            IdentityKey::Ip {
                address: "10.0.0.1".into(),
                family: IpFamily::V4,
            },
            AssetKind::Network(NetworkKind::Router),
            "r-01",
            AssetMeta::Network(NetworkMeta::default()),
            sighting("observer-a"),
        );
        let hid = host.id;
        let sid = switch.id;
        let rid = router.id;
        store.put_asset(host).unwrap();
        store.put_asset(switch).unwrap();
        store.put_asset(router).unwrap();
        store
            .put_relationship(Relationship::new(
                hid,
                sid,
                RelationshipKind::ConnectedTo,
                sighting("o"),
            ))
            .unwrap();
        store
            .put_relationship(Relationship::new(
                sid,
                rid,
                RelationshipKind::ConnectedTo,
                sighting("o"),
            ))
            .unwrap();

        let neighbours = store
            .traverse(&TraversalQuery {
                root: hid,
                max_depth: 2,
                allowed_kinds: None,
                direction: IoDirection::Outgoing,
            })
            .unwrap();
        let ids: HashSet<AssetId> = neighbours.iter().map(|a| a.id).collect();
        assert!(ids.contains(&hid));
        assert!(ids.contains(&sid));
        assert!(ids.contains(&rid));
    }

    #[test]
    fn merge_identities_combines_sightings_and_edges() {
        let store = InMemoryStore::new();
        let host_by_mac = make_host("web-01", "00:1b:21:3c:4d:5e");
        let host_by_fqdn = Asset::new(
            IdentityKey::Fqdn { name: "web-01.example.com".into() },
            AssetKind::Compute(ComputeKind::PhysicalHost),
            "web-01",
            AssetMeta::Compute(ComputeMeta::default()),
            sighting("observer-b"),
        );
        let switch = make_switch("sw-01", "aa:bb:cc:dd:ee:ff");
        let mac_id = host_by_mac.id;
        let fqdn_id = host_by_fqdn.id;
        let sw_id = switch.id;
        assert_ne!(mac_id, fqdn_id);

        store.put_asset(host_by_mac).unwrap();
        store.put_asset(host_by_fqdn).unwrap();
        store.put_asset(switch).unwrap();

        // One edge from each identity to the switch.
        store
            .put_relationship(Relationship::new(
                mac_id,
                sw_id,
                RelationshipKind::ConnectedTo,
                sighting("o"),
            ))
            .unwrap();
        store
            .put_relationship(Relationship::new(
                fqdn_id,
                sw_id,
                RelationshipKind::ConnectedTo,
                sighting("o"),
            ))
            .unwrap();

        let merged = store.merge_identities(&mac_id, &fqdn_id).unwrap();
        assert_eq!(merged.id, mac_id);
        assert!(merged.aliases.iter().any(|a| matches!(a, IdentityKey::Fqdn { .. })));
        assert_eq!(merged.provenance.len(), 2);

        // The old fqdn-keyed asset is gone.
        assert!(store.get_asset(&fqdn_id).unwrap().is_none());

        // Both edges collapsed into a single edge, with two sightings.
        let edges = store.relationships_from(&mac_id).unwrap();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].provenance.len(), 2);

        // And the merged asset is findable by either identity key.
        let by_fqdn = store
            .asset_by_identity(&IdentityKey::Fqdn { name: "web-01.example.com".into() })
            .unwrap();
        assert!(by_fqdn.is_some());
        assert_eq!(by_fqdn.unwrap().id, mac_id);
    }

    #[test]
    fn stats_aggregate() {
        let store = InMemoryStore::new();
        store.put_asset(make_host("a", "00:1b:21:3c:4d:01")).unwrap();
        store.put_asset(make_host("b", "00:1b:21:3c:4d:02")).unwrap();
        store.put_asset(make_switch("s", "aa:bb:cc:dd:ee:ff")).unwrap();
        let s = store.stats().unwrap();
        assert_eq!(s.asset_count, 3);
        assert_eq!(s.by_category.get("compute"), Some(&2));
        assert_eq!(s.by_category.get("network"), Some(&1));
    }
}
