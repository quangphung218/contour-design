#!/usr/bin/env bash
# Fails when the UI WASM of a release bundle is larger than the limit, so
# that growth shows in the job that built it instead of in the app (#579).
# Usage: scripts/wasm-size.sh [DIST]   (default crates/od-ui/dist)
#   WASM_MAX_BYTES  the limit (default 9000000)
# Run it after `trunk build --release` only: a dev build is ~76 MB.
#
# Why 9 MB: the release WASM at `opt-level = "z"` (profile wasm-release)
# was 7.9 MB in Dec 2026. At `opt-level = 3` it was 15.5 MB. 9 MB keeps
# about 13% of room for new UI code, and a build at level 3 always fails.
# When new code needs more room, raise the limit in the same pull request
# and give the reason there.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
dist="${1:-$here/../crates/od-ui/dist}"
max="${WASM_MAX_BYTES:-9000000}"

shopt -s nullglob
files=("$dist"/*_bg.wasm)
if [ "${#files[@]}" -ne 1 ]; then
  echo "wasm-size: expected one *_bg.wasm in $dist, found ${#files[@]}" >&2
  exit 2
fi
size="$(wc -c < "${files[0]}" | tr -d ' ')"
name="$(basename "${files[0]}")"
if [ "$size" -gt "$max" ]; then
  echo "wasm-size: $name is $size bytes, over the limit of $max (scripts/wasm-size.sh)" >&2
  exit 1
fi
echo "wasm-size: $name is $size bytes (limit $max)"
