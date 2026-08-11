#!/usr/bin/env bash
# Regenerate the committed man pages — this repo ships no man-page
# surface (no CLI, or none documented that way), so there is nothing to
# generate. The entry point exists so `make man` is callable in every
# repo; replace this with the real generator when ao-base gains one.
set -euo pipefail
echo "no man surface in ao-base — nothing to generate"
