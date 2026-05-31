//! Entity kinds — the four core categories from the AO architecture.
//!
//! Compute, Storage, Network, Data. Each category has several concrete
//! types. The non-core categories (Identity, Application, Observability)
//! are represented by the `Other` variant so discover can still stash
//! findings there; proper types come in a later crate increment.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// The top-level asset taxonomy. Every asset falls into one of
/// five categories, each with typed subtypes:
///
/// - **Compute** — physical hosts, VMs, containers, LPARs.
/// - **Storage** — block devices, file systems, object stores.
/// - **Network** — switches, fabrics, load balancers.
/// - **Data** — databases, schemas, tables, PL/SQL objects.
/// - **Application** — workflow engines, ERPs, integration buses.
///
/// `Other` is the escape hatch for categories not yet modelled.
///
/// # Serialization
///
/// Serde-tagged: `{ "category": "compute", "kind": "PhysicalHost" }`.
/// This makes JSON payloads self-describing without external schema
/// negotiation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "category", content = "kind", rename_all = "snake_case")]
pub enum AssetKind {
    Compute(ComputeKind),
    Storage(StorageKind),
    Network(NetworkKind),
    Data(DataKind),
    /// Application-layer assets (workflow engines, ERPs, integration
    /// buses). Workflow systems were the first concrete content here
    /// (Phase 5.3a — Airflow, Control-M, Automic, IWA, HCL WA,
    /// Stonebranch). ERP/integration come later.
    Application(ApplicationKind),
    /// Escape hatch for categories we haven't fully modelled yet
    /// (Identity, Observability, and any application not yet typed).
    Other { category: String, kind: String },
}

impl AssetKind {
    pub fn category(&self) -> &'static str {
        match self {
            AssetKind::Compute(_) => "compute",
            AssetKind::Storage(_) => "storage",
            AssetKind::Network(_) => "network",
            AssetKind::Data(_) => "data",
            AssetKind::Application(_) => "application",
            AssetKind::Other { .. } => "other",
        }
    }

    pub fn subtype(&self) -> String {
        match self {
            AssetKind::Compute(c) => format!("{:?}", c).to_lowercase(),
            AssetKind::Storage(s) => format!("{:?}", s).to_lowercase(),
            AssetKind::Network(n) => format!("{:?}", n).to_lowercase(),
            AssetKind::Data(d) => format!("{:?}", d).to_lowercase(),
            AssetKind::Application(a) => format!("{:?}", a).to_lowercase(),
            AssetKind::Other { kind, .. } => kind.clone(),
        }
    }

    pub fn label(&self) -> String {
        format!("{}:{}", self.category(), self.subtype())
    }
}

// ═════════════════════════════════════════════════════════════════
// Compute category
// ═════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeKind {
    /// Physical bare-metal server.
    PhysicalHost,
    /// Virtual machine on a hypervisor.
    VirtualMachine,
    /// Container (Docker, containerd).
    Container,
    /// Kubernetes pod.
    Pod,
    /// HPC compute node.
    HpcNode,
    /// Cloud compute instance (EC2, GCE, Azure VM).
    CloudInstance,
}

/// Metadata specific to compute assets.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ComputeMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_state: Option<PowerState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerState {
    Running,
    Stopped,
    Suspended,
    Unknown,
}

// ═════════════════════════════════════════════════════════════════
// Storage category
// ═════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageKind {
    /// Physical disk / NVMe device.
    Disk,
    /// SAN LUN.
    Lun,
    /// Block volume (cloud EBS, K8s PV, LVM volume).
    Volume,
    /// Generic filesystem mount point — back-compat alias.
    /// New code should prefer `LocalFilesystem`, `ClusterFilesystem`,
    /// `NetworkFilesystem`, or `ObjectFilesystem` based on the family.
    Filesystem,
    /// Local filesystem on a single host (ext4, xfs, zfs, btrfs, ntfs, refs, fat32, hfs+, apfs, ufs, jfs).
    LocalFilesystem,
    /// Cluster filesystem spanning multiple hosts (gpfs, lustre, weka, cephfs, beegfs, glusterfs, ocfs2, gfs2).
    ClusterFilesystem,
    /// Network filesystem from the *server side* — the export/share that
    /// network clients consume. The client-side mount is a `Mount` asset.
    /// Examples: cifs share, nfs export, novell volume.
    NetworkFilesystem,
    /// Object storage container (s3 bucket, gcs bucket, azure blob container, swift container).
    ObjectFilesystem,
    /// First-class mount record on a specific host. Carries the device
    /// spec, mount point, options, and persistence in `MountMeta`.
    /// Connected via `MountedOn` to its host and `MountTo` to its filesystem.
    Mount,
    /// NAS share (NFS, SMB) — generic shorthand for what a client mounts.
    /// New code should prefer `NetworkFilesystem` for the server-side
    /// export and `Mount` for the client-side attachment.
    Share,
    /// Object storage bucket — back-compat alias for `ObjectFilesystem`.
    Bucket,
    /// Storage array / controller.
    Array,
    /// Directory entry within a filesystem.
    Directory,
    /// Regular file within a filesystem.
    File,
    /// Symbolic link.
    Symlink,
    /// Block device node (`S_IFBLK`) — disks, partitions, loopback devices.
    BlockDevice,
    /// Character device node (`S_IFCHR`) — terminals, /dev/null, etc.
    CharDevice,
    /// Named pipe / FIFO (`S_IFIFO`).
    Fifo,
    /// Unix domain socket (`S_IFSOCK`).
    Socket,
}

