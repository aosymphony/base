#!/usr/bin/env python3
"""
Phase 3: Workspace-wide `ao-ai-` prefix removal.

What this does
==============

For every crate in the workspace whose [package] name starts with
`ao-ai-`, this script:

  1. Renames the crate: ao-ai-X → ao-X (in both Cargo.toml and lib name)
  2. Renames the directory: crates/.../ao-ai-X → crates/.../ao-X
  3. Updates every consumer Cargo.toml's path-deps and dep keys
  4. Updates every .rs source file's `use ao_ai_X` → `use ao_X`
  5. Updates the workspace Cargo.toml members list (if it uses
     explicit paths; glob members survive the move automatically)

After running this script, every package name and directory name
match — no more vestigial `ao-ai-` prefix anywhere structural.
Some description-string mentions of `ao-ai-X` will remain in the
[package].description = "..." field of various crates; those are
cosmetic and don't affect builds. Sweep them later with a doc pass.

Usage
=====

    cd /path/to/ao-work
    python3 phase3_strip_ao_ai_prefix.py [--dry-run]

The script is idempotent: running it twice is a no-op the second
time.

Required tools
==============

Python 3.8+. No third-party deps.
"""
from __future__ import annotations
import argparse
import re
import shutil
import sys
from pathlib import Path


def find_renames(root: Path) -> dict[str, str]:
    """Find every Cargo.toml whose [package] name starts with ao-ai-.
    Returns {old_package_name: new_package_name}."""
    renames: dict[str, str] = {}
    for cargo in (root / "crates").rglob("Cargo.toml"):
        if "target" in cargo.parts:
            continue
        text = cargo.read_text(errors="replace")
        m = re.search(r'^name = "(ao-ai-[a-z0-9-]+)"', text, re.M)
        if not m:
            continue
        old = m.group(1)
        new = "ao-" + old[len("ao-ai-"):]
        renames[old] = new
    return renames


def find_dirs_to_move(root: Path) -> list[tuple[Path, Path]]:
    """Find every directory whose name starts with `ao-ai-` and that
    contains a Cargo.toml. Returns (old_dir, new_dir) pairs."""
    moves: list[tuple[Path, Path]] = []
    for cargo in (root / "crates").rglob("Cargo.toml"):
        if "target" in cargo.parts:
            continue
        parent = cargo.parent
        dirname = parent.name
        if dirname.startswith("ao-ai-"):
            new_name = "ao-" + dirname[len("ao-ai-"):]
            moves.append((parent, parent.parent / new_name))
    return moves


def update_crate_own_cargo_tomls(root: Path, renames: dict[str, str], dry_run: bool) -> int:
    """For each renamed crate, update its own Cargo.toml's [package]
    name and lib name."""
    n = 0
    for cargo in (root / "crates").rglob("Cargo.toml"):
        if "target" in cargo.parts:
            continue
        text = cargo.read_text(errors="replace")
        original = text
        for old, new in renames.items():
            old_und = old.replace("-", "_")
            new_und = new.replace("-", "_")
            text = re.sub(
                rf'^name = "{re.escape(old)}"',
                f'name = "{new}"',
                text,
                flags=re.M,
            )
            text = re.sub(
                rf'^name = "{re.escape(old_und)}"',
                f'name = "{new_und}"',
                text,
                flags=re.M,
            )
        if text != original:
            n += 1
            if not dry_run:
                cargo.write_text(text)
    return n


def update_consumer_cargo_tomls(root: Path, renames: dict[str, str], dry_run: bool) -> int:
    """Update every Cargo.toml's dep keys and path-deps."""
    n = 0
    for cargo in (root / "crates").rglob("Cargo.toml"):
        if "target" in cargo.parts:
            continue
        text = cargo.read_text(errors="replace")
        original = text

        # Sort longest-first to avoid prefix shadowing
        for old, new in sorted(renames.items(), key=lambda kv: -len(kv[0])):
            # Dep key at start of line: `ao-ai-foo = ...`
            text = re.sub(
                rf'^{re.escape(old)} = ',
                f'{new} = ',
                text,
                flags=re.M,
            )
            # Feature spec: `ao-ai-foo/feature`
            text = re.sub(rf'\b{re.escape(old)}/', f'{new}/', text)

        # Path-dep paths: replace any `/ao-ai-X"` with `/ao-X"`
        for old, new in sorted(renames.items(), key=lambda kv: -len(kv[0])):
            text = text.replace(f'/{old}"', f'/{new}"')
            text = text.replace(f'/{old}/', f'/{new}/')

        if text != original:
            n += 1
            if not dry_run:
                cargo.write_text(text)
    return n


