//! # `persistence` — Uniform configurable persistence layer
//!
//! Skeleton crate exposing the type vocabulary every AO platform
//! product and utility uses to configure where its persistent
//! state lives. Operators choose a deployment **mode** in their
//! config TOML; each consuming product asks `default_kind()`
//! what its per-mode default backend is, optionally accepts an
//! operator override, and instantiates the actual backend from
//! whatever wire-level driver crates the workspace ships.
//!
//! See [`crates/fndn/docs/base-persistence.md`] for
//! the cross-cutting reference covering all backends, the per-
//! package cheat-sheet, and operator decision support. This crate
//! is the *type vocabulary* counterpart of that doc.
//!
//! ## What this crate IS
//!
//! - [`PersistenceMode`] — the four canonical deployment modes.
//! - [`PackageId`] — the workspace's 14 packages enumerated.
//! - [`BackendKind`] — every supported backend kind, parameter-free.
//! - [`Backend`] — the full backend value with kind-specific
//!   params (paths, URLs, credentials), serde-friendly so config
//!   TOML round-trips through it.
//! - [`PersistenceConfig`] — the `[persistence]` config block
//!   every product / utility consumes from operator config.
//! - [`default_kind`] — the per-package per-mode default backend
//!   factory, encoding the cheat-sheet from the fndn doc.
//! - [`xdg`] module — XDG-aware path resolution helpers
//!   ([`xdg::xdg_config_path`], [`xdg::xdg_data_path`],
//!   [`xdg::resolve_backend_path`], [`xdg::xdg_config_path_or`])
//!   for the path-bearing backend variants. Implements the AO
//!   convention `$XDG_CONFIG_HOME/aomation/<package>/<sub>` with
//!   the spec'd `$HOME/.config/...` fallback chain.
//! - [`factory`] module — [`BackendFactory<O>`] trait that driver
//!   crates implement to construct concrete backend instances
//!   (`Box<dyn KvStore>`, `sqlx::Pool`, etc.) from a [`Backend`]
//!   config value. Plus [`NoopFactory<O>`] for tests.
//!
//! ## What this crate is NOT (yet)
//!
//! - **Not** the actual backend driver code. `Backend::Postgres`
//!   here is a config value — the product wiring code uses sqlx
//!   (or whatever) to actually connect.
//! - **Not** the path / URL resolver. `BackendKind::File` says
//!   "use a file" without specifying which file; the consuming
//!   product applies XDG resolution / its own conventions.
//! - **Not** the migration layer. Schema migrations / format
//!   evolution are per-product concerns.
//!
//! ## Pending follow-up
//!
//! The skeleton's job is to settle the type shape and the
//! defaults table. Once products start consuming this crate, the
//! follow-up arcs are:
//! - Per-product wire-up: replace the existing ad-hoc config
//!   structs with this crate's [`PersistenceConfig`].
//! - Per-backend driver factories: a `BackendFactory` trait that
//!   each driver crate (kv-embedded, kv-tikv, wfen-persist's
//!   PostgresBackend, etc.) implements.
//! - XDG-aware path resolution helpers for the path-bearing
//!   variants.

#![forbid(unsafe_code)]

pub mod factory;
pub mod xdg;

pub use factory::{BackendFactory, NoopFactory, NoopFactoryError};

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// ════════════════════════════════════════════════════════════════════
// Errors
// ════════════════════════════════════════════════════════════════════

#[derive(Debug, thiserror::Error)]
pub enum PersistenceError {
    /// The selected mode is not supported for the given package.
    /// Some packages (e.g. `snap`, `emit`, `exec`, `orc`,
    /// `objstor`) have no persistent state of their own — every
    /// mode returns `None` for them; treating that as an error
    /// is the consuming product's call.
    #[error("package {package:?} has no persistent state in mode {mode:?}")]
    NoStateInMode {
        package: PackageId,
        mode: PersistenceMode,
    },

