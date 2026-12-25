#!/usr/bin/env bash
# Tests for .github/workflows/ci.yml, nightly.yml and nightly-rerun.yml: runs ci.yml's "Plan"
# step (which jobs a run gets) with a stand-in scripts/ci-changes.sh, and
# checks the job wiring: `CI result` waits for every job, Rust caches are
# saved from main only, actions are pinned to a commit.
# Needs ruby (YAML parsing; present on macOS and GitHub's Ubuntu runners).
# Usage: scripts/tests/ci_workflow_test.sh   (or `make test-scripts`)
set -uo pipefail
# No warnings from ruby: macOS /usr/bin/ruby warns about gems with unbuilt
# extensions on stderr, and some checks read stderr with stdout.
export RUBYOPT="-W0${RUBYOPT:+ $RUBYOPT}"
here="$(cd "$(dirname "$0")" && pwd)"
workflows="$here/../../.github/workflows"
ci="$workflows/ci.yml"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
check() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; [ -f "$work/out" ] && sed 's/^/     /' "$work/out"; failures=$((failures + 1)); fi
}

ruby -ryaml -e '
  s = YAML.load_file(ARGV[0])["jobs"]["changes"]["steps"].find { |x| x["name"] == "Plan" } or abort("no Plan step")
  print s["run"]' "$ci" > "$work/plan.sh"

# A repository with two commits, and a ci-changes.sh that prints $FAKE.
repo="$work/repo"
mkdir -p "$repo/scripts"
git -C "$repo" init -q
git -C "$repo" -c user.email=t@t -c user.name=t commit -q --allow-empty -m one
mkdir -p "$repo/crates/od-ui/src"
echo x > "$repo/crates/od-ui/src/app.rs"
echo x > "$repo/thử.md"
git -C "$repo" add crates "thử.md"
git -C "$repo" -c user.email=t@t -c user.name=t commit -q -m two
printf '#!/bin/sh\necho "base $1" >&2\nprintf "%%s\\n" $FAKE\n' > "$repo/scripts/ci-changes.sh"
chmod +x "$repo/scripts/ci-changes.sh"
# And a quick.sh that logs the files it gets and prints $FAKE_CRATES
# (`|` for a line break), or fails when FAKE_CRATES=fail.
cat > "$repo/scripts/quick.sh" <<'SH'
#!/bin/sh
[ "$1" = --ci ] || exit 9
shift
printf '%s\n' "$@" > "$RUNNER_TEMP/quick-files"
[ "$FAKE_CRATES" = fail ] && exit 1
printf '%s\n' "$FAKE_CRATES" | tr '|' '\n'
SH
chmod +x "$repo/scripts/quick.sh"

# plan EVENT ONLY [FAKE]: runs the step; its outputs, one line, in $work/out.
plan() {
  rm -f "$work/output" "$work/summary"
  rm -f "$work/quick-files"
  (cd "$repo" && env EVENT="$1" ONLY="$2" FAKE="${3-}" BEFORE="${4-}" FAKE_CRATES="${FAKE_CRATES-}" RUNNER_TEMP="$work" \
    GITHUB_OUTPUT="$work/output" GITHUB_STEP_SUMMARY="$work/summary" bash -e "$work/plan.sh") > "$work/log" 2>&1
  local rc=$?
  { [ -f "$work/output" ] && tr '\n' ' ' < "$work/output"; echo "rc=$rc"; } > "$work/out"
}
want() { grep -qxF -- "$1" "$work/out"; }

ALL_OS='["ubuntu-24.04","macos-15"]'
plan workflow_dispatch ""
check "a manual run runs every job" 'want "kind=code lint=true test-os=$ALL_OS e2e=true deny=true windows-test=true windows-build=true chrome=true packages=* doc-packages=* guards= rc=0"'
plan push full
check "only=full (nightly) runs every job" 'want "kind=code lint=true test-os=$ALL_OS e2e=true deny=true windows-test=true windows-build=true chrome=true packages=* doc-packages=* guards= rc=0"'
plan push release
check "only=release (tag) runs every test, the Windows tests included" 'want "kind=code lint=true test-os=$ALL_OS e2e=true deny=true windows-test=true windows-build=false chrome=true packages=* doc-packages=* guards= rc=0"'
plan push windows
check "only=windows runs the Windows build only" 'want "kind=code lint=false test-os=[] e2e=false deny=false windows-test=false windows-build=true chrome=false packages=* doc-packages=* guards= rc=0"'
plan push macos
check "an unknown only fails the plan" 'grep -q "rc=1" "$work/out" && grep -q "::error::unknown only" "$work/log"'

