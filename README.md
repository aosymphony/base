# ao-base — the AO runtime substrate (the floor)

**Provides the shared runtime plumbing every AO product binary links
against.** Eleven library crates supply the cross-cutting machinery a
product CLI needs: kubectl-style command nesting and structured errors
(`cli-common`), profiles with layered configuration and indirect secrets
(`profile`), the persistence vocabulary (`persistence`), the
vendor/engine/variant capability registry (`registry`), the fleet's
identifiers (`ids`), content addressing (`content`) and the storage seam —
locators and S3 dialect profiles (`stor`), filesystem flavors (`stor-ioc`),
the `Storage` trait with its POSIX, S3, Azure Blob, GCS and in-memory
backends (`stor-read`), retention (`stor-retention`) and tape
(`stor-tape`). This is one of the two AO polyrepo floors (the other is
`ao-pkmg`). The `aoex` umbrella **executor** that fronts the products
lives in its own repo, **`ao-aoex`**; `ao-base` is a pure library.

> **substrate · embedded** · surfaces: **library**

## Surfaces

- **Library** — depend on the `base-*` crates (and `stor-ioc`), listed
  in [Layout](#layout). These are the substrate every product CLI and
  service builds on. (The `aoex` executor that consumes `base-cli-common`
  lives in [`ao-aoex`](../aoex).)

## Layout

```
ao-base/
├── lib/cli-common/      base-cli-common — kubectl-style nesting, --elapsed,
│                         agent mode, machine-readable help, deep links,
│                         registry arguments, structured errors
├── lib/content/         base-content — content keys (BLAKE3, SHA-2),
│                         sharded content paths, binary delta codec
├── lib/ids/             base-ids — PackageId, ContainerId, RunId, … as names
├── lib/persistence/     base-persistence — PersistenceMode, BackendKind,
│                         PersistenceConfig, the BackendFactory trait
├── lib/profile/         base-profile — profiles.yaml, active profile,
│                         layered fields with provenance, secrets by
│                         reference (env, OS keyring, OpenBao)
├── lib/registry/        base-registry — per-deployment vendor/engine/variant
│                         catalogue + capability flags
├── lib/stor/            base-stor — StorageLocator, archive layout,
│                         S3 dialect profiles
├── lib/stor-ioc/        stor-ioc — filesystem flavors, I/O strategy hints
├── lib/stor-read/       base-stor-read — the Storage trait (byte buffers,
│                         streams, async front), POSIX, S3, Azure Blob, GCS,
│                         in-memory; the factory from a persistence value or
│                         URL; envelope encryption and S3 SSE; the
│                         observation layer (spans, Prometheus metrics)
├── lib/stor-retention/  base-stor-retention — retention policy re-exports
├── lib/stor-tape/       base-stor-tape — LTFS volumes with an mtx changer,
│                         raw st(4) tape with libraries, pools and a catalog,
│                         LTO hardware encryption keys
├── scripts/             live-run.sh — recorded runs against real stores
├── Makefile             build / test / doc / fmt / clippy
└── Cargo.toml           workspace
```

Layout follows [`../ao/LAYOUT-conventions.md`](../ao/LAYOUT-conventions.md)
(a Library: no `cli/`, `deploy/`, or man pages).

| Crate | Role |
|---|---|
| `base-cli-common` | shared CLI helpers: command nesting, timing, agent mode, machine-readable help, deep links, errors |
| `base-content` | content keys with a selectable hash, sharded content paths, binary delta codec |
| `base-ids` | the fleet's identifiers as pure names |
| `base-persistence` | the persistence vocabulary: deployment mode, backend kind, config, factory trait |
| `base-profile` | profiles, layered configuration per field with provenance, secrets by reference (env, OS keyring, OpenBao) |
| `base-registry` | vendor/engine/variant registry + capability flags |
| `base-stor` | where a set lives (POSIX or object store), archive layout, S3 dialect profiles |
| `stor-ioc` | filesystem-flavor and I/O-strategy hint types |
| `base-stor-read` | the `Storage` trait and its backends (POSIX, S3, Azure Blob, GCS, in-memory), streaming and async I/O, the factory, encryption at rest, metrics and tracing |
| `base-stor-retention` | retention policy over the storage substrate |
| `base-stor-tape` | tape: LTFS with a changer, raw `st(4)` with libraries, pools and a catalog, LTO hardware encryption keys |

The `fndn/` + `walkers/` domain layer lives in **ao-fndn**, the
migration IR family in **ao-irpr**, and the per-product vocabulary in
**ao-onto**; the PKGM archive format lives in **ao-pkgm** (the other
floor). `ao-base` is purely the runtime substrate.

## Dependencies / Dependents

This repo (a library repo — no family CLI) sits in two dependency
graphs. Edge convention in both: an edge points dependency →
dependent, so dependencies are in-neighbours and dependents
out-neighbours.

**The Rust graph** — repos (families) importing each other's crates by
git tag:

- **rust-dependencies:** `ao-fndn` for its open leaf crates only
  (`fndn-prim`: places, secret references, SigV4; `fndn-source-access`) —
  `ao-base` is an L0 floor of the AO polyrepo; otherwise every crate
  depends on sibling `base-*` crates and crates.io.
- **rust-dependents:** the family executor `ao-aoex` (for
  `base-cli-common`), `ao-pkgm` (the package format, the other floor),
  and the products that build their CLIs on the substrate — `ao-wfen`,
  `ao-mftr`, `ao-obsv`, `ao-micv`, `ao-trfm`, `ao-emit`, `ao-extr`,
  `ao-disc`, `ao-prot`, `ao-migr`.

Not part of the workflow graph — a library repo integrates through the
Rust graph only.

## Build / test

```sh
cargo build --workspace
cargo test  --workspace
```

## Polyrepo integration

HOW the Rust graph above is wired mechanically: `ao-base` depends on
the open fndn leaf crates only — it's a polyrepo floor (see
`../ao/REPOSITORY-MODEL.md`). Downstream repos depend on it by git tag from
`github.com/bs2910/ao-*`, so a fresh standalone clone builds by fetching
its siblings; for local co-development a gitignored `.cargo/config.toml`
`[patch]` override (generated by `ao/scripts/build/cohort-convert-to-patch.py`) redirects
those deps at the working sibling checkouts. Build/test every repo with
`ao/fleet/build-all.sh`. Every crate inherits `version` / `edition` /
`rust-version` / `license` / `authors` from `[workspace.package]` in the
root `Cargo.toml`.

## Diagrams

- Every picture below is generated by `aoex diag` from a source AO holds — never drawn by hand; `aoex diag export --docs` on this page redraws them, and the fleet gate check-doc-diagrams fails on a stale one.
- The terms: a DAG (directed acyclic graph) has arrows one way and no path that comes back — a card, a build order, a chain; a DG (directed graph) may have one — the families' needs, a network, a state machine.

- As a UML component: what it uses, what uses it, the daemons it ships.

<!-- diag:view uml_component_base -->
![UML: base — components](docs/diagrams/types/uml_component_base.svg)
