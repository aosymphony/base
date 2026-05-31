# asset

**AO Platform asset engine** — content-addressed, cross-fabric asset graph
with provenance tracking. The foundation layer that the dsc product writes
into and the orc/pct products read from.

## What this crate is

`asset` is the canonical asset model and store for the AO Platform.
It answers three questions any IT-management substrate has to answer:

1. **What did we find?** — entity model with four core categories
   (Compute, Storage, Network, Data) and concrete subtypes per category
2. **How do we know it's the same thing?** — content-addressed identity
   keyed off MAC, IP, FQDN, WWN, GUID, cloud URN, K8s ref, or composite
3. **Who saw it, when, and how confident are they?** — full provenance
   record on every asset *and* every relationship, so cross-fabric
   correlation can reconcile sightings without losing history

The store sits behind a trait so the in-memory backend used here can be
swapped for RocksDB later without an API break.

## Architecture

### Content-addressed AssetIds

Every asset has a deterministic 32-byte `AssetId` derived as
`blake3(canonical(IdentityKey))`. Two `IdentityKey` values that
canonicalize to the same bytes — same MAC in upper- vs lower-case, FQDN
with vs without trailing dot, composite key with members in different
order — produce the *same* `AssetId`. Independent discovery runs converge
on the same identifier for the same physical thing without coordination.

```rust
let key = IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() };
let id  = key.asset_id();
// `id` is stable across processes, hosts, and discovery runs
```

### Cross-fabric identity

The `IdentityKey` enum models the full set of globally-unique cross-fabric
identifiers from the dsc architecture paper:

| Variant         | Source                                  |
|-----------------|-----------------------------------------|
| `Mac`           | IEEE 802 MAC address                    |
| `Ip` (v4 / v6)  | Network layer                           |
| `Fqdn`          | DNS                                     |
| `Wwn`           | Fibre Channel                           |
| `Guid`          | InfiniBand                              |
| `CloudResource` | AWS ARN, GCP resource name, Azure ID    |
| `K8sRef`        | Kubernetes namespace/kind/name          |
| `HostPath`      | Host-qualified filesystem path          |
| `Composite`     | Multi-identity fusion (post-merge)      |
| `Opaque`        | Escape hatch for user-defined keys      |

### Four core entity categories

```rust
pub enum AssetKind {
    Compute(ComputeKind),  // PhysicalHost | VirtualMachine | Container | Pod | HpcNode | CloudInstance
    Storage(StorageKind),  // Disk | Lun | Volume | Filesystem | Share | Bucket | Array
    Network(NetworkKind),  // Switch | Router | Firewall | LoadBalancer | Vlan | Subnet | Interface | IbPort | FcPort
    Data(DataKind),        // Database | Table | Schema | Queue | Dataset | CatalogEntry
    Other { category: String, kind: String },  // escape hatch for Identity / Application / Observability
}
```

Each category has typed metadata (`ComputeMeta`, `StorageMeta`,
`NetworkMeta`, `DataMeta`) covering the per-kind facts discover wants
to record.

### Per-sighting provenance

Every `Asset` carries a `Vec<ProvenanceRecord>`. Each record is one
sighting:

```rust
pub struct ProvenanceRecord {
    pub observed_at: DateTime<Utc>,
    pub source:      DiscoverySource,  // ActiveScan | Snmp | Agent | CloudApi | …
    pub fabric:      Fabric,           // EthernetL2 | IpL3 | FibreChannel | …
    pub confidence:  f32,              // 0.0 – 1.0
    pub observer_id: String,
    pub note:        Option<String>,
}
```

When discover finds the same physical thing on two different fabrics,
both sightings get appended — the asset's history is preserved rather
than overwritten. This is load-bearing for the discover engine: without
per-sighting provenance, merge-on-identity becomes last-writer-wins.

### Typed relationships

```rust
pub enum RelationshipKind {
    ConnectedTo, HostedOn, DependsOn, PartOf,
    ReplicaOf, BelongsTo, Accesses, PeerOf,
}
```

Edges carry their own provenance and are deduplicated by `(from, to, kind)`.

### Pluggable storage