PR_CODE='kind=code lint=true test-os=["ubuntu-24.04"] e2e=true deny=true'
FAKE_CRATES="packages=od-ui|doc-packages=od-ui|guards=od-store:name_key od-mcp:stdio_entry" plan pull_request "" "kind=code windows=false"
check "a code change: lint, Linux tests, e2e, deny, no macOS job; the crates quick.sh --ci picks" 'want "$PR_CODE windows-test=false windows-build=false chrome=false packages=od-ui doc-packages=od-ui guards=od-store:name_key od-mcp:stdio_entry rc=0"'
check "a pull request is compared with the merge commit's first parent" 'grep -qx "base $(git -C "$repo" rev-parse HEAD^1)" "$work/log"'
check "quick.sh --ci gets every file the pull request changes, names outside ASCII as they are" '[ "$(cat "$work/quick-files")" = "$(printf "crates/od-ui/src/app.rs\nthử.md")" ]'
check "the summary names the crates tested" 'grep -qx "crates tested: od-ui · source guards: od-store:name_key od-mcp:stdio_entry" "$work/summary"'
FAKE_CRATES="packages=od-cli od-desktop|doc-packages=od-cli|guards=" plan pull_request "" "kind=code windows=true"
check "a code change reaching Windows adds its tests" 'want "$PR_CODE windows-test=true windows-build=false chrome=false packages=od-cli od-desktop doc-packages=od-cli guards= rc=0"'
FAKE_CRATES="packages=|doc-packages=|guards=" plan pull_request "" "kind=code windows=false"
check "a code change to no crate tests none" 'want "$PR_CODE windows-test=false windows-build=false chrome=false packages= doc-packages= guards= rc=0"'
check "the summary says no crate is tested" 'grep -qx "crates tested: none · source guards: none" "$work/summary"'
FAKE_CRATES="packages=*|doc-packages=*|guards=" plan pull_request "" "kind=code windows=false"
check "a build change tests every crate on Linux" 'want "$PR_CODE windows-test=false windows-build=false chrome=false packages=* doc-packages=* guards= rc=0"'
FAKE_CRATES=fail plan pull_request "" "kind=code windows=false"
check "quick.sh --ci failing tests every crate on Linux, with a warning in the log and the summary" 'want "$PR_CODE windows-test=false windows-build=false chrome=false packages=* doc-packages=* guards= rc=0" && grep -q "::warning::scripts/quick.sh --ci failed" "$work/log" && grep -q "quick.sh --ci failed" "$work/summary"'
FAKE_CRATES="packages=od-ui|doc-packages=od-ui|guards=" plan push "" "kind=code windows=false" abc123
check "a push to main tests every crate on Linux, whatever quick.sh would pick; no macOS job" 'want "kind=code lint=true test-os=[\"ubuntu-24.04\"] e2e=true deny=true windows-test=false windows-build=false chrome=false packages=* doc-packages=* guards= rc=0" && [ ! -e "$work/quick-files" ]'
plan pull_request "" "kind=version windows=false"
check "a version bump runs no other job" 'want "kind=version lint=false test-os=[] e2e=false deny=false windows-test=false windows-build=false chrome=false packages=* doc-packages=* guards= rc=0"'
plan pull_request "" "kind=docs windows=false"
check "a docs change runs no other job" 'want "kind=docs lint=false test-os=[] e2e=false deny=false windows-test=false windows-build=false chrome=false packages=* doc-packages=* guards= rc=0"'
plan push "" "kind=code windows=false" abc123
check "a push is compared with the commit before it" 'grep -qx "base abc123" "$work/log"'
check "the plan goes to the job summary" 'grep -q "^## Plan: changes, code" "$work/summary"'

