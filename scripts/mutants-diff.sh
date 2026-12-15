#!/usr/bin/env bash
# Mutation tests (cargo-mutants) on the Rust lines changed since BASE only.
# A mutant that no test catches ("missed") is a changed line that you can
# delete or invert and every test stays green: for example a new guard with
# no test that holds it. The nightly runs this on the last day of main
# (nightly.yml, job `mutants`); `make mutants-diff` runs it on a branch.
#
# Usage: scripts/mutants-diff.sh BASE [CARGO-MUTANTS-ARG…]
#   BASE          a commit; the diff is BASE...HEAD (from the merge base)
#   extra args    go to cargo mutants, e.g. `-p od-store` for one crate
#   MUTANTS_OUT   folder for mutants.out (default: the repository root)
#   MUTANTS_JOBS  builds side by side (default 2; each builds in a copy of
#                 the tree with its own target dir)
#   MUTANTS_TIME_LIMIT  seconds; stop the run after this time and report
#                 what was tested so far (default: no limit)
#
# The diff takes crates/**/*.rs without the test code: tests/, benches/,
# examples/, *_tests.rs, tests.rs, od-testkit and od-workspace-hack.
# cargo-mutants itself skips #[cfg(test)] code. It leaves out the browser
# UI crates too (od-ui, od-ui-core, od-ui-library, od-ui-studio): the e2e
# tests hold their code, and cargo-mutants runs cargo tests only (on #586,
# 49 of its 52 missed mutants were there). od-ui-model stays in.
# Each mutant runs the tests of its own crate only: a line that only the
# tests of another crate hold shows as missed (add `--test-package` and
# `--minimum-test-timeout`: the timeout comes from the own crate's tests).
#
# Prints each missed mutant as `file:line: description`.
# Exit status: 0 when the run finished or reached MUTANTS_TIME_LIMIT,
# missed mutants or not (they are a report, not a failure); 1 for a usage
# error or uncommitted changes; else the status of cargo mutants (4: the
# tests fail before any mutation, 5 or 6: it could not read the diff,
# 70: an internal error).
set -uo pipefail
# The checkout to test is the one you run it in (another worktree works too).
root="$(git rev-parse --show-toplevel)" || exit 1
cd "$root" || exit 1

if [ $# -lt 1 ] || [ -z "$1" ]; then
  echo "usage: scripts/mutants-diff.sh BASE [CARGO-MUTANTS-ARG…]" >&2
  exit 1
fi
base="$1"
shift
if ! git rev-parse --verify --quiet "$base^{commit}" > /dev/null; then
  echo "mutants-diff: $base is not a commit" >&2
  exit 1
fi

paths=(
  'crates/**/*.rs'
  ':(exclude,glob)crates/**/tests/**'
  ':(exclude,glob)crates/**/benches/**'
  ':(exclude,glob)crates/**/examples/**'
  ':(exclude,glob)crates/**/*_tests.rs'
  ':(exclude,glob)crates/**/tests.rs'
  ':(exclude,glob)crates/od-testkit/**'
  ':(exclude,glob)crates/od-workspace-hack/**'
  ':(exclude,glob)crates/od-ui/**'
  ':(exclude,glob)crates/od-ui-core/**'
  ':(exclude,glob)crates/od-ui-library/**'
  ':(exclude,glob)crates/od-ui-studio/**'
)

# cargo-mutants mutates the working tree: its text must be HEAD's, or the
# diff does not match (status 5) and the result is not that of HEAD.
dirty="$(git status --porcelain --untracked-files=no -- "${paths[@]}")"
if [ -n "$dirty" ]; then
  echo "mutants-diff: commit these changes first (the diff is $base...HEAD):" >&2
  printf '%s\n' "$dirty" >&2
  exit 1
fi

out="${MUTANTS_OUT:-$root}"
mkdir -p "$out" || exit 1
diff="$out/mutants-diff.patch"
# -M: a moved file shows as a rename with its edits, not as all new lines.
if ! git -c core.quotepath=off diff --no-ext-diff --no-color -M "$base...HEAD" -- "${paths[@]}" > "$diff"; then
  echo "mutants-diff: git diff $base...HEAD failed" >&2
  exit 1
fi
if ! grep -q '^@@' "$diff"; then
  echo "mutants-diff: no changed lines in crates/ since $base (test code left out); nothing to test"
  rm -f "$diff"
  exit 0
fi
echo "mutants-diff: $(grep -c '^+++ b/' "$diff") changed file(s) since $base"

args=(--in-diff "$diff" --no-shuffle -j "${MUTANTS_JOBS:-2}" --timeout-multiplier 2 --output "$out")
# nextest, as make quick and CI: .config/nextest.toml holds the per-test
# limits and the serial watcher tests.
if cargo nextest --version > /dev/null 2>&1; then args+=(--test-tool nextest); fi

# cargo-mutants passes CARGO_TARGET_DIR on (the Makefile sets one per
# worktree): the parallel copies would then build into one target dir, and
# into the worktree's own. Without it each copy builds in its own.
# Job control: cargo mutants gets a process group of its own, and SIGINT
# (ignored by a background job without it) reaches it and its tests, as a
# Ctrl-C in a terminal would.
set -m
env -u CARGO_TARGET_DIR cargo mutants "${args[@]}" "$@" &
pid=$!
set +m
limit="${MUTANTS_TIME_LIMIT:-}"
mark="$(mktemp -d)" || exit 1
watcher=''
if [ -n "$limit" ]; then
  # cargo-mutants stops its tests on SIGINT and keeps the results so far.
  # The loop ends a few seconds after cargo mutants does: no sleep is left.
  (
    waited=0
    while [ "$waited" -lt "$limit" ]; do
      sleep 5
      waited=$((waited + 5))
      kill -0 "$pid" 2> /dev/null || exit 0
    done
    touch "$mark/stopped"
    kill -INT -- "-$pid" 2> /dev/null
  ) &
  watcher=$!
fi
wait "$pid"
rc=$?
if [ -n "$watcher" ]; then wait "$watcher"; fi
stopped=false
if [ -f "$mark/stopped" ]; then stopped=true; fi
rm -rf "$mark"

results="$out/mutants.out"
count() { if [ -f "$results/$1.txt" ]; then wc -l < "$results/$1.txt" | tr -d ' '; else echo 0; fi; }
missed="$(count missed)"
echo "mutants-diff: $missed missed, $(count caught) caught, $(count timeout) timeout, $(count unviable) unviable ($results)"
if [ "$missed" -gt 0 ]; then
  # file:line:column: description → file:line: description
  sed -E 's/^([^:]+):([0-9]+):[0-9]+: /\1:\2: /' "$results/missed.txt"
fi

if [ "$stopped" = true ]; then
  echo "mutants-diff: stopped at the time limit (${limit} s); the counts above are the mutants tested by then"
  exit 0
fi
case "$rc" in
  0 | 2 | 3) exit 0 ;; # 2: missed mutants, 3: timeouts; both are the report
  4) echo "mutants-diff: the tests fail without any mutation (cargo mutants 4); see $results/log" >&2 ;;
  5 | 6) echo "mutants-diff: cargo mutants could not use the diff (status $rc): $diff" >&2 ;;
  *) echo "mutants-diff: cargo mutants failed (status $rc)" >&2 ;;
esac
exit "$rc"
