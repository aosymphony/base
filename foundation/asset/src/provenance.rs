//! Provenance tracking for asset sightings.
//!
//! Every asset carries a `Vec<ProvenanceRecord>`. Each record is one
//! sighting: a specific observer saw this asset on a specific fabric at
//! a specific time with a specific confidence. When discover finds the
//! same physical thing from two different fabrics, both sightings get
//! appended — so the asset's history is preserved rather than overwritten.
//!
//! This is load-bearing for the discover engine: without per-sighting
//! provenance, merge-on-identity becomes last-writer-wins and you lose
//! the cross-fabric correlation story.
//!
//! # Two scopes of provenance
//!
//! Two enums live here at different scopes:
//!
//! * [`AssetProvenance`] — the **lifecycle channel** that produced an
//!   asset declaration: Definition (compile-time taxonomy), Manifest
//!   (per-binary, build-time), Config (operator deploy-time), or
//!   Discovery (runtime observation). Used by the asset store to
//!   answer questions like "is this asset known because the operator
//!   wrote it down, because some discoverer found it, or because the
//!   binary ships with the kind?"
//!
//! * [`DiscoverySource`] — sub-discriminates *within* the Discovery
//!   channel: Active scan, SNMP, Agent, CloudApi, etc. Carried inside
//!   each `ProvenanceRecord` for cross-fabric correlation.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A single sighting of an asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProvenanceRecord {
    /// When the observer saw this asset.
    pub observed_at: DateTime<Utc>,
    /// High-level source — which discovery subsystem produced this sighting.
    pub source: DiscoverySource,
    /// Which fabric the observation was made on.
    pub fabric: Fabric,
    /// Confidence 0.0–1.0. Higher is stronger evidence.
    pub confidence: f32,
    /// Observer ID — typically the hostname or agent identifier
    /// of the component that performed the observation.
    pub observer_id: String,
    /// Optional free-form note (e.g., raw CLI output excerpt, ICMP round-trip).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl ProvenanceRecord {
    pub fn new(
        source: DiscoverySource,
        fabric: Fabric,
        confidence: f32,
        observer_id: impl Into<String>,
    ) -> Self {
        Self {
            observed_at: Utc::now(),
            source,
            fabric,
            confidence: confidence.clamp(0.0, 1.0),
            observer_id: observer_id.into(),
            note: None,
        }
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    pub fn with_observed_at(mut self, when: DateTime<Utc>) -> Self {
        self.observed_at = when;
        self
    }
}

/// Which lifecycle channel produced an asset declaration.
///
/// Orthogonal to [`DiscoverySource`]: `AssetProvenance` answers the
/// *coarse* question "where did this declaration come from?" while
/// `DiscoverySource` answers the *fine* question "if discovery, then
/// which discovery subsystem?".
///
/// An asset can carry multiple `AssetProvenance` values over its
/// lifetime — e.g. first declared by a manifest at build time, then
/// again observed by Discovery at runtime. The asset store keeps
/// every one so consumers can ask "is this in the operator's config?"
/// vs "did discovery find this in the customer environment?".
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "channel", rename_all = "snake_case")]
pub enum AssetProvenance {
    /// Built into the platform's compile-time taxonomy. Used for the
    /// canonical kind catalogue (e.g. "Veeam is a known
    /// BackupSystemKind"). Not tied to any specific binary or
    /// deployment.
    Definition,
    /// Declared by a binary's manifest at build time. The binary
    /// shipped with knowledge of this asset because some crate it
    /// depends on implements a handler for it (e.g. `aoctl-mig`
    /// declares Veeam in its manifest because it links
    /// `emt-lib-pct-veeam`).
    Manifest {
        /// The binary whose manifest declared this asset.
        binary: String,
    },
    /// Declared by an operator's configuration at deploy time. Used
    /// to express "this deployment permits / restricts this asset".
    /// Operator configs are typically YAML files under
    /// `/etc/ao/registries/` or supplied via `--registry-config`.
    Config {
        /// Path or logical name of the operator config file that
        /// declared this asset.
        source: String,
    },
    /// Observed by a discovery driver at runtime. The `driver` field
    /// is the same `DiscoverySource` recorded in per-sighting
    /// `ProvenanceRecord`s — duplicated here so a coarse "where did
    /// this come from?" lookup doesn't require walking the sighting
    /// list.
    Discovery {
        /// Which discovery subsystem produced the observation.
        driver: DiscoverySource,
    },
}

