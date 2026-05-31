//! The [`Asset`] record and typed [`Relationship`] edges.
//!
//! An `Asset` is a content-addressed logical entity: `id` is derived from
//! its primary identity key, and the asset carries a list of alias
//! identities that have been merged into it, plus a `Vec<ProvenanceRecord>`
//! of sightings, plus typed metadata per category.
//!
//! A `Relationship` is a typed directed edge between two assets with its
//! own provenance, so "discover thinks X depends on Y because it saw this
//! on fabric Z at time T" is a first-class thing the graph can represent.

use crate::capability::Capability;
use crate::identity::{AssetId, IdentityKey};
use crate::kind::{AssetKind, AssetMeta};
use crate::provenance::{AssetProvenance, ProvenanceRecord};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

// ═════════════════════════════════════════════════════════════════
// Asset
// ═════════════════════════════════════════════════════════════════

/// A discovered asset — the central node in the AO asset graph.
///
/// Assets represent physical or logical things in an IT estate:
/// servers, storage volumes, network switches, databases, workflow
/// definitions, connections. Each asset has a content-addressed
/// [`AssetId`] derived from its [`IdentityKey`], so independent
/// discovery runs converge on the same ID for the same thing.
///
/// # Construction
///
/// Use [`Asset::new`] with an identity key, kind, name, metadata,
/// and an initial provenance record:
///
/// ```no_run
/// # use foundation_asset::*;
/// let asset = Asset::new(
///     IdentityKey::Fqdn { name: "web-01.example.com".into() },
///     AssetKind::Compute(ComputeKind::PhysicalHost),
///     "web-01",
///     AssetMeta::Compute(ComputeMeta::default()),
///     ProvenanceRecord::new(DiscoverySource::Snmp, Fabric::Unknown, 0.9, "agent-1"),
/// );
/// ```
///
/// # Identity stability
///
/// The `id` field is deterministic: the same `IdentityKey` always
/// produces the same `AssetId`. Two assets built from different
/// identity keys are different assets even if they represent the
/// same physical thing — merge is the mechanism for unification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    /// Content-addressed ID — derived from `primary_identity`.
    pub id: AssetId,

    /// The canonical identity key this asset was built around.
    pub primary_identity: IdentityKey,

    /// Additional identity keys known to refer to the same physical thing.
    /// Populated by merge operations.
    #[serde(default)]
    pub aliases: Vec<IdentityKey>,

    /// Top-level type and subtype.
    pub kind: AssetKind,

    /// Human-readable name — free-form, not used for lookup.
    pub name: String,

    /// Typed metadata for this asset's category.
    pub meta: AssetMeta,

    /// Free-form tags for user-defined grouping.
    #[serde(default)]
    pub tags: HashSet<String>,

    /// What this asset is *allowed to do* in this deployment.
    /// Used by per-product CLIs to gate dispatch (e.g.
    /// `aoctl mig emit --product veeam` succeeds only if the
    /// veeam asset's capabilities include `Emittable`).
    #[serde(default)]
    pub capabilities: std::collections::BTreeSet<Capability>,

    /// What lifecycle channel(s) declared this asset.
    /// Distinct from per-sighting `provenance` (`ProvenanceRecord`s):
    /// `asset_provenance` answers the coarse question "is this asset
    /// known because it ships with the binary's manifest, because
    /// the operator wrote it down, or because some discoverer found
    /// it?"
    #[serde(default)]
    pub asset_provenance: Vec<AssetProvenance>,

    /// All sightings of this asset, in chronological order.
    #[serde(default)]
    pub provenance: Vec<ProvenanceRecord>,

    /// Convenience: first time any observer saw this asset.
    pub first_seen: DateTime<Utc>,

    /// Convenience: most recent time any observer saw this asset.
    pub last_seen: DateTime<Utc>,
}

impl Asset {
    /// Construct a new asset. The `id` is computed from the primary identity.
    pub fn new(
        primary_identity: IdentityKey,
        kind: AssetKind,
        name: impl Into<String>,
        meta: AssetMeta,
        initial_sighting: ProvenanceRecord,
    ) -> Self {
        let id = AssetId::from_identity(&primary_identity);
        let first_seen = initial_sighting.observed_at;
        let last_seen = initial_sighting.observed_at;
        Self {
            id,
            primary_identity,
            aliases: Vec::new(),
            kind,
            name: name.into(),
            meta,
            tags: HashSet::new(),
            capabilities: std::collections::BTreeSet::new(),
            asset_provenance: Vec::new(),
            provenance: vec![initial_sighting],
            first_seen,
            last_seen,
        }
    }