impl StorageKind {
    /// Return the filesystem family for fs-kind variants, or `None` for
    /// non-filesystem variants (Disk, File, Mount, etc.)
    pub fn filesystem_family(self) -> Option<FilesystemFamily> {
        match self {
            StorageKind::LocalFilesystem | StorageKind::Filesystem => {
                Some(FilesystemFamily::Local)
            }
            StorageKind::ClusterFilesystem => Some(FilesystemFamily::Cluster),
            StorageKind::NetworkFilesystem | StorageKind::Share => {
                Some(FilesystemFamily::Network)
            }
            StorageKind::ObjectFilesystem | StorageKind::Bucket => {
                Some(FilesystemFamily::Object)
            }
            _ => None,
        }
    }

    /// True if this kind represents per-entry content (a file, directory, symlink, etc.)
    /// rather than a filesystem-level or mount-level concept.
    pub fn is_content(self) -> bool {
        matches!(
            self,
            StorageKind::File
                | StorageKind::Directory
                | StorageKind::Symlink
                | StorageKind::BlockDevice
                | StorageKind::CharDevice
                | StorageKind::Fifo
                | StorageKind::Socket
        )
    }
}

/// Filesystem family classification — see the discover-fs-architecture
/// document for the full taxonomy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilesystemFamily {
    /// Local to a single host: ext4, xfs, zfs, btrfs, ntfs, refs, …
    Local,
    /// Spans multiple hosts: gpfs, lustre, weka, cephfs, beegfs, …
    Cluster,
    /// Server-side network exports: cifs share, nfs export, novell volume
    Network,
    /// Object storage: s3, gcs, azure blob, swift, …
    Object,
}

impl FilesystemFamily {
    pub fn label(self) -> &'static str {
        match self {
            FilesystemFamily::Local => "local",
            FilesystemFamily::Cluster => "cluster",
            FilesystemFamily::Network => "network",
            FilesystemFamily::Object => "object",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StorageMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount_point: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption: Option<EncryptionStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncryptionStatus {
    None,
    AtRest,
    InTransit,
    Both,
    Unknown,
}

// ═════════════════════════════════════════════════════════════════
// Network category
// ═════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkKind {
    /// L2 switch.
    Switch,
    /// L3 router.
    Router,
    /// Firewall.
    Firewall,
    /// Load balancer.
    LoadBalancer,
    /// VLAN (logical L2 segment).
    Vlan,
    /// IP subnet.
    Subnet,
    /// Network interface on a host.
    Interface,
    /// InfiniBand HCA / port.
    IbPort,
    /// Fibre Channel HBA / port.
    FcPort,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NetworkMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_speed_mbps: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtu: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cidr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vlan_id: Option<u16>,
}

// ═════════════════════════════════════════════════════════════════
// Data category
// ═════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataKind {
    /// Database instance (PostgreSQL, MySQL, Oracle).
    Database,
    /// Table / collection / index.
    Table,
    /// Schema / namespace.
    Schema,
    /// Message queue / topic.
    Queue,
    /// Dataset (file, parquet, dataframe).
    Dataset,
    /// Data catalogue entry.
    CatalogEntry,
    // ─── Oracle PL/SQL-bearing objects ──────────────
    // Added for ao-ai-discover-oracle. Each variant
    // corresponds to one Oracle DBA_OBJECTS.object_type
    // value. PL/SQL source code and metadata live in
    // AssetMeta::Plsql(PlsqlObjectMeta).
    //
    // Prefixed with `Oracle` because PL/SQL is
    // vendor-specific; future SQL Server / DB2
    // discoverers will introduce their own prefixed
    // variants (SqlServerStoredProcedure, Db2Routine,
    // etc.) rather than sharing these.
    /// Oracle package spec (DBA_OBJECTS.object_type = 'PACKAGE').
    OraclePackage,
    /// Oracle package body (DBA_OBJECTS.object_type = 'PACKAGE BODY').
    OraclePackageBody,
    /// Oracle standalone procedure.
    OracleProcedure,
    /// Oracle standalone function.
    OracleFunction,
    /// Oracle trigger.
    OracleTrigger,
    /// Oracle object type spec.
    OracleType,
    /// Oracle object type body.
    OracleTypeBody,
    /// Oracle view (may contain PL/SQL expressions).
    OracleView,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DataMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classification: Option<DataClassification>,
}

/// Data sensitivity classification.
///
/// Built-in variants cover the most common ladders. Operators in
/// regulated industries with bespoke classifications (defense:
/// `top_secret` / `secret` / `cui`; finance: `mnpi`; healthcare:
/// `phi_l1` / `phi_l2`; jurisdictional: `gdpr_personal`,
/// `pci_cardholder`, `gobd_relevant`) use `Custom(String)`.
/// `#[non_exhaustive]` so future built-ins are additive.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DataClassification {
    Public,
    Internal,
    Confidential,
    Restricted,
    Pii,
    Phi,
    Unknown,
    /// Deployment-defined classification — e.g. `top_secret`, `cui`,
    /// `mnpi`, `gdpr_personal`, `phi_l2`, `gobd_relevant`.
    Custom(String),
}

