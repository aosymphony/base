#!/usr/bin/env bash
# Entry point — a thin delegator to the fleet-shared runner
# (ao-test/scripts/run-mutants.sh). Peer of tests/cli/run-all.sh.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_fleet="$(cd "$here/../.." && pwd)"
exec "${AO_MUTANTS:-$_fleet/ao-test/scripts/run-mutants.sh}" "$here/.." "$@"
