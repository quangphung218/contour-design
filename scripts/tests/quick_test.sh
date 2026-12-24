#!/usr/bin/env bash
# Tests for the crate selection of scripts/quick.sh (`make quick`) against
# this workspace's real crate graph (cargo metadata, nothing is built).
# Usage: scripts/tests/quick_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
script="$here/../quick.sh"
failures=0
# expect NAME WANT FILE…: the selected crates, space-separated.
expect() {
  local name="$1" want="$2" got
  shift 2
  got="$("$script" --packages "$@" | tr '\n' ' ' | sed 's/ $//')"
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name"; echo "     want: $want"; echo "     got:  $got"; failures=$((failures + 1)); fi
}

expect "a crate and its direct dependents" "od-job od-mcp-client od-runtime od-term" crates/od-job/src/lib.rs
expect "only direct dependents, not theirs" "od-cli od-content od-contracts od-export od-mcp od-preview od-runs od-runtime od-server od-store od-ui od-ui-core od-ui-library od-ui-model od-ui-studio" crates/od-contracts/src/lib.rs
expect "a crate nothing depends on, and the crates whose UI scans read it" "od-ui od-ui-core od-ui-model" crates/od-ui/src/app.rs
expect "od-ui-core: its dependents, and od-ui-model whose scan reads it" "od-ui od-ui-core od-ui-library od-ui-model od-ui-studio" crates/od-ui-core/src/api.rs
expect "the desktop app" "od-desktop" apps/desktop/src/main.rs
expect "two crates" "od-desktop od-media od-server" crates/od-media/src/lib.rs apps/desktop/build.rs
expect "docs select nothing" "" docs/development.md docs/spec.md
expect "the READMEs and STATUS select od-runtime, whose test counts the agents in them" "od-runtime" README.md
expect "README.vi.md selects od-runtime" "od-runtime" README.vi.md
expect "docs/STATUS.md selects od-runtime" "od-runtime" docs/STATUS.md
expect "docs/getting-started.md selects od-runtime" "od-runtime" docs/getting-started.md
expect "LICENSE selects od-server, whose test serves it" "od-server" LICENSE
expect "NOTICE selects od-content and od-server, whose tests read it" "od-content od-server" NOTICE
expect "THIRD-PARTY-LICENSES selects od-server, whose test serves it" "od-server" THIRD-PARTY-LICENSES
expect "content selects the crates whose tests read it" "od-cli od-content od-export od-preview od-render-cdp od-server od-ui-library od-ui-model" content/skills/a/SKILL.md
expect "od-content's prompts select od-render-cdp, whose deck test includes one" "od-cli od-content od-desktop od-render-cdp od-server od-ui-model" crates/od-content/prompts/legacy/DECK_FRAMEWORK_DIRECTIVE.md
expect "od-ui's strings and guide select od-ui-model and od-ui-studio, whose tests read them" "od-ui od-ui-model od-ui-studio" crates/od-ui/locales/de.txt crates/od-ui/docs/guide.en.md
expect "the nextest config selects every crate" "*" .config/nextest.toml
expect "the preview bridge selects the crates that embed it" "od-preview od-render-cdp" bridges/od-bridge.js
expect "Cargo.lock selects every crate" "*" Cargo.lock crates/od-ui/src/app.rs
expect "a workspace Cargo.toml selects every crate" "*" Cargo.toml
expect "a crate's own Cargo.toml selects that crate" "od-cli od-export od-render-cdp od-server" crates/od-export/Cargo.toml
expect "a prefix of a crate name is not that crate" "" crates/od-ui-extra/x.rs

# --ci: what CI's test job runs for a pull request (ci.yml).
# expect_ci NAME WANT FILE…: the four lines, joined by " | ".
expect_ci() {
  local name="$1" want="$2" got
  shift 2
  got="$("$script" --ci "$@" | tr '\n' '|' | sed 's/|$//; s/|/ | /g')"
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name"; echo "     want: $want"; echo "     got:  $got"; failures=$((failures + 1)); fi
}
guards="od-store:name_key od-store:list_files_sites od-server:it:cors_sites od-server:it:reference_downloads od-mcp:stdio_entry od-server:it:docs_point_to_real_tests"
expect_ci "ci: od-ui pulls in only the crates whose UI scans read it, not od-store" \
  "packages=od-ui od-ui-core od-ui-model | doc-packages=od-ui od-ui-core od-ui-model | guards=$guards | macos-packages=od-ui od-ui-core od-ui-model" crates/od-ui/src/app.rs
