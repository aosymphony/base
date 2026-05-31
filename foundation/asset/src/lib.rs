//! # asset — AO Platform asset engine
//!
//! Content-addressed, cross-fabric asset graph with provenance tracking.
//! This crate is the **foundation layer** shared across AO's three
//! product lines (`ao-dsc`, `ao-obs`, `ao-ai`). Discovery engines
//! write assets into the graph; protection/archival services read
//! from it; the asset taxonomy is the common language.
//!
//! ## Core concepts
//!
//! ### Assets and identity
//!
//! Every asset has a deterministic [`AssetId`] derived from its
//! [`IdentityKey`]. Independent discovery runs (different agents,
//! different times) converge on the same identifier for the same
//! physical or logical thing. Identity keys cover the full set of
//! global identifiers — MAC, IP, FQDN, WWN, InfiniBand GUID,
//! cloud URN, Kubernetes ref — plus `Opaque` for vendor-specific
//! keys (e.g. `"airflow-dag|https://airflow.example.com|etl_daily"`).
//!
//! ### Taxonomy
//!
//! [`AssetKind`] classifies assets into five categories:
//!
//! - **Compute** — physical hosts, VMs, containers, LPARs.
//! - **Storage** — block, file, object storage arrays and volumes.
//! - **Network** — switches, fabrics, load balancers, links.
//! - **Data** — databases, schemas, tables, PL/SQL objects.
//! - **Application** — workflow engines (Airflow, IWA, Control-M,
//!   Automic, HCL WA, Stonebranch), ERPs, integration buses.
//!   Subtypes: `ApplicationKind::Workflow(WorkflowKind)` with
//!   `Definition`, `Task`, `Run`, `Connection` variants.
//!
//! Each category has typed metadata ([`AssetMeta`]) carrying
//! vendor-specific fields without schema pollution across
//! categories.
//!
//! ### Relationships
//!
//! Directed edges between assets with semantic kinds:
//! `ConnectedTo`, `HostedOn`, `DependsOn`, `PartOf`, `ReplicaOf`,
//! `BelongsTo`, `Accesses`, `PeerOf`, `Instantiates`, `Uses`,
//! `UpstreamOf`. Each edge carries its own provenance.
//!
//! ### Provenance
//!
//! Every asset carries a `Vec<ProvenanceRecord>`. Each record is
//! one sighting: observer, fabric, source, confidence, timestamp.
//! Merge operations preserve all sightings rather than overwriting.
//!
//! ### Store
//!
//! [`AssetStore`] is a trait; [`InMemoryStore`] is the primary
//! implementation. A RocksDB backend slots in later without an
//! API break.
//!
//! ## Quick start — discovering a workflow engine
//!
//! ```no_run
//! use foundation_asset::*;
//!
//! // 1. Create a store.
//! let store = InMemoryStore::new();
//!
//! // 2. Build an asset for an Airflow DAG.
//! let dag = Asset::new(
//!     IdentityKey::Opaque {
//!         namespace: "airflow-dag".into(),
//!         value: "https://airflow.example.com|etl_daily".into(),
//!     },
//!     AssetKind::Application(ApplicationKind::Workflow(WorkflowKind::Definition)),
//!     "etl_daily",
//!     AssetMeta::Workflow(WorkflowMeta {
//!         // Engine identity is open-universe (string id + name +
//!         // vendor), not the obsolete closed `WorkflowEngine` enum.
//!         engine_id: "airflow".into(),
//!         engine_name: "Apache Airflow".into(),
//!         engine_vendor: "Apache Software Foundation".into(),
//!         engine_instance: "https://airflow.example.com".into(),
//!         workflow_id: "etl_daily".into(),
//!         task_id: String::new(),
//!         run_id: String::new(),
//!         connection_id: String::new(),
//!         engine_version: Some("3.0.1".into()),
//!         additional_props: Default::default(),
//!     }),
//!     ProvenanceRecord::new(
//!         DiscoverySource::Agent,
//!         Fabric::Unknown,
//!         1.0,
//!         "dsc-lib-systems-wf-dag-airflow",
//!     ),
//! );
//!
//! // 3. Write it.
//! store.put_asset(dag).unwrap();
//!
//! // 4. Query.
//! let stats = store.stats().unwrap();
//! assert_eq!(stats.asset_count, 1);
//! ```
//!
//! ## Quick start — discovering a compute host
//!
//! ```no_run
//! use foundation_asset::*;
//!
//! let store = InMemoryStore::new();
//! let host = Asset::new(
//!     IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() },
//!     AssetKind::Compute(ComputeKind::PhysicalHost),
//!     "web-01",
//!     AssetMeta::Compute(ComputeMeta::default()),
//!     ProvenanceRecord::new(DiscoverySource::Snmp, Fabric::Unknown, 0.9, "agent-1"),
//! );
//! store.put_asset(host).unwrap();
//! ```

pub mod asset;
pub mod backup_mode;
pub mod capability;
pub mod credential;
pub mod error;
pub mod executor_kind;
pub mod fs_attribute;
pub mod graph;
pub mod http_service_auth;
pub mod identity;
pub mod kind;
pub mod log_level;
pub mod provenance;
pub mod query;
pub mod run_status;
pub mod severity;
pub mod stor_attribute;
pub mod store;
pub mod validate;

// ── Prelude re-exports ──
pub use crate::asset::{Asset, Relationship, RelationshipKind};
pub use crate::backup_mode::BackupMode;
pub use crate::capability::{Capability, KnownCapability};
pub use crate::credential::CredentialKind;
pub use crate::executor_kind::ExecutorKind;
pub use crate::fs_attribute::FsAttribute;
pub use crate::http_service_auth::HttpServiceAuth;
pub use crate::log_level::LogLevel;
pub use crate::run_status::RunStatus;
pub use crate::severity::{AlertSeverity, Severity};
pub use crate::stor_attribute::StorAttribute;
pub use crate::error::{AssetError, AssetResult};
pub use crate::identity::{AssetId, IdentityKey, IpFamily};
pub use crate::kind::{
    AoProductMeta, AoUtilityMeta, ApplicationKind, AssetKind, AssetMeta, BackupSystemMeta,
    ClusterFilesystemMeta, ComputeKind, ComputeMeta, DataClassification, DataKind, DataMeta,
    EncryptionStatus, FilesystemFamily, LocalFilesystemMeta, MountMeta, MountPersistence,
    NetworkFilesystemMeta, NetworkKind, NetworkMeta, ObjectFilesystemMeta, PlsqlObjectMeta,
    PowerState, StorageKind, StorageMeta, WorkflowKind, WorkflowMeta,
};
pub use crate::provenance::AssetProvenance;
pub use crate::validate::{validate_operator_assets, ValidationError, ValidationReport, ValidationWarning};
pub use crate::provenance::{DiscoverySource, Fabric, ProvenanceRecord};
pub use crate::query::{AssetQuery, IoDirection, StoreStats, TraversalQuery};
pub use crate::store::{AssetStore, InMemoryStore};
pub use crate::graph::{
    InMemoryAssetGraph, TraversalResult,
    reachable_from, impact_analysis, find_paths, find_roots, find_leaves,
    detect_cycle, edge_statistics,
};