# The wiring.
ruby -ryaml -e '
  jobs = YAML.load_file(ARGV[0])["jobs"]
  others = (jobs.keys - ["result"]).sort
  r = jobs["result"]
  puts "result needs all: #{Array(r["needs"]).sort == others}"
  puts "result if: #{r["if"]}"
  gated = (jobs.keys - ["changes", "result"]).reject { |k| Array(jobs[k]["needs"]) == ["changes"] && jobs[k]["if"].to_s.include?("needs.changes.outputs.") }
  puts "jobs not gated by changes: #{gated.join(",")}"
  caches = jobs.values.flat_map { |j| j["steps"] || [] }.select { |s| s["uses"].to_s.start_with?("Swatinem/rust-cache") }
  puts "caches: #{caches.size}, saved from main only: #{caches.all? { |s| s.dig("with", "save-if") == "${{ github.ref == \x27refs/heads/main\x27 }}" }}"
  saves = jobs.values.flat_map { |j| j["steps"] || [] }.select { |s| s["uses"].to_s.start_with?("actions/cache/save") }
  puts "cache saves: #{saves.size}, from main, a failed apt or a run without its own: #{saves.all? { |s| s["if"].to_s.include?("(github.ref == \x27refs/heads/main\x27 || steps.deps.outcome == \x27failure\x27 || !startsWith(steps.apt-cache.outputs.cache-matched-key, format(\x27apt-{0}-\x27, github.job)))") }}"
  apt = jobs.flat_map { |k, j| (j["steps"] || []).select { |s| s["run"].to_s.include?("scripts/linux-deps.sh") }.map { |s| [k, s] } }
  puts "linux-deps steps: #{apt.size}, all with a budget: #{apt.all? { |_, s| s.dig("env", "APT_BUDGET_SECONDS").to_s =~ /\A[1-9][0-9]*\z/ }}"
  e2e_runs = jobs["e2e"]["steps"].map { |s| s["run"].to_s }
  puts "e2e system packages: #{e2e_runs.any? { |r| r.include?("scripts/linux-deps.sh --playwright crates/od-ui/e2e ffmpeg") }}"
  e2e = jobs["e2e"]
  puts "e2e retries: #{e2e["env"]["OD_E2E_RETRIES"]}"
  puts "e2e shards: #{e2e["strategy"]["matrix"]["shard"].join(",")} env: #{e2e["env"]["OD_E2E_SHARD"]}"
  tests = jobs["test"]["steps"]
  step = ->(name) { tests.find { |s| s["name"] == name } || {} }
  nextest, doc, ui = step.("Tests (nextest)"), step.("Doc tests"), step.("UI bundle")
  puts "nextest: #{nextest["run"].to_s.include?("cargo nextest run --workspace --profile ci")} doc tests: #{doc["run"].to_s.include?("cargo test --workspace --doc")}"
  puts "nextest reads: #{nextest.dig("env", "PACKAGES")} #{nextest.dig("env", "GUARDS")} doc tests read: #{doc.dig("env", "PACKAGES")}"
  puts "ui bundle reads: #{ui.dig("env", "PACKAGES")}"
  puts "outputs: #{%w[packages doc-packages guards].map { |k| jobs["changes"]["outputs"][k] }.join(" ")}"
  scripts = tests.find { |s| s["run"] == "make test-scripts" } || {}
  puts "test steps with a condition: #{[scripts["if"], doc["if"]].compact.join(" / ")}"
  mac = jobs.select { |_, j| j["runs-on"].to_s.include?("macos") }.map { |k, j| "#{k} if #{j["if"]}" }
  puts "macOS jobs: #{mac.join("; ")}"
  puts "test OS: #{jobs["test"]["strategy"]["matrix"]["os"]}"
  cache = tests.find { |s| s["uses"].to_s.start_with?("Swatinem/rust-cache") } || {}
  puts "test cache on failure: #{cache.dig("with", "cache-on-failure")}"
