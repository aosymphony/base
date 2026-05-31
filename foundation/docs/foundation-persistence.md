# AO Platform Persistence Reference

This document is the cross-cutting reference for the AO platform's persistence layer. Every product (`dsc`, `mft`, `mig`, `obs`, `pct`, `wge`) and utility (`aip`, `emit`, `etr`, `exec`, `foundation`, `objstor`, `orc`, `snap`) ships a uniform configurable persistence layer. Operators choose a deployment **mode** in config; the platform applies the right per-package default backend for that mode. This document is the catalogue of supported modes, the catalogue of supported backends, and the operator-actionable "which backend should I pick" guidance that the per-package architecture docs cross-reference.

## 1. Deployment modes

The four canonical modes are encoded in the `[persistence] mode` config field. Every package supports all four, though the *defaults* and *what's actually persisted* differ per package.

| Mode | When to pick | Durability | Concurrency | Operational footprint |
|---|---|---|---|---|
| **local** | Dev workstations, single-node deployments, sovereignty-first installs that explicitly don't want a network-attached database. | On-disk, single-node fsync semantics. Loss = local disk loss. | Single writer (file lock) or RwLock-protected in-process. | One file or directory per package. No DB to operate. |
| **in_memory** | Tests, demos, ephemeral runs (CI smoke tests, transient agent invocations). | None — process exit drops state. | RwLock-protected. | Zero. |
| **distributed** | Multi-tenant production deployments where a network DB is acceptable but HA isn't required (or HA is provided externally by the DB). | On-disk at the network DB; per-DB durability semantics (Postgres WAL, MariaDB binlog, etc.). | DB's transaction model (Postgres MVCC, etc.). | One networked DB instance to operate. |
| **clustered** | Mission-critical production with HA SLAs, large-scale multi-region, regulated deployments where quorum-based consistency is contractually required. | Quorum-replicated (Raft, Galera synchronous replication, Postgres streaming replication, etc.). | Cluster-managed; quorum required for writes. | Multi-node cluster + ops complexity (membership changes, monitoring, failover testing). |

**Mode is not the same as backend.** Mode is the *intent*; backend is the *implementation*. `mode = "distributed"` for the `wge` product defaults to Postgres but operators can override `backend = "tikv"` if they're already standardised on TiKV. The defaults table in each package's `<package>-architecture.md` lists the per-mode picks.

## 2. Backend catalogue

Each backend below is a supported persistence option somewhere in the platform. Per-package architecture docs say which backends each mode admits for that package.

### 2.1 File-backed (local-mode primary)

#### File JSON / YAML

A single file per logical store, atomic-rename-replaced on save.

- **Used by:** `wge-persist` JSON snapshot, `mig` plan store, `pct` policy store, `dsc` asset store.
- **Latency profile:** Sub-millisecond reads from in-memory cache; write latency dominated by fsync (1-10 ms on typical SSDs, 50+ ms on rotational disks).
- **Durability:** atomic rename guarantees you never see a half-written file; on host crash you see either the prior or the new state, never a torn write.
- **Scaling:** Bounded by single-file size — fine for KB-to-MB stores, problematic past ~100 MB (every save rewrites the whole file).
- **Operational:** None. The file lives at an XDG path (`$XDG_CONFIG_HOME/aomation/<product>/...`) by default. Backups are `cp` or `rsync`.
- **Sovereignty:** Maximum — bytes never leave the operator's host.
- **When to pick:** local-mode default for stores measured in KB to low MB. Operator workstation. Single-tenant CLI-only deployments.

#### SQLite

Embedded SQL database, single file.

- **Used by:** AIP package internal `metadata.db` (intrinsic to the AIP container format), pct chain index.
- **Latency profile:** Sub-millisecond for indexed reads; writes go through fsync per transaction commit (1-10 ms).
- **Durability:** WAL mode + fsync gives crash-consistent commits.
- **Scaling:** Single-writer (multi-reader) by design. Excellent up to ~100 GB databases on a single host. No horizontal scaling.
- **Operational:** None. The DB is a file you back up with `cp` while the process is paused or via `sqlite3 .backup`.
- **Sovereignty:** Maximum.
- **When to pick:** structured queries needed (joins, indexed range scans), single-writer fine, want zero deployment overhead. AIP packages use it because the OAIS standard expects a structured catalog.

#### redb

Embedded Rust-native KV store (B-tree, MVCC, single-process).

