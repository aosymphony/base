# persistence

The persistence vocabulary: the types with which a program says where its persistent state lives.

The reference for the backends is [`fndn/docs/persistence.md`](../../../fndn/docs/persistence.md). A `[persistence]` configuration block names a deployment mode (`local`, `in_memory`, `distributed`, `clustered`); the crate gives the default backend of a package in that mode, and the operator may name another one.

## Public API

- `PersistenceMode` — the four deployment modes
- `PackageId` — the 14 packages the defaults table knows
- `BackendKind` — the backend kinds, without parameters; a kind in this list is a word of the vocabulary, not a promise that a driver exists
- `Backend` — the backend value with the parameters of its kind (paths, URLs), read and written by serde
- `PersistenceConfig` — the `[persistence]` block
- `default_kind(package, mode) -> Option<BackendKind>` — the default per package and mode; `None` for a package without persistent state
- `paths` — the places of an installation: configuration under `$AO_HOME/config/<package>/`, state under `$AO_DATA/state/<package>/`
- `factory` — the trait `BackendFactory` a driver implements to build its backend from a `Backend` value, and `NoopFactory` for tests

## Who uses it

- `stor-read` (this repository) implements `BackendFactory` for the storages it opens.
- `extr` reads its `[persistence]` block with it.

## What this crate is not

- Not a driver: `Backend::Postgres` is a configuration value; the program that uses it opens the connection.
- Not a migration layer: a change of a schema or a format belongs to the family that owns the data.

## Tests

```
cargo test -p persistence
```

The tests cover the serde round trips, the defaults table, the modes and kinds, the paths, the factory and the reading of a TOML block.
