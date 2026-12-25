#!/usr/bin/env bash
# THE RECORDED RUNS OF BASE'S STORAGE AGAINST REAL PRODUCTS (maturity rule
# "live = real product"). Runs the ignored live tests and keeps their JSON
# records under $AO_LIVE_RECORD_DIR (default ./live-records/<UTC time>).
#
#   scripts/live-run.sh storage <url> [<url> …]   one record per store URL
#   scripts/live-run.sh tape                      AO_LIVE_TAPE_CHANGER / _DRIVE / _SCRATCH
#
# Store URLs are the factory's: s3://<bucket>?endpoint=http://<rgw>:7480&profile=rgw,
# s3://<bucket>?endpoint=http://<minio>:9000&profile=minio, azblob://…, gs://…
# Credentials come by reference from the environment (AWS_ACCESS_KEY_ID,
# AWS_SECRET_ACCESS_KEY, AZURE_STORAGE_KEY, GOOGLE_APPLICATION_CREDENTIALS) —
# never on the command line. The run writes and deletes only under a fresh
# ao-live-<time>-<pid>/ prefix; the tape run writes only with
# AO_LIVE_TAPE_SCRATCH=yes, on the cartridge loaded (a scratch one).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
what="${1:-}"; shift || true
dir="${AO_LIVE_RECORD_DIR:-$here/live-records/$(date -u +%Y%m%dT%H%M%SZ)}"
mkdir -p "$dir"
cargo_test() { (cd "$here" && cargo test --release "$@"); }
case "$what" in
  storage)
    [ $# -gt 0 ] || { echo "usage: $0 storage <url> [<url> …]" >&2; exit 2; }
    rc=0; i=0
    for url in "$@"; do
      i=$((i + 1))
      rec="$dir/storage-$i.json"
      echo "== $(printf '%s' "$url" | cut -d'?' -f1) -> $rec"
      AO_LIVE_STORAGE_URL="$url" AO_LIVE_RECORD="$rec" \
        cargo_test -p base-stor-read --test live_backends -- live_storage_conformance --ignored --exact --nocapture || rc=1
    done
    ;;
  tape)
    rc=0
    AO_LIVE_RECORD="$dir/tape.json" \
      cargo_test -p base-stor-tape --test live_tape -- live_tape_library --ignored --exact --nocapture || rc=1
    ;;
  *) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
echo "records: $dir"
exit "$rc"