impl DataClassification {
    /// Stable string id (matches serde-snake-case for built-ins,
    /// passes through verbatim for `Custom`).
    pub fn id(&self) -> String {
        match self {
            Self::Public => "public".into(),
            Self::Internal => "internal".into(),
            Self::Confidential => "confidential".into(),
            Self::Restricted => "restricted".into(),
            Self::Pii => "pii".into(),
            Self::Phi => "phi".into(),
            Self::Unknown => "unknown".into(),
            Self::Custom(s) => s.clone(),
        }
    }
}

// ═════════════════════════════════════════════════════════════════
// Oracle PL/SQL object metadata
// ═════════════════════════════════════════════════════════════════

/// Metadata for an Oracle PL/SQL-bearing object (package,
/// package body, procedure, function, trigger, type, type
/// body, view). Populated by `ao-ai-discover-oracle` from
/// `DBA_SOURCE`, `DBA_OBJECTS`, `DBA_DEPENDENCIES`.
///
/// The full source code is stored inline in
/// `source_text`. PL/SQL objects are typically small
/// enough (tens to low-hundreds of lines) that inline
/// storage is simpler than content-addressed blob
/// references. Databases with very large PL/SQL surfaces
/// can iterate on this choice later.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlsqlObjectMeta {
    /// Oracle schema owning this object
    /// (DBA_OBJECTS.owner).
    pub owner: String,
    /// Object name (DBA_OBJECTS.object_name).
    pub object_name: String,
    /// Full PL/SQL source text, assembled from
    /// DBA_SOURCE ordered by line number.
    pub source_text: String,
    /// Number of source lines.
    #[serde(default)]
    pub line_count: u32,
    /// Fully-qualified names of other Oracle objects this
    /// object depends on, sourced from DBA_DEPENDENCIES.
    /// Format: "OWNER.OBJECT_NAME".
    #[serde(default)]
    pub dependencies: Vec<String>,
    /// Object status from DBA_OBJECTS.status — "VALID"
    /// or "INVALID". INVALID objects need to be recompiled
    /// on the source before migration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// Last DDL timestamp from DBA_OBJECTS.last_ddl_time.
    /// Format: RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ddl_time: Option<String>,
    /// Oracle database version that hosted this object,
    /// e.g. "19.12.0.0.0". Used by downstream
    /// assessment/migration tools to determine feature
    /// availability on the source side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oracle_version: Option<String>,
}

// ═════════════════════════════════════════════════════════════════
// Filesystem-family-specific metadata (layer-1: filesystem-self)
// ═════════════════════════════════════════════════════════════════

/// Layer-1 metadata for a local filesystem (ext4, xfs, zfs dataset, btrfs subvol, ntfs volume).
///
/// Captures everything needed to recreate an equivalent empty filesystem
/// on target hardware as part of disaster recovery or migration.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalFilesystemMeta {
    /// Filesystem type as the kernel reports it: `"ext4"`, `"xfs"`,
    /// `"zfs"`, `"btrfs"`, `"ntfs3"`, `"refs"`.
    pub fs_type: String,
    /// Filesystem UUID (if any).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    /// Filesystem label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Block / cluster size in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_size: Option<u32>,
    /// Inode size in bytes (POSIX-style fs only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inode_size: Option<u32>,
    /// Total inode count (POSIX-style fs only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inode_count: Option<u64>,
    /// Inodes currently in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inodes_used: Option<u64>,
    /// Total capacity in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    /// Bytes currently in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_bytes: Option<u64>,
    /// Reserved block percentage (ext4-style).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved_percent: Option<f32>,
    /// Filesystem feature flags as the underlying tool reports them
    /// (e.g. `["has_journal", "extent", "huge_file", "metadata_csum"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feature_flags: Vec<String>,
    /// Default mount options encoded in the superblock.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_mount_options: Vec<String>,
    /// Underlying block device path (`/dev/sda1`, `/dev/mapper/vg-lv`).
    /// Empty for ZFS datasets and similar where the dataset isn't bound
    /// to a single block device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// For ZFS datasets: parent pool name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zfs_pool: Option<String>,
    /// For ZFS datasets: dataset path within the pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zfs_dataset: Option<String>,
    /// Shell command that would recreate an equivalent empty filesystem
    /// (e.g. `"mkfs.ext4 -U <uuid> -L <label> -b 4096 -I 256 ..."`).
    /// Used by the recreate-then-restore disaster recovery workflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recreation_command: Option<String>,
    /// Catch-all for tool-specific properties not covered by named fields.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub additional_props: BTreeMap<String, String>,
}

/// Layer-1 metadata for a cluster filesystem (GPFS, Lustre, Weka, CephFS, BeeGFS).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClusterFilesystemMeta {
    /// Filesystem type: `"gpfs"`, `"lustre"`, `"weka"`, `"cephfs"`, `"beegfs"`, `"glusterfs"`.
    pub fs_type: String,
    /// Cluster name as the cluster manager reports it.
    pub cluster_name: String,
    /// Cluster identifier (UUID, GUID, or numeric depending on the family).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_id: Option<String>,
    /// Number of member hosts in the cluster.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_host_count: Option<u32>,
    /// Total capacity in bytes across all storage in the cluster.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    /// Bytes currently used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_bytes: Option<u64>,
    /// Replication factor (or stripe width for parity-based clusters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replication_factor: Option<u32>,
    /// Number of storage pools defined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_pool_count: Option<u32>,
    /// Number of filesets / volumes defined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fileset_count: Option<u32>,
    /// Catch-all for tool-specific properties.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub additional_props: BTreeMap<String, String>,
}