' "$ci" > "$work/out" 2>&1
Q="'"  # a single quote, for the patterns below
check "CI result waits for every other job, even after a failure" 'grep -qx "result needs all: true" "$work/out" && grep -qx "result if: always()" "$work/out"'
check "every job but changes and CI result is picked by changes" 'grep -qx "jobs not gated by changes: " "$work/out"'
check "every Rust cache is saved from main only" 'grep -qE "^caches: [1-9][0-9]*, saved from main only: true$" "$work/out"'
check "apt package caches are saved from main, after a failed apt, or by a run that found none of its job's" 'grep -qE "^cache saves: [1-9][0-9]*, from main, a failed apt or a run without its own: true$" "$work/out"'
check "every linux-deps.sh call in ci.yml has an apt budget" 'grep -qE "^linux-deps steps: [3-9], all with a budget: true$" "$work/out"'
check "e2e installs the Playwright and ffmpeg packages through linux-deps.sh" 'grep -qx "e2e system packages: true" "$work/out"'
check "e2e runs a failed scenario once more" 'grep -qx "e2e retries: 1" "$work/out"'
check "e2e runs in two shards that together cover the list" 'grep -qx "e2e shards: 1,2 env: \${{ matrix.shard }}/2" "$work/out"'
check "the test job runs nextest and the doc tests" 'grep -qx "nextest: true doc tests: true" "$work/out"'
check "the test job takes its crates from changed paths, on every OS" 'grep -qxF "nextest reads: \${{ needs.changes.outputs.packages }} \${{ needs.changes.outputs.guards }} doc tests read: \${{ needs.changes.outputs.doc-packages }}" "$work/out" && grep -qxF "outputs: \${{ steps.plan.outputs.packages }} \${{ steps.plan.outputs.doc-packages }} \${{ steps.plan.outputs.guards }}" "$work/out"'
check "the script tests and the doc tests run on every OS" 'grep -qxF "test steps with a condition: " "$work/out"'
check "a macOS job runs only when the plan picks it: the chrome output, or the OS list of the test job" 'grep -qxF "macOS jobs: chrome-macos if needs.changes.outputs.chrome == ${Q}true$Q" "$work/out" && grep -qxF "test OS: \${{ fromJSON(needs.changes.outputs.test-os) }}" "$work/out"'
check "the macOS test job saves its build to the cache even when a test fails (nightly)" 'grep -qxF "test cache on failure: \${{ runner.os == ${Q}macOS$Q }}" "$work/out"'
check "the UI bundle step picks real or stand-in by the crates" 'grep -qxF "ui bundle reads: \${{ needs.changes.outputs.packages }}" "$work/out"'

# The test job's steps with a cargo and a make that log what they are
# asked: which crates, guards and UI bundle each plan gets.
for name in "UI bundle" "Tests (nextest)" "Doc tests"; do
  ruby -ryaml -e 'print YAML.load_file(ARGV[0])["jobs"]["test"]["steps"].find { |x| x["name"] == ARGV[1] }["run"]' "$ci" "$name" > "$work/step-${name%% *}.sh"
done
mkdir -p "$work/bin"
printf '#!/bin/sh\necho "$(basename "$0") $*" >> "$STEP_LOG"\n' > "$work/bin/cargo"
cp "$work/bin/cargo" "$work/bin/make"
chmod +x "$work/bin/cargo" "$work/bin/make"
# steps PACKAGES DOC GUARDS: runs the three steps; what they ran, one line, in $work/out.
steps() {
  : > "$work/steps"
  for f in UI Tests Doc; do
    case "$f" in Doc) pk="$2" ;; *) pk="$1" ;; esac
    env PATH="$work/bin:$PATH" STEP_LOG="$work/steps" PACKAGES="$pk" GUARDS="$3" bash -e "$work/step-$f.sh" || echo "rc=$?" >> "$work/steps"
  done
  tr '\n' ';' < "$work/steps" > "$work/out"
}
steps '*' '*' ''
check "every crate: the real UI bundle, nextest and doc tests of the workspace" '[ "$(cat "$work/out")" = "make ui-dist;cargo nextest run --workspace --profile ci;cargo test --workspace --doc;" ]'
steps 'od-ui' 'od-ui' 'od-store:name_key od-server:it:cors_sites'
check "some crates: the stand-in UI, those crates, then the guards of other crates (a file of tests/it.rs by its module)" '[ "$(cat "$work/out")" = "make ui-dist-stub;cargo nextest run --profile ci -p od-ui;cargo nextest run --profile ci -p od-store --test name_key -p od-server --test it -E (package(od-store) & binary(name_key)) | (package(od-server) & binary(it) & test(/^cors_sites::/));cargo test --doc -p od-ui;" ]'
steps 'od-desktop' '' ''
check "a crate with no library: no doc tests, no guards" '[ "$(cat "$work/out")" = "make ui-dist-stub;cargo nextest run --profile ci -p od-desktop;" ]'
steps '' '' ''
check "no crate: no test run (never the whole workspace)" '[ "$(cat "$work/out")" = "make ui-dist-stub;" ]'
steps '' '' 'od-mcp:stdio_entry'
check "guards alone run" '[ "$(cat "$work/out")" = "make ui-dist-stub;cargo nextest run --profile ci -p od-mcp --test stdio_entry -E (package(od-mcp) & binary(stdio_entry));" ]'