impl AssetProvenance {
    /// Compact label suitable for CLI output / logs.
    pub fn label(&self) -> String {
        match self {
            AssetProvenance::Definition => "definition".into(),
            AssetProvenance::Manifest { binary } => format!("manifest:{binary}"),
            AssetProvenance::Config { source } => format!("config:{source}"),
            AssetProvenance::Discovery { driver } => format!("discovery:{}", driver.id()),
        }
    }

    /// True if this provenance represents an operator-controlled
    /// declaration (Config) — the kind of channel that the validator
    /// utility cross-checks against Manifest.
    pub fn is_operator_authored(&self) -> bool {
        matches!(self, AssetProvenance::Config { .. })
    }
}

/// What discovery subsystem produced this sighting.
///
/// Built-in variants cover the discovery methods AO ships native
/// drivers for. Bespoke / in-house discovery sources can use
/// `Custom(String)` and gate the entry through the deployment's
/// `base_registry::Registry` (see `base/registry`). Air-gapped
/// deployments typically restrict `CloudApi`; agent-less deployments
/// restrict `Agent`. `#[non_exhaustive]` so future built-ins can be
/// added without breaking external matches.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DiscoverySource {
    /// Active scan — ICMP, port probe, etc.
    ActiveScan,
    /// Passive listening — ARP cache, DHCP leases, LLDP/CDP frames.
    PassiveScan,
    /// SNMP query against a known device.
    Snmp,
    /// SSH/agent-based interrogation.
    Agent,
    /// Protocol-specific discovery — NBNS, mDNS, LLMNR.
    Protocol,
    /// Cloud provider API — AWS, GCP, Azure.
    CloudApi,
    /// Kubernetes API server.
    KubernetesApi,
    /// Vendor API — NetApp, Pure, Hitachi, etc.
    StorageApi,
    /// Manual entry or imported from inventory.
    Manual,
    /// Another asset instance via federation.
    Federated,
    /// Deployment-defined source; the string id must match an entry
    /// in the deployment's `discovery_sources` registry. The
    /// confidence value is supplied as `confidence` in the registry
    /// entry's metadata (defaults to 0.50 if absent).
    Custom(String),
}

impl DiscoverySource {
    /// Stable string id (matches serde-snake-case for built-ins,
    /// passes through verbatim for `Custom`).
    pub fn id(&self) -> String {
        match self {
            DiscoverySource::ActiveScan => "active_scan".into(),
            DiscoverySource::PassiveScan => "passive_scan".into(),
            DiscoverySource::Snmp => "snmp".into(),
            DiscoverySource::Agent => "agent".into(),
            DiscoverySource::Protocol => "protocol".into(),
            DiscoverySource::CloudApi => "cloud_api".into(),
            DiscoverySource::KubernetesApi => "kubernetes_api".into(),
            DiscoverySource::StorageApi => "storage_api".into(),
            DiscoverySource::Manual => "manual".into(),
            DiscoverySource::Federated => "federated".into(),
            DiscoverySource::Custom(s) => s.clone(),
        }
    }

    /// Default confidence for this source class. Agent-based is highest
    /// because it runs on the target; passive scan is lower because it's
    /// inference from shared media. `Custom` defaults to 0.50 — operators
    /// wanting a specific value should override via the registry entry's
    /// `confidence` metadata.
    pub fn default_confidence(&self) -> f32 {
        match self {
            DiscoverySource::Agent => 0.98,
            DiscoverySource::CloudApi => 0.95,
            DiscoverySource::KubernetesApi => 0.95,
            DiscoverySource::StorageApi => 0.95,
            DiscoverySource::Snmp => 0.90,
            DiscoverySource::ActiveScan => 0.80,
            DiscoverySource::Protocol => 0.75,
            DiscoverySource::PassiveScan => 0.70,
            DiscoverySource::Manual => 1.00,
            DiscoverySource::Federated => 0.85,
            DiscoverySource::Custom(_) => 0.50,
        }
    }
}

