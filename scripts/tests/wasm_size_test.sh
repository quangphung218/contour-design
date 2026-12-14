#!/usr/bin/env bash
# Tests for scripts/wasm-size.sh: the release WASM size limit (#579).
# Usage: scripts/tests/wasm_size_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
script="$here/../wasm-size.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
check() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; failures=$((failures + 1)); fi
}
size() { "$script" "$work/dist" > "$work/out" 2>&1; echo $? > "$work/rc"; }
rc() { cat "$work/rc"; }

mkdir -p "$work/dist"
size
check "no wasm is an error, not a pass" '[ "$(rc)" = 2 ] && grep -q "found 0" "$work/out"'

head -c 1000 /dev/zero > "$work/dist/od-ui-1_bg.wasm"
WASM_MAX_BYTES=1000 size
check "a file at the limit passes" '[ "$(rc)" = 0 ] && grep -q "1000 bytes (limit 1000)" "$work/out"'
WASM_MAX_BYTES=999 size
check "a file one byte over the limit fails" '[ "$(rc)" = 1 ] && grep -q "over the limit of 999" "$work/out"'

head -c 9000001 /dev/zero > "$work/dist/od-ui-1_bg.wasm"
size
check "the default limit is 9 MB" '[ "$(rc)" = 1 ] && grep -q "9000001 bytes, over the limit of 9000000" "$work/out"'

head -c 10 /dev/zero > "$work/dist/od-ui-2_bg.wasm"
size
check "two wasm files are an error (a stale bundle)" '[ "$(rc)" = 2 ] && grep -q "found 2" "$work/out"'

[ "$failures" -eq 0 ] || { echo "wasm-size: $failures check(s) failed" >&2; exit 1; }
echo "wasm-size: all checks passed"