    /// Append a new sighting. Updates `last_seen` (and `first_seen`
    /// if the new sighting is somehow older).
    pub fn add_sighting(&mut self, record: ProvenanceRecord) {
        if record.observed_at < self.first_seen {
            self.first_seen = record.observed_at;
        }
        if record.observed_at > self.last_seen {
            self.last_seen = record.observed_at;
        }
        self.provenance.push(record);
    }

    /// Add an alias identity key (does not recompute the AssetId).
    pub fn add_alias(&mut self, key: IdentityKey) {
        if key != self.primary_identity && !self.aliases.contains(&key) {
            self.aliases.push(key);
        }
    }

    /// Builder: attach capabilities (replaces existing set).
    pub fn with_capabilities<I>(mut self, caps: I) -> Self
    where
        I: IntoIterator<Item = Capability>,
    {
        self.capabilities = caps.into_iter().collect();
        self
    }

    /// Builder: attach a lifecycle-channel provenance entry.
    pub fn with_asset_provenance(mut self, channel: AssetProvenance) -> Self {
        if !self.asset_provenance.contains(&channel) {
            self.asset_provenance.push(channel);
        }
        self
    }

    /// True if this asset is allowed to perform `cap` in this deployment.
    pub fn allows(&self, cap: &Capability) -> bool {
        self.capabilities.contains(cap)
    }

    /// True if this asset's known channel set includes one matching the predicate.
    pub fn has_provenance_channel(&self, pred: impl Fn(&AssetProvenance) -> bool) -> bool {
        self.asset_provenance.iter().any(pred)
    }

    /// Maximum confidence across all sightings.
    pub fn max_confidence(&self) -> f32 {
        self.provenance
            .iter()
            .map(|p| p.confidence)
            .fold(0.0f32, f32::max)
    }

    /// Number of distinct observer IDs that have sighted this asset.
    pub fn observer_count(&self) -> usize {
        let set: HashSet<&str> = self.provenance.iter().map(|p| p.observer_id.as_str()).collect();
        set.len()
    }

    /// Does this asset have this identity key (primary or alias)?
    pub fn matches_identity(&self, key: &IdentityKey) -> bool {
        &self.primary_identity == key || self.aliases.iter().any(|a| a == key)
    }

    /// Serialise this asset to MessagePack bytes (storage format).
    /// Uses named encoding to preserve field names and enum string tags
    /// so the format is stable across schema evolution.
    pub fn to_msgpack(&self) -> Result<Vec<u8>, rmp_serde::encode::Error> {
        rmp_serde::to_vec_named(self)
    }

    /// Deserialise from MessagePack bytes.
    pub fn from_msgpack(bytes: &[u8]) -> Result<Self, rmp_serde::decode::Error> {
        rmp_serde::from_slice(bytes)
    }
}

// ═════════════════════════════════════════════════════════════════
// Relationship
// ═════════════════════════════════════════════════════════════════

/// A typed directed edge between two assets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Relationship {
    pub from: AssetId,
    pub to: AssetId,
    pub kind: RelationshipKind,
    /// Provenance — same sighting model as assets.
    #[serde(default)]
    pub provenance: Vec<ProvenanceRecord>,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
}

/// The semantic flavour of a relationship.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationshipKind {
    /// Physical / logical connection (switch ↔ host, HBA ↔ LUN).
    ConnectedTo,
    /// Runs on / hosted by (pod → node, VM → hypervisor).
    HostedOn,
    /// Runtime dependency (service → database).
    DependsOn,
    /// Composition (array → LUNs, VM → virtual disks, dir → entries).
    PartOf,
    /// Replication / mirror (primary → replica).
    ReplicaOf,
    /// Ownership / membership (host → VLAN, table → schema).
    BelongsTo,
    /// Usage (user → file, service → bucket).
    Accesses,
    /// Peer / HA partner / hardlink alias.
    PeerOf,
    /// Symlink target — link → target.
    SymlinkTo,
    /// Per-entry content lives inside a filesystem.
    /// File → LocalFilesystem / ClusterFilesystem / NetworkFilesystem / ObjectFilesystem.
    ContainedIn,
    /// Mount asset is registered on a host.
    /// Mount → Host (Compute).
    MountedOn,
    /// Mount asset attaches a particular filesystem.
    /// Mount → LocalFilesystem / ClusterFilesystem / NetworkFilesystem / ObjectFilesystem.
    MountTo,
    /// Network filesystem (server-side export) is backed by an underlying
    /// local or cluster filesystem on the server.
    /// NetworkFilesystem → LocalFilesystem / ClusterFilesystem.
    BackedBy,
    /// Network filesystem (server-side export) is hosted by a specific
    /// server. NetworkFilesystem → Host (Compute).
    ExportedBy,
    /// Host is a member of a cluster filesystem's cluster.
    /// Host (Compute) → ClusterFilesystem.
    MemberOf,
    /// Mount X depends on mount Y being up first (e.g. /var depends on /).
    /// Mount → Mount.
    DependsOnMount,
    /// Workflow run instantiates a workflow definition (DAG run → DAG,
    /// job execution → job definition). The "this is a particular
    /// occurrence of that template" relationship.
    /// WorkflowRun → WorkflowDefinition.
    Instantiates,
    /// Workflow task or job uses a configured connection / credential
    /// (Airflow Task → Airflow Connection, Control-M Job → Connection
    /// Profile, IWA Job → Variable Table). Distinct from `Accesses`,
    /// which is runtime read/write — `Uses` is a *programmatic*
    /// reference declared in the workflow definition.
    Uses,
    /// Workflow task A is an upstream dependency of workflow task B
    /// within the same workflow definition (Airflow `>>`, Control-M
    /// in-condition, IWA job-stream successor). Directional: from
    /// upstream to downstream.
    /// WorkflowTask → WorkflowTask.
    UpstreamOf,
}

