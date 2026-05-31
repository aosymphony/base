# AIP Phase 1-5 Handoff Pack

This directory contains everything a fresh Claude Code session
needs to apply Phases 1-5+5b of the AO Platform restructure
to the `ao_ai.7z` workspace.

**If this is your first time here, read `START_HERE.md` first.**
That file is an ordered checklist for working through the
artifacts. The current file (`phase-handoff-readme.md`) is more
detailed reference documentation.

## Files in this pack

| File | Purpose |
|------|---------|
| `START_HERE.md` | **Read first.** Ordered checklist for Claude Code sessions. |
| `phase-handoff-readme.md` | This file. Detailed reference. |
| `../../aip/docs/aip-architecture.md` (Annex A) | The full architectural spec (~2750 lines). The source of truth for every decision. |
| `phase2_dsc_restructure.py` | Phase 2: dsc/* directory restructure script |
| `phase3_strip_ao_ai_prefix.py` | Phase 3: workspace-wide `ao-ai-` prefix removal script |
| `phase4_asset_discoverer_pattern.rs` | Phase 4: AssetDiscoverer adapter template (CIFS reference) |
| `phase5_emit_from_package_pattern.rs` | Phase 5: emit_from_package template (local-fs reference) |
| `../../dsc/docs/debt3_discoveryrun_unification.md` | Debt 3: DiscoveryRun unification plan |
| `debt4_delete_extract_layer.py` | Debt 4: delete obsolete mig/*/extract/* layer |

## Phases at a glance

| Phase | What it does | Artifact |
|-------|-------------|----------|
| 1 | Define `AssetDiscoverer` + `ContentDiscoverer` traits in `dsc-lib-core-core` | (already done in spec) |
| 2 | Restructure dsc/* into asset/ + content/ split, ~103 crate moves | `phase2_dsc_restructure.py` |
| 3 | Strip the `ao-ai-` prefix from ~46 crate names + their directories | `phase3_strip_ao_ai_prefix.py` |
| 4 | Wire each driver crate onto the canonical AssetDiscoverer/ContentDiscoverer trait via an adapter struct | `phase4_asset_discoverer_pattern.rs` |
| 5 | Migration emitters consume AIP packages instead of `Vec<EmitObject>` | `phase5_emit_from_package_pattern.rs` |
| 5b | Fix pre-existing breakage in `ao-discover-asset-storage` + the no-op `DiscoveryRun` counters | (described in spec) |

## Architectural debts (after the phases)

| Debt | What it fixes | Artifact | Status |
|------|---------------|----------|--------|
| 3 | Two `DiscoveryRun` types in `dsc-lib-core-core` | `../../dsc/docs/debt3_discoveryrun_unification.md` | One session, sandbox-verifiable |
| 4 | `mig/*/extract/*` layer is wrong-by-design under new architecture | `debt4_delete_extract_layer.py` | One session, trivially verifiable |

(Debts 1 and 2 — `ao-aip-reader` v9 manifest update and
`ao-aip-unpack` v9 metadata application — were dropped in
2026-05-25. The aip layer was reshaped on a different arc
since this handoff was written; the original debt scaffolds
no longer reflect the current architecture.)

(The earlier debt list also flagged `ao-assess-*` crate relocation
as item 5. After review, this was identified as a non-debt: the
classifiers correctly live in `crates/dsc/data/` because their
primary caller is `ao-discover-asset-db-oracle`, they share data
shapes with the discoverers, and they're conceptually a pipeline
stage within discovery. Item 5 has been struck from the debt list.)

## How to apply

### 0. Bootstrap the workspace

Standard ao_ai bootstrap:

```bash
cd /mnt/user-data/outputs
7z x ao_ai.7z -o/home/claude/ao-work
cd /home/claude/ao-work
```

Confirm it loads cleanly:

```bash
cargo metadata --no-deps --format-version 1 > /dev/null
```

### 1. Phase 1: traits

Already specified in `../../aip/docs/aip-architecture.md` (Annex A) (search for
"Canonical Discoverer trait families"). Add the trait definitions
to `crates/dsc/core/dsc-lib-core-core/src/lib.rs`. The traits are:

```rust
#[async_trait]
pub trait AssetDiscoverer: Send + Sync {
    fn name(&self) -> &'static str;
    fn supported_fabrics(&self) -> &'static [&'static str];
    async fn discover(
        &self,
        run: DiscoveryRun,
        sink: Arc<dyn Sink>,
    ) -> DiscoverResult<RunSnapshot>;
}

#[async_trait]
pub trait ContentDiscoverer: Send + Sync {
    fn name(&self) -> &'static str;
    fn supported_fabrics(&self) -> &'static [&'static str];
    async fn discover(
        &self,
        request: ContentDiscoveryRequest,
    ) -> DiscoverResult<ContentDiscoveryOutcome>;
}
```

`ContentDiscoveryRequest` carries `target_asset_id: String`,
`package_root: PathBuf`, `parent_package: Option<PackageRef>`,
`options: BTreeMap<String,String>`.

`ContentDiscoveryOutcome` carries `package_id: String`,
`package_path: PathBuf`, `bytes_written: u64`,
`files_packaged: u64`, `warnings: Vec<String>`.

Verify with:

```bash
cargo check -p dsc-lib-core-core
cargo test --lib -p dsc-lib-core-core
```

### 2. Phase 2: dsc/* restructure

```bash
python3 /mnt/user-data/outputs/phase2_dsc_restructure.py --dry-run
# inspect plan, then:
python3 /mnt/user-data/outputs/phase2_dsc_restructure.py
cargo metadata --no-deps --format-version 1 > /dev/null
cargo check -p aoctl-pct  # or any sample
```

The script is idempotent. If it reports "skip (target exists)" on
some moves, that means Phase 2 has already partly run; continue
anyway, it won't break anything.

### 3. Phase 3: prefix strip

```bash
python3 /mnt/user-data/outputs/phase3_strip_ao_ai_prefix.py --dry-run
# inspect plan, then:
python3 /mnt/user-data/outputs/phase3_strip_ao_ai_prefix.py
cargo metadata --no-deps --format-version 1 > /dev/null
```

Same idempotency: re-running is a no-op.

After Phase 3, fix any consumer Cargo.toml dep keys that the
script's regex didn't catch. The pattern to look for:

```bash
grep -rn "^ao-ai-" crates/ Cargo.toml | grep "Cargo.toml:"
```

If that command returns anything, those are stale dep keys. Edit
each by hand: `ao-ai-X = ...` → `ao-X = ...`.

### 4. Phase 4: per-driver trait wiring

Apply `phase4_asset_discoverer_pattern.rs` to each driver crate.
The file is self-documenting: it shows the CIFS adapter as the
template, with comments explaining how to adapt for other vendors.

The mechanical work per driver:

1. Add `dsc-lib-core-core` and `async-trait` to `[dependencies]`,
   `tokio` (full + macros) to `[dev-dependencies]`
2. Append the adapter struct + `impl AssetDiscoverer for ...`
   block to the bottom of the crate's `lib.rs`
3. Add one `#[tokio::test]` verifying `.name()` and
   `.supported_fabrics()`

`cargo check -p <crate>` must pass after each application.

For ContentDiscoverer (the content-side variant), the trait method
signature differs (`async fn discover(&self, request: ContentDiscoveryRequest)`)
but the pattern is identical otherwise.

### 5. Phase 5: migration emitters consume AIP packages

Apply `phase5_emit_from_package_pattern.rs` to each migration
emitter crate. The file shows the local-fs emitter as the template
and includes notes on how the pattern adapts to the other emitter
families (cifs/gpfs/lustre/nfs/object, db, storage, protect).

The mechanical work per emitter:

1. Add `ao-aip-types` and `ao-aip-unpack` to `[dependencies]`,
   `tempfile` to `[dev-dependencies]`
2. Append the `PackageEmitConfig` + `PackageEmitResult` +
   `EmitError` types and the `emit_from_package` function
3. Append the five test cases shown at the bottom of the
   pattern file

For db/storage/protect emitters, the body of `emit_from_package`
needs vendor-specific replay logic (calling RMAN, ONTAP REST,
Veeam API, etc.) instead of `ao-aip-unpack::unpack`. The
top-level shape (PackageEmitConfig in, PackageEmitResult out,
dry-run path, error mapping) stays the same.

### 6. Phase 5b: pre-existing breakage fix

Applied to `crates/dsc/asset/storage/ao-discover-asset-storage/`
and `crates/dsc/core/dsc-lib-core-core/`. Five edits, all
documented in the spec under "Phase 5b: pre-existing storage
discoverer fix":

1. `src/ontap.rs:104`: `HttpStatus::Http` → `HttpStatus::Transport`
2. `src/ontap.rs:115`: `HttpStatus::Schema` → `HttpStatus::Other`
3. `src/lib.rs:247`: `BreakerSource::Override` → `BreakerSource::ResolvedConfig`
4. `src/lib.rs:249`: `BreakerSource::Global` → `BreakerSource::ResolvedConfig`
5. `src/lib.rs:240`: drop the `record_breaker_replaced` import + call

Plus, in `crates/dsc/core/dsc-lib-core-core/src/lib.rs`, replace
the `DiscoveryRun` no-op counter stubs with real `AtomicU64`-backed
counters (full code in the spec).

Verify:

```bash
cargo test --lib -p ao-discover-asset-storage
# expect: 25 passed; 0 failed
```

## Architectural debts that remain

These are real and documented in the spec; none block the phases
from being applied. Tackle them in dedicated future sessions.

1. **`ao-aip-reader` predates the v9 spec.** Reader expects
   `set-manifest.msgpack`; v9 uses `package-metadata.msgpack` +
   `containers-metadata.msgpack`. Phase 5 emitters work around
   this by walking the directory directly via std::fs.

2. **`ao-aip-unpack` is a `tar xf` shell-out.** Doesn't apply
   per-row `fle_fs_metadata` blobs (Ext4 inode flags, XFS
   project IDs, etc.). Real metadata replay needs a syscall-based
   unpack architecture.

3. **Two `DiscoveryRun` and two `RunSnapshot` types** in
   `dsc-lib-core-core` (`lib.rs` + `event.rs`). Both compile, both
   work, serve different consumers with different shapes. Unifying
   them is a separate arc.

4. **Migration extract layer** (`mig/*/extract/*`, ~6 fs + ~6 db
   + storage + protect crates) is wrong-by-design under the new
   architecture. Once Phase 5 lands across all emitters, the
   extract layer becomes obsolete and can be deleted.

(The earlier debt list also flagged `ao-assess-*` crate relocation
as item 5. After review, this was identified as a non-debt: the
classifiers correctly live in `crates/dsc/data/` because their
primary caller is `ao-discover-asset-db-oracle`, they share data
shapes with the discoverers, and they're conceptually a pipeline
stage within discovery. Item 5 has been struck from the debt list.)

## Test totals to expect

After applying all six phases cleanly, you should see test counts
in this rough range (varies based on how many drivers you wire
in Phase 4):

| Layer | Tests |
|-------|-------|
| dsc-lib-core-core | ~14 |
| AIP layer (pack/types/unpack/reader/container/etc.) | ~600 |
| Discoverer drivers (varies by Phase 4 progress) | 10-1000+ |
| Migration emitters (varies by Phase 5 progress) | 50-300 |
| **Workspace total** | depends on Phase 4/5 fanout |

The starting state (this session's working copy) was at
**1174+ tests passing** with Phase 4/5 only on representative
drivers. Mass-applying Phases 4/5 will multiply this.

## Bootstrap discipline

Per the standing memory: every Rust session starts by listing
`/mnt/user-data/outputs/` to confirm `ao_ai.7z` is present.
Use only the canonical bundle, never `ao-full.7z` /
`ao-full__N_.7z` / `ao.7z` / anything containing `ui-*` directories.

Rust 1.94.1 is required (workspace floor). Earlier versions
(notably 1.78) will not compile.
