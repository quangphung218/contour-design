#!/usr/bin/env bash
# Tests for `make ui-dist` and `make ui-dist-stub` with a stand-in trunk:
# the stub CI's test job uses on a pull request never stays in place of the
# real UI bundle, and never replaces one.
# Usage: scripts/tests/ui_dist_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$here/../.."
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
check() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; failures=$((failures + 1)); fi
}

# A trunk that writes a bundle and counts its builds.
mkdir -p "$work/bin"
cat > "$work/bin/trunk" <<'SH'
#!/bin/sh
mkdir -p dist && echo real > dist/index.html && echo build >> "$TRUNK_LOG"
SH
chmod +x "$work/bin/trunk"
ui="$work/ui"
mkdir -p "$ui"
export TRUNK_LOG="$work/builds"
: > "$TRUNK_LOG"
mk() { make -s -C "$root" "$1" UI="$ui" PATH="$work/bin:$PATH" > "$work/out" 2>&1; }
builds() { wc -l < "$TRUNK_LOG" | tr -d ' '; }

mk ui-dist-stub
check "the stub writes a page and its mark" '[ -f "$ui/dist/index.html" ] && [ -f "$ui/dist/.stub" ] && grep -q "stand-in" "$ui/dist/index.html"'
# The e2e runner strips the wasm of whatever bundle is there (run.sh, and
# e2e_cleanup_test.sh through it): the stand-in has none, and is no error.
strip="$root/crates/od-ui/e2e/strip-wasm-names.mjs"
check "the e2e wasm strip passes over the stand-in" 'node "$strip" "$ui/dist" > "$work/out" 2>&1'
mk ui-dist
check "ui-dist builds over the stub" '[ "$(builds)" = 1 ] && [ "$(cat "$ui/dist/index.html")" = real ] && [ ! -e "$ui/dist/.stub" ]'
mk ui-dist
check "ui-dist keeps a real bundle" '[ "$(builds)" = 1 ]'
mk ui-dist-stub
check "the stub never replaces a real bundle" '[ "$(cat "$ui/dist/index.html")" = real ] && [ ! -e "$ui/dist/.stub" ]'

check "the e2e wasm strip still refuses a real bundle with no wasm" '! node "$strip" "$ui/dist" > "$work/out" 2>&1 && grep -q "no \*_bg.wasm" "$work/out"'

[ "$failures" -eq 0 ] || { echo "ui-dist: $failures check(s) failed" >&2; exit 1; }
echo "ui-dist: all checks passed"
