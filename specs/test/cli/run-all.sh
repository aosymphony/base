#!/usr/bin/env bash
# The CLI test-suite entry point — a thin delegator to the fleet-shared
# table-driven runner (ao-test/scripts/run-scenarios.sh), which executes this
# repo's specs/test/cli/scenarios.tab, one sandbox per scenario, reporting by
# scenario NAME. `make cli-tests` and build-all call it beside `cargo
# test`. Pass scenario names to run a subset. Exit 77 from a case = SKIP.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_fleet="$(cd "$here/../../.." && pwd)"
exec "${AO_TEST_RUNNER:-$_fleet/ao-test/scripts/run-scenarios.sh}" "$here" "$@"