/// Layer-1 metadata for the *server side* of a network filesystem.
/// The client-side attachment is a `Mount` asset; this is the export.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NetworkFilesystemMeta {
    /// Protocol: `"cifs"`, `"smb2"`, `"smb3"`, `"nfs3"`, `"nfs4"`, `"novell_ncp"`, `"sshfs"`.
    pub protocol: String,
    /// Server hostname or IP that hosts the export.
    pub server: String,
    /// Path or share name as exposed to clients.
    /// For CIFS this is the share name (`"data"`), for NFS the export
    /// path (`"/srv/data"`), for Novell the volume name.
    pub export_path: String,
    /// Options the export was created with — for NFS this is the
    /// fields after the export path in `/etc/exports`
    /// (`"rw,sync,no_subtree_check,no_root_squash"`).
    /// For CIFS this is the relevant `smb.conf` directives flattened.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub export_options: Vec<String>,
    /// The filesystem on the server that backs this export, if known.
    /// Used by `BackedBy` relationships in the asset graph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backing_filesystem_id: Option<String>,
    /// Allowed client hosts / networks (e.g. `["10.0.0.0/24", "*.corp.example.com"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_hosts: Vec<String>,
    /// Security flavour: `"sys"`, `"krb5"`, `"krb5i"`, `"krb5p"`, `"ntlm"`, `"ntlmv2"`, `"kerberos"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_flavour: Option<String>,
    /// Catch-all for protocol-specific extras.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub additional_props: BTreeMap<String, String>,
}

/// Layer-1 metadata for an object storage container (S3 bucket, GCS
/// bucket, Azure blob container, Swift container).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ObjectFilesystemMeta {
    /// Provider: `"aws_s3"`, `"gcp_gcs"`, `"azure_blob"`, `"swift"`, `"ceph_rgw"`, `"minio"`.
    pub provider: String,
    /// Region or location (`"us-east-1"`, `"europe-west4"`, `"westeurope"`).
    pub region: String,
    /// API endpoint URL when not the provider default (custom S3-compatible endpoints).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Bucket / container name.
    pub bucket_name: String,
    /// Bucket creation time (ISO-8601 string).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// Versioning enabled?
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versioning_enabled: Option<bool>,
    /// Encryption at rest mode: `"none"`, `"sse-s3"`, `"sse-kms"`, `"sse-c"`, `"google-managed"`, `"customer-supplied"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption_mode: Option<String>,
    /// Number of lifecycle rules configured (object aging, transitions, expiration).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle_rule_count: Option<u32>,
    /// Cross-region replication target if configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replication_target: Option<String>,
    /// Public access blocked by bucket policy?
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_access_blocked: Option<bool>,
    /// Object count (estimate — buckets are too large for accurate counting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_count_estimate: Option<u64>,
    /// Total bytes stored (estimate).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_count_estimate: Option<u64>,
    /// Catch-all for provider-specific extras.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub additional_props: BTreeMap<String, String>,
}

// ═════════════════════════════════════════════════════════════════
// Mount metadata (layer-3: how a filesystem is attached to a host)
// ═════════════════════════════════════════════════════════════════

/// Layer-3 metadata for a single mount record on a specific host.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MountMeta {
    /// Device specifier as it appears in fstab/vfstab/registry.
    /// Examples: `"/dev/sda1"`, `"UUID=abc-123"`, `"LABEL=data"`,
    /// `"//server/share"`, `"server:/export"`, `"s3://bucket/"`.
    pub device_spec: String,
    /// Mount point on the host filesystem.
    pub mount_point: String,
    /// Filesystem type as the kernel/OS reports it.
    pub fs_type: String,
    /// Mount options as a list (`["rw", "noatime", "nodiratime", "data=ordered"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mount_options: Vec<String>,
    /// fstab `dump` field (Linux).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dump_freq: Option<u32>,
    /// fstab `pass` field — fsck order at boot (Linux).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fsck_pass: Option<u32>,
    /// Persistence model — when does this mount come up?
    pub persistence: MountPersistence,
    /// Read-only at the mount level (independent of the underlying fs).
    pub read_only: bool,
    /// Reference to a credential store entry (e.g. `"keyring://cifs-data-prod"`).
    /// Never the credentials themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credentials_ref: Option<String>,
    /// IDs of mounts this mount depends on (e.g. `/var` depends on `/`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on_mount_ids: Vec<String>,
    /// The literal source line as it appears in fstab/vfstab/registry,
    /// preserved for round-trip restore fidelity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_record: Option<String>,
    /// Hostname this mount lives on.
    pub host: String,
}

/// When does a mount come up?
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MountPersistence {
    /// Declared in fstab/vfstab/registry — comes up at boot.
    Boot,
    /// Currently mounted but not declared persistently.
    Runtime,
    /// Auto-mounted on access (autofs, systemd .automount).
    OnDemand,
    /// Bind mount.
    Bind,
    /// Unknown persistence model.
    #[default]
    Unknown,
}