    /// The backend kind is not valid for the package + mode pair.
    /// Surfaces when an operator overrides
    /// `[persistence.backend] kind = ...` with something the
    /// consuming product rejects.
    #[error("backend kind {kind:?} not supported for package {package:?} in mode {mode:?}")]
    UnsupportedBackend {
        package: PackageId,
        mode: PersistenceMode,
        kind: BackendKind,
    },
}

// ════════════════════════════════════════════════════════════════════
// PersistenceMode — operator's deployment-shape choice
// ════════════════════════════════════════════════════════════════════

/// The four canonical deployment modes. Maps directly to the
/// `[persistence] mode = "..."` config field.
///
/// See `base-persistence.md § 1` for the operator-facing
/// trade-offs (when to pick each).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistenceMode {
    /// Single-host file-backed. Default for dev workstations,
    /// single-node deployments, sovereignty-first installs.
    Local,
    /// RAM-only. For tests, demos, ephemeral runs.
    InMemory,
    /// Single networked backend (Postgres, MariaDB, TiKV single,
    /// etc.). For shared deployments without HA requirements.
    Distributed,
    /// Multi-node HA backend with quorum (Raft, Galera, Postgres
    /// streaming replication, etc.). Production at scale.
    Clustered,
}

impl PersistenceMode {
    /// All four canonical modes, in declaration order.
    pub const fn all() -> [PersistenceMode; 4] {
        [
            PersistenceMode::Local,
            PersistenceMode::InMemory,
            PersistenceMode::Distributed,
            PersistenceMode::Clustered,
        ]
    }
}

// ════════════════════════════════════════════════════════════════════
// PackageId — the 14 packages, products + utilities
// ════════════════════════════════════════════════════════════════════

/// Identifies which workspace package a [`PersistenceConfig`] is
/// for, so the per-package defaults table can be looked up.
///
/// The taxonomy (which are products, which are utilities) is
/// captured in `feedback_doc_template.md`; relevant here only
/// because some utilities (`snap`, `emit`, `exec`, `orc`,
/// `objstor`) have no persistent state and so [`default_kind`]
/// returns `None` for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageId {
    // ── Products (6) ────────────────────────────────────────────
    Disc,
    Mftr,
    Migr,
    Obsy,
    Prot,
    Wfen,
    // ── Utilities (8) ───────────────────────────────────────────
    Inpk,
    Emit,
    Extr,
    Exec,
    Fndn,
    Objstor,
    Orc,
    Snap,
}

impl PackageId {
    /// All 14 packages.
    pub const fn all() -> [PackageId; 14] {
        [
            PackageId::Disc, PackageId::Mftr, PackageId::Migr,
            PackageId::Obsy, PackageId::Prot, PackageId::Wfen,
            PackageId::Inpk, PackageId::Emit, PackageId::Extr,
            PackageId::Exec, PackageId::Fndn,
            PackageId::Objstor, PackageId::Orc, PackageId::Snap,
        ]
    }

    /// Whether this package has persistent state of its own.
    /// `false` for transformation utilities (emit, exec, orc,
    /// objstor) and vendor-orchestration utilities (snap).
    pub const fn has_persistent_state(self) -> bool {
        !matches!(self,
            PackageId::Emit
            | PackageId::Exec
            | PackageId::Orc
            | PackageId::Objstor
            | PackageId::Snap
        )
    }
}

// ════════════════════════════════════════════════════════════════════
// BackendKind — every backend, parameter-free discriminator
// ════════════════════════════════════════════════════════════════════

