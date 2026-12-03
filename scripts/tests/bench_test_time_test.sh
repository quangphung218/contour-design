#!/usr/bin/env bash
# Tests for scripts/bench/test-time.sh (the pull request's test job time
# against main's) with a stand-in `gh` that answers from files.
# Usage: scripts/tests/bench_test_time_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
script="$here/../bench/test-time.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
fail() { echo "FAIL $1"; sed 's/^/     /' "$work/out"; failures=$((failures + 1)); }

# gh api URL --jq EXPR: the file for URL in $FAKE (slashes and ? as _),
# through jq; none: exit 1, as gh on an HTTP error.
mkdir -p "$work/bin"
cat > "$work/bin/gh" <<'SH'
#!/bin/sh
[ "$1" = api ] || exit 9
f="$FAKE/$(printf '%s' "$2" | tr '/?&=' '____')"
[ -f "$f" ] || { echo "gh: HTTP 404 $2" >&2; exit 1; }
[ "$3" = --jq ] || { cat "$f"; exit; }
jq -r "$4" "$f"
SH
chmod +x "$work/bin/gh"
key() { printf '%s' "$1" | tr '/?&=' '____'; }
iso() { jq -nr --argjson s "$1" '$s | todate'; }
runs_url='repos/o/r/actions/workflows/ci.yml/runs?branch=main&event=push&status=success&per_page=40'

# main_run ID SECONDS [CONCLUSION] [STEP]: a run of main whose test job took
# SECONDS from its start to the end of STEP (default "Doc tests"), and
# 40 s more for the rust-cache save.
main_run() {
  local s=1800000000 c="${3:-success}" st="${4:-Doc tests}"
  jq -n --arg s "$(iso $s)" --arg e "$(iso $((s + $2)))" --arg end "$(iso $((s + $2 + 40)))" --arg c "$c" --arg st "$st" '{jobs: [
    {name: "lint", conclusion: "success", started_at: $s, completed_at: $end, steps: []},
    {name: "test (ubuntu-24.04)", conclusion: $c, started_at: $s, completed_at: $end, steps: [
      {name: "Tests (nextest)", conclusion: "success", started_at: $s, completed_at: $s},
      {name: $st, conclusion: "success", started_at: $s, completed_at: $e},
      {name: "Post Run Swatinem/rust-cache", conclusion: "success", started_at: $e, completed_at: $end}]}]}' \
    > "$FAKE/$(key "repos/o/r/actions/runs/$1/jobs?per_page=100")"
}
# docs_run ID: a docs-only push, whose test job was skipped (not listed).
docs_run() {
  jq -n '{jobs: [{name: "changes", conclusion: "success", started_at: "2027-01-15T08:00:00Z", completed_at: "2027-01-15T08:00:10Z", steps: []}]}' \
    > "$FAKE/$(key "repos/o/r/actions/runs/$1/jobs?per_page=100")"
}
# this_job AGE [NAME]: this run's test job, started AGE seconds ago.
this_job() {
  jq -n --arg s "$(iso $(($(date -u +%s) - $1)))" --arg n "${2:-test (ubuntu-24.04)}" '{jobs: [
    {name: "test (macos-15)", started_at: "2001-01-01T00:00:00Z"},
    {name: $n, started_at: $s}]}' > "$FAKE/$(key 'repos/o/r/actions/runs/77/attempts/2/jobs?per_page=100')"
}
# runs ID…: the list of main's runs, newest first.
runs() { printf '%s\n' "$@" | jq -R 'tonumber' | jq -s '{workflow_runs: map({id: .})}' > "$FAKE/$(key "$runs_url")"; }
# check PACKAGES: runs the script; output and summary in $work/out, exit code in $rc.
check() {
  : > "$work/summary"
  env PATH="$work/bin:$PATH" FAKE="$FAKE" GITHUB_REPOSITORY=o/r GITHUB_RUN_ID=77 GITHUB_RUN_ATTEMPT=2 \
    GITHUB_STEP_SUMMARY="$work/summary" PACKAGES="$1" "$script" > "$work/out" 2>&1
  rc=$?
  cat "$work/summary" >> "$work/out"
}
fresh() { FAKE="$(mktemp -d "$work/fake.XXXX")"; }