# rust-cache hashes CARGO_* and RUST* variables into its key: one more at
# the workflow level and no job finds main's cache (they were these four
# when main last saved).
ruby -ryaml -e 'puts YAML.load_file(ARGV[0])["env"].keys.grep(/\A(CARGO|RUST)/).sort.join(",")' "$ci" > "$work/out" 2>&1
check "the workflow env keeps the rust-cache key" 'grep -qx "CARGO_BUILD_JOBS,CARGO_INCREMENTAL,CARGO_TERM_COLOR,RUST_BACKTRACE" "$work/out"'

# Incremental builds. Locally cargo's profiles decide (dev and test on,
# release off): a one-line od-ui edit rebuilds the UI in ~20 s instead of
# ~130 s. Nothing in the repo turns them off for dev builds, and every
# workflow that builds turns them off (full builds, cached target dirs).
repo_root="$here/../.."
# Every shell script in the repo (qa/run.sh too), not the tests of scripts.
git -C "$repo_root" ls-files '*.sh' | grep -v '^scripts/tests/' | sed "s|^|$repo_root/|" > "$work/scripts"
grep -nE '^[^#]*CARGO_INCREMENTAL' "$repo_root/Makefile" $(cat "$work/scripts") "$repo_root/.cargo/config.toml" > "$work/out"
check "make, the scripts and the cargo config leave incremental builds to cargo's profiles" '[ -s "$work/scripts" ] && [ ! -s "$work/out" ]'
grep -nE '^[[:space:]]*incremental[[:space:]]*=' "$repo_root/Cargo.toml" "$repo_root/.cargo/config.toml" > "$work/out"
check "no cargo profile or config sets incremental (cargo's defaults: dev on, release off)" '[ ! -s "$work/out" ]'
: > "$work/out"
# builds FILE: the workflow runs cargo or trunk, or a make target that does.
# Targets that build nothing: docs.yml only runs make test-scripts.
builds() {
  grep -vE '^[[:space:]]*#' "$1" | grep -qE '\b(cargo|trunk)\b' && return 0
  grep -vE '^[[:space:]]*#' "$1" | grep -oE '\bmake +[a-z][a-z-]*' | awk '{print $2}' |
    grep -qvxE 'test-scripts|machete|links|commitlint|version|help|hooks|setup'
}
printf 'jobs:\n  e2e:\n    steps:\n      - run: make e2e\n' > "$work/make.yml"
printf 'jobs:\n  docs:\n    steps:\n      - run: make test-scripts\n      # cargo build\n' > "$work/docs.yml"
check "a workflow that builds only through make counts as building" 'builds "$work/make.yml" && ! builds "$work/docs.yml"'
for wf in "$workflows"/*.yml; do
  builds "$wf" || continue
  ruby -ryaml -e 'v = (YAML.load_file(ARGV[0])["env"] || {})["CARGO_INCREMENTAL"]; puts "#{File.basename(ARGV[0])}: CARGO_INCREMENTAL=#{v.inspect}" unless v == "0"' "$wf" >> "$work/out" 2>&1
done
check "every workflow that builds sets CARGO_INCREMENTAL=0" '[ ! -s "$work/out" ]'

# nightly.yml: the full tier on main, red when it fails, and never writes.
ruby -ryaml -e '
  wf = YAML.load_file(ARGV[0])
  on = wf["on"] || wf[true]
  ci = wf["jobs"]["ci"]
  puts "nightly: #{ci["uses"]} only=#{ci["with"]["only"]} cron=#{on["schedule"].map { |c| c["cron"] }.join(",")}"
  puts "permissions: #{wf["permissions"]}"
  puts "report needs ci always: #{Array(wf["jobs"]["report"]["needs"]).include?("ci") && wf["jobs"]["report"]["if"] == "always()"}"
  m = wf["jobs"]["mutants"]
  puts "mutants: needs=#{m["needs"].inspect} timeout=#{m["timeout-minutes"]} report-needs=#{Array(wf["jobs"]["report"]["needs"]).include?("mutants")}"
  run = m["steps"].find { |st| st["id"] == "mutants" }
  puts "mutants run: limit=#{run["env"]["MUTANTS_TIME_LIMIT"]} script=#{run["run"].include?("scripts/mutants-diff.sh")}"
  puts "mutants artifact: #{m["steps"].any? { |st| st["uses"].to_s.start_with?("actions/upload-artifact@") && st["with"]["path"].include?("mutants.out") }}"
' "$workflows/nightly.yml" > "$work/out" 2>&1
check "nightly runs ci.yml with only=full on a schedule" 'grep -qE "^nightly: ./.github/workflows/ci.yml only=full cron=.+" "$work/out"'
check "nightly reads only (no issue, no comment)" 'grep -qx "permissions: {\"contents\"=>\"read\"}" "$work/out" || grep -qx "permissions: {\"contents\" => \"read\"}" "$work/out"'
check "nightly reports even when CI failed" 'grep -qx "report needs ci always: true" "$work/out"'
check "nightly opens no issue" '! grep -qiE "gh issue|issues:" "$workflows/nightly.yml"'
check "nightly runs mutants beside CI, at most 60 minutes, and the report waits for it" 'grep -qx "mutants: needs=nil timeout=60 report-needs=true" "$work/out"'
check "the mutants run stops itself well inside the job limit (40 of 60 minutes)" 'grep -qx "mutants run: limit=2400 script=true" "$work/out"'
check "nightly uploads mutants.out" 'grep -qx "mutants artifact: true" "$work/out"'
# Missed mutants are a report: only a failed script turns the night red.
check "nightly result fails for a failed mutants job only, not a missed mutant" 'grep -q "if \[ \"\$MUTANTS\" = failure \]; then" "$workflows/nightly.yml"'
# Run the nightly's Mutants and Result steps as the runner does: a step
# with `shell: bash` runs `bash --noprofile --norc -eo pipefail`, one
# without `shell` runs `bash -e` (no pipefail: `… | tee` ends with tee's
# status). A stand-in scripts/mutants-diff.sh exits STUB_RC.
step_script() { # JOB STEP-NAME OUT [WORKFLOW]: writes the step's run, prints its bash flags
  ruby -ryaml -e '
    st = YAML.load_file(ARGV[0])["jobs"][ARGV[1]]["steps"].find { |s| s["name"] == ARGV[2] }
    File.write(ARGV[3], st["run"])
    puts(st["shell"] == "bash" ? "-eo pipefail" : "-e")
  ' "${4:-$workflows/nightly.yml}" "$1" "$2" "$3"
}
run_step() { # FLAGS SCRIPT: runs it in $work/step, prints the status
  (cd "$work/step" && bash --noprofile --norc $1 "$2" > "$work/step.out" 2>&1); echo $?
}
mkdir -p "$work/step/scripts"
printf '#!/usr/bin/env bash\necho "mutants-diff: stand-in"\nexit "$STUB_RC"\n' > "$work/step/scripts/mutants-diff.sh"
chmod +x "$work/step/scripts/mutants-diff.sh"
flags="$(step_script mutants Mutants "$work/mutants-step.sh")"
export BASE=HEAD~1 RUNNER_TEMP="$work/step" GITHUB_OUTPUT="$work/step/output" GITHUB_STEP_SUMMARY="$work/step/summary"
check "the Mutants step fails when scripts/mutants-diff.sh fails (pipefail through tee)" '[ "$(STUB_RC=4 run_step "$flags" "$work/mutants-step.sh")" != 0 ]'
check "the Mutants step passes when the script passes (missed mutants are status 0)" '[ "$(STUB_RC=0 run_step "$flags" "$work/mutants-step.sh")" = 0 ]'
flags="$(step_script report Result "$work/result-step.sh")"
check "nightly result is red when the mutants job failed" '[ "$(RESULT=success MUTANTS=failure run_step "$flags" "$work/result-step.sh")" = 1 ] && grep -q "the mutants job failed" "$work/step.out"'
check "nightly result is green when CI and mutants passed" '[ "$(RESULT=success MUTANTS=success run_step "$flags" "$work/result-step.sh")" = 0 ]'
check "nightly result is green when the mutants job was cancelled or skipped" '[ "$(RESULT=success MUTANTS=cancelled run_step "$flags" "$work/result-step.sh")" = 0 ] && [ "$(RESULT=success MUTANTS=skipped run_step "$flags" "$work/result-step.sh")" = 0 ]'
# ci.yml's `CI result`: only success and skipped pass. A job that no runner
# took ends as "abandoned" (24/12: macOS untested, and the check was green).
flags="$(step_script result "Every job that ran passed" "$work/ci-result-step.sh" "$ci")"
ci_result() { # RESULT-OF-TEST: the step's status, lint green and e2e left out
  NEEDS="{\"lint\":{\"result\":\"success\"},\"test\":{\"result\":\"$1\"},\"e2e\":{\"result\":\"skipped\"}}" KIND=code \
    run_step "$flags" "$work/ci-result-step.sh"
}
check "CI result is green when each job passed or was left out" '[ "$(ci_result success)" = 0 ] && [ "$(ci_result skipped)" = 0 ]'
for bad in failure cancelled abandoned timed_out ""; do
  check "CI result is red when a job ends as '$bad'" '[ "$(ci_result "$bad")" = 1 ] && grep -qF "::error::did not pass: test ($bad)" "$work/step.out"'
done

# nightly-rerun.yml: its step with a stand-in gh, which prints $JOBS for the
# list of jobs and logs a POST. A job with no runner has runner_id 0.
rerun_wf="$workflows/nightly-rerun.yml"
flags="$(step_script rerun Rerun "$work/rerun-step.sh" "$rerun_wf")"
mkdir -p "$work/gh"
cat > "$work/gh/gh" <<'SH'
#!/usr/bin/env bash
case "$*" in *POST*) echo "$*" >> "$POSTED" ;; *) printf '{"jobs":[%s]}' "$JOBS" ;; esac
SH
chmod +x "$work/gh/gh"
export POSTED="$work/posted" RUN=repos/o/r/actions/runs/7
job() { printf '{"name":"%s","conclusion":"%s","runner_id":%s}' "$1" "$2" "$3"; }
reruns() { # JOB...: does the step start the run again
  : > "$POSTED"
  [ "$(JOBS="$(IFS=,; echo "$*")" PATH="$work/gh:$PATH" run_step "$flags" "$work/rerun-step.sh")" = 0 ] || return 2
  grep -qx "api -X POST repos/o/r/actions/runs/7/rerun-failed-jobs" "$POSTED"
}
lost="$(job "full CI / test (macos-15)" cancelled 0)"
sums="$(job "full CI / CI result" failure 5),$(job "nightly result" failure 6)"
good="$(job "full CI / lint" success 4),$(job "full CI / linked" skipped 0)"
check "a night whose macOS job got no runner starts again" 'reruns "$lost" "$sums" "$good"'
check "also when mutants ran out of time" 'reruns "$lost" "$sums" "$(job "mutants on the day'"'"'s changes" cancelled 8)"'
check "also when GitHub names the end otherwise" 'reruns "$(job "full CI / Chrome on macOS (LaunchServices)" abandoned null)" "$sums"'
reruns "$lost" "$sums" "$(job "full CI / e2e (Playwright, 1/2)" failure 9)"; real=$?
check "a night with a test that failed is left as it is" '[ "$real" = 1 ]'
reruns "$sums" "$good" "$(job "mutants on the day's changes" failure 8)"; script=$?
check "a night red for its mutants script only is left as it is" '[ "$script" = 1 ]'
ruby -ryaml -e '
  wf = YAML.load_file(ARGV[0]); on = (wf["on"] || wf[true])["workflow_run"]; j = wf["jobs"]["rerun"]
  puts "names nightly: #{on["workflows"] == [YAML.load_file(ARGV[1])["name"]]} main: #{on["branches"] == ["main"]}"
  puts "ends: #{j["if"].include?("run_attempt < 4")} token: #{wf["permissions"] == {} && j["permissions"] == {"actions" => "write"}}"
  puts "code: #{j["steps"].any? { |s| s["uses"] }}"
' "$rerun_wf" "$workflows/nightly.yml" > "$work/out" 2>&1
check "nightly-rerun.yml follows the nightly of main, stops after 4 attempts and runs no code of the repository" \
  '[ "$(tr "\n" "|" < "$work/out")" = "names nightly: true main: true|ends: true token: true|code: false|" ]'
unset BASE RUNNER_TEMP GITHUB_OUTPUT GITHUB_STEP_SUMMARY POSTED RUN

# A workflow that calls ci.yml grants every permission ci.yml or one of
# its jobs asks for: else GitHub refuses to load the caller (every job,
# even one its `if` skips), and nightly and release run nothing.
ruby -ryaml -e '
  rank = { "none" => 0, "read" => 1, "write" => 2 }
  ci = YAML.load_file(ARGV[0])
  want = Hash.new(0)
  ([ci["permissions"]] + ci["jobs"].values.map { |j| j["permissions"] }).compact.each do |p|
    p.each { |k, v| want[k] = [want[k], rank[v.to_s]].max }
  end
  ARGV[1..].each do |f|
    wf = YAML.load_file(f)
    (wf["jobs"] || {}).each do |name, j|
      next unless j["uses"].to_s == "./.github/workflows/ci.yml"
      have = j["permissions"] || wf["permissions"] || {}
      short = want.select { |k, v| rank[have[k].to_s].to_i < v }.keys
      puts "#{File.basename(f)} #{name}: grants #{have.inspect}, short of #{short.join(",")}" unless short.empty?
    end
  end
' "$ci" "$workflows"/*.yml > "$work/out" 2>&1
check "every workflow that calls ci.yml grants the permissions its jobs ask for" '[ ! -s "$work/out" ]'
grep -l "uses: ./.github/workflows/ci.yml" "$workflows"/*.yml | wc -l | tr -d " " > "$work/out"
check "nightly.yml and release.yml call ci.yml (the check above reads them)" 'grep -qx 2 "$work/out"'

# Playwright's `--with-deps` runs its own `sudo apt-get`: no time limit
# (`timeout` stopped npx but left that apt-get holding the dpkg lock), no
# retry, no .deb cache; on 18-19/11 it took 35 to 44 minutes. The e2e job
# gets those packages from linux-deps.sh --playwright instead.
check "no Playwright --with-deps in any workflow" '! grep -n -- "--with-deps" "$workflows"/*.yml | grep -vE "^[^:]+:[0-9]+: *#"'

# The msrv job: its toolchain is Cargo.toml's rust-version, the default
# (rust-cache keys on it) before the check; no rust-version fails the job.
ruby -ryaml -e '
  steps = YAML.load_file(ARGV[0])["jobs"]["msrv"]["steps"]
  print steps.find { |s| s["name"] == "Toolchain from rust-version" }["run"]
  File.write(ARGV[1], steps.map { |s| s["run"] || s["uses"].to_s.sub(/@.*/, "") }.compact.join("\n"))
