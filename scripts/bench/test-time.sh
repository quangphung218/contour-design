#!/usr/bin/env bash
# CI, last step of a pull request's Linux test job: warns (never fails)
# when this job took more than 1.5× the median of the same job in the last
# 10 successful pushes to main.
# Usage: scripts/bench/test-time.sh   (in GitHub Actions; reads gh api)
# Reads GITHUB_REPOSITORY, GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT, GH_TOKEN, and:
#   JOB       the job's name (default "test (ubuntu-24.04)")
#   PACKAGES  the crates this job tested (changed paths' `packages`)
# Time measured: from the job's start to the end of its "Doc tests" step,
# here as on main, so main's rust-cache save (pull requests save none)
# does not count. A pull request that tests only some crates runs a
# different job from main's, which tests them all: it is not compared.
# Any data missing (an API error, fewer than 10 runs of main) skips the
# check with a notice. Always exits 0.
set -uo pipefail

job="${JOB:-test (ubuntu-24.04)}"
step="Doc tests"
want=10
repo="${GITHUB_REPOSITORY:?}"
run="${GITHUB_RUN_ID:?}"
attempt="${GITHUB_RUN_ATTEMPT:-1}"
summary="${GITHUB_STEP_SUMMARY:-/dev/null}"

skip() {
  echo "::notice::test job time not compared: $1"
  printf '%s\n' "Test job time: not compared ($1)." >> "$summary"
  exit 0
}

if [ "${PACKAGES-}" != '*' ]; then
  skip "this pull request tests only some crates (${PACKAGES:-none}), main tests them all"
fi

# Seconds since the epoch of an ISO 8601 time from the API, by jq: BSD date
# (macOS) has no -d.
epoch='sub("\\.[0-9]+Z$"; "Z") | fromdateiso8601'

started="$(gh api "repos/$repo/actions/runs/$run/attempts/$attempt/jobs?per_page=100" \
  --jq ".jobs[] | select(.name == \"$job\") | .started_at | $epoch" 2> /dev/null | head -n1)" ||
  skip "could not read this run's jobs"
[ -n "$started" ] || skip "no job named \"$job\" in this run"
now="$(date -u +%s)"
this=$((now - started))

ids="$(gh api "repos/$repo/actions/workflows/ci.yml/runs?branch=main&event=push&status=success&per_page=40" \
  --jq '.workflow_runs[].id' 2> /dev/null)" || skip "could not list main's runs"
times=()
for id in $ids; do
  # The job's start to the end of the step; nothing when the job did not
  # run or pass (a docs-only push skips it) or has no such step.
  t="$(gh api "repos/$repo/actions/runs/$id/jobs?per_page=100" --jq "
    .jobs[] | select(.name == \"$job\" and .conclusion == \"success\")
    | (.started_at | $epoch) as \$s
    | .steps[] | select(.name == \"$step\" and .conclusion == \"success\")
    | (.completed_at | $epoch) - \$s" 2> /dev/null | head -n1)" || continue
  case "$t" in '' | *[!0-9]*) continue ;; esac
  times+=("$t")
  [ "${#times[@]}" -lt "$want" ] || break
done
[ "${#times[@]}" -ge "$want" ] || skip "only ${#times[@]} of the last $want runs of \"$job\" on main found"

median="$(printf '%s\n' "${times[@]}" | sort -n | awk '{ v[NR] = $1 } END { print int((v[int((NR + 1) / 2)] + v[int(NR / 2) + 1]) / 2) }')"
line="Test job time: ${this} s, main's median ${median} s over $want runs."
echo "$line"
printf '%s\n' "$line" >> "$summary"
# More than 1.5×: 2 × this > 3 × median, in whole seconds.
if [ $((2 * this)) -gt $((3 * median)) ]; then
  echo "::warning::the test job took ${this} s, more than 1.5x main's median of ${median} s (last $want pushes): a test or build step got slower?"
  printf '%s\n' "**Slower than 1.5× main's median.**" >> "$summary"
fi
exit 0
