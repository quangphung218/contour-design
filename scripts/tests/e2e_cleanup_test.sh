#!/usr/bin/env bash
# crates/od-ui/e2e/run.sh and qa/run.sh leave no daemon behind: a scenario that dies
# before it stops the daemon it spawned (an uncaught error), and run.sh
# itself stopped mid-scenario (SIGTERM), both end that daemon. Stand-in
# scenarios spawn `sleep` as their daemon; nothing is built
# (OD_E2E_SKIP_BUILD=1, QA_SKIP_BUILD=1).
# Usage: scripts/tests/e2e_cleanup_test.sh   (or `make test-scripts`)
set -uo pipefail
cd "$(dirname "$0")/../.."
run="$PWD/crates/od-ui/e2e/run.sh"
failures=0
fail() { echo "FAIL $1"; failures=$((failures + 1)); }
command -v node > /dev/null || { echo "FAIL node is not on PATH: the e2e runner needs it" >&2; exit 1; }

tmp="$(mktemp -d)"
cleanup() {
  # Whatever a failing case left running.
  for f in "$tmp"/*.pid; do [ -f "$f" ] && kill "$(cat "$f")" 2> /dev/null; done
  rm -rf "$tmp"
}
trap cleanup EXIT

# scenario NAME TAIL: a scenario that spawns its daemon (`sleep 300`, its
# pid in NAME.pid) as the e2e scripts do, then runs TAIL.
scenario() {
  cat > "$tmp/$1.mjs" << EOF
import { spawn } from 'node:child_process';
import { writeFileSync } from 'node:fs';
const daemon = spawn('sleep', ['300'], { stdio: 'ignore' });
writeFileSync('$tmp/$1.pid', String(daemon.pid));
$2
EOF
}

# gone PIDFILE: the process in PIDFILE ends within 5 s.
gone() {
  local pid i
  pid="$(cat "$1" 2> /dev/null)" || return 1
  for i in $(seq 1 50); do
    kill -0 "$pid" 2> /dev/null || return 0
    sleep 0.1
  done
  return 1
}

# 1. The scenario throws without stopping its daemon.
scenario crash "throw new Error('scenario failed');"
OD_E2E_SKIP_BUILD=1 "$run" "$tmp/crash.mjs" > "$tmp/crash.log" 2>&1
rc=$?
[ "$rc" != 0 ] || fail "run.sh passed a scenario that threw"
[ -f "$tmp/crash.pid" ] || fail "the crashing scenario never started its daemon: $(cat "$tmp/crash.log")"
gone "$tmp/crash.pid" || fail "a scenario that threw left its daemon running"

# 2. run.sh is stopped while the scenario runs.
scenario hang "setInterval(() => {}, 1000);"
OD_E2E_SKIP_BUILD=1 "$run" "$tmp/hang.mjs" > "$tmp/hang.log" 2>&1 &
runner=$!
for i in $(seq 1 100); do [ -f "$tmp/hang.pid" ] && break; sleep 0.1; done
if [ -f "$tmp/hang.pid" ]; then
  kill -TERM "$runner"
  wait "$runner"
  rc=$?
  [ "$rc" != 0 ] || fail "run.sh stopped by SIGTERM exited 0"
  gone "$tmp/hang.pid" || fail "run.sh stopped by SIGTERM left the scenario's daemon running"
else
  kill "$runner" 2> /dev/null
  fail "the hanging scenario never started its daemon: $(cat "$tmp/hang.log")"
fi

# 3. A scenario that passes still passes.
cat > "$tmp/pass.mjs" << 'EOF'
console.log('PASS');
EOF
OD_E2E_SKIP_BUILD=1 "$run" "$tmp/pass.mjs" > "$tmp/pass.log" 2>&1 || fail "a passing scenario failed: $(cat "$tmp/pass.log")"

# qa/run.sh runs every qa/*.qa.mjs beside it and needs `od` built: a copy
# of it in a stand-in tree, one flow file, a summary and an `od` that are
# stand-ins too.
# qa_tree NAME TAIL: that tree in $tmp/NAME-tree, its flow file the
# scenario NAME (its daemon's pid in NAME.pid).
qa_tree() {
  local tree="$tmp/$1-tree"
  mkdir -p "$tree/e2e/qa" "$tree/e2e/node_modules/playwright" "$tree/target/debug"
  cp crates/od-ui/e2e/qa/run.sh "$tree/e2e/qa/run.sh"
  cp crates/od-ui/e2e/strip-wasm-names.mjs "$tree/e2e/strip-wasm-names.mjs"
  scenario "$1" "$2"
  mv "$tmp/$1.mjs" "$tree/e2e/qa/$1.qa.mjs"
  echo "console.log('SUMMARY');" > "$tree/e2e/qa/summary.mjs"
  printf '#!/bin/sh\n' > "$tree/target/debug/od"
  chmod +x "$tree/target/debug/od"
}
qa_run() { QA_SKIP_BUILD=1 CARGO_TARGET_DIR="$tmp/$1-tree/target" "$tmp/$1-tree/e2e/qa/run.sh"; }

# 4. qa/run.sh: a flow file throws without stopping its daemon; the
# summary still runs.
qa_tree qacrash "throw new Error('flow failed');"
qa_run qacrash > "$tmp/qacrash.log" 2>&1
[ -f "$tmp/qacrash.pid" ] || fail "the crashing QA flow never started its daemon: $(cat "$tmp/qacrash.log")"
gone "$tmp/qacrash.pid" || fail "qa/run.sh: a flow file that threw left its daemon running"
grep -q SUMMARY "$tmp/qacrash.log" || fail "qa/run.sh skipped the summary after a flow file threw: $(cat "$tmp/qacrash.log")"

# 5. qa/run.sh is stopped while a flow file runs.
qa_tree qahang "setInterval(() => {}, 1000);"
# Not through qa_run: $! is then run.sh itself, not a subshell.
QA_SKIP_BUILD=1 CARGO_TARGET_DIR="$tmp/qahang-tree/target" "$tmp/qahang-tree/e2e/qa/run.sh" > "$tmp/qahang.log" 2>&1 &
runner=$!
for i in $(seq 1 100); do [ -f "$tmp/qahang.pid" ] && break; sleep 0.1; done
if [ -f "$tmp/qahang.pid" ]; then
  kill -TERM "$runner"
  wait "$runner"
  rc=$?
  [ "$rc" != 0 ] || fail "qa/run.sh stopped by SIGTERM exited 0"
  gone "$tmp/qahang.pid" || fail "qa/run.sh stopped by SIGTERM left the flow file's daemon running"
else
  kill "$runner" 2> /dev/null
  fail "the hanging QA flow never started its daemon: $(cat "$tmp/qahang.log")"
fi

# 6. OD_E2E_RETRIES=1 (CI): every scenario through the parallel runner;
# each failed one runs once more, alone. Each counts its runs in NAME.runs.
# `flip` fails its first run only, `broken` every run.
counted() {
  cat > "$tmp/$1.mjs" << EOF
import { appendFileSync, readFileSync } from 'node:fs';
appendFileSync('$tmp/$1.runs', 'x');
const runs = readFileSync('$tmp/$1.runs', 'utf8').length;
$2
EOF
}
runs() { cat "$tmp/$1.runs" 2> /dev/null | wc -c | tr -d ' '; }
suite() {
  rm -f "$tmp"/*.runs
  local specs="" s
  for s in "$@"; do specs="$specs- $tmp/$s.mjs"$'\n'; done
  OD_E2E_SKIP_BUILD=1 OD_E2E_LOGS="$tmp/logs" OD_E2E_SCENARIOS="$specs" "$run" > "$tmp/suite.log" 2>&1
}
counted flip "if (runs === 1) throw new Error('first run fails');"
counted broken "throw new Error('always fails');"
counted fine "console.log('PASS');"

OD_E2E_RETRIES=1 suite flip fine; rc=$?
[ "$rc" = 0 ] || fail "retry: a scenario that passed on its second run failed the suite: $(cat "$tmp/suite.log")"
[ "$(runs flip)/$(runs fine)" = 2/1 ] || fail "retry: want flip run 2 times, fine 1; got $(runs flip)/$(runs fine)"
[ "$(cat "$tmp/logs/flaky.txt")" = flip.mjs ] || fail "retry: flaky.txt should name flip.mjs: $(cat "$tmp/logs/flaky.txt" 2> /dev/null)"
[ -f "$tmp/logs/flip.try1.log" ] || fail "retry: the first run's log was not kept"

OD_E2E_RETRIES=1 suite broken fine; rc=$?
[ "$rc" != 0 ] || fail "retry: a scenario failing twice passed the suite"
[ "$(runs broken)" = 2 ] || fail "retry: a failing scenario must run exactly twice, ran $(runs broken)"
[ ! -s "$tmp/logs/flaky.txt" ] || fail "retry: a scenario failing twice is not flaky: $(cat "$tmp/logs/flaky.txt")"

# A scenario that says which of its cases failed gets those alone; the run
# before it and the scenarios beside it get none.
counted cases "import { writeFileSync } from 'node:fs';
appendFileSync('$tmp/cases.asked', (process.env.OD_SOME_ONLY ?? 'all') + ' ');
if (runs === 1) { writeFileSync(process.env.OD_E2E_AGAIN, 'OD_SOME_ONLY=two,four'); throw new Error('two and four fail'); }"
counted other "appendFileSync('$tmp/other.asked', (process.env.OD_SOME_ONLY ?? 'all') + ' ');
if (runs === 1) throw new Error('fails, and says no case');"
rm -f "$tmp"/*.asked
OD_E2E_RETRIES=1 suite cases other; rc=$?
[ "$rc" = 0 ] || fail "retry of cases: rc $rc: $(cat "$tmp/suite.log")"
[ "$(cat "$tmp/cases.asked")" = "all two,four " ] || fail "retry of cases: want all, then two,four; got $(cat "$tmp/cases.asked")"
[ "$(cat "$tmp/other.asked")" = "all all " ] || fail "retry with no case named: want all of it twice; got $(cat "$tmp/other.asked")"

suite flip fine; rc=$?
[ "$rc" != 0 ] || fail "no retry by default: a failed scenario passed the suite"
[ "$(runs flip)" = 1 ] || fail "no retry by default: flip ran $(runs flip) times"

OD_E2E_RETRIES=2 suite fine; rc=$?
[ "$rc" = 2 ] || fail "OD_E2E_RETRIES=2 must be refused (exit 2), got $rc"

# 7. OD_E2E_SHARD=K/N: every Nth scenario from the Kth; together the
# shards run each scenario once.
counted one "console.log('PASS');"
counted two "console.log('PASS');"
counted three "console.log('PASS');"
OD_E2E_SHARD=1/2 suite one two three; rc=$?
[ "$rc" = 0 ] && [ "$(runs one)$(runs two)$(runs three)" = 101 ] || fail "shard 1/2 should run one and three: rc $rc, runs $(runs one)$(runs two)$(runs three)"
OD_E2E_SHARD=2/2 suite one two three; rc=$?
[ "$rc" = 0 ] && [ "$(runs one)$(runs two)$(runs three)" = 010 ] || fail "shard 2/2 should run two: rc $rc, runs $(runs one)$(runs two)$(runs three)"
OD_E2E_SHARD=3/2 suite one; rc=$?
[ "$rc" = 2 ] || fail "OD_E2E_SHARD=3/2 must be refused (exit 2), got $rc"
OD_E2E_SHARD=x suite one; rc=$?
[ "$rc" = 2 ] || fail "OD_E2E_SHARD=x must be refused (exit 2), got $rc"

# 8. A scenario marked "split" runs in every shard, with the shard as its part;
# the others are shared out as before. Without a shard it runs once, whole.
counted long "appendFileSync('$tmp/long.part', (process.env.OD_E2E_PART || 'whole') + ' ');"
split_suite() {
  rm -f "$tmp"/*.runs "$tmp/long.part"
  OD_E2E_SKIP_BUILD=1 OD_E2E_LOGS="$tmp/logs" OD_E2E_SCENARIOS="- $tmp/long.mjs split
- $tmp/one.mjs
- $tmp/two.mjs" "$run" > "$tmp/suite.log" 2>&1
  echo "$?: $(runs one)$(runs two) $(cat "$tmp/long.part")"
}
[ "$(OD_E2E_SHARD=1/2 split_suite)" = "0: 10 1/2 " ] || fail "split, shard 1/2: $(OD_E2E_SHARD=1/2 split_suite)"
[ "$(OD_E2E_SHARD=2/2 split_suite)" = "0: 01 2/2 " ] || fail "split, shard 2/2: $(OD_E2E_SHARD=2/2 split_suite)"
[ "$(split_suite)" = "0: 11 whole " ] || fail "split, no shard: $(split_suite)"

[ "$failures" -eq 0 ] || { echo "e2e cleanup: $failures check(s) failed" >&2; exit 1; }
echo "e2e cleanup: all checks passed"