- **Used by:** `foundation/kv/embedded`, `obs` manifest catalog, `mft` partner / token-revocation column families.
- **Latency profile:** Microseconds for point lookups, sub-millisecond writes (with fsync on commit).
- **Durability:** MVCC + write-ahead approach gives crash safety; commits are durable on fsync.
- **Scaling:** Single-process, single-writer. Multi-reader from same process via MVCC. Hundreds of GB feasible per host.
- **Operational:** None. File lives at the configured path.
- **Sovereignty:** Maximum.
- **When to pick:** the workspace's default local-mode KV. Want a typed Rust API rather than SQL. Heavy small-write workloads (audit chains, event streams, partner-state CFs).

#### RocksDB

Embedded LSM-tree KV store.

- **Used by:** future `wge-persist` backend (currently `NotYetWired`).
- **Latency profile:** Optimised for high write throughput (LSM trees absorb sequential writes excellently); read amplification depends on level configuration.
- **Durability:** WAL + memtable + SST flush; crash recovery from WAL.
- **Scaling:** Single-process. Excellent at terabyte scale on a single host. Compaction tuning matters at high write volumes.
- **Operational:** Tuning required for write-heavy workloads (compaction strategy, bloom filters, block cache size). Otherwise transparent.
- **Sovereignty:** Maximum.
- **When to pick:** high-throughput append-heavy local-mode stores (audit logs at scale, observability hot tier on a single node, run-history streams). Pick over redb when write rate exceeds redb's B-tree comfort zone.

### 2.2 Networked SQL (distributed-mode primary)

#### PostgreSQL

The platform's "distributed-mode default" SQL backend.

- **Used by:** `wge-daemon` Postgres backend (Phase 1 wired, Phase 2 pending sqlx integration); future per-product KV-backed stores.
- **Latency profile:** Network-bound. 1-5 ms for indexed reads on a LAN; write commits gated on WAL fsync at the server.
- **Durability:** WAL with fsync; synchronous commit modes available; streaming replication for HA.
- **Scaling:** Vertical scaling is excellent (single instance handles many TB); horizontal scaling is read-only via replicas. Write scaling requires sharding (Citus, etc.) which AO doesn't bundle.
- **Operational:** Mature. Every cloud has a managed offering (RDS Postgres, Cloud SQL, Azure Database for PostgreSQL). Self-hosted needs backups, replication, monitoring.
- **Sovereignty:** Self-hostable; cloud-managed options also available for sites that accept that.
- **When to pick:** distributed-mode default. SQL ergonomics needed. Mature ops story is a hard requirement.

#### MySQL

Network SQL alternative.

- **Used by:** future `wge-persist` backend (currently `NotYetWired`).
- **Latency profile:** Comparable to Postgres for most workloads.
- **Durability:** binlog + InnoDB redo log; durable on commit with `innodb_flush_log_at_trx_commit=1`.
- **Scaling:** Vertical excellent; horizontal via primary/replica or Galera (see below).
- **Operational:** Mature. Broad cloud-managed offering set (Aurora MySQL, RDS, Cloud SQL, Azure Database).
- **Sovereignty:** Same as Postgres.
- **When to pick:** sites already standardised on MySQL. Aurora deployments where Aurora MySQL's compatibility layer + auto-scaling read replicas are valuable.

#### MariaDB

MySQL fork; protocol-compatible drop-in for most workloads.

- **Used by:** future `wge-persist` backend (currently `NotYetWired`).
- **Latency profile:** Comparable to MySQL.
- **Durability:** Comparable to MySQL.
- **Scaling:** Vertical comparable to MySQL; horizontal via Galera (next entry).
- **Operational:** Comparable to MySQL. Often the choice in EU sovereignty contexts because the project is community-governed (vs. Oracle ownership of MySQL trunk).
- **Sovereignty:** Maximum among networked SQL — community-governed, AGPL/GPL options available.
- **When to pick:** sovereignty-conscious deployments where Postgres isn't preferred and Oracle-owned MySQL isn't acceptable.

#### MariaDB Galera

Synchronous multi-master MariaDB cluster.

- **Used by:** future `wge-persist` clustered-mode option.
- **Latency profile:** Write latency increases with cluster size and inter-node RTT (synchronous certification on every write). Reads are local-node-fast.
- **Durability:** Synchronous quorum — committed writes are durable on quorum-confirmation.
- **Scaling:** Read scaling is excellent (any node serves reads). Write scaling is bounded — synchronous replication caps practical write rate around the slowest node's capacity.
- **Operational:** Multi-master means no failover ceremony — any node accepts writes — but split-brain prevention requires a quorum (typically 3+ nodes, ideally with a witness in a third location).
- **Sovereignty:** Same as MariaDB.
- **When to pick:** clustered-mode where transparent multi-master is desirable and the workload is read-heavy or moderate-write. Avoid for very write-intensive workloads.

### 2.3 Networked KV (distributed / clustered)

#### TiKV