// ═════════════════════════════════════════════════════════════════
// Application category — workflow engines, ERPs, integration buses
// ═════════════════════════════════════════════════════════════════

/// Subkinds of `AssetKind::Application`.
///
/// Three subkind families are first-class today; each models a
/// CATEGORY of application asset, with the specific identity
/// (system name, vendor, product type, version) carried as typed
/// metadata in [`AssetMeta`] — *not* baked into closed enum variants.
/// This separates "what kind of thing this is" (closed enum, here)
/// from "which specific product / which company / what version"
/// (open universe, in `AssetMeta`).
///
/// 1. **Workflow** — workflow-engine artifacts (DAGs, jobs, runs).
/// 2. **BackupSystem** — backup / protection-product instances.
///    The system name (e.g. "Veeam Data Platform"), vendor (e.g.
///    "Veeam Software AB"), and product type (e.g. "protection_suite")
///    live in [`BackupSystemMeta`].
/// 3. **AoProduct** / **AoUtility** — *the AO platform itself*: each
///    AO product binary (aoctl-mig, wge-daemon, ...) and each AO
///    utility crate (foundation, aip, etr, ...) is also an asset.
///    The self-discovery driver populates these from the workspace's
///    Cargo metadata; identity (system name, vendor=AOmation GmbH,
///    product_type, version) lives in [`AoProductMeta`] /
///    [`AoUtilityMeta`].
///
/// `#[non_exhaustive]` so future subkinds (ERP, IntegrationBus,
/// MessageQueue, ...) can be added without breaking external matches.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ApplicationKind {
    /// Workflow engine artifact — DAG/job definition, run, task, or
    /// connection. Discriminated further by [`WorkflowKind`] in
    /// [`AssetMeta::Workflow`].
    Workflow(WorkflowKind),
    /// Backup / protection-product instance. Identity (Veeam Data
    /// Platform vs Cohesity DataProtect vs ...) is carried as
    /// `BackupSystemMeta` in [`AssetMeta::BackupSystem`], not as an
    /// enum variant. Used by `pct` for backup operations, by `mig`
    /// for migration translation, by `etr` for catalog extraction.
    BackupSystem,
    /// An AO platform product binary (the binary itself is an
    /// asset). Discovered by the self-discovery driver walking
    /// Cargo workspace metadata at build time. Identity (which
    /// product: mig vs wge vs ...) lives in [`AoProductMeta`].
    AoProduct,
    /// An AO platform utility crate (the library is an asset).
    /// Distinguished from `AoProduct` because utilities don't ship
    /// a CLI of their own — they're consumed by products. Identity
    /// (foundation vs aip vs ...) lives in [`AoUtilityMeta`].
    AoUtility,
    // ERP / IntegrationBus / MessageQueue / etc. land here in later arcs.
}

// ─── Application metadata structs ───────────────────────────────────
//
// Each follows the same three-tier shape:
//   - system_name : human-readable product name
//                    ("Veeam Data Platform", "Apache Airflow",
//                     "AO Migrate")
//   - vendor      : the company / community that ships the system
//                    ("Veeam Software AB", "Apache Software
//                     Foundation", "AOmation GmbH")
//   - product_type: category / class label, configurable per-deployment
//                    ("protection_suite", "workflow_engine",
//                     "platform_product", "platform_utility",
//                     "dedup_appliance", "saas_backup", ...)
//   - version     : engine-version string, optional

/// Identity + metadata for a backup / protection-product asset.
/// See [`ApplicationKind::BackupSystem`] for context.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BackupSystemMeta {
    /// Human-readable product/system name, e.g. "Veeam Data Platform".
    pub system_name: String,
    /// Vendor / company that ships the system, e.g.
    /// "Veeam Software AB".
    pub vendor: String,
    /// Product type / category — open vocabulary. Common values:
    /// "protection_suite", "dedup_appliance", "dr_appliance",
    /// "saas_backup", "tape_management".
    pub product_type: String,
    /// Engine / product version, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// Identity + metadata for an AO platform product asset.
/// See [`ApplicationKind::AoProduct`] for context.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AoProductMeta {
    /// Human-readable product name, e.g. "AO Migrate".
    pub system_name: String,
    /// Vendor / company — for AO products, always "AOmation GmbH".
    pub vendor: String,
    /// Product type / category, e.g. "platform_product",
    /// "ao_cli_plugin".
    pub product_type: String,
    /// Build version, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// Identity + metadata for an AO platform utility asset.
/// See [`ApplicationKind::AoUtility`] for context.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AoUtilityMeta {
    /// Human-readable utility name, e.g. "AO Foundation".
    pub system_name: String,
    /// Vendor / company — for AO utilities, always "AOmation GmbH".
    pub vendor: String,
    /// Product type / category, e.g. "platform_utility".
    pub product_type: String,
    /// Build version, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// Subkinds of `ApplicationKind::Workflow`. Engine-agnostic — the
