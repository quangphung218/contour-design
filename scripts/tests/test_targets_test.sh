#!/usr/bin/env bash
# Tests for scripts/test-targets.py: with `autotests = false` (one test
# binary per crate, tests/it.rs), a tests/*.rs file no target takes never
# runs. The repo itself passes; made-up crates show what it catches.
# Usage: scripts/tests/test_targets_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
script="$here/../test-targets.py"
failures=0
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
check() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; failures=$((failures + 1)); fi
}

check "every test file of this repo runs" '"$script" "$here/../.." > "$work/out" 2>&1 || { cat "$work/out"; false; }'

# crate NAME AUTOTESTS: a workspace member with tests/it.rs taking a.rs.
mkdir -p "$work/ws"
printf '[workspace]\nmembers = ["crates/*"]\n' > "$work/ws/Cargo.toml"
crate() {
  local d="$work/ws/crates/$1"
  rm -rf "$d"; mkdir -p "$d/tests/common"
  printf '[package]\nname = "%s"\nautotests = %s\n\n[[test]]\nname = "it"\npath = "tests/it.rs"\n\n[[test]]\nname = "alone"\npath = "tests/alone.rs"\n' "$1" "$2" > "$d/Cargo.toml"
  printf 'mod common;\n#[path = "common/x.rs"]\nmod x;\n\nmod a;\n' > "$d/tests/it.rs"
  touch "$d/tests/a.rs" "$d/tests/alone.rs" "$d/tests/common/mod.rs" "$d/tests/common/x.rs"
}
crate one false
check "a crate whose files are all taken passes" '"$script" "$work/ws" > "$work/out"'
touch "$work/ws/crates/one/tests/b.rs"
check "a file no target takes fails, named" '! "$script" "$work/ws" > "$work/out" && grep -q "crates/one/tests/b.rs: no \[\[test\]\] target" "$work/out"'
printf 'mod common;\nmod a;\nmod b;\n' > "$work/ws/crates/one/tests/it.rs"
check "its mod in tests/it.rs takes it" '"$script" "$work/ws" > "$work/out"'
rm "$work/ws/crates/one/tests/b.rs"
printf '[package]\nname = "one"\nautotests = false\n\n[[test]]\nname = "it"\npath = "tests/it.rs"\n' > "$work/ws/crates/one/Cargo.toml"
check "a file of its own needs its [[test]] target" '! "$script" "$work/ws" > "$work/out" && grep -q "tests/alone.rs" "$work/out"'
crate two true
touch "$work/ws/crates/two/tests/c.rs"
rm -rf "$work/ws/crates/one"
check "autotests on: cargo finds every file itself" '"$script" "$work/ws" > "$work/out"'

if [ "$failures" -gt 0 ]; then echo "test-targets: $failures failed"; exit 1; fi
echo "test-targets: all checks passed"
