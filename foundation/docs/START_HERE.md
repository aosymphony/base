# START HERE — applying the AIP Phase 1-5 + debts pack

This is the ordered checklist. Open Claude Code, work through
sessions in this order. Each session has a clear scope; don't
combine them.

## Prerequisites

- [ ] Claude Code installed (`curl -fsSL https://claude.ai/install.sh | bash`)
- [ ] Logged in (`claude` → follow browser prompt)
- [ ] `ao_ai.7z` extracted to a permanent directory (not `/tmp`)
- [ ] All 10 files from this artifact pack copied into the
      workspace at `docs/handoff/`:
  - `START_HERE.md` (this file)
  - `phase-handoff-readme.md`
  - `../../aip/docs/aip-architecture.md` (Annex A)
  - `phase2_dsc_restructure.py`
  - `phase3_strip_ao_ai_prefix.py`
  - `phase4_asset_discoverer_pattern.rs`
  - `phase5_emit_from_package_pattern.rs`
  - `../../dsc/docs/debt3_discoveryrun_unification.md`
  - `debt4_delete_extract_layer.py`

```bash
cd /path/to/ao-work
mkdir -p docs/handoff
cp ~/Downloads/{START_HERE,PHASE_HANDOFF_README,aip-package-design-locked-v9,debt1_reader_v9_update,debt2_unpack_v9_metadata,debt3_discoveryrun_unification}.md docs/handoff/
cp ~/Downloads/{phase2_dsc_restructure,phase3_strip_ao_ai_prefix,debt4_delete_extract_layer}.py docs/handoff/
cp ~/Downloads/{phase4_asset_discoverer_pattern,phase5_emit_from_package_pattern}.rs docs/handoff/

# Verify
ls docs/handoff/

# Sanity: workspace builds before you start
cargo metadata --no-deps --format-version 1 > /dev/null
```

## The work, ordered

Each session is a separate `claude` invocation. Use `claude -c`
between sessions to continue context, or start fresh if you've
deviated.

---

### Session 1 — Phase 2 (~30 min)

**Goal:** restructure `crates/dsc/` into asset/content split.

**Open Claude Code** in the workspace, then:

```
Read docs/handoff/START_HERE.md and docs/handoff/PHASE_HANDOFF_README.md.

Goal for this session: apply Phase 2 — the dsc/* directory
restructure. The script at docs/handoff/phase2_dsc_restructure.py
moves ~103 driver crates into the asset/content split.

Steps:
1. Run `python3 docs/handoff/phase2_dsc_restructure.py --dry-run`
   from the workspace root. Show me the plan.
2. If it looks right, run without --dry-run.
3. Run `cargo metadata --no-deps --format-version 1 > /dev/null`
   to verify workspace loads.
4. Run `cargo check -p aoctl-pct` for a sample compile.
5. Stop. Don't move to Phase 3 in this session.
```

**Verification:**
- [ ] `cargo metadata` exits cleanly
- [ ] `cargo check -p aoctl-pct` succeeds
- [ ] Directory layout matches the spec: `crates/dsc/asset/{fs,db,app,protect,storage,network,cloud,fabric}/` and `crates/dsc/content/{fs,storage}/`

**Commit before moving on:** `git add -A && git commit -m "Phase 2: dsc/* restructure (asset/content split)"`

---

### Session 2 — Phase 3 (~20 min)

**Goal:** strip `ao-ai-` prefix from ~46 crates.

```
Goal: apply Phase 3 — the ao-ai- prefix removal.
docs/handoff/phase3_strip_ao_ai_prefix.py renames ~46 crates
(ao-ai-X → ao-X) and their directories.

Steps:
1. Dry-run the script.
2. If correct, apply.
3. Verify cargo metadata loads.
4. Run `cargo check -p aoctl-pct -p ao-aip-pack` as a sample.
5. Search for any remaining stale `ao-ai-` dep keys:
   grep -rn "^ao-ai-" crates/ Cargo.toml | grep "Cargo.toml:"
   If anything shows, fix by hand.
6. Stop.
```

**Verification:**
- [ ] No `^ao-ai-` dep keys remain
- [ ] Sample crates compile

**Commit:** `git commit -am "Phase 3: ao-ai- prefix removal (46 crates)"`

---

### Session 3 — Debt 4 (~10 min)

**Goal:** delete the now-obsolete `mig/*/extract/*` layer.

```
Goal: apply debt 4 — delete the wrong-by-design migration
extract layer. The script at docs/handoff/debt4_delete_extract_layer.py
removes ~22 crates that became obsolete when Phase 5 redirected
migration to consume AIP packages.

Pre-flight: confirm nothing outside extract/ depends on these:
  grep -rln "ao-migrate-.*-extract-" crates/ --include="Cargo.toml" \
    | grep -v "/extract/"
Should be empty. If it isn't, fix consumers first.

Then run the deletion script (dry-run first), verify cargo
metadata, commit.
```

**Verification:**
- [ ] No external consumers found in pre-flight grep
- [ ] cargo metadata clean after delete

**Commit:** `git commit -am "debt 4: delete obsolete mig/*/extract/* layer"`

---

### Session 4 — Debt 3 (~30 min)

**Goal:** unify the two `DiscoveryRun` types in dsc-lib-core-core.