/// Every supported persistence backend, as a parameter-free
/// discriminator. Operators set this via
/// `[persistence.backend] kind = "..."` to override the per-
/// package default.
///
/// Built-in variants cover the backends AO ships native support for.
/// Bespoke / proprietary stores can use `Custom(String)` and gate the
/// entry through the deployment's `base_registry::Registry` (see
/// `base/registry`); the corresponding [`Backend::Custom`]
/// carries the connection parameters.
///
/// `#[non_exhaustive]` so future built-ins can be added without
/// breaking external matches.
///
/// See `base-persistence.md § 2` for the operator-facing
/// per-backend trade-offs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BackendKind {
    // ── In-memory ───────────────────────────────────────────────
    /// `RwLock<HashMap>` / `RwLock<Vec>`. No durability.
    /// in_memory mode default for every package that has any state.
    InMemory,
    // ── File-backed local ──────────────────────────────────────
    /// File-backed JSON or YAML, atomic-rename on save.
    /// One logical store = one file.
    File,
    /// Embedded SQL DB, single file, single-writer / multi-reader.
    Sqlite,
    /// Embedded Rust-native KV (B-tree, MVCC).
    Redb,
    /// Embedded LSM-tree KV.
    RocksDb,
    // ── Networked SQL ──────────────────────────────────────────
    Postgres,
    Mysql,
    Mariadb,
    /// MariaDB Galera synchronous multi-master cluster.
    MariadbGalera,
    // ── Networked KV ───────────────────────────────────────────
    Tikv,
    // ── Object stores ──────────────────────────────────────────
    Seaweedfs,
    Arangodb,
    /// AWS S3 / MinIO / Pure FlashBlade S3 / etc. — any S3-
    /// compatible endpoint.
    S3,
    AzureBlob,
    // ── Specialised ────────────────────────────────────────────
    /// Time-series / observability database. obsy-only.
    Greptimedb,
    /// Apache Iceberg table format (over an object store).
    /// Pairs with [`BackendKind::DataFusion`] as the query engine.
    Iceberg,
    /// DataFusion query engine. Stateless workers over Iceberg
    /// tables.
    DataFusion,
    /// Deployment-defined backend; the string id must match an entry
    /// in the deployment's `persistence_backends` registry. Pair with
    /// [`Backend::Custom`] to supply connection parameters.
    Custom(String),
}

impl BackendKind {
    /// Stable string id (matches serde-snake-case for built-ins,
    /// passes through verbatim for `Custom`).
    pub fn id(&self) -> String {
        match self {
            BackendKind::InMemory => "in_memory".into(),
            BackendKind::File => "file".into(),
            BackendKind::Sqlite => "sqlite".into(),
            BackendKind::Redb => "redb".into(),
            BackendKind::RocksDb => "rocks_db".into(),
            BackendKind::Postgres => "postgres".into(),
            BackendKind::Mysql => "mysql".into(),
            BackendKind::Mariadb => "mariadb".into(),
            BackendKind::MariadbGalera => "mariadb_galera".into(),
            BackendKind::Tikv => "tikv".into(),
            BackendKind::Seaweedfs => "seaweedfs".into(),
            BackendKind::Arangodb => "arangodb".into(),
            BackendKind::S3 => "s3".into(),
            BackendKind::AzureBlob => "azure_blob".into(),
            BackendKind::Greptimedb => "greptimedb".into(),
            BackendKind::Iceberg => "iceberg".into(),
            BackendKind::DataFusion => "data_fusion".into(),
            BackendKind::Custom(s) => s.clone(),
        }
    }
}

// ════════════════════════════════════════════════════════════════════
// Backend — concrete backend with kind-specific params
// ════════════════════════════════════════════════════════════════════