def update_workspace_cargo_toml(root: Path, renames: dict[str, str], dry_run: bool) -> bool:
    """Update the workspace Cargo.toml's members list."""
    ws = root / "Cargo.toml"
    text = ws.read_text(errors="replace")
    original = text
    for old, new in sorted(renames.items(), key=lambda kv: -len(kv[0])):
        # Path entries in workspace.members
        text = text.replace(f'/{old}"', f'/{new}"')
        text = text.replace(f'/{old}/', f'/{new}/')
    if text != original:
        if not dry_run:
            ws.write_text(text)
        return True
    return False


def update_source_imports(root: Path, renames: dict[str, str], dry_run: bool) -> int:
    """Rewrite `use ao_ai_X` → `use ao_X` in every .rs file."""
    und_renames = {
        old.replace("-", "_"): new.replace("-", "_")
        for old, new in renames.items()
    }
    n = 0
    for rs in (root / "crates").rglob("*.rs"):
        if "target" in rs.parts:
            continue
        text = rs.read_text(errors="replace")
        original = text
        for old, new in sorted(und_renames.items(), key=lambda kv: -len(kv[0])):
            text = re.sub(rf"\b{re.escape(old)}\b", new, text)
        if text != original:
            n += 1
            if not dry_run:
                rs.write_text(text)
    return n


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__.splitlines()[1])
    p.add_argument("--dry-run", action="store_true",
                   help="Print plan without applying")
    p.add_argument("--root", type=Path, default=Path.cwd(),
                   help="Workspace root (defaults to cwd)")
    args = p.parse_args()

    root: Path = args.root.resolve()
    if not (root / "Cargo.toml").is_file() or not (root / "crates").is_dir():
        print(f"error: {root} doesn't look like a Cargo workspace root",
              file=sys.stderr)
        return 1

    # Phase 3 has two passes: rename packages, then rename directories.
    # We do them in this order because consumer Cargo.toml files use
    # path-deps (which depend on directory names) — by renaming
    # packages first, then dirs, then rewriting both in one pass,
    # we keep the workspace internally consistent throughout.

    renames = find_renames(root)
    print(f"Phase 3 prefix-strip plan: {len(renames)} crates")
    for old, new in list(renames.items())[:5]:
        print(f"  {old:<48} → {new}")
    if len(renames) > 5:
        print(f"  ... and {len(renames) - 5} more")
    print()

    if not renames:
        print("Nothing to rename. Exiting.")
        return 0

    # 1) Rename packages in each crate's own Cargo.toml
    n_own = update_crate_own_cargo_tomls(root, renames, args.dry_run)
    print(f"{'(dry-run) ' if args.dry_run else ''}Crate Cargo.toml files updated (package + lib names): {n_own}")

    # 2) Move directories
    dirs_to_move = find_dirs_to_move(root)
    print(f"{'(dry-run) ' if args.dry_run else ''}Directory moves: {len(dirs_to_move)}")
    if not args.dry_run:
        for old_dir, new_dir in dirs_to_move:
            if new_dir.exists():
                print(f"  skip (target exists): {new_dir}", file=sys.stderr)
                continue
            shutil.move(str(old_dir), str(new_dir))

    # 3) Update consumer Cargo.toml (dep keys + path-deps)
    n_consumer = update_consumer_cargo_tomls(root, renames, args.dry_run)
    print(f"{'(dry-run) ' if args.dry_run else ''}Consumer Cargo.toml files updated: {n_consumer}")

    # 4) Update workspace Cargo.toml members
    ws_changed = update_workspace_cargo_toml(root, renames, args.dry_run)
    print(f"{'(dry-run) ' if args.dry_run else ''}Workspace Cargo.toml updated: {ws_changed}")

    # 5) Update source imports
    n_rs = update_source_imports(root, renames, args.dry_run)
    print(f"{'(dry-run) ' if args.dry_run else ''}.rs files updated (use ao_ai_* → use ao_*): {n_rs}")

    if not args.dry_run:
        print("\nNext: cargo metadata --no-deps --format-version 1 > /dev/null")
        print("Then: cargo check on a few sample crates to verify.")
        print("\nNote: description strings in Cargo.toml may still contain")
        print("'ao-ai-X' references; those are cosmetic and don't affect")
        print("builds. Sweep them in a separate doc-pass if desired.")

    return 0


if __name__ == "__main__":
    sys.exit(main())