```
Goal: apply debt 3 — DiscoveryRun unification.
docs/handoff/debt3_discoveryrun_unification.md is the
detailed plan. Summary:
- Delete the legacy lib.rs DiscoveryRun + RunSnapshot
- Re-export event::DiscoveryRun + event::RunSnapshot from crate root
- Fix 7 zero-arg DiscoveryRun::new() call sites (need string arg)
- Drop the severity arg at walker.rs:580 (canonical record_warning
  takes no arg)

After:
- cargo check -p dsc-lib-core-core
- cargo test --lib -p dsc-lib-core-core
- cargo test --lib -p ao-discover-asset-storage  # expect 25 passed
```

**Verification:**
- [ ] Only one `DiscoveryRun` type (the canonical one from event.rs)
- [ ] Storage discoverer at 25 passing
- [ ] All Pattern B sites (zero-arg `new()`) fixed

**Commit:** `git commit -am "debt 3: DiscoveryRun unification"`

---

### Session 5 — Phase 4 representative (~45 min)

**Goal:** wire one driver onto `AssetDiscoverer` to confirm the
pattern. Don't try to wire all ~199.

```
Goal: apply Phase 4 to a single driver as a representative,
following docs/handoff/phase4_asset_discoverer_pattern.rs.

Pick one driver to start with. Suggestion:
ao-discover-asset-fs-cifs (smallest, simplest API surface).

Steps:
1. Read the pattern file.
2. Add dsc-lib-core-core + async-trait deps to the crate's Cargo.toml
3. Add the adapter struct + AssetDiscoverer impl at the bottom of lib.rs
4. Add one #[tokio::test] verifying name() and supported_fabrics()
5. cargo check -p <crate>; cargo test --lib -p <crate>

Then stop. The remaining ~198 drivers follow the same pattern;
they can be done in subsequent sessions or via a script that
applies the template across crates.
```

**Verification:**
- [ ] One driver implements AssetDiscoverer
- [ ] Trait test passes
- [ ] Existing tests still pass

**Commit:** `git commit -am "Phase 4: AssetDiscoverer adapter on <vendor>"`

---

### Session 6 — Phase 5 representative (~60 min)

**Goal:** wire one migration emitter to `emit_from_package`.
Don't try to wire all ~50.

```
Goal: apply Phase 5 to one emitter as a representative,
following docs/handoff/phase5_emit_from_package_pattern.rs.

Suggestion: start with ao-migrate-fs-emit-local (already used
as the reference in the pattern file). The pattern includes
the full real-emit body that walks containers/ and dispatches
to ao-aip-unpack.

Steps:
1. Add ao-aip-types + ao-aip-unpack deps + tempfile dev-dep
2. Append PackageEmitConfig + PackageEmitResult + EmitError types
3. Append emit_from_package() function with the real-emit body
4. Append the 5 test cases from the pattern file's bottom section
5. cargo check -p <crate>; cargo test --lib -p <crate>
   (expect 9 tests passing: 4 original + 5 Phase 5)
```

**Verification:**
- [ ] Emitter has both legacy `emit()` and new `emit_from_package()`
- [ ] All 9 tests pass
- [ ] Dry-run path works without a real package

**Commit:** `git commit -am "Phase 5: emit_from_package on <vendor>"`

---

### Session 7+ — debts 1 and 2 (DROPPED 2026-05-25)

Debts 1 (`ao-aip-reader` v9 manifest update) and 2
(`ao-aip-unpack` v9 metadata application) are no longer
on the roadmap. The aip layer was reshaped on a different
arc after this handoff was written; the original debt
scaffolds described work against a layout that no longer
applies. See `../../aip/docs/aip-architecture.md` for the
current spec.

---

## Coming back to chat

For each session above, you can come back to chat
(claude.ai) for:

- **Architectural questions** that surface mid-session
  ("should this trait be split?")
- **Reviewing diffs** before you commit
- **Fresh perspective** when Claude Code goes in circles
- **Spec updates** as decisions are made

The chat session that produced this pack is gone, but a new
chat works fine — point it at the spec doc + relevant artifact
and ask away.

## Rough time budget

| Phase | Session count | Total time |
|-------|---------------|------------|
| Phase 2 | 1 | 30 min |
| Phase 3 | 1 | 20 min |
| Debt 4 | 1 | 10 min |
| Debt 3 | 1 | 30 min |
| Phase 4 (1 driver) | 1 | 45 min |
| Phase 5 (1 emitter) | 1 | 60 min |
| **Subtotal: scripted + representative work** | **6** | **~3 hours** |
| Phase 4 mass application | varies | maybe 1 day |
| Phase 5 mass application | varies | maybe 1 day |

The first 3 hours buy you the architectural foundation. Phase 4/5
mass application is mechanical and parallelizable.

(Debts 1 and 2 — `ao-aip-reader` v9 manifest update and
`ao-aip-unpack` v9 metadata application — were dropped
2026-05-25; the aip layer was reshaped on a different arc.
See `../../aip/docs/aip-architecture.md`.)

## Checklist for finishing

When all phases + debts are landed:

- [ ] Phases 1-5 + debts 3, 4 applied
- [ ] Phase 4 trait wiring on every relevant driver crate
- [ ] Phase 5 emit_from_package on every migration emitter
- [ ] Spec doc updated with any decisions made along the way
- [ ] All `mig/*/extract/*` crates deleted
- [ ] Test suite green at workspace level: `cargo test --workspace --no-fail-fast`

Good luck.
