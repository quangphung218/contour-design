#!/usr/bin/env bash
# Builds the UI bundle and the `od` daemon, then runs the Playwright e2e
# against the real daemon with the mock `claude` CLI in e2e/mock-agent.
# Usage: crates/od-ui/e2e/run.sh [script.mjs…]   (from anywhere; needs trunk,
# node, npm). With arguments, runs only those scripts, one after another
# (e.g. demo.mjs). Without, runs every scenario, OD_E2E_JOBS at a time
# (default 3 on CI, 2 elsewhere: each scenario has its own browser and
# daemon, and the debug UI bundle takes about 1 GB per tab).
#   OD_E2E_SKIP_BUILD=1  reuse the built UI bundle, `od` and node_modules
#   OD_E2E_RETRIES=1     run each scenario that failed once more, on its own
#                        (CI sets it). One that passes then is flaky: listed
#                        in test-results/logs/flaky.txt, and the run passes.
#                        0 (the default) or 1; never more. A scenario that
#                        wrote NAME=cases into the file $OD_E2E_AGAIN gets
#                        that variable then, and runs those cases alone.
#   OD_E2E_SHARD=K/N     run only every Nth scenario of the list, starting
#                        with the Kth (CI runs 1/2 and 2/2 side by side). A
#                        scenario marked "split" runs in each shard, which
#                        gives it OD_E2E_PART=K/N: every Nth of its cases.
# A scenario that dies before it stops its daemon (an uncaught error, run.sh
# itself stopped) leaves no `od daemon start` behind: each scenario runs in
# a process group of its own, ended when the scenario ends and on exit.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ui="$here/.."
root="$(cd "$ui/../.." && pwd)"

if [ -z "${OD_E2E_SKIP_BUILD:-}" ]; then
  (cd "$ui" && trunk build)
  cargo build -p od-cli --bin od --manifest-path "$root/Cargo.toml"
fi
# The debug wasm without its 454 MB `name` section (see the script: WebKit
# on the Linux runner left page fetches open with it, #407).
node "$here/strip-wasm-names.mjs" "$ui/dist"
target_dir="$(cargo metadata --format-version 1 --no-deps --manifest-path "$root/Cargo.toml" | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>console.log(JSON.parse(s).target_directory))')"

cd "$here"
if [ -z "${OD_E2E_SKIP_BUILD:-}" ]; then
  [ -d node_modules/playwright ] && [ -d node_modules/axe-core ] || npm ci --no-audit --no-fund
fi
export OD_UI_DIST="$ui/dist" OD_E2E_BIN="$target_dir/debug/od" OD_MOCK_AGENTS="$here/mock-agent" \
  OD_RESOURCE_ROOT="$root/content"
# A fixed port collides when two worktrees run the e2e at once, so each
# script gets a free port of its own, taken right before it starts, unless
# OD_E2E_PORT is given (then the scripts use it and the next twenty
# ports). The ports come from 20000-32767, below the ephemeral range on
# Linux (32768-60999) and macOS (49152-65535): a port from listen(0) lies in
# that range, and the browser's client sockets, open or in TIME_WAIT for a
# minute, took base + n before its script bound it ("Address already in
# use" on CI).
fixed_port="${OD_E2E_PORT:-}"
free_port() {
  node -e '
    const net = require("net");
    const pick = (left) => {
      const port = 20000 + Math.floor(Math.random() * 12768);
      const s = net.createServer().once("error", () => {
        if (left > 0) pick(left - 1); else process.exit(1);
      });
      s.listen(port, "127.0.0.1", () => { console.log(port); s.close(); });
    };
    pick(50);'
}

# Job control: every background job gets a process group of its own, whose
# id is the job's pid, so `kill -- -PID` ends the scenario's node and the
# daemon it spawned, even once node is gone. Scenarios no longer get the
# terminal's Ctrl+C themselves: run.sh traps it and ends their groups.
set -m
pids=()
# end_group PID: ends what is left of the scenario PID started.
end_group() { kill -TERM -- "-$1" 2>/dev/null || true; }
cleanup() {
  for pid in ${pids[@]+"${pids[@]}"}; do end_group "$pid"; done
}
trap cleanup EXIT
trap 'exit 130' INT TERM