/// concrete vendor (Airflow, Control-M, Automic, IWA, HCL WA,
/// Stonebranch) is recorded in [`WorkflowMeta::engine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowKind {
    /// A workflow definition (Airflow DAG, Control-M job/folder,
    /// Automic JOBP, IWA job-stream, Stonebranch task).
    Definition,
    /// A task / job step within a workflow definition.
    Task,
    /// A specific execution instance of a workflow definition
    /// (Airflow DAG run, Control-M ordered job, IWA job instance).
    Run,
    /// A configured connection / credential profile referenced by
    /// workflow tasks (Airflow Connection, Control-M Connection
    /// Profile, Automic Connection object, IWA Variable Table).
    Connection,
    /// A calendar / schedule definition (Control-M Calendar,
    /// Automic CALE object, IWA Calendar, Stonebranch Calendar).
    /// Used to anchor date-based triggers and business-day rules.
    Calendar,
    /// A shared resource / quota (Control-M Resource, Automic HOST,
    /// IWA Workstation, Stonebranch Agent, Redwood Queue). Workflows
    /// acquire resources before executing; resource scarcity affects
    /// scheduling behaviour.
    Resource,
    /// A script / code-bearing object (Automic JOBS script body,
    /// Control-M AutoEdit, Stonebranch inline script, Airflow
    /// operator Python callable). Tracked separately so ao-migrate
    /// can extract script text for cross-engine conversion.
    Script,
    /// An event / trigger (Control-M Event, Automic CALL object,
    /// Stonebranch Trigger). File-watcher, time-based, or manual
    /// triggers that start workflows.
    Event,
    /// A variable / parameter object (Automic VARA, Control-M Auto
    /// Edit Variable, IWA Variable Table entry, Airflow Variable).
    /// Scoped to tenant / workflow / task.
    Variable,
}

/// Engine-agnostic workflow metadata. The engine system identity
/// (id, name, vendor, version) lives in dedicated fields on
/// [`WorkflowMeta`] — no closed enum. The vocabulary
/// (id="airflow", name="Apache Airflow", vendor="Apache Software
/// Foundation") is conventional but not enforced; operators with
/// bespoke engines use any consistent string.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowMeta {
    /// Stable id of the workflow engine system, e.g. `airflow`,
    /// `control_m`, `iwa`. Open universe — operators with bespoke
    /// engines use any string here. Replaces the closed
    /// `WorkflowEngine` enum from earlier revisions.
    pub engine_id: String,
    /// Human-readable engine system name, e.g. "Apache Airflow",
    /// "BMC Control-M", "IBM Workload Automation".
    pub engine_name: String,
    /// Vendor / company / community that ships the engine, e.g.
    /// "Apache Software Foundation", "BMC Software", "IBM",
    /// "Broadcom".
    pub engine_vendor: String,
    /// Engine instance identifier — base URL, hostname, or any
    /// other stable handle (used in identity keys to disambiguate
    /// the same DAG name across two Airflow instances).
    pub engine_instance: String,
    /// Workflow / DAG / job-stream identifier within the engine.
    /// Empty string for assets where this doesn't apply (e.g.
    /// Connection assets).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workflow_id: String,
    /// Task / job / step identifier within a workflow definition.
    /// Empty string for non-Task assets.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub task_id: String,
    /// Run / execution identifier. Empty string for non-Run assets.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub run_id: String,
    /// Connection / credential-profile identifier. Empty string
    /// for non-Connection assets.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connection_id: String,
    /// Engine-version / schema-version string ("airflow 2.10.3",
    /// "controlm 9.0.21", "iwa 10.2.5", etc.) for downstream
    /// version-specific handling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_version: Option<String>,
    /// Engine-specific properties not yet first-class (Airflow
    /// `is_paused`, Control-M `application`/`subapplication`, IWA
    /// `workstation`, etc.).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub additional_props: BTreeMap<String, String>,
}

// ═════════════════════════════════════════════════════════════════
// Typed metadata wrapper — one shape per category
// ═════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AssetMeta {
    Compute(ComputeMeta),
    Storage(StorageMeta),
    Network(NetworkMeta),
    Data(DataMeta),
    /// Layer-1 metadata for a local filesystem.
    LocalFs(LocalFilesystemMeta),
    /// Layer-1 metadata for a cluster filesystem.
    ClusterFs(ClusterFilesystemMeta),
    /// Layer-1 metadata for a network filesystem (server-side export).
    NetworkFs(NetworkFilesystemMeta),
    /// Layer-1 metadata for an object filesystem (S3 bucket etc.).
    ObjectFs(ObjectFilesystemMeta),
    /// Layer-3 metadata for a mount record on a host.
    Mount(MountMeta),
    /// Oracle PL/SQL object metadata — source code +
    /// dependencies + owner/name.
    Plsql(PlsqlObjectMeta),
    /// Workflow-engine asset metadata (DAGs, tasks, runs,
    /// connections across Airflow / Control-M / Automic / IWA /
    /// HCL WA / Stonebranch).
    Workflow(WorkflowMeta),
    /// Backup / protection-product asset metadata. Carries the
    /// open-universe identity (system_name, vendor, product_type,
    /// version) for any [`ApplicationKind::BackupSystem`] asset.
    BackupSystem(BackupSystemMeta),
    /// AO platform product asset metadata.
    /// See [`ApplicationKind::AoProduct`].
    AoProduct(AoProductMeta),
    /// AO platform utility asset metadata.
    /// See [`ApplicationKind::AoUtility`].
    AoUtility(AoUtilityMeta),
    /// Free-form key-value bag for `Other` assets.
    Other(HashMap<String, String>),
}