Distributed transactional KV, Raft-based, horizontally scalable.

- **Used by:** `foundation/kv/tikv`; planned for products' distributed-mode KV-backed stores (mft partner state, mig plan store, dsc asset store, etc.).
- **Latency profile:** Single-digit ms for point lookups on a healthy cluster; transactions cross multiple Raft groups on multi-region writes.
- **Durability:** Raft quorum; configurable replication factor.
- **Scaling:** Designed for horizontal scaling — add nodes, ranges auto-rebalance. Multi-region with placement rules.
- **Operational:** TiUP / Operator handles bootstrap, scaling, rolling upgrades. Rich observability story.
- **Sovereignty:** Apache 2.0; self-hostable; managed options (TiDB Cloud) also available.
- **When to pick:** clustered-mode KV. Multi-region. Workloads that outgrow single-Postgres write scaling. Operators who want a KV API rather than SQL.

### 2.4 Object stores (warm / cold tiers, AIP storage)

#### SeaweedFS

Content-addressed distributed object store, master + volume server architecture.

- **Used by:** `obs` warm-raw + cold tiers (with Iceberg + DataFusion); `dsc` asset graph backend (default); generally the platform's "we don't want MinIO AGPL" choice.
- **Latency profile:** Sub-100 ms for typical object writes; reads cache-friendly.
- **Durability:** Replication or erasure coding (configurable).
- **Scaling:** Horizontal — add volume servers. Filer layer separates metadata from data; metadata can sit on different backend (Postgres, redis, etcd).
- **Operational:** Lightweight compared to Ceph; runs as a single binary in dev, scales out with explicit volume server placement.
- **Sovereignty:** Apache 2.0 (no AGPL contamination — distinct from MinIO's licensing).
- **When to pick:** warm/cold tier object storage, asset-graph object storage, large-blob AIP package storage. Distributed-mode and clustered-mode default.

#### ArangoDB

Native multi-model graph + document database.

- **Used by:** `dsc` asset graph backend (alternative to SeaweedFS for sites already standardised on ArangoDB).
- **Latency profile:** Native graph traversals are fast (no SQL recursive-CTE overhead); single-server reads sub-ms on hot data.
- **Durability:** WAL-based; cluster mode adds Raft for the agency.
- **Scaling:** Cluster mode shards collections across DB-Servers; smart-graph features for pre-sharded graph workloads.
- **Operational:** Standalone or cluster. Web UI included. Backups via `arangodump`.
- **Sovereignty:** Source available (Business Source License) — verify license fit per deployment.
- **When to pick:** asset-graph backend when the operator already runs ArangoDB elsewhere and wants a single graph DB across systems.

#### S3-compatible cloud object stores (AWS S3, Azure Blob, GCS via S3 gateway)

External object storage.

- **Used by:** `pct` distributed-mode AIP storage; `objstor` walker + uploader.
- **Latency profile:** Network-bound (10-100 ms typical for uploads). PUT-then-overwrite consistency is strong on S3 (since 2020), Azure Blob, GCS.
- **Durability:** Provider-managed; eleven 9s for S3 Standard, comparable for Azure / GCS.
- **Scaling:** Effectively infinite; provider-managed.
- **Operational:** Bucket policies, lifecycle rules, cross-region replication — provider-managed.
- **Sovereignty:** Depends on provider + region. EU operators often pair with sovereignty-aware regions or use SeaweedFS instead.
- **When to pick:** distributed-mode AIP storage when the operator is already on AWS/Azure/GCP and OK with provider-managed storage. AO's `aip` containers are storage-agnostic via the `Storage` trait — swapping POSIX → S3 is config-only.

### 2.5 Specialised stores

#### GreptimeDB

Time-series / observability database. Columnar; designed for metrics + logs + traces.

- **Used by:** `obs` hot tier + warm rollup tier (the time-series engine — there's no current alternative for this role).
- **Latency profile:** Sub-second for point queries on hot data; range scans optimised by columnar layout.
- **Durability:** WAL; cluster mode adds replication.
- **Scaling:** Designed for horizontal scaling out of the box; cluster mode shards data by time + tag.
- **Operational:** Single binary in dev; cluster mode for production. Operator integrates via OTLP / Prometheus remote-write / direct SQL.
- **Sovereignty:** Apache 2.0.
- **When to pick:** any time-series workload — metrics, logs, traces. Currently the only choice for `obs`'s hot path; alternative engines aren't wired today.

#### Apache Iceberg + DataFusion

Table format + query engine over object storage.

- **Used by:** `obs` warm-raw tier (analytical scans of cold-but-queryable data over SeaweedFS) and `pct` warm catalog scans.
- **Latency profile:** Tens-of-seconds to minutes for analytical scans of TB-scale partitions; fast for pruned scans on partition keys.
- **Durability:** Inherits from underlying object store (SeaweedFS or S3).
- **Scaling:** Effectively infinite — compute (DataFusion workers) scales independently of storage.
- **Operational:** Stateless query workers; metadata (Iceberg catalogs) lives separately (often Postgres or Hive Metastore).
- **Sovereignty:** Both Apache 2.0; open table format, no vendor lock.
- **When to pick:** warm-raw analytical query layer. Long-retention observability data where you want SQL access without paying for a hot DB to hold it.

## 3. Per-mode default cheat-sheet

Each package's `<package>-architecture.md` has its own definitive defaults table; this is a cross-product summary for orientation.

| Package | local default | in_memory | distributed default | clustered default |
|---|---|---|---|---|
| `dsc` | file YAML + JSON | RwLock | TiKV (KV) + SeaweedFS (graph) | TiKV cluster + SeaweedFS replicated; ArangoDB alternative for graph |
| `mft` | redb | RwLock | TiKV | TiKV cluster |
| `mig` | file YAML | RwLock | TiKV | TiKV cluster |
| `obs` | redb (catalog) + GreptimeDB single | RwLock | GreptimeDB single + SeaweedFS warm + redb catalog | GreptimeDB cluster + SeaweedFS replicated + TiKV catalog |
| `pct` | local FS storage-dir | tmpfs / RwLock | S3-compatible / Azure Blob (AIP storage) | replicated object store |
| `wge` | file (JSON snapshot) | RwLock\<HashMap\> | Postgres | Postgres + Raft (or MariaDB Galera) |
| `aip` | POSIX storage | in-memory `Storage` impl | S3 / Azure Blob | replicated object store |
| `etr` | local FS output | tmpfs | piped to AIP-on-cloud | piped to replicated AIP |
| `foundation/kv` | redb embedded | RwLock | TiKV single | TiKV cluster |
| `snap` | n/a (vendor-managed snapshots) | n/a | n/a | n/a |
| `emit` / `exec` / `objstor` / `orc` | n/a (no persistent state of their own) | n/a | n/a | n/a |

## 4. Backend trade-off summary (operator decision support)

When picking a backend for a given package + mode, weigh these axes:

| Axis | file (JSON/YAML) | redb | SQLite | RocksDB | Postgres | MariaDB | TiKV | SeaweedFS | ArangoDB | GreptimeDB |
|---|---|---|---|---|---|---|---|---|---|---|
| Latency (point lookup) | sub-ms (cached) | µs | sub-ms | sub-ms | 1-5 ms | 1-5 ms | 1-10 ms | network | sub-ms | sub-second |
| Write throughput | low | medium | medium | very high | medium-high | medium-high | high | high | medium-high | very high (TS) |
| Durability | fsync | fsync | WAL+fsync | WAL+fsync | WAL | binlog+redo | Raft quorum | replication / EC | WAL / Raft | WAL / replication |
| Scaling | bounded by file size | single-host TB | single-writer | single-host TB+ | vertical excellent, horizontal RO | vertical + Galera | horizontal | horizontal | horizontal cluster | horizontal cluster |
| Operational footprint | none | none | none | tuning at scale | mature, broadly known | mature, sovereignty-friendly | TiUP / Operator | self-managed or managed | standalone or cluster | single binary or cluster |
| Sovereignty | maximum | maximum | maximum | maximum | self-hosted or managed | community-governed | Apache 2.0 | Apache 2.0 (no AGPL) | BSL — verify | Apache 2.0 |

## 5. Configuration shape (proposed)

The unified config shape every package consumes from `base/persistence`:

```toml
[persistence]
mode = "local"   # local | in_memory | distributed | clustered

# Optional override of the per-mode default backend.
# When omitted, each package picks its own default per the
# cheat-sheet above.

[persistence.backend]
kind = "postgres"
url  = "postgresql://ao_admin@db.example.de:5432/ao"
# kind-specific extras live here (sslmode, pool size, etc.)
```

Operators set this once at the platform level, products inherit unless they override. A `crates/base/persistence/` crate exposes `PersistenceMode` + `PersistenceConfig` + per-package `default_for(package, mode)` factory.

This crate is **pending implementation** as of 2026-05-08; the doc shape and per-package defaults catalogued above are what the implementation will satisfy.

## Cross-references

- Per-product persistence sections: `crates/<package>/docs/<package>-architecture.md` § Persistence
- Workspace layout + product/utility taxonomy: `crates/foundation/docs/foundation-master.md`
- Foundation-level shared infrastructure: `crates/foundation/docs/foundation-architecture.md`