if [ $# -gt 0 ]; then
  [ -n "$fixed_port" ] || { OD_E2E_PORT="$(free_port)"; export OD_E2E_PORT; }
  for script in "$@"; do
    node "$script" &
    pids=($!)
    rc=0
    wait "${pids[0]}" || rc=$?
    end_group "${pids[0]}"
    pids=()
    [ "$rc" = 0 ] || exit "$rc"
  done
  exit 0
fi

# Every scenario, as "PORT_VARIABLE script", the longest first so the last
# ones to start are short. With OD_E2E_PORT, a script's port is
# OD_E2E_PORT + its offset (in the script). The preview bridge needs no
# daemon and no port ("-").
specs=(
  "OD_E2E_EDIT_PORT edit.e2e.mjs split"      # + 33; the Edit button (Chromium and WebKit)
  "OD_E2E_C4_PORT c4-depth.e2e.mjs"          # + 9; 19 languages × 12 screens
  "OD_E2E_FILES_PORT files.e2e.mjs"          # + 5
  "OD_E2E_CHAT_PORT chat.e2e.mjs"            # + 4
  "OD_E2E_MANAGE_PORT manage.e2e.mjs"        # + 3
  "OD_E2E_LIB_PORT library.e2e.mjs"          # + 2
  "OD_E2E_PORT studio.e2e.mjs"               # + 0
  "OD_E2E_PREVIEW_PORT preview.e2e.mjs"      # + 6 (track C1)
  "OD_E2E_A11Y_PORT a11y.e2e.mjs"            # + 10; axe-core, narrow windows
  "OD_E2E_FOCUS_PORT focus-walk.e2e.mjs"     # + 29; Tab through every screen (Chromium and WebKit)
  "OD_E2E_CLIP_PORT clip-sweep.e2e.mjs"      # + 30; cut text on every screen (Chromium and WebKit)
  "OD_E2E_UPDATES_PORT updates.e2e.mjs"      # + 11; stub GitHub Releases
  "OD_E2E_C3_PORT c3-runtimes.e2e.mjs"       # + 8
  "OD_E2E_C2_PORT c2.e2e.mjs"                # + 7
  "OD_E2E_DS_PORT design-system.e2e.mjs"     # + 1
  "OD_E2E_MOTION_PORT motion.e2e.mjs"        # + 15; MP4 through `od media`
  "- bridge.e2e.mjs"                         # Chromium and WebKit, no daemon
  "- keys.e2e.mjs"                           # Chromium and WebKit, no daemon
  "OD_E2E_REVIEW_PORT review.e2e.mjs"        # + 17; 2026-11-04 design review
  "OD_E2E_POLISH_PORT polish.e2e.mjs"        # + 14; beta.7 design review
  "OD_E2E_USAGE_PORT usage.e2e.mjs"          # + 12; Settings ▸ About ▸ usage
  "OD_E2E_SETUP_PORT setup.e2e.mjs"          # + 13; first-run setup
  "OD_E2E_GALLERY_PORT gallery.e2e.mjs"      # + 16; a remixed gallery deck
  "OD_E2E_ROUTES_PORT routes.e2e.mjs"        # + 18; screens left through the router
  "OD_E2E_NEXT_PORT next-steps.e2e.mjs"      # + 19; suggestions under a turn
  "OD_E2E_IDLE_PORT idle.e2e.mjs"            # + 20; a hidden window stops its work
  "OD_E2E_INBOX_PORT inbox.e2e.mjs"          # + 21; no message center: results on cards
  "OD_E2E_BUNDLE_PORT bundle.e2e.mjs"        # + 22; what a first load downloads
  "OD_E2E_FRAMES_PORT frames.e2e.mjs"        # + 23; thumbnails and covers near the view
  "OD_E2E_DETAILS_PORT ui-details.e2e.mjs"   # + 24; tables, narrow Studio, tabs, search, placeholder
  "OD_E2E_FIND_PORT find.e2e.mjs"            # + 26; find in project (#529)
  "OD_E2E_COMPARE_PORT compare.e2e.mjs"     # + 25; version compare (Chromium and WebKit)
  "OD_E2E_UNDO_PORT undo-turn.e2e.mjs"       # + 27; Undo this turn (#525)
  "OD_E2E_BYOK_PORT byok.e2e.mjs"            # + 31; API-key turns, a stub provider (#659, #660, #663, #689)
  "OD_E2E_HOME_PORT home-types.e2e.mjs"      # + 32; the eight types, template cards (#665)
  "OD_E2E_DEVICES_PORT devices.e2e.mjs"     # + 28; Phone and Tablet frames (Chromium and WebKit)
)
# For scripts/tests/e2e_cleanup_test.sh: other scenarios, one spec a line.
if [ -n "${OD_E2E_SCENARIOS:-}" ]; then
  specs=()
  while IFS= read -r line; do [ -z "$line" ] || specs+=("$line"); done <<< "$OD_E2E_SCENARIOS"
fi
# "VAR script split" → "VAR script", in `split` too.
split=" "
for i in "${!specs[@]}"; do
  [[ "${specs[$i]}" == *" split" ]] || continue
  specs[i]="${specs[$i]% split}"
  split="$split${specs[$i]#* } "
done
# A shard: the list is longest first, so every Nth spec gives each shard
# about the same time. One that is too long for that is split: at 26 minutes,
# edit.e2e took a job of its own past its limit.
if [ -n "${OD_E2E_SHARD:-}" ]; then
  [[ "$OD_E2E_SHARD" =~ ^([1-9][0-9]*)/([1-9][0-9]*)$ ]] && [ "${BASH_REMATCH[1]}" -le "${BASH_REMATCH[2]}" ] ||
    { echo "OD_E2E_SHARD must be K/N with 1 <= K <= N, not '$OD_E2E_SHARD'" >&2; exit 2; }
  shard_k="${BASH_REMATCH[1]}" shard_n="${BASH_REMATCH[2]}"
  all=("${specs[@]}")
  specs=()
  export OD_E2E_PART="$OD_E2E_SHARD"
  i=0
  for spec in "${all[@]}"; do
    if [[ "$split" == *" ${spec#* } "* ]]; then specs+=("$spec"); continue; fi
    [ $((i % shard_n)) -ne $((shard_k - 1)) ] || specs+=("$spec")
    i=$((i + 1))
  done
  [ "${#specs[@]}" -gt 0 ] || { echo "e2e: shard $OD_E2E_SHARD has no scenario" >&2; exit 0; }
fi
retries="${OD_E2E_RETRIES:-0}"
[[ "$retries" =~ ^[01]$ ]] || { echo "OD_E2E_RETRIES must be 0 or 1, not '$retries'" >&2; exit 2; }

jobs_max="${OD_E2E_JOBS:-$([ -n "${CI:-}" ] && echo 3 || echo 2)}"
[[ "$jobs_max" =~ ^[1-9][0-9]*$ ]] || { echo "OD_E2E_JOBS must be a positive number, not '$jobs_max'" >&2; exit 2; }
# One log per scenario, printed whole when it ends, so lines of scenarios
# running together do not interleave.
logs="${OD_E2E_LOGS:-$here/test-results/logs}"
rm -rf "$logs"
mkdir -p "$logs"

# Running scenarios, as parallel arrays (bash 3.2 on macOS has neither
# associative arrays nor `wait -n`).
pids=() names=() starts=() running=()
used_ports=" "
failed=() failed_specs=() flaky=()
started_all=$(date +%s)

# start VAR SCRIPT [NAME=cases]: the last one only for a run again.
start() {
  local var="$1" script="$2" port vars=()
  [ -z "${3:-}" ] || vars=("$3")
  local name
  name="$(basename "$script" .mjs)"
  vars+=("OD_E2E_AGAIN=$logs/$name.again")
  if [ "$var" = - ] || [ -n "$fixed_port" ]; then
    env "${vars[@]}" node "$script" >"$logs/$name.log" 2>&1 &
  else
    # Two scenarios starting together must not draw the same port.
    port="$(free_port)"
    while [[ "$used_ports" == *" $port "* ]]; do port="$(free_port)"; done
    used_ports="$used_ports$port "
    env "${vars[@]}" "$var=$port" node "$script" >"$logs/$name.log" 2>&1 &
  fi
  pids+=($!) names+=("$name") starts+=("$(date +%s)") running+=("$var $script")
}

# Waits until one scenario ends, prints its log and drops it from the arrays.
reap() {
  local i rc
  while :; do
    for i in "${!pids[@]}"; do
      kill -0 "${pids[$i]}" 2>/dev/null && continue
      rc=0
      wait "${pids[$i]}" || rc=$?
      end_group "${pids[$i]}"
      local name="${names[$i]}" took=$(($(date +%s) - starts[i]))
      echo "--- ${name} ($([ "$rc" = 0 ] && echo PASS || echo "FAIL, exit $rc"), ${took}s)"
      cat "$logs/$name.log"
      [ "$rc" = 0 ] || { failed+=("$name"); failed_specs+=("${running[$i]}"); }
      unset 'pids[i]' 'names[i]' 'starts[i]' 'running[i]'
      pids=(${pids[@]+"${pids[@]}"}) names=(${names[@]+"${names[@]}"}) starts=(${starts[@]+"${starts[@]}"})
      running=(${running[@]+"${running[@]}"})
      return
    done
    sleep 1
  done
}

echo "e2e: ${#specs[@]} scenarios${OD_E2E_SHARD:+ (shard $OD_E2E_SHARD)}, $jobs_max at a time; logs in $logs"
for spec in "${specs[@]}"; do
  while [ "${#pids[@]}" -ge "$jobs_max" ]; do reap; done
  start "${spec%% *}" "${spec#* }"
done
while [ "${#pids[@]}" -gt 0 ]; do reap; done

# Each failed scenario once more, alone, its first log kept as NAME.try1.log.
: > "$logs/flaky.txt"
if [ "$retries" = 1 ] && [ "${#failed[@]}" -gt 0 ]; then
  again=("${failed_specs[@]}")
  failed=() failed_specs=()
  for spec in "${again[@]}"; do
    script="${spec#* }"
    name="$(basename "$script" .mjs)"
    mv "$logs/$name.log" "$logs/$name.try1.log"
    cases="$(cat "$logs/$name.again" 2>/dev/null || true)"
    echo "--- ${name}: failed; running it again on its own (OD_E2E_RETRIES=1)${cases:+, $cases}"
    start "${spec%% *}" "$script" "$cases"
    reap
    if [[ " ${failed[*]-} " != *" $name "* ]]; then
      flaky+=("$name")
      echo "$(basename "$script")" >> "$logs/flaky.txt"
    fi
  done
fi

echo "--- e2e: $(( ${#specs[@]} - ${#failed[@]} ))/${#specs[@]} passed in $(($(date +%s) - started_all))s"
if [ "${#flaky[@]}" -gt 0 ]; then
  echo "--- flaky (failed, then passed on their own): ${flaky[*]}"
fi
if [ "${#failed[@]}" -gt 0 ]; then
  # The failing logs again, last, where CI shows them.
  for name in "${failed[@]}"; do
    echo "--- FAIL ${name}: $logs/$name.log"
    cat "$logs/$name.log"
  done
  echo "e2e failed: ${failed[*]}" >&2
  exit 1
fi