# Ten runs of main at 600..1500 s (median 1050), a docs-only push and a
# failed one among them, which do not count.
setup_main() {
  fresh
  local ids=() i=0
  for t in 600 700 800 900 1000 1100 1200 1300 1400 1500; do
    i=$((i + 1)); main_run "$i" "$t"; ids+=("$i")
    if [ "$i" = 3 ]; then docs_run 90; ids+=(90); main_run 91 9000 failure; ids+=(91); fi
  done
  runs "${ids[@]}"
}

setup_main; this_job 1500; check '*'
[ "$rc" = 0 ] && ! grep -q '::warning::' "$work/out" && grep -q "main's median 1050 s over 10 runs" "$work/out" ||
  fail "1500 s against a median of 1050 s (under 1.5x): no warning, the median skips docs-only and failed runs"
grep -q 'Test job time: 15[0-9][0-9] s' "$work/out" || fail "this job's time is measured from its start"

setup_main; this_job 1700; check '*'
[ "$rc" = 0 ] && grep -q "::warning::the test job took 1[67][0-9][0-9] s, more than 1.5x main's median of 1050 s" "$work/out" ||
  fail "1700 s against 1050 s: a warning, and still exit 0"
grep -q 'Slower than 1.5×' "$work/summary" || fail "the warning goes into the job summary"

# Main's time stops at "Doc tests": with the 40 s cache save counted the
# median would be 1090 and 1600 s would pass.
setup_main; this_job 1600; check '*'
grep -q '::warning::' "$work/out" || fail "main's rust-cache save is not counted (1600 s against 1050 s warns)"

setup_main; this_job 9000; check 'od-ui od-server'
[ "$rc" = 0 ] && ! grep -q '::warning::' "$work/out" && grep -q 'tests only some crates (od-ui od-server)' "$work/out" ||
  fail "a pull request that tests some crates is not compared"
check ''
[ "$rc" = 0 ] && ! grep -q '::warning::' "$work/out" && grep -q 'not compared' "$work/out" || fail "no crate tested: not compared"

# Fewer than 10 runs of main with the job.
fresh; for i in 1 2 3 4 5 6 7 8 9; do main_run "$i" 600; done; docs_run 10
runs 1 2 3 4 5 6 7 8 9 10; this_job 9000; check '*'
[ "$rc" = 0 ] && ! grep -q '::warning::' "$work/out" && grep -q 'only 9 of the last 10 runs' "$work/out" ||
  fail "9 runs of main with the job: skipped with a notice"

# A run of main whose test job has no "Doc tests" step does not count.
fresh; for i in 1 2 3 4 5 6 7 8 9; do main_run "$i" 600; done; main_run 10 600 success "Renamed step"
runs 1 2 3 4 5 6 7 8 9 10; this_job 9000; check '*'
grep -q 'only 9 of the last 10 runs' "$work/out" || fail "a job without the Doc tests step does not count"

# The API failing.
fresh; this_job 9000; check '*'
[ "$rc" = 0 ] && grep -q "could not list main's runs" "$work/out" || fail "main's runs not readable: skipped"
setup_main; check '*'
[ "$rc" = 0 ] && grep -q "could not read this run's jobs" "$work/out" || fail "this run's jobs not readable: skipped"
setup_main; this_job 9000 "test (ubuntu-22.04)"; check '*'
[ "$rc" = 0 ] && ! grep -q '::warning::' "$work/out" && grep -q 'no job named "test (ubuntu-24.04)"' "$work/out" ||
  fail "this run has no job of that name: skipped"
# A main run whose jobs cannot be read is passed over.
setup_main; rm "$FAKE/$(key 'repos/o/r/actions/runs/5/jobs?per_page=100')"; this_job 9000; check '*'
grep -q 'only 9 of the last 10 runs' "$work/out" || fail "a main run whose jobs cannot be read is passed over"

[ "$failures" -eq 0 ] || { echo "bench test time: $failures check(s) failed" >&2; exit 1; }
echo "bench test time: all checks passed"
