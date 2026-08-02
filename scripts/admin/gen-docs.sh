#!/usr/bin/env bash
# Thin delegator — the shared fleet driver in ao/scripts/admin does the work.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
exec "${AO_SCRIPTS:-$here/../../../ao/scripts/admin}/gen-docs.sh" "$here/../.." "$@"