impl AssetMeta {
    pub fn category(&self) -> &'static str {
        match self {
            AssetMeta::Compute(_) => "compute",
            AssetMeta::Storage(_) => "storage",
            AssetMeta::Network(_) => "network",
            AssetMeta::Data(_) => "data",
            AssetMeta::LocalFs(_) => "storage",
            AssetMeta::ClusterFs(_) => "storage",
            AssetMeta::NetworkFs(_) => "storage",
            AssetMeta::ObjectFs(_) => "storage",
            AssetMeta::Mount(_) => "storage",
            AssetMeta::Plsql(_) => "data",
            AssetMeta::Workflow(_) => "application",
            AssetMeta::BackupSystem(_) => "application",
            AssetMeta::AoProduct(_) => "application",
            AssetMeta::AoUtility(_) => "application",
            AssetMeta::Other(_) => "other",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_kind_categories() {
        let k = AssetKind::Compute(ComputeKind::PhysicalHost);
        assert_eq!(k.category(), "compute");
        assert_eq!(k.subtype(), "physicalhost");
        assert_eq!(k.label(), "compute:physicalhost");
    }

    #[test]
    fn meta_matches_category() {
        let m = AssetMeta::Network(NetworkMeta {
            vendor: Some("Cisco".into()),
            port_count: Some(48),
            ..Default::default()
        });
        assert_eq!(m.category(), "network");
    }

    // ── Oracle PL/SQL schema extension ─────────────────

    #[test]
    fn oracle_plsql_kinds_categorize_as_data() {
        let kinds = [
            DataKind::OraclePackage,
            DataKind::OraclePackageBody,
            DataKind::OracleProcedure,
            DataKind::OracleFunction,
            DataKind::OracleTrigger,
            DataKind::OracleType,
            DataKind::OracleTypeBody,
            DataKind::OracleView,
        ];
        for k in kinds {
            let ak = AssetKind::Data(k);
            assert_eq!(ak.category(), "data");
        }
    }

    #[test]
    fn plsql_asset_meta_categorizes_as_data() {
        let meta = AssetMeta::Plsql(PlsqlObjectMeta {
            owner: "HR".into(),
            object_name: "GET_EMPLOYEE".into(),
            source_text: "FUNCTION get_employee RETURN NUMBER IS BEGIN RETURN 1; END;".into(),
            line_count: 1,
            dependencies: vec!["HR.EMPLOYEES".into()],
            status: Some("VALID".into()),
            last_ddl_time: Some("2026-01-15T10:20:30Z".into()),
            oracle_version: Some("19.12.0.0.0".into()),
        });
        assert_eq!(meta.category(), "data");
    }

    #[test]
    fn plsql_object_meta_serde_roundtrip() {
        let original = PlsqlObjectMeta {
            owner: "FINANCE".into(),
            object_name: "CALC_INTEREST".into(),
            source_text: "FUNCTION calc_interest(p NUMBER) RETURN NUMBER IS BEGIN RETURN p * 0.05; END;".into(),
            line_count: 1,
            dependencies: vec![],
            status: Some("VALID".into()),
            last_ddl_time: None,
            oracle_version: Some("19.12.0.0.0".into()),
        };
        let json = serde_json::to_string(&original).unwrap();
        let parsed: PlsqlObjectMeta = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.owner, "FINANCE");
        assert_eq!(parsed.object_name, "CALC_INTEREST");
        assert!(parsed.source_text.contains("calc_interest"));
        assert_eq!(parsed.status, Some("VALID".into()));
        assert_eq!(parsed.last_ddl_time, None);
    }