```rust
pub trait AssetStore: Send + Sync {
    fn put_asset(&self, asset: Asset) -> AssetResult<()>;
    fn get_asset(&self, id: &AssetId) -> AssetResult<Option<Asset>>;
    fn delete_asset(&self, id: &AssetId) -> AssetResult<bool>;
    fn asset_by_identity(&self, key: &IdentityKey) -> AssetResult<Option<Asset>>;
    fn put_relationship(&self, rel: Relationship) -> AssetResult<()>;
    fn relationships_from(&self, id: &AssetId) -> AssetResult<Vec<Relationship>>;
    fn relationships_to(&self, id: &AssetId) -> AssetResult<Vec<Relationship>>;
    fn query(&self, q: &AssetQuery) -> AssetResult<Vec<Asset>>;
    fn traverse(&self, q: &TraversalQuery) -> AssetResult<Vec<Asset>>;
    fn merge_identities(&self, primary: &AssetId, secondary: &AssetId) -> AssetResult<Asset>;
    fn stats(&self) -> AssetResult<StoreStats>;
    /* … */
}
```

This crate ships `InMemoryStore` (HashMap-backed, primary impl). A
`RocksDbStore` will slot in behind the same trait without an API break,
once the workspace toolchain catches up to Rust 1.94.1.

## Build

```bash
cargo build -p asset
cargo test  -p asset
```

## Test status

```
$ cargo test -p asset
running 28 tests (lib)
test result: ok. 28 passed; 0 failed

running 6 tests (integration)
test result: ok. 6 passed; 0 failed

running 1 doc-test
test result: ok. 1 passed; 0 failed

Total: 35 tests, 35 passing
```

The integration test `tests/integration.rs` builds a six-asset
datacenter topology (two hosts, switch, router, storage array,
database), exercises the full CRUD/query surface, runs identity merge,
traverses the graph, and round-trips through MessagePack.

## CLI usage

```bash
# Run the built-in demo
asset demo

# Show storage statistics
asset stats

# List assets, filtered by category
asset list --category compute
asset list --name web

# Look up an asset by identity key
asset lookup mac "00:1b:21:3c:4d:5e"
asset lookup fqdn web-01.example.com
asset lookup wwn "50:06:01:60:c0:20:12:34"

# Show relationships for an asset
asset edges mac "00:1b:21:3c:4d:5e" --direction out
asset edges mac "00:1b:21:3c:4d:5e" --direction both

# N-hop graph traversal
asset traverse mac "00:1b:21:3c:4d:5e" --depth 3

# Demonstrate identity merge (same host found via MAC and via FQDN)
asset merge
```

The `merge` subcommand is the most interesting: it shows the same
physical host being discovered twice via different identities, then
merged into one logical asset with both sightings preserved. This is
the cross-fabric correlation pattern that the discover engine relies on.

## Where this fits in the platform

```
                        ┌─────────────────┐
                        │     asset       │ ← you are here
                        │  (this crate)   │
                        └────────┬────────┘
                                 │
                  ┌──────────────┴──────────────┐
                  │                             │
                  ▼                             ▼
          ┌─────────────────┐        ┌─────────────────┐
          │   dsc product   │        │ orc + pct       │
          │ writes assets   │        │ read assets     │
          └─────────────────┘        └─────────────────┘
```

The dsc product implements per-fabric scanners that emit `Asset`
records into an `AssetStore`. The orc + pct products consume the
graph: orc plans cross-fabric workflows over the asset graph; pct
plans backup, restore, and recovery operations against assets that
appear in scope.

## What's deliberately not in this version

- **RocksDB backend** — trait-compatible stub only; the real impl is a
  follow-up once the sandbox has Rust 1.94.1
- **GreptimeDB time-series layer** — that's `ao-observe`'s territory
- **PostgreSQL governance/IAM layer** — separate crate
- **gRPC/REST API** — library API is the foundation; wire protocol is
  a separate concern
- **Persistence of the in-memory store** — HashMap is in-process only;
  persistence comes with RocksDB
- **Identity / Application / Observability categories** — represented
  by the `Other` escape hatch; full types are a follow-up