/// Full backend value, kind + kind-specific connection params.
/// Round-trips through serde for TOML config:
///
/// ```toml
/// [persistence.backend]
/// kind = "postgres"
/// url  = "postgresql://ao_admin@db.example.de:5432/ao"
/// ```
///
/// Path-bearing variants ([`Backend::File`], [`Backend::Sqlite`],
/// [`Backend::Redb`], [`Backend::RocksDb`]) take a [`PathBuf`].
/// The consuming product is responsible for XDG-aware path
/// resolution when the operator config supplies a relative
/// path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Backend {
    InMemory,
    File { path: PathBuf },
    Sqlite { path: PathBuf },
    Redb { path: PathBuf },
    RocksDb { path: PathBuf },
    Postgres { url: String },
    Mysql { url: String },
    Mariadb { url: String },
    MariadbGalera { nodes: Vec<String> },
    Tikv { pd_endpoints: Vec<String> },
    Seaweedfs { master: String },
    Arangodb { url: String },
    S3 { endpoint: String, bucket: String, region: String },
    AzureBlob { account: String, container: String },
    Greptimedb { url: String },
    Iceberg { catalog_url: String, warehouse: String },
    DataFusion { iceberg_warehouse: String },
    /// Deployment-defined backend. `kind_id` must match an entry in
    /// the deployment's `persistence_backends` registry; `params`
    /// carries the bespoke connection parameters as opaque
    /// key/value pairs the operator-supplied
    /// [`BackendFactory`](crate::factory::BackendFactory) interprets.
    Custom { kind_id: String, params: std::collections::BTreeMap<String, String> },
}

impl Backend {
    /// The discriminator for this backend.
    pub fn kind(&self) -> BackendKind {
        match self {
            Backend::InMemory       => BackendKind::InMemory,
            Backend::File { .. }    => BackendKind::File,
            Backend::Sqlite { .. }  => BackendKind::Sqlite,
            Backend::Redb { .. }    => BackendKind::Redb,
            Backend::RocksDb { .. } => BackendKind::RocksDb,
            Backend::Postgres { .. }      => BackendKind::Postgres,
            Backend::Mysql { .. }         => BackendKind::Mysql,
            Backend::Mariadb { .. }       => BackendKind::Mariadb,
            Backend::MariadbGalera { .. } => BackendKind::MariadbGalera,
            Backend::Tikv { .. }       => BackendKind::Tikv,
            Backend::Seaweedfs { .. }  => BackendKind::Seaweedfs,
            Backend::Arangodb { .. }   => BackendKind::Arangodb,
            Backend::S3 { .. }         => BackendKind::S3,
            Backend::AzureBlob { .. }  => BackendKind::AzureBlob,
            Backend::Greptimedb { .. } => BackendKind::Greptimedb,
            Backend::Iceberg { .. }    => BackendKind::Iceberg,
            Backend::DataFusion { .. } => BackendKind::DataFusion,
            Backend::Custom { kind_id, .. } => BackendKind::Custom(kind_id.clone()),
        }
    }
}

// ════════════════════════════════════════════════════════════════════
// PersistenceConfig — the [persistence] config block
// ════════════════════════════════════════════════════════════════════

/// The `[persistence]` config block consumed by every product /
/// utility. Operators set `mode` (mandatory) and optionally a
/// `backend` override; when `backend` is `None` the consuming
/// product applies its per-mode default via [`default_kind`].
///
/// TOML shape:
///
/// ```toml
/// [persistence]
/// mode = "distributed"
///
/// # Optional override
/// [persistence.backend]
/// kind = "tikv"
/// pd_endpoints = ["pd-0:2379", "pd-1:2379", "pd-2:2379"]
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistenceConfig {
    pub mode: PersistenceMode,
    /// Optional override of the per-package default backend.
    /// When absent, the consuming product asks
    /// [`default_kind`] for its per-mode default.
    #[serde(default)]
    pub backend: Option<Backend>,
}

// ════════════════════════════════════════════════════════════════════
// default_kind — per-package per-mode default backend factory
// ════════════════════════════════════════════════════════════════════

