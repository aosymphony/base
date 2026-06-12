# persistence

Uniform configurable persistence layer — type vocabulary every AO platform product and utility uses to configure where its persistent state lives.

This crate is the **skeleton** behind the directive captured in
[`crates/fndn/docs/base-persistence.md`](../../ao-fndn/docs/fndn-persistence.md): every product / utility ships a `[persistence]` config block with mode-aware defaults; operators choose a deployment mode (`local`, `in_memory`, `distributed`, `clustered`) and the platform applies the right per-package default backend for that mode.

## Public API

- `PersistenceMode` — the four canonical deployment modes
- `PackageId` — the workspace's 14 packages enumerated
- `BackendKind` — every supported backend kind, parameter-free (16 kinds)
- `Backend` — full backend value with kind-specific params (paths, URLs, etc.), serde-friendly
- `PersistenceConfig` — the `[persistence]` config block products consume
- `default_kind(package, mode) -> Option<BackendKind>` — per-package per-mode defaults factory

## What this crate is NOT

- Not the actual backend driver code. `Backend::Postgres` here is a config value — the consuming product's wiring uses sqlx (or whatever) to actually connect.
- Not the path / URL resolver. `BackendKind::File` says "use a file" without specifying which file; consuming products apply XDG resolution / their own conventions.
- Not the migration layer. Schema migrations / format evolution are per-product concerns.

## Pending follow-up arcs

- Per-product wire-up: replace existing ad-hoc config structs with this crate's `PersistenceConfig`.
- Per-backend driver factories: a `BackendFactory` trait that each driver crate (kv-embedded, kv-tikv, wfen-persist's PostgresBackend, etc.) implements.
- XDG-aware path-resolution helpers for path-bearing variants.

## Tests

```
cargo test -p persistence
```

16 tests cover serde round-trips, the defaults table, mode/backend kind invariants, and TOML config parsing.