    #[test]
    fn plsql_object_meta_tolerates_missing_optional_fields() {
        // Mid-stream schema evolution: older producers may
        // omit optional fields. #[serde(default)] on the
        // struct must accept that.
        let minimal_json = r#"{
            "owner": "HR",
            "object_name": "SIMPLE_PROC",
            "source_text": "PROCEDURE p IS BEGIN NULL; END;"
        }"#;
        let parsed: PlsqlObjectMeta = serde_json::from_str(minimal_json).unwrap();
        assert_eq!(parsed.owner, "HR");
        assert_eq!(parsed.line_count, 0);
        assert_eq!(parsed.dependencies.len(), 0);
        assert_eq!(parsed.status, None);
    }

    #[test]
    fn oracle_package_body_subtype_label() {
        let k = AssetKind::Data(DataKind::OraclePackageBody);
        assert_eq!(k.category(), "data");
        // Subtype uses debug formatting lowercased
        assert_eq!(k.subtype(), "oraclepackagebody");
        assert_eq!(k.label(), "data:oraclepackagebody");
    }

    #[test]
    fn serde_roundtrip_messagepack() {
        let k = AssetKind::Storage(StorageKind::Filesystem);
        let bytes = rmp_serde::to_vec(&k).unwrap();
        let back: AssetKind = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(k, back);
    }

    #[test]
    fn storage_kind_filesystem_family_classification() {
        assert_eq!(
            StorageKind::LocalFilesystem.filesystem_family(),
            Some(FilesystemFamily::Local)
        );
        assert_eq!(
            StorageKind::ClusterFilesystem.filesystem_family(),
            Some(FilesystemFamily::Cluster)
        );
        assert_eq!(
            StorageKind::NetworkFilesystem.filesystem_family(),
            Some(FilesystemFamily::Network)
        );
        assert_eq!(
            StorageKind::ObjectFilesystem.filesystem_family(),
            Some(FilesystemFamily::Object)
        );
        // Back-compat aliases still classify
        assert_eq!(
            StorageKind::Filesystem.filesystem_family(),
            Some(FilesystemFamily::Local)
        );
        assert_eq!(
            StorageKind::Share.filesystem_family(),
            Some(FilesystemFamily::Network)
        );
        assert_eq!(
            StorageKind::Bucket.filesystem_family(),
            Some(FilesystemFamily::Object)
        );
        // Non-fs kinds return None
        assert_eq!(StorageKind::Disk.filesystem_family(), None);
        assert_eq!(StorageKind::File.filesystem_family(), None);
        assert_eq!(StorageKind::Mount.filesystem_family(), None);
    }

    #[test]
    fn storage_kind_is_content_classification() {
        // Per-entry content kinds — all 7 POSIX file types
        assert!(StorageKind::File.is_content());
        assert!(StorageKind::Directory.is_content());
        assert!(StorageKind::Symlink.is_content());
        assert!(StorageKind::BlockDevice.is_content());
        assert!(StorageKind::CharDevice.is_content());
        assert!(StorageKind::Fifo.is_content());
        assert!(StorageKind::Socket.is_content());
        // Non-content kinds
        assert!(!StorageKind::LocalFilesystem.is_content());
        assert!(!StorageKind::Mount.is_content());
        assert!(!StorageKind::Disk.is_content());
    }

    #[test]
    fn local_filesystem_meta_serde_roundtrip() {
        let meta = AssetMeta::LocalFs(LocalFilesystemMeta {
            fs_type: "ext4".into(),
            uuid: Some("abc-123".into()),
            label: Some("data".into()),
            block_size: Some(4096),
            inode_size: Some(256),
            inode_count: Some(655360),
            inodes_used: Some(1024),
            total_bytes: Some(10737418240),
            used_bytes: Some(5368709120),
            reserved_percent: Some(5.0),
            feature_flags: vec!["has_journal".into(), "extent".into(), "metadata_csum".into()],
            default_mount_options: vec!["user_xattr".into(), "acl".into()],
            device: Some("/dev/sda1".into()),
            zfs_pool: None,
            zfs_dataset: None,
            recreation_command: Some(
                "mkfs.ext4 -U abc-123 -L data -b 4096 -I 256 /dev/sda1".into(),
            ),
            additional_props: BTreeMap::new(),
        });
        assert_eq!(meta.category(), "storage");
        // Use JSON because skip_serializing_if is incompatible with
        // positional MessagePack — fields would shift on round-trip.
        let s = serde_json::to_string(&meta).unwrap();
        let back: AssetMeta = serde_json::from_str(&s).unwrap();
        assert_eq!(meta, back);
    }

    #[test]
    fn mount_meta_serde_roundtrip() {
        let meta = AssetMeta::Mount(MountMeta {
            device_spec: "UUID=abc-123".into(),
            mount_point: "/var/lib/postgresql/15/main".into(),
            fs_type: "ext4".into(),
            mount_options: vec![
                "rw".into(),
                "noatime".into(),
                "nodiratime".into(),
                "data=ordered".into(),
            ],
            dump_freq: Some(0),
            fsck_pass: Some(2),
            persistence: MountPersistence::Boot,
            read_only: false,
            credentials_ref: None,
            depends_on_mount_ids: vec![],
            source_record: Some(
                "UUID=abc-123 /var/lib/postgresql/15/main ext4 rw,noatime,nodiratime,data=ordered 0 2"
                    .into(),
            ),
            host: "db-01.example.com".into(),
        });
        assert_eq!(meta.category(), "storage");
        let s = serde_json::to_string(&meta).unwrap();
        let back: AssetMeta = serde_json::from_str(&s).unwrap();
        assert_eq!(meta, back);
    }

    #[test]
    fn object_filesystem_meta_serde_roundtrip() {
        let meta = AssetMeta::ObjectFs(ObjectFilesystemMeta {
            provider: "aws_s3".into(),
            region: "eu-central-1".into(),
            endpoint: None,
            bucket_name: "company-prod-data".into(),
            created_at: Some("2024-03-15T10:00:00Z".into()),
            versioning_enabled: Some(true),
            encryption_mode: Some("sse-kms".into()),
            lifecycle_rule_count: Some(3),
            replication_target: Some("arn:aws:s3:::company-dr-data".into()),
            public_access_blocked: Some(true),
            object_count_estimate: Some(1_500_000),
            byte_count_estimate: Some(4_398_046_511_104),
            additional_props: BTreeMap::new(),
        });
        let s = serde_json::to_string(&meta).unwrap();
        let back: AssetMeta = serde_json::from_str(&s).unwrap();
        assert_eq!(meta, back);
    }

    #[test]
    fn family_label() {
        assert_eq!(FilesystemFamily::Local.label(), "local");
        assert_eq!(FilesystemFamily::Cluster.label(), "cluster");
        assert_eq!(FilesystemFamily::Network.label(), "network");
        assert_eq!(FilesystemFamily::Object.label(), "object");
    }
}
