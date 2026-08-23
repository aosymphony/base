#!/usr/bin/env bash
# Thin delegator — THE entry point for this family, over every developer verb:
# run, install/uninstall/verify, generate, list, example, test. The shared
# fleet driver in ao/scripts does the work; this repo identifies itself via the
# internal AO_REPO_ROOT seam and all arguments pass through (--help for the
# surface).
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export AO_REPO_ROOT="$here/.."
exec "${AO_FLEET_SCRIPTS:-$here/../../ao/scripts/run}/ao.sh" "$@"