/// Which fabric the sighting was observed on. Mirrors the five fabrics
/// the ao-ai-discover architecture paper covers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Fabric {
    /// Ethernet L2 — same broadcast domain.
    EthernetL2 { vlan: Option<u16> },
    /// IP L3 routed network.
    IpL3 { subnet: Option<String> },
    /// InfiniBand fabric.
    Infiniband { partition_key: Option<u16> },
    /// Fibre Channel SAN.
    FibreChannel { fabric_id: Option<String> },
    /// WAN / cross-site.
    Wan { site: Option<String> },
    /// Logical fabric — K8s cluster network, cloud VPC, etc.
    Logical { name: String },
    /// Unknown / unspecified fabric.
    Unknown,
}

impl Fabric {
    pub fn label(&self) -> String {
        match self {
            Fabric::EthernetL2 { vlan: Some(v) } => format!("eth-l2 vlan {}", v),
            Fabric::EthernetL2 { vlan: None } => "eth-l2".into(),
            Fabric::IpL3 { subnet: Some(s) } => format!("ip-l3 {}", s),
            Fabric::IpL3 { subnet: None } => "ip-l3".into(),
            Fabric::Infiniband { partition_key: Some(k) } => format!("ib pk={:#x}", k),
            Fabric::Infiniband { partition_key: None } => "ib".into(),
            Fabric::FibreChannel { fabric_id: Some(id) } => format!("fc {}", id),
            Fabric::FibreChannel { fabric_id: None } => "fc".into(),
            Fabric::Wan { site: Some(s) } => format!("wan {}", s),
            Fabric::Wan { site: None } => "wan".into(),
            Fabric::Logical { name } => format!("logical:{}", name),
            Fabric::Unknown => "unknown".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provenance_record_construction() {
        let p = ProvenanceRecord::new(
            DiscoverySource::Snmp,
            Fabric::EthernetL2 { vlan: Some(100) },
            0.9,
            "observer-01",
        );
        assert_eq!(p.confidence, 0.9);
        assert_eq!(p.observer_id, "observer-01");
    }

    #[test]
    fn confidence_clamped_to_0_1() {
        let p = ProvenanceRecord::new(DiscoverySource::Agent, Fabric::Unknown, 1.5, "x");
        assert_eq!(p.confidence, 1.0);
        let p = ProvenanceRecord::new(DiscoverySource::Agent, Fabric::Unknown, -0.3, "x");
        assert_eq!(p.confidence, 0.0);
    }

    #[test]
    fn default_confidence_ordering() {
        assert!(DiscoverySource::Agent.default_confidence() > DiscoverySource::PassiveScan.default_confidence());
        assert!(DiscoverySource::Manual.default_confidence() > DiscoverySource::ActiveScan.default_confidence());
    }

    #[test]
    fn asset_provenance_labels() {
        assert_eq!(AssetProvenance::Definition.label(), "definition");
        assert_eq!(
            AssetProvenance::Manifest { binary: "aoctl-mig".into() }.label(),
            "manifest:aoctl-mig"
        );
        assert_eq!(
            AssetProvenance::Config { source: "/etc/ao/registries/backup_products.yml".into() }.label(),
            "config:/etc/ao/registries/backup_products.yml"
        );
        assert_eq!(
            AssetProvenance::Discovery { driver: DiscoverySource::Snmp }.label(),
            "discovery:snmp"
        );
    }

    #[test]
    fn asset_provenance_operator_authored() {
        assert!(!AssetProvenance::Definition.is_operator_authored());
        assert!(!AssetProvenance::Manifest { binary: "x".into() }.is_operator_authored());
        assert!(AssetProvenance::Config { source: "x".into() }.is_operator_authored());
        assert!(!AssetProvenance::Discovery { driver: DiscoverySource::Manual }.is_operator_authored());
    }

    #[test]
    fn asset_provenance_serializes_with_channel_tag() {
        let p = AssetProvenance::Manifest { binary: "aoctl-mig".into() };
        let j = serde_json::to_string(&p).unwrap();
        assert!(j.contains("\"channel\":\"manifest\""));
        assert!(j.contains("\"binary\":\"aoctl-mig\""));
    }
}
