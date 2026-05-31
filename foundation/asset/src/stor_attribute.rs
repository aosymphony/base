//! # StorAttribute
//!
//! Vocabulary for tagging storage products with their
//! characteristics — protocol modes, architecture,
//! form factor, use case, tier. Each [`product-stor-X`]
//! crate declares a `pub const ATTRIBUTES: &[StorAttribute]`
//! describing what the product *is* — used by dispatch /
//! catalog / capability-match code to pick the right
//! product for a workload.

use serde::{Deserialize, Serialize};

/// Characteristics of a storage product. Multiple
/// attributes per product are expected (e.g. NetApp
/// ONTAP: File + Block + Object + Multiprotocol +
/// Unified + Appliance + Enterprise).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StorAttribute {
    // ─── Protocol modes (pick one or more) ───────────
    /// Block storage — iSCSI / FC / FCoE / NVMe-oF.
    /// Volumes / LUNs as the addressable unit.
    Block,
    /// File storage — NFS / SMB / CIFS. Filesystems +
    /// shares as the addressable unit.
    File,
    /// Object storage — S3-compatible (or native S3).
    /// Buckets + objects as the addressable unit.
    Object,

    // ─── Protocol-mode summary modifiers ─────────────
    /// Multi-protocol — serves more than one of
    /// `Block` / `File` / `Object` simultaneously.
    Multiprotocol,
    /// Unified — multi-protocol with a *single shared
    /// namespace + capacity pool* across modes (e.g.
    /// NetApp ONTAP). Stricter than Multiprotocol.
    Unified,

    // ─── Architecture ────────────────────────────────
    /// Distributed / scale-out — capacity + perf scale
    /// by adding nodes.
    Distributed,
    /// Monolithic / scale-up — single (typically dual-
    /// controller) chassis.
    Monolithic,
    /// Hyperconverged — compute + storage on the same
    /// nodes (Nutanix / vSAN style).
    Hyperconverged,

    // ─── Form factor ─────────────────────────────────
    /// Appliance — ships as integrated hardware.
    Appliance,
    /// Software-defined — runs on commodity hardware
    /// the operator supplies (BYO).
    SoftwareDefined,
    /// Cloud-managed — vendor-operated managed service.
    CloudManaged,

    // ─── Primary use case ────────────────────────────
    /// General-purpose enterprise (mixed workload).
    Enterprise,
    /// HPC / scientific computing — bandwidth +
    /// parallel I/O priority.
    Hpc,
    /// AI / ML — high-throughput sequential read for
    /// training data pipelines.
    Ai,
    /// Backup / data-protection target.
    Backup,
    /// Archive / cold storage — capacity + retention
    /// priority over performance.
    Archive,
    /// Content-addressed storage (CAS) — write-once,
    /// retention-policy-driven (e.g. EMC Centera).
    ContentAddressed,

    // ─── Media tier ──────────────────────────────────
    /// All-flash (NVMe / SSD only).
    AllFlash,
    /// Hybrid (flash + HDD tiering).
    Hybrid,
    /// HDD only.
    Hdd,
    /// Tape / library.
    Tape,
}

impl StorAttribute {
    pub fn as_label(self) -> &'static str {
        match self {
            StorAttribute::Block => "block",
            StorAttribute::File => "file",
            StorAttribute::Object => "object",
            StorAttribute::Multiprotocol => "multiprotocol",
            StorAttribute::Unified => "unified",
            StorAttribute::Distributed => "distributed",
            StorAttribute::Monolithic => "monolithic",
            StorAttribute::Hyperconverged => "hyperconverged",
            StorAttribute::Appliance => "appliance",
            StorAttribute::SoftwareDefined => "software_defined",
            StorAttribute::CloudManaged => "cloud_managed",
            StorAttribute::Enterprise => "enterprise",
            StorAttribute::Hpc => "hpc",
            StorAttribute::Ai => "ai",
            StorAttribute::Backup => "backup",
            StorAttribute::Archive => "archive",
            StorAttribute::ContentAddressed => "content_addressed",
            StorAttribute::AllFlash => "all_flash",
            StorAttribute::Hybrid => "hybrid",
            StorAttribute::Hdd => "hdd",
            StorAttribute::Tape => "tape",
        }
    }
}
