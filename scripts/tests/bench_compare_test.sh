#!/usr/bin/env bash
# Tests for scripts/bench/compare.sh (a bench run against the baseline) and
# for bench.mjs leaving no metric of an earlier run behind.
# Usage: scripts/tests/bench_compare_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bench="$here/../bench"
compare="$bench/compare.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
fail() { echo "FAIL $1"; sed 's/^/     /' "$work/out"; failures=$((failures + 1)); }

base='{"factor":2,"slack_ms":50,"metrics":{"export_pdf":1000,"first_token":9,"home_cold":150}}'
echo "$base" > "$work/baseline.json"
# run JSON: compare.sh on a results.json holding JSON; its exit code in $rc.
run() {
  printf '%s\n' "$1" > "$work/results.json"
  "$compare" "$work/results.json" "$work/baseline.json" > "$work/out" 2>&1
  rc=$?
}

run '{"metrics":{"export_pdf":1900,"first_token":12,"home_cold":160}}'
[ "$rc" = 0 ] || fail "within 2x: passes (rc $rc)"
grep -q '^| export_pdf | 1000 | 1900 | 1.9 | ok |$' "$work/out" || fail "the table lists each metric with its ratio"

run '{"metrics":{"export_pdf":2100,"first_token":12,"home_cold":160}}'
[ "$rc" = 1 ] || fail "a metric over 2x its baseline: exit 1 (rc $rc)"
grep -q '^| export_pdf | 1000 | 2100 | 2.1 | \*\*slower\*\* |$' "$work/out" || fail "the slower metric is marked"
grep -q 'Slower than 2× the baseline: export_pdf' "$work/out" || fail "the slower metric is named"

run '{"metrics":{"export_pdf":2000,"first_token":12,"home_cold":160}}'
[ "$rc" = 0 ] || fail "exactly 2x is not slower (rc $rc)"

# 9 ms → 40 ms: over 2x but only 31 ms over, under slack_ms.
run '{"metrics":{"export_pdf":1000,"first_token":40,"home_cold":150}}'
[ "$rc" = 0 ] || fail "a short path over 2x but under slack_ms over its baseline passes (rc $rc)"
run '{"metrics":{"export_pdf":1000,"first_token":60,"home_cold":150}}'
[ "$rc" = 1 ] || fail "a short path over 2x and over slack_ms: exit 1 (rc $rc)"

run '{"metrics":{"export_pdf":1000,"home_cold":150}}'
[ "$rc" = 2 ] || fail "a metric of the baseline not measured: exit 2, never a pass (rc $rc)"
grep -q 'first_token | 9 | - | - | \*\*missing\*\*' "$work/out" || fail "the metric not measured is listed"

run '{"metrics":{"export_pdf":1000,"first_token":9,"home_cold":150,"new_path":70}}'
[ "$rc" = 0 ] || fail "a metric the baseline lacks is listed, not judged (rc $rc)"
grep -q '^| new_path | - | 70 | - | no baseline |$' "$work/out" || fail "the metric without a baseline is listed"

run '{"daemon":"crashed"}'
[ "$rc" = 2 ] || fail "results without metrics: exit 2 (rc $rc)"
printf 'not json' > "$work/results.json"
"$compare" "$work/results.json" "$work/baseline.json" > "$work/out" 2>&1; rc=$?
[ "$rc" = 2 ] || fail "results that are not JSON: exit 2 (rc $rc)"
"$compare" "$work/none.json" "$work/baseline.json" > "$work/out" 2>&1; rc=$?
[ "$rc" = 2 ] || fail "no results file: exit 2 (rc $rc)"
echo '{"metrics":{}}' > "$work/empty.json"
echo '{"metrics":{"a":1}}' > "$work/results.json"
"$compare" "$work/results.json" "$work/empty.json" > "$work/out" 2>&1; rc=$?
[ "$rc" = 2 ] || fail "a baseline without metrics: exit 2 (rc $rc)"
grep -q '^| a | 1 |$' "$work/out" || fail "a baseline without metrics: the run's numbers are listed all the same"
"$compare" "$work/results.json" "$work/none.json" > "$work/out" 2>&1; rc=$?
[ "$rc" = 2 ] && grep -q '^| a | 1 |$' "$work/out" || fail "no baseline file: exit 2, the run's numbers listed (rc $rc)"

# --baseline: a baseline.json from a run, which then compares clean.
echo '{"metrics":{"a":10,"b":2000}}' > "$work/results.json"
"$compare" --baseline "$work/results.json" https://example.invalid/run/1 > "$work/new.json" 2> "$work/out"; rc=$?
[ "$rc" = 0 ] && [ "$(jq -c '[.metrics, .factor, .slack_ms, .source]' "$work/new.json")" = '[{"a":10,"b":2000},2,50,"https://example.invalid/run/1"]' ] ||
  fail "--baseline writes the run's medians, factor 2, slack 50 and the source (rc $rc)"
"$compare" "$work/results.json" "$work/new.json" > "$work/out" 2>&1 || fail "a run compares clean with the baseline made from it"
"$compare" --baseline "$work/empty.json" > "$work/out" 2>&1; rc=$?
[ "$rc" = 2 ] || fail "--baseline from a run without metrics: exit 2 (rc $rc)"

# The baseline in the repository is one compare.sh reads.
jq -e '.metrics | length > 0 and all(.[]; type == "number" and . > 0)' "$bench/baseline.json" > "$work/out" 2>&1 ||
  fail "scripts/bench/baseline.json holds positive metrics"
jq -e '.source | test("^https://github.com/.+/actions/runs/[0-9]+")' "$bench/baseline.json" > "$work/out" 2>&1 ||
  fail "scripts/bench/baseline.json names the CI run it comes from"

# bench.mjs: a results.json left in the folder by an earlier run is gone
# when this run measures nothing (an `od` that exits at once), and the run
# fails instead of waiting for a daemon that is not there.
if command -v node > /dev/null; then
  mkdir -p "$work/stale"
  echo '{"metrics":{"daemon_start_empty":170}}' > "$work/stale/results.json"
  printf '#!/bin/sh\nexit 1\n' > "$work/od"
  chmod +x "$work/od"
  N=1 PORT=1 node "$bench/bench.mjs" "$work/od" "$work/stale" start > "$work/out" 2>&1; rc=$?
  [ "$rc" != 0 ] || fail "bench.mjs fails when the daemon exits before answering"
  grep -q 'exited before /api/health' "$work/out" || fail "bench.mjs says the daemon exited"
  ! grep -q daemon_start_empty "$work/stale/results.json" 2> /dev/null || fail "bench.mjs leaves no metric of an earlier run"
else
  echo "node not found" > "$work/out"
  fail "bench.mjs checks need node"
fi

[ "$failures" -eq 0 ] || { echo "bench compare: $failures check(s) failed" >&2; exit 1; }
echo "bench compare: all checks passed"
