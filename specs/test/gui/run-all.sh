#!/usr/bin/env bash
# The GUI test-suite entry point — a thin delegator to the fleet-shared
# runner (ao-test/scripts/run-gui.sh), which runs every gui/<app> workspace
# that ships a `test` script, reporting by app. Peer of
# specs/test/cli/run-all.sh. Pass app names to run a subset.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_fleet="$(cd "$here/../../.." && pwd)"
exec "${AO_GUI_RUNNER:-$_fleet/ao-test/scripts/run-gui.sh}" "$here/../.." "$@"
