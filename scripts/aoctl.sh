#!/usr/bin/env bash
# Thin delegator — THE entry point for this family, over every developer verb:
# run, install/uninstall/verify, generate, list, example, test. The shared
# fleet driver in $AO_AO_ROOT/scripts does the work; this repo identifies
# itself via the internal AO_REPO_ROOT seam and all arguments pass through
# (--help for the surface).
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export AO_REPO_ROOT="$here/.."
export AO_AO_ROOT="${AO_AO_ROOT:-$(cd "$here/../../ao-ao" 2>/dev/null && pwd || echo "$here/../../ao-ao")}"
exec "${AO_FLEET_SCRIPTS:-$AO_AO_ROOT/scripts}/aoctl.sh" "$@"