impl Relationship {
    pub fn new(
        from: AssetId,
        to: AssetId,
        kind: RelationshipKind,
        initial_sighting: ProvenanceRecord,
    ) -> Self {
        let first_seen = initial_sighting.observed_at;
        let last_seen = initial_sighting.observed_at;
        Self {
            from,
            to,
            kind,
            provenance: vec![initial_sighting],
            first_seen,
            last_seen,
        }
    }

    pub fn add_sighting(&mut self, record: ProvenanceRecord) {
        if record.observed_at < self.first_seen {
            self.first_seen = record.observed_at;
        }
        if record.observed_at > self.last_seen {
            self.last_seen = record.observed_at;
        }
        self.provenance.push(record);
    }

    /// Stable key for deduplication within the store — two relationships
    /// are "the same edge" if they have the same (from, to, kind) tuple.
    pub fn edge_key(&self) -> (AssetId, AssetId, RelationshipKind) {
        (self.from, self.to, self.kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kind::{ComputeKind, ComputeMeta, NetworkKind, NetworkMeta};
    use crate::provenance::{DiscoverySource, Fabric};

    fn sighting() -> ProvenanceRecord {
        ProvenanceRecord::new(DiscoverySource::Snmp, Fabric::Unknown, 0.9, "test")
    }

    #[test]
    fn asset_id_comes_from_primary_identity() {
        let key = IdentityKey::Fqdn { name: "host.example.com".into() };
        let a = Asset::new(
            key.clone(),
            AssetKind::Compute(ComputeKind::PhysicalHost),
            "host",
            AssetMeta::Compute(ComputeMeta::default()),
            sighting(),
        );
        assert_eq!(a.id, AssetId::from_identity(&key));
    }

    #[test]
    fn add_sighting_updates_last_seen() {
        let key = IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() };
        let mut a = Asset::new(
            key,
            AssetKind::Compute(ComputeKind::PhysicalHost),
            "host",
            AssetMeta::Compute(ComputeMeta::default()),
            sighting(),
        );
        let initial = a.last_seen;
        std::thread::sleep(std::time::Duration::from_millis(5));
        a.add_sighting(sighting());
        assert!(a.last_seen >= initial);
        assert_eq!(a.provenance.len(), 2);
    }

    #[test]
    fn alias_tracking() {
        let primary = IdentityKey::Mac { address: "aa:bb:cc:dd:ee:ff".into() };
        let alias = IdentityKey::Fqdn { name: "host.example.com".into() };
        let mut a = Asset::new(
            primary.clone(),
            AssetKind::Compute(ComputeKind::PhysicalHost),
            "host",
            AssetMeta::Compute(ComputeMeta::default()),
            sighting(),
        );
        a.add_alias(alias.clone());
        assert!(a.matches_identity(&primary));
        assert!(a.matches_identity(&alias));
        assert_eq!(a.aliases.len(), 1);
        a.add_alias(alias.clone()); // idempotent
        assert_eq!(a.aliases.len(), 1);
    }

    #[test]
    fn msgpack_roundtrip() {
        let a = Asset::new(
            IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() },
            AssetKind::Network(NetworkKind::Switch),
            "switch-01",
            AssetMeta::Network(NetworkMeta {
                vendor: Some("Cisco".into()),
                port_count: Some(48),
                ..Default::default()
            }),
            sighting(),
        );
        let bytes = a.to_msgpack().unwrap();
        let back = Asset::from_msgpack(&bytes).unwrap();
        assert_eq!(a, back);
    }

    #[test]
    fn relationship_edge_key_deduplication() {
        let a = AssetId::from_bytes(b"a");
        let b = AssetId::from_bytes(b"b");
        let r1 = Relationship::new(a, b, RelationshipKind::HostedOn, sighting());
        let r2 = Relationship::new(a, b, RelationshipKind::HostedOn, sighting());
        assert_eq!(r1.edge_key(), r2.edge_key());
    }
}
