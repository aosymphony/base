#!/usr/bin/env bash
# Regenerate this repo's derived artifacts (man pages, cli.yaml, API docs).
# Thin delegator — the shared fleet driver in ao/scripts/admin does the
# work; per-repo parameters live in specs/deploy/host/repo.conf.
#
#   scripts/generate.sh --list        what this repo can generate
#   scripts/generate.sh man           committed man pages
#   scripts/generate.sh specs-cli     specs/run/cli/cli.yaml
#   scripts/generate.sh docs          API docs into target/doc
#   scripts/generate.sh all           every artifact this repo has
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
exec "${AO_SCRIPTS:-$here/../../ao/scripts/admin}/generate.sh" "$here/.." "$@"
