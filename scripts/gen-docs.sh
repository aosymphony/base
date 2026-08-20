#!/usr/bin/env bash
# Build this workspace's API docs into target/doc/.
# Thin delegator — the shared fleet driver in ao/scripts/admin does the work.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec "${AO_SCRIPTS:-$here/../../ao/scripts/admin}/gen-docs.sh" "$here/.." "$@"
