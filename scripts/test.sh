#!/usr/bin/env bash
# Thin delegator — the shared fleet driver in ao-test/scripts does the
# work; per-repo parameters live in specs/test/repo.conf. This repo identifies
# itself via the internal AO_REPO_ROOT seam; all arguments pass through
# (see the shared driver's --help). Peer of specs/deploy/host/deploy.sh.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export AO_REPO_ROOT="$here/.."
exec "${AO_TEST_SCRIPTS:-$here/../../ao-test/scripts}/test.sh" "$@"
