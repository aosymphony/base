#!/usr/bin/env bash
# Thin delegator — the shared fleet driver in ao/script/admin does the work.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
exec "${AO_SCRIPTS:-$here/../../../ao/script/admin}/gen-docs.sh" "$here/../.." "$@"
