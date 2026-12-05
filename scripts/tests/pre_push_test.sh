#!/usr/bin/env bash
# Tests for .githooks/pre-push: which checks run for which change, that a
# failure names its fix and the other checks still run, that the commit is
# checked (not the files on disk), and that its checkout is removed after.
# The checks are stand-ins that log their call; cargo is one on PATH.
# Usage: scripts/tests/pre_push_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
hook="$here/../../.githooks/pre-push"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
check() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; sed 's/^/     /' "$work/out"; failures=$((failures + 1)); fi
}

# A stand-in: logs its name and arguments; fails when named in $FAIL.
stub='#!/bin/sh
n="$(basename "$0")"
echo "$n $*" >> "$LOG"
case " $FAIL " in *" $n "*) exit 1 ;; esac
exit 0'
mkdir -p "$work/bin"
cat > "$work/bin/cargo" <<'SH'
#!/bin/sh
echo "cargo $*" >> "$LOG"
case "$*" in
  "deny --version") [ "${NO_DENY-}" = 1 ] && exit 101 ;;
  # rustfmt reads the files of the checkout it runs in.
  "fmt --all --check") ! grep -q bad fmt-state 2> /dev/null || exit 1 ;;
esac
exit 0
SH
chmod +x "$work/bin/cargo"

repo="$work/repo"
mkdir -p "$repo/scripts/tests" "$repo/docs"
for s in commitlint.sh changelog-lint.sh changelog-placement.sh stale-names.sh check-links.sh \
  licenses.py workspace-hack.py foo.sh; do
  printf '%s\n' "$stub" > "$repo/scripts/$s"
done
printf '%s\n# checks scripts/foo.sh\n' "$stub" > "$repo/scripts/tests/foo_test.sh"
printf '%s\n# checks nothing that changes\n' "$stub" > "$repo/scripts/tests/bar_test.sh"
chmod +x "$repo"/scripts/* "$repo"/scripts/tests/*
echo good > "$repo/fmt-state"
git -C "$repo" init -q
commit() { git -C "$repo" add -A && git -C "$repo" -c user.email=t@t -c user.name=t commit -q -m "$1"; }
commit base
git -C "$repo" update-ref refs/remotes/origin/main HEAD

# push [ENV…]: runs the hook in the repository; the calls (one line each,
# "; "-joined), its stderr and rc in $work/out.
push() {
  : > "$work/log"
  (cd "$repo" && env PATH="$work/bin:$PATH" LOG="$work/log" FAIL="" "$@" "$hook") > "$work/stdout" 2> "$work/stderr"
  local rc=$?
  { echo "calls: $(sed 's/ *$//' "$work/log" | paste -sd ';' - | sed 's/;/; /g')"; sed 's/^/stderr: /' "$work/stderr"; echo "rc=$rc"; } > "$work/out"
}
called() { grep -q "^calls: .*$1" "$work/out"; }
always="commitlint.sh .*; changelog-lint.sh; changelog-placement.sh .*; cargo fmt --all --check; stale-names.sh; cargo deny --version; cargo deny check licenses advisories bans sources"

push
check "no change: the checks that always run, and pass" 'grep -qx "calls: $always" "$work/out" && grep -qx "rc=0" "$work/out"'

echo text > "$repo/docs/a.md"
commit docs
push
check "a Markdown change adds the link check" 'grep -qx "calls: $always; check-links.sh" "$work/out" && grep -qx "rc=0" "$work/out"'
git -C "$repo" reset -q --hard origin/main

echo lock > "$repo/Cargo.lock"
commit lock
push
check "Cargo.lock adds licenses and the workspace hack" 'grep -qx "calls: $always; licenses.py check; workspace-hack.py --check" "$work/out"'
git -C "$repo" reset -q --hard origin/main

mkdir -p "$repo/content/x"
echo text > "$repo/content/x/SKILL.md"
commit content
push
check "a content/ change adds licenses and the bundled tests" 'grep -q "licenses.py check; cargo test -q -p od-content --test bundled" "$work/out" && grep -qx "rc=0" "$work/out"'
git -C "$repo" reset -q --hard origin/main

mkdir -p "$repo/crates/a"
echo '[package]' > "$repo/crates/a/Cargo.toml"
commit manifest
push
check "a crate's Cargo.toml adds the workspace hack, not licenses" 'grep -qx "calls: $always; workspace-hack.py --check" "$work/out"'
git -C "$repo" reset -q --hard origin/main

echo '# changed' >> "$repo/scripts/foo.sh"
commit script
push
check "a changed script runs the script tests that name it, not the others" 'grep -qx "calls: $always; foo_test.sh" "$work/out"'
git -C "$repo" reset -q --hard origin/main
echo '# changed' >> "$repo/scripts/tests/bar_test.sh"
commit test
push
check "a changed script test runs itself" 'grep -qx "calls: $always; bar_test.sh" "$work/out"'
git -C "$repo" reset -q --hard origin/main

echo bad > "$repo/fmt-state"
mkdir -p "$repo/docs"
echo text > "$repo/docs/a.md"
commit unformatted
push FAIL="commitlint.sh"
check "a failure names the fix; every later check still runs; the push fails" \
  'grep -q "^stderr: pre-push: failed: cargo fmt --all --check$" "$work/out" && grep -q "^stderr: pre-push:   fix: cargo fmt --all$" "$work/out" && grep -q "^stderr: pre-push: failed: scripts/commitlint.sh" "$work/out" && called "check-links.sh" && grep -qx "rc=1" "$work/out"'
# The commit is checked, not the disk: fixed on disk only still fails.
echo good > "$repo/fmt-state"
push
check "a fix on disk but not committed: the commit still fails" 'grep -q "^stderr: pre-push: failed: cargo fmt --all --check$" "$work/out" && grep -qx "rc=1" "$work/out"'
commit formatted
echo bad > "$repo/fmt-state"
push
check "a file being edited (not committed) does not block the push" 'grep -qx "rc=0" "$work/out"'
git -C "$repo" checkout -q -- fmt-state
git -C "$repo" worktree list > "$work/out"
check "the hook's checkout is removed after it" '[ "$(wc -l < "$work/out")" -eq 1 ]'
git -C "$repo" reset -q --hard origin/main

push NO_DENY=1
check "cargo-deny missing fails, naming how to install it" 'grep -q "^stderr: pre-push:   fix: cargo install cargo-deny --locked" "$work/out" && ! called "cargo deny check" && grep -qx "rc=1" "$work/out"'

git -C "$repo" update-ref -d refs/remotes/origin/main
push
check "no origin/main: nothing to compare with, nothing runs" 'grep -qx "calls: " "$work/out" && grep -qx "rc=0" "$work/out"'

[ "$failures" -eq 0 ] && echo "pre-push: all checks passed" || { echo "pre-push: $failures failed"; exit 1; }
