#!/usr/bin/env bash
# The test-catalog entry point — a thin delegator to the fleet-shared
# generator (ao-test/scripts/test-catalog.sh), which derives from this tree:
# every unit and whether a test exercises it, the unit and integration
# test inventories, and the CLI scenarios with their type (tier), data
# and assertions. Peer of tests/cli/run-all.sh.
#   tests/catalog.sh [--out FILE]
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_fleet="$(cd "$here/../.." && pwd)"
exec "${AO_CATALOG:-$_fleet/ao-test/scripts/test-catalog.sh}" "$here/.." "$@"
