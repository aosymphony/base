//! # ir-stor — Storage array migration IR
//!
//! Vendor-neutral representation of storage array configuration
//! for cross-array migration: ONTAP → Pure, HNAS → ONTAP,
//! on-prem → cloud block/file.
//!
//! Captures volumes, LUNs, qtrees, exports, snapshots,
//! replication relationships, QoS policies, and tiering rules.

#![forbid(unsafe_code)]

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};


// `StorageArrayVendor` (closed enum: Ontap, Pure, Hnas, CloudBlock,
// CloudFile, Custom(String)) was dropped in Phase 3.1 of the asset-
// unification arc. Storage-array identity now lives as a `String` id
// (e.g. "ontap", "pure", "cloud_block") referenced by `source_vendor`
// below. Rich metadata (system_name, vendor company, product_type,
// version) lives in the asset graph — operators add it via
// `/etc/ao/registries/storage_arrays.yml`. Consumers that previously
// matched on the enum (emt-stor-* / dsc-intn-stor-*) now match on
// the string id verbatim.

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageMigrationPlan {
    /// Stable id of the source storage array system (e.g. "ontap",
    /// "pure", "hnas", "cloud_block", "cloud_file"). Open universe —
    /// operators with bespoke arrays use any string.
    pub source_vendor: String,
    pub extracted_at: DateTime<Utc>,
    pub volumes: Vec<VolumeDef>,
    pub luns: Vec<LunDef>,
    pub exports: Vec<ExportDef>,
    pub replication: Vec<ReplicationDef>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeDef {
    pub name: String,
    pub size_bytes: u64,
    pub used_bytes: u64,
    pub protocol: StorageProtocol,
    #[serde(default)]
    pub qos_policy: Option<String>,
    #[serde(default)]
    pub tiering_policy: Option<String>,
    #[serde(default)]
    pub snapshots: Vec<SnapshotDef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageProtocol {
    Nfs,
    Cifs,
    Iscsi,
    Fc,
    Nvmeof,
    S3,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LunDef {
    pub name: String,
    pub size_bytes: u64,
    pub volume: String,
    pub serial: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportDef {
    pub path: String,
    pub protocol: StorageProtocol,
    pub clients: Vec<String>,
    pub permissions: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplicationDef {
    pub source_volume: String,
    pub target_array: String,
    pub target_volume: String,
    pub replication_type: ReplicationType,
    pub schedule: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplicationType {
    Synchronous,
    Asynchronous,
    Snapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotDef {
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub size_bytes: u64,
}

pub trait StorageExtractor: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;
    fn extract(&self) -> Result<StorageMigrationPlan, Self::Error>;
    /// Stable id of the storage-array system this extractor produces
    /// IR for (e.g. "ontap", "pure"). String in place of the dropped
    /// `StorageArrayVendor` enum.
    fn vendor(&self) -> String;
}

pub trait StorageEmitter: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;
    fn emit(&self, plan: &StorageMigrationPlan) -> Result<StorageEmitOutcome, Self::Error>;
    /// Stable id of the storage-array system this emitter targets.
    fn vendor(&self) -> String;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageEmitOutcome {
    pub volumes_created: usize,
    pub luns_created: usize,
    pub exports_created: usize,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_round_trips() {
        let plan = StorageMigrationPlan {
            source_vendor: "ontap".into(),
            extracted_at: Utc::now(),
            volumes: vec![],
            luns: vec![],
            exports: vec![],
            replication: vec![],
            notes: vec![],
        };
        let json = serde_json::to_string(&plan).unwrap();
        let _: StorageMigrationPlan = serde_json::from_str(&json).unwrap();
    }
}