' "$ci" "$work/msrv-steps" > "$work/msrv-step.sh"
msrv_dir="$work/msrv"
mkdir -p "$msrv_dir/bin"
printf '#!/bin/sh\necho "$(basename "$0") $*" >> "$STEP_LOG"\n' > "$msrv_dir/bin/rustup"
cp "$msrv_dir/bin/rustup" "$msrv_dir/bin/rustc"
chmod +x "$msrv_dir/bin/rustup" "$msrv_dir/bin/rustc"
cp "$here/../../Cargo.toml" "$msrv_dir/Cargo.toml"
want_v="$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' "$here/../../Cargo.toml")"
: > "$work/msrv-log"
(cd "$msrv_dir" && env PATH="$msrv_dir/bin:$PATH" STEP_LOG="$work/msrv-log" bash -eo pipefail "$work/msrv-step.sh" > /dev/null)
check "the msrv job installs Cargo.toml's rust-version ($want_v) and makes it the default" '[ -n "$want_v" ] && grep -qx "rustup toolchain install $want_v --profile minimal" "$work/msrv-log" && grep -qx "rustup default $want_v" "$work/msrv-log"'
sed -i.bak '/^rust-version/d' "$msrv_dir/Cargo.toml"
check "the msrv job fails with no rust-version" '! (cd "$msrv_dir" && env PATH="$msrv_dir/bin:$PATH" STEP_LOG=/dev/null bash -eo pipefail "$work/msrv-step.sh" > /dev/null 2>&1)'
check "the msrv job sets the toolchain before rust-cache, and checks every target with the lock file" 'awk "/rustup default/{d=NR} /Swatinem\/rust-cache/{c=NR} /^cargo check --workspace --all-targets --locked\$/{k=NR} END{exit !(d && c > d && k > c)}" "$work/msrv-steps"'

# Every action is pinned to a full commit SHA.
grep -hE '^\s*-?\s*uses:' "$workflows"/*.yml | grep -vE 'uses: \./' | grep -vE '@[0-9a-f]{40}( |$)' > "$work/out"
check "every action is pinned to a commit SHA" '[ ! -s "$work/out" ]'

[ "$failures" -eq 0 ] || { echo "ci workflow: $failures check(s) failed" >&2; exit 1; }
echo "ci workflow: all checks passed"
