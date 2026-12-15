#!/usr/bin/env bash
# Tests for scripts/mutants-diff.sh: mutation tests on the changed lines.
# A stand-in `cargo` on PATH plays cargo mutants, and cargo nextest when
# FAKE_NEXTEST is set.
# Usage: scripts/tests/mutants_diff_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
script="$here/../mutants-diff.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
check() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; failures=$((failures + 1)); fi
}

# A stand-in for cargo: `cargo mutants …` records its arguments and
# CARGO_TARGET_DIR, writes the result files of FAKE_RC's run and exits
# FAKE_RC; FAKE_SLEEP makes it run that long (stopped early by SIGINT).
mkdir -p "$work/bin"
cat > "$work/bin/cargo" << 'EOF'
#!/usr/bin/env bash
if [ "$1" = nextest ] && [ -n "${FAKE_NEXTEST:-}" ]; then echo "cargo-nextest 0.9.0"; exit 0; fi
[ "$1" = mutants ] || exit 101
shift
printf '%s\n' "$@" > "$FAKE_LOG"
echo "CARGO_TARGET_DIR=${CARGO_TARGET_DIR-unset}" >> "$FAKE_LOG"
out=.
while [ $# -gt 0 ]; do
  case "$1" in
    --output) out="$2"; shift ;;
    --in-diff) cp "$2" "$FAKE_LOG.diff" ;;
  esac
  shift
done
mkdir -p "$out/mutants.out"
: > "$out/mutants.out/missed.txt"
echo "crates/demo/src/lib.rs:2:5: replace guard -> bool with true" > "$out/mutants.out/caught.txt"
if [ "${FAKE_RC:-0}" = 2 ]; then
  echo "crates/demo/src/lib.rs:3:12: replace > with >= in guard" > "$out/mutants.out/missed.txt"
fi
if [ -n "${FAKE_SLEEP:-}" ]; then
  trap 'echo interrupted >> "$FAKE_LOG"; exit 70' INT
  sleep "$FAKE_SLEEP" &
  wait $!
fi
exit "${FAKE_RC:-0}"
EOF
chmod +x "$work/bin/cargo"

repo="$work/repo"
mkdir -p "$repo/crates/demo/src" "$repo/crates/demo/tests" "$repo/crates/od-testkit/src" \
  "$repo/crates/od-ui-core/src" "$repo/crates/od-ui-model/src"
git -C "$repo" init -q -b main
git -C "$repo" config user.email test@example.com
git -C "$repo" config user.name test
printf 'pub fn guard(n: u32) -> bool {\n    n > 1\n}\n' > "$repo/crates/demo/src/lib.rs"
echo '// docs' > "$repo/README.md"
git -C "$repo" add -A && git -C "$repo" commit -qm base

run() {
  (cd "$repo" && PATH="$work/bin:$PATH" FAKE_LOG="$work/args" CARGO_TARGET_DIR=/shared/target \
    "$script" "$@") > "$work/out" 2>&1
  echo $? > "$work/rc"
}
rc() { cat "$work/rc"; }
commit() { git -C "$repo" add -A && git -C "$repo" commit -qm "$1"; }

rm -f "$work/args"
run main
check "no change is no test run, status 0" '[ "$(rc)" = 0 ] && grep -q "no changed lines" "$work/out" && [ ! -f "$work/args" ]'

git -C "$repo" checkout -qb work
echo '// more' >> "$repo/README.md"
printf '#[test]\nfn t() {}\n' > "$repo/crates/demo/tests/it.rs"
printf 'pub fn helper() {}\n' > "$repo/crates/od-testkit/src/lib.rs"
printf '#[test]\nfn t() {}\n' > "$repo/crates/demo/src/kept_tests.rs"
printf 'pub fn ago() {}\n' > "$repo/crates/od-ui-core/src/lib.rs"
commit "tests, docs and browser UI only"
run main
check "changes to tests, od-testkit, the browser UI and docs only are no changed lines" '[ "$(rc)" = 0 ] && grep -q "no changed lines" "$work/out" && [ ! -f "$work/args" ]'

