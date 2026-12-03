#!/usr/bin/env bash
# Builds the release UI bundle and `od`, times the main user paths
# (scripts/bench/bench.mjs) and compares them with scripts/bench/baseline.json
# (scripts/bench/compare.sh, whose exit code it returns).
# Usage: scripts/bench/run.sh [--quick] [part…]
#   --quick              one run of each metric instead of five (N=1)
#   part…                start seed home deck token export (default all;
#                        home, deck, token and export need seed)
#   BENCH_SKIP_BUILD=1   reuse the built UI bundle and `od`
#   BENCH_OUT=DIR        keep results.json, the table and the logs there
#                        (default: a new temporary folder, printed)
# Needs trunk, node with crates/od-ui/e2e's packages (npm ci) and their
# browsers (npx playwright install chromium webkit), Chrome (PDF, PPTX,
# MP4), ffmpeg, perl (the mock agent) and jq. The release build of od takes
# 10-20 minutes cold and several GB of memory: on a dev machine run it once.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"

n=5
parts=()
for a in "$@"; do
  case "$a" in
    --quick) n=1 ;;
    -h|--help) sed -n '2,16p' "$0"; exit 0 ;;
    -*) echo "run.sh: unknown option $a" >&2; exit 2 ;;
    *) parts+=("$a") ;;
  esac
done

for tool in node jq perl ffmpeg ffprobe; do
  command -v "$tool" > /dev/null || { echo "run.sh: $tool not found" >&2; exit 2; }
done
[ -d "$root/crates/od-ui/e2e/node_modules/playwright" ] || {
  echo "run.sh: no Playwright: (cd crates/od-ui/e2e && npm ci && npx playwright install chromium webkit)" >&2
  exit 2
}

if [ -z "${BENCH_SKIP_BUILD:-}" ]; then
  (cd "$root/crates/od-ui" && trunk build --release)
  cargo build --release -p od-cli --bin od --manifest-path "$root/Cargo.toml"
fi
target_dir="$(cargo metadata --format-version 1 --no-deps --manifest-path "$root/Cargo.toml" | jq -r .target_directory)"
od="$target_dir/release/od"
[ -x "$od" ] || { echo "run.sh: $od not built" >&2; exit 2; }
[ -f "$root/crates/od-ui/dist/index.html" ] || { echo "run.sh: no UI bundle in crates/od-ui/dist" >&2; exit 2; }

# A new folder every run: results.json holds only what this run measured.
if [ -n "${BENCH_OUT:-}" ]; then
  mkdir -p "$BENCH_OUT"
  out="$(cd "$BENCH_OUT" && pwd)"
  rm -rf "$out/work"
else
  out="$(mktemp -d "${TMPDIR:-/tmp}/contour-bench.XXXXXX")"
fi
work="$out/work"
mkdir -p "$work/bin"
echo "bench: $out (N=$n)"

# The daemon's PATH is this folder, /usr/bin and /bin: the mock agent, and
# ffmpeg wherever it is installed (Homebrew on macOS).
cp "$here/agent/claude" "$work/bin/claude"
chmod +x "$work/bin/claude"
for tool in ffmpeg ffprobe; do ln -s "$(command -v "$tool")" "$work/bin/$tool"; done

rc=0
(cd "$root" && N="$n" BENCH_BIN="$work/bin" OD_UI_DIST="$root/crates/od-ui/dist" OD_RESOURCE_ROOT="$root/content" \
  node "$here/bench.mjs" "$od" "$work" ${parts[@]+"${parts[@]}"}) 2>&1 | tee "$out/bench.log" || rc=$?
# No results.json: the bench stopped before its first metric.
[ -f "$work/results.json" ] || echo '{"metrics":{}}' > "$work/results.json"
cp "$work/results.json" "$out/results.json"
cmp=0
"$here/compare.sh" "$out/results.json" "$here/baseline.json" > "$out/table.md" || cmp=$?
cat "$out/table.md"
echo "bench: results in $out/results.json, table in $out/table.md"
if [ "$rc" -ne 0 ]; then
  echo "run.sh: bench.mjs failed (exit $rc), see $out/bench.log" >&2
  [ "$cmp" -ne 0 ] || cmp=2
fi
exit "$cmp"