expect_ci "ci: od-contracts pulls in every crate that depends on it, however far (od-desktop); macOS only the direct ones" \
  "packages=od-cli od-content od-contracts od-desktop od-export od-mcp od-preview od-render-cdp od-runs od-runtime od-server od-store od-ui od-ui-core od-ui-library od-ui-model od-ui-studio | doc-packages=od-cli od-content od-contracts od-export od-mcp od-preview od-render-cdp od-runs od-runtime od-server od-store od-ui od-ui-core od-ui-library od-ui-model od-ui-studio | guards= | macos-packages=od-cli od-content od-contracts od-export od-mcp od-preview od-runs od-runtime od-server od-store od-ui od-ui-core od-ui-library od-ui-model od-ui-studio" \
  crates/od-contracts/src/lib.rs
expect_ci "ci: od-store reaches od-desktop through od-server" \
  "packages=od-cli od-desktop od-mcp od-preview od-runtime od-server od-store | doc-packages=od-cli od-mcp od-preview od-runtime od-server od-store | guards= | macos-packages=od-cli od-desktop od-mcp od-preview od-runtime od-server od-store" \
  crates/od-store/src/lib.rs
expect_ci "ci: content selects the crates whose tests read it, not their dependents; no guard (no .rs)" \
  "packages=od-cli od-content od-export od-preview od-render-cdp od-server od-ui-library od-ui-model | doc-packages=od-cli od-content od-export od-preview od-render-cdp od-server od-ui-library od-ui-model | guards= | macos-packages=od-cli od-content od-export od-preview od-render-cdp od-server od-ui-library od-ui-model" \
  content/skills/a/SKILL.md
expect_ci "ci: the desktop app has no library: no doc tests; the source guards run" \
  "packages=od-desktop | doc-packages= | guards=$guards | macos-packages=od-desktop" apps/desktop/src/main.rs
expect_ci "ci: a guard already in the list is not run twice" \
  "packages=od-cli od-desktop od-server | doc-packages=od-cli od-server | guards=od-store:name_key od-store:list_files_sites od-mcp:stdio_entry | macos-packages=od-cli od-desktop od-server" \
  crates/od-server/src/lib.rs
expect_ci "ci: a README selects od-runtime, whose test reads it, not its dependents" \
  "packages=od-runtime | doc-packages=od-runtime | guards= | macos-packages=od-runtime" README.md
expect_ci "ci: the workflow and scripts select no crate" \
  "packages= | doc-packages= | guards= | macos-packages=" .github/workflows/ci.yml scripts/quick.sh Makefile
expect_ci "ci: Cargo.lock selects every crate" "packages=* | doc-packages=* | guards= | macos-packages=*" Cargo.lock crates/od-ui/src/app.rs
expect_ci "ci: the nextest config selects every crate" "packages=* | doc-packages=* | guards= | macos-packages=*" .config/nextest.toml
# --guards: what make quick runs beside its crates. Its list of crates is
# shorter than CI's, so it can hold a guard that CI runs with a crate.
expect_guards() {
  local name="$1" want="$2" got
  shift 2
  got="$("$script" --guards "$@" | tr '\n' ' ' | sed 's/ $//')"
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name"; echo "     want: $want"; echo "     got:  $got"; failures=$((failures + 1)); fi
}
expect_guards "guards: a UI change runs every source guard" "$guards" crates/od-ui/src/app.rs
expect_guards "guards: not those of a crate that is tested whole" "od-store:name_key od-store:list_files_sites od-mcp:stdio_entry" crates/od-server/src/lib.rs
expect_guards "guards: none without a .rs file" "" content/skills/a/SKILL.md README.md
expect_guards "guards: none when every crate is tested" "" Cargo.lock crates/od-ui/src/app.rs
# make quick itself, on a throwaway repository: scripts/quick.sh with a cargo
# that logs its arguments and hands `metadata` a fixed crate graph.
fake="$(mktemp -d)"
mkdir -p "$fake/repo/scripts" "$fake/repo/crates/od-ui/src" "$fake/bin"
cp "$script" "$fake/repo/scripts/quick.sh"
echo 'fn a() {}' > "$fake/repo/crates/od-ui/src/app.rs"
git -C "$fake/repo" init -q
git -C "$fake/repo" add -A
git -C "$fake/repo" -c user.email=t@t -c user.name=t commit -q -m one
echo 'fn b() {}' >> "$fake/repo/crates/od-ui/src/app.rs"
cat > "$fake/bin/cargo" <<'SH'
#!/bin/sh
case "$*" in
  metadata*) [ -z "$FAKE_BROKEN" ] || exit 101
     printf '{"packages":[{"name":"od-ui","manifest_path":"%s/crates/od-ui/Cargo.toml","dependencies":[],"targets":[{"kind":["lib"]}]}]}' "$FAKE_ROOT" ;;
  "nextest --version") [ -n "$FAKE_NEXTEST" ] ;;
  *) echo "$*" >> "$FAKE_LOG"
     case "$*" in *"--test name_key"*) exit "${FAKE_GUARD:-0}" ;; esac ;;