printf 'pub fn guard(n: u32) -> bool {\n    if n == 0 { return false; }\n    n > 1\n}\n' > "$repo/crates/demo/src/lib.rs"
printf 'pub fn model() {}\n' > "$repo/crates/od-ui-model/src/lib.rs"
commit "a guard"
run main
check "a change runs cargo mutants on the diff with the brief's flags" '[ "$(rc)" = 0 ] && grep -qx -- "--in-diff" "$work/args" && grep -qx -- "--no-shuffle" "$work/args" && grep -qx -- "--timeout-multiplier" "$work/args" && grep -A1 -x -- "-j" "$work/args" | grep -qx 2'
check "the diff holds the source file only, not the tests" 'grep -q "^+++ b/crates/demo/src/lib.rs" "$work/args.diff" && ! grep -qE "tests/it.rs|kept_tests.rs|od-testkit|od-ui-core" "$work/args.diff"'
check "od-ui-model (natively tested) stays in the diff" 'grep -q "^+++ b/crates/od-ui-model/src/lib.rs" "$work/args.diff"'
check "CARGO_TARGET_DIR is not passed on (one target dir per copy)" 'grep -qx "CARGO_TARGET_DIR=unset" "$work/args"'
check "no missed mutant prints 0 missed" 'grep -q "0 missed, 1 caught" "$work/out"'

check "without cargo-nextest the tests run under cargo test" '! grep -qx -- "--test-tool" "$work/args"'
FAKE_NEXTEST=1 run main
check "with cargo-nextest the tests run under nextest (.config/nextest.toml)" 'grep -A1 -x -- "--test-tool" "$work/args" | grep -qx nextest'

run main -p demo
check "extra arguments go to cargo mutants" 'grep -qx -- "-p" "$work/args" && grep -qx demo "$work/args"'

FAKE_RC=2 run main
check "missed mutants are a report: status 0" '[ "$(rc)" = 0 ]'
check "a missed mutant prints as file:line: description" 'grep -qx "crates/demo/src/lib.rs:3: replace > with >= in guard" "$work/out" && grep -q "1 missed" "$work/out"'
FAKE_RC=3 run main
check "timeouts are a report too: status 0" '[ "$(rc)" = 0 ]'
FAKE_RC=4 run main
check "tests red before any mutation is an error" '[ "$(rc)" = 4 ] && grep -q "fail without any mutation" "$work/out"'
FAKE_RC=5 run main
check "a diff cargo mutants cannot use is an error" '[ "$(rc)" = 5 ] && grep -q "could not use the diff" "$work/out"'
FAKE_RC=70 run main
check "an internal error is an error" '[ "$(rc)" = 70 ]'

FAKE_SLEEP=60 MUTANTS_TIME_LIMIT=5 run main
check "the time limit stops the run with SIGINT and reports, status 0" '[ "$(rc)" = 0 ] && grep -qx interrupted "$work/args" && grep -q "stopped at the time limit" "$work/out"'

MUTANTS_OUT="$work/results" run main
check "MUTANTS_OUT moves the results" '[ -d "$work/results/mutants.out" ] && [ -f "$work/results/mutants-diff.patch" ]'

run no-such-ref
check "a base that is no commit is an error" '[ "$(rc)" = 1 ] && grep -q "is not a commit" "$work/out"'
run
check "no base is a usage error" '[ "$(rc)" = 1 ] && grep -q "usage:" "$work/out"'

echo '// edited' >> "$repo/crates/demo/src/lib.rs"
rm -f "$work/args"
run main
check "uncommitted changes in crates/ are an error (the diff is to HEAD)" '[ "$(rc)" = 1 ] && grep -q "commit these changes first" "$work/out" && [ ! -f "$work/args" ]'
git -C "$repo" checkout -q -- crates

[ "$failures" -eq 0 ] || { echo "mutants-diff: $failures check(s) failed" >&2; exit 1; }
echo "mutants-diff: all checks passed"
