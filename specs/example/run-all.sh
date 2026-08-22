#!/usr/bin/env bash
# The examples entry point — a thin delegator to the fleet-shared runner
# (ao-test/scripts/run-examples.sh), which runs every specs/example/<name>.sh
# as a smoke test, reporting by name. Peer of specs/test/cli/run-all.sh, and
# what scripts/example.sh resolves to. Pass example names to run a subset.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_fleet="$(cd "$here/../../.." && pwd)"
exec "${AO_EXAMPLES_RUNNER:-$_fleet/ao-test/scripts/run-examples.sh}" "$here" "$@"