esac
SH
chmod +x "$fake/bin/cargo"
# quick NEXTEST GUARD: runs it; the cargo calls in $fake/log, its exit code in $rc.
quick() {
  : > "$fake/log"
  (cd "$fake/repo" && env PATH="$fake/bin:$PATH" QUICK_BASE=HEAD FAKE_ROOT="$(pwd -P)" FAKE_LOG="$fake/log" \
    FAKE_NEXTEST="$1" FAKE_GUARD="$2" FAKE_BROKEN="${FAKE_BROKEN-}" scripts/quick.sh > "$fake/out" 2>&1)
  rc=$?
}
holds() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; sed 's/^/     /' "$fake/log" "$fake/out"; failures=$((failures + 1)); fi
}
quick 1 0
holds "make quick runs the guards with nextest, each cut to its scan" \
  '[ "$rc" = 0 ] && grep -qF "nextest run -p od-store --test name_key" "$fake/log" && grep -qF "(package(od-server) & binary(it) & test(/^cors_sites::/))" "$fake/log"'
quick 1 1
holds "make quick is red when a guard is (nextest)" '[ "$rc" != 0 ] && ! grep -q "quick: passed" "$fake/out"'
quick "" 0
holds "make quick runs every guard without nextest" \
  '[ "$rc" = 0 ] && grep -qx "test -p od-server --test it cors_sites::" "$fake/log" && [ "$(grep -c "^test -p .* --test " "$fake/log")" = "$(wc -w <<< "$guards" | tr -d " ")" ]'
quick "" 1
holds "make quick is red when a guard is (cargo test)" '[ "$rc" != 0 ] && ! grep -q "quick: passed" "$fake/out"'
FAKE_BROKEN=1 quick 1 0
holds "make quick is red when cargo cannot read the workspace" '[ "$rc" != 0 ] && ! grep -q "fmt only" "$fake/out"'
rm -rf "$fake"

# Without cargo, --ci fails (CI then runs everything) instead of printing an empty list.
if PATH="/usr/bin:/bin" CARGO_HOME=/nonexistent RUSTUP_HOME=/nonexistent "$script" --ci crates/od-ui/src/app.rs > /dev/null 2>&1; then
  echo "FAIL ci: --ci fails when cargo cannot read the workspace"; failures=$((failures + 1))
else
  echo "ok   ci: --ci fails when cargo cannot read the workspace"
fi

# make quick reads the file names with core.quotepath=off: a name outside
# ASCII reaches the selection as it is.
work="$(mktemp -d)"
git -C "$work" init -q
printf 'x\n' > "$work/thử.rs"
listed="$(git -C "$work" -c core.quotepath=off ls-files --others --exclude-standard)"
rm -rf "$work"
expect "a file name outside ASCII selects its crate" "od-job od-mcp-client od-runtime od-term" "crates/od-job/src/$listed"
if grep -q 'git -c core.quotepath=off diff' "$script" && grep -q 'git -c core.quotepath=off ls-files' "$script"; then
  echo "ok   quick.sh lists changed files with core.quotepath=off"
else
  echo "FAIL quick.sh lists changed files with core.quotepath=off"; failures=$((failures + 1))
fi

[ "$failures" -eq 0 ] || { echo "quick: $failures check(s) failed" >&2; exit 1; }
echo "quick: all checks passed"
