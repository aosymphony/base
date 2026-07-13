#!/usr/bin/env bash
# Build the API docs for this library workspace into target/doc/.
set -euo pipefail
here="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$here"
cargo doc --workspace --no-deps "$@"
echo "docs in target/doc/ — open target/doc/<crate>/index.html"