/// Returns the canonical default [`BackendKind`] for the given
/// package + mode pair. Encodes the per-package cheat-sheet from
/// `base-persistence.md § 3`.
///
/// Returns `None` when:
/// - The package has no persistent state of its own (snap,
///   emit, exec, orc, objstor — any mode).
/// - The package + mode combination is not yet supported (rare;
///   currently every package with state has a default for every
///   mode).
///
/// The consuming product takes the returned `BackendKind` and
/// fills in the kind-specific params (paths, URLs) using its
/// own conventions (XDG path resolution for file/embedded
/// backends; operator config for networked backends).
pub const fn default_kind(package: PackageId, mode: PersistenceMode) -> Option<BackendKind> {
    use BackendKind as B;
    use PackageId as P;
    use PersistenceMode as M;

    // Stateless utilities — no defaults in any mode.
    match package {
        P::Snap | P::Emit | P::Exec | P::Orc | P::Objstor => return None,
        _ => {}
    }

    // in_memory is universally the default-of-defaults for tests.
    if matches!(mode, M::InMemory) {
        return Some(B::InMemory);
    }

    Some(match (package, mode) {
        // ── Products ────────────────────────────────────────────
        (P::Disc, M::Local)       => B::File,           // file-YAML asset store
        (P::Disc, M::Distributed) => B::Tikv,           // KV side; graph side is Seaweedfs
        (P::Disc, M::Clustered)   => B::Tikv,

        (P::Mftr, M::Local)       => B::Redb,
        (P::Mftr, M::Distributed) => B::Tikv,
        (P::Mftr, M::Clustered)   => B::Tikv,

        (P::Migr, M::Local)       => B::File,
        (P::Migr, M::Distributed) => B::Tikv,
        (P::Migr, M::Clustered)   => B::Tikv,

        (P::Obsy, M::Local)       => B::Redb,           // catalog; ts-tier is Greptimedb
        (P::Obsy, M::Distributed) => B::Greptimedb,
        (P::Obsy, M::Clustered)   => B::Greptimedb,

        (P::Prot, M::Local)       => B::File,           // POSIX storage-dir
        (P::Prot, M::Distributed) => B::S3,             // INPK packages on S3-compatible
        (P::Prot, M::Clustered)   => B::S3,

        (P::Wfen, M::Local)       => B::File,           // JSON snapshot
        (P::Wfen, M::Distributed) => B::Postgres,
        (P::Wfen, M::Clustered)   => B::Postgres,

        // ── Utilities with state ────────────────────────────────
        (P::Inpk, M::Local)       => B::File,           // PosixStorage
        (P::Inpk, M::Distributed) => B::S3,
        (P::Inpk, M::Clustered)   => B::S3,

        (P::Extr, M::Local)       => B::File,           // output dir
        (P::Extr, M::Distributed) => B::S3,
        (P::Extr, M::Clustered)   => B::S3,

        (P::Fndn, M::Local)       => B::Redb,    // kv embedded
        (P::Fndn, M::Distributed) => B::Tikv,
        (P::Fndn, M::Clustered)   => B::Tikv,

        // Stateless utilities handled above; in_memory handled above.
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_round_trip_through_serde() {
        for m in PersistenceMode::all() {
            let s = serde_json::to_string(&m).unwrap();
            let back: PersistenceMode = serde_json::from_str(&s).unwrap();
            assert_eq!(m, back);
        }
    }

    #[test]
    fn modes_serialise_as_snake_case() {
        assert_eq!(serde_json::to_string(&PersistenceMode::Local).unwrap(), "\"local\"");
        assert_eq!(serde_json::to_string(&PersistenceMode::InMemory).unwrap(), "\"in_memory\"");
        assert_eq!(serde_json::to_string(&PersistenceMode::Distributed).unwrap(), "\"distributed\"");
        assert_eq!(serde_json::to_string(&PersistenceMode::Clustered).unwrap(), "\"clustered\"");
    }

    #[test]
    fn package_count_is_14() {
        assert_eq!(PackageId::all().len(), 14);
    }

    #[test]
    fn stateless_utilities_have_no_persistent_state() {
        let stateless = [
            PackageId::Snap,
            PackageId::Emit,
            PackageId::Exec,
            PackageId::Orc,
            PackageId::Objstor,
        ];
        for p in stateless {
            assert!(!p.has_persistent_state(),
                "{p:?} should be stateless");
            for m in PersistenceMode::all() {
                assert_eq!(default_kind(p, m), None,
                    "{p:?} mode={m:?} should have no default kind");
            }
        }
    }

    #[test]
    fn stateful_packages_default_to_in_memory_when_in_memory_mode() {
        for p in PackageId::all() {
            if !p.has_persistent_state() { continue; }
            assert_eq!(
                default_kind(p, PersistenceMode::InMemory),
                Some(BackendKind::InMemory),
                "{p:?} in_memory mode should default to in-memory backend"
            );
        }
    }

    #[test]
    fn wfen_local_defaults_to_file() {
        assert_eq!(
            default_kind(PackageId::Wfen, PersistenceMode::Local),
            Some(BackendKind::File)
        );
    }

    #[test]
    fn wfen_distributed_defaults_to_postgres() {
        assert_eq!(
            default_kind(PackageId::Wfen, PersistenceMode::Distributed),
            Some(BackendKind::Postgres)
        );
    }

    #[test]
    fn obsy_local_defaults_to_redb() {
        assert_eq!(
            default_kind(PackageId::Obsy, PersistenceMode::Local),
            Some(BackendKind::Redb)
        );
    }

    #[test]
    fn obsy_distributed_defaults_to_greptimedb() {
        assert_eq!(
            default_kind(PackageId::Obsy, PersistenceMode::Distributed),
            Some(BackendKind::Greptimedb)
        );
    }

    #[test]
    fn disc_distributed_defaults_to_tikv() {
        assert_eq!(
            default_kind(PackageId::Disc, PersistenceMode::Distributed),
            Some(BackendKind::Tikv)
        );
    }

    #[test]
    fn prot_distributed_defaults_to_s3() {
        assert_eq!(
            default_kind(PackageId::Prot, PersistenceMode::Distributed),
            Some(BackendKind::S3)
        );
    }

    #[test]
    fn fndn_local_defaults_to_redb() {
        assert_eq!(
            default_kind(PackageId::Fndn, PersistenceMode::Local),
            Some(BackendKind::Redb)
        );
    }

    #[test]
    fn every_stateful_package_has_a_default_for_every_mode() {
        for p in PackageId::all() {
            if !p.has_persistent_state() { continue; }
            for m in PersistenceMode::all() {
                assert!(default_kind(p, m).is_some(),
                    "expected default for {p:?} mode={m:?}");
            }
        }
    }

    #[test]
    fn backend_kind_round_trips() {
        let b = Backend::Postgres { url: "postgresql://localhost/test".into() };
        assert_eq!(b.kind(), BackendKind::Postgres);
        let json = serde_json::to_string(&b).unwrap();
        let back: Backend = serde_json::from_str(&json).unwrap();
        assert_eq!(b, back);
    }

    #[test]
    fn config_round_trips_through_toml() {
        let cfg_text = r#"
mode = "distributed"

[backend]
kind = "tikv"
pd_endpoints = ["pd-0:2379", "pd-1:2379", "pd-2:2379"]
"#;
        let cfg: PersistenceConfig = toml::from_str(cfg_text).unwrap();
        assert_eq!(cfg.mode, PersistenceMode::Distributed);
        match cfg.backend {
            Some(Backend::Tikv { ref pd_endpoints }) => {
                assert_eq!(pd_endpoints.len(), 3);
                assert_eq!(pd_endpoints[0], "pd-0:2379");
            }
            other => panic!("expected Tikv backend, got {other:?}"),
        }
    }

    #[test]
    fn config_with_no_backend_override_round_trips() {
        let cfg_text = r#"mode = "local""#;
        let cfg: PersistenceConfig = toml::from_str(cfg_text).unwrap();
        assert_eq!(cfg.mode, PersistenceMode::Local);
        assert!(cfg.backend.is_none());
    }
}
