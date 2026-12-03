#!/usr/bin/env bash
# Compares a bench run (scripts/bench/bench.mjs, results.json) with the
# baseline (scripts/bench/baseline.json) and prints a Markdown table.
# Usage: scripts/bench/compare.sh RESULTS BASELINE
#        scripts/bench/compare.sh --baseline RESULTS [SOURCE]
# Exit 0: every metric of the baseline measured, none slower than
#   `factor` × its baseline (2 by default).
# Exit 1: a metric slower than that, unless it is less than `slack_ms` (50
#   by default) over its baseline: a 9 ms path doubling on a busy runner is
#   noise, not a regression.
# Exit 2: a file missing or unreadable, or a metric of the baseline that the
#   run did not measure (a part that failed counts as red, not as passed).
# A metric the run measured but the baseline lacks is listed, not judged.
# --baseline prints a baseline.json holding RESULTS' medians; SOURCE (the
# CI run's URL) goes into it.
set -euo pipefail

if [ "${1:-}" = --baseline ]; then
  results="${2:?usage: compare.sh --baseline RESULTS [SOURCE]}"
  jq -e '.metrics | type == "object" and length > 0' "$results" > /dev/null 2>&1 || {
    echo "compare.sh: no metrics in $results" >&2
    exit 2
  }
  jq --arg source "${3:-}" --arg day "$(date -u +%F)" '{
    note: "Medians of scripts/bench/bench.mjs (N=5) on the GitHub ubuntu-24.04 runner, never a dev machine. Update: docs/development.md, Benchmarks.",
    source: $source, date: $day, factor: 2, slack_ms: 50,
    metrics: .metrics
  }' "$results"
  exit 0
fi

results="${1:?usage: compare.sh RESULTS BASELINE}"
baseline="${2:?usage: compare.sh RESULTS BASELINE}"
if ! jq -e . "$results" > /dev/null 2>&1; then
  echo "compare.sh: cannot read $results as JSON" >&2
  exit 2
fi
# No baseline to judge by: the run's numbers alone (a first run, from which
# a baseline is made), and red.
if ! jq -e '.metrics | type == "object" and length > 0' "$baseline" > /dev/null 2>&1; then
  echo "| metric | now ms |"
  echo "|---|---:|"
  jq -r '(.metrics // {}) | to_entries[] | "| \(.key) | \(.value) |"' "$results"
  echo
  echo "No baseline in $baseline: nothing judged."
  echo "compare.sh: no metrics in $baseline (missing or unreadable)" >&2
  exit 2
fi

# One line per metric: name, baseline, now, ratio, verdict.
rows="$(jq -r --slurpfile run "$results" '
  (.factor // 2) as $factor | (.slack_ms // 50) as $slack
  | ($run[0].metrics // {}) as $now
  | (.metrics | keys) as $known
  | (.metrics | to_entries[] | . as $e
      | ($now[$e.key]) as $v
      | if ($v | type) != "number" then [$e.key, $e.value, "-", "-", "missing"]
        else ($v / $e.value) as $r
        | [$e.key, $e.value, $v, (($r * 100 | round) / 100),
           (if $v > $factor * $e.value and $v - $e.value > $slack then "slower" else "ok" end)]
        end),
    ($now | to_entries[] | select(.key | IN($known[]) | not) | [.key, "-", .value, "-", "no baseline"])
  | @tsv' "$baseline")"

factor="$(jq -r '.factor // 2' "$baseline")"
echo "| metric | baseline ms | now ms | × baseline | |"
echo "|---|---:|---:|---:|---|"
awk -F'\t' '{ mark = ($5 == "ok") ? "ok" : ($5 == "slower" ? "**slower**" : ($5 == "missing" ? "**missing**" : $5)); printf "| %s | %s | %s | %s | %s |\n", $1, $2, $3, $4, mark }' <<< "$rows"
echo
slower="$(awk -F'\t' '$5 == "slower" { printf "%s ", $1 }' <<< "$rows")"
missing="$(awk -F'\t' '$5 == "missing" { printf "%s ", $1 }' <<< "$rows")"
if [ -n "$missing" ]; then
  echo "Not measured: $missing(a part of the bench failed; see its log)."
  echo "compare.sh: not measured: $missing" >&2
  exit 2
fi
if [ -n "$slower" ]; then
  echo "Slower than ${factor}× the baseline: $slower"
  echo "compare.sh: slower than ${factor}x the baseline: $slower" >&2
  exit 1
fi
echo "Every metric within ${factor}× the baseline."
