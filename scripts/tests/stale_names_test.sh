#!/usr/bin/env bash
# Tests for scripts/stale-names.sh: a removed feature's name in a file fails
# with file:line, unless the list allows that file for every name or for
# that name; the committed tree is what counts; a search that cannot run
# fails. Then the real list against this repository.
# Usage: scripts/tests/stale_names_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
script="$here/../stale-names.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
check() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; sed 's/^/     /' "$work/out"; failures=$((failures + 1)); fi
}

repo="$work/repo"
mkdir -p "$repo/scripts" "$repo/docs/qa"
cp "$script" "$repo/scripts/"
cat > "$repo/scripts/stale-names.txt" <<'TXT'
# a comment
allow CHANGELOG.md   # the history
allow docs/qa/**

gen[-_ ]?ui
  docs/removed.md    # records the removal
vibe
export[-_ ]?jsx|react \(jsx\)
TXT
git -C "$repo" init -q
commit() { git -C "$repo" add -A && git -C "$repo" -c user.email=t@t -c user.name=t commit -q --allow-empty -m "$1"; }
# run [ARGS…]: the script in the repository; output and rc in $work/out.
run() { (cd "$repo" && scripts/stale-names.sh "$@") > "$work/out" 2>&1; echo "rc=$?" >> "$work/out"; }

printf 'Nothing removed here.\nThe vibes are good.\n' > "$repo/README.md"
commit clean
run
check "no removed name: passes" 'grep -qx "rc=0" "$work/out"'
check "a name matches whole words only (vibes is not vibe)" 'grep -qx "rc=0" "$work/out"'

printf 'One\nExport to HTML or React (JSX).\n' > "$repo/README.md"
commit jsx
run
check "a removed name fails and names file:line" 'grep -qx "rc=1" "$work/out" && grep -qF "README.md:2:Export to HTML or React (JSX)." "$work/out"'

printf 'One\nExport to HTML.\n' > "$repo/README.md"
printf 'Removed: GenUI surfaces.\n' > "$repo/CHANGELOG.md"
mkdir -p "$repo/docs/qa/run1"
printf 'Step 4: Vibe answered.\n' > "$repo/docs/qa/run1/notes.md"
commit allowed
run
check "a file allowed for every name passes (a file, a ** glob)" 'grep -qx "rc=0" "$work/out"'

printf 'Gen-UI surfaces were removed.\n' > "$repo/docs/removed.md"
commit per-name
run
check "a file allowed for one name passes for that name" 'grep -qx "rc=0" "$work/out"'
printf 'Gen-UI surfaces were removed.\nThe Vibe CLI too.\n' > "$repo/docs/removed.md"
commit other-name
run
check "a file allowed for one name fails for another" 'grep -qx "rc=1" "$work/out" && grep -qF "docs/removed.md:2:The Vibe CLI too." "$work/out" && ! grep -q "docs/removed.md:1" "$work/out"'

printf 'Gen-UI surfaces were removed.\n' > "$repo/docs/removed.md"
printf 'Try GENUI.\n' > "$repo/docs/guide.md"
commit upper
run
check "case is ignored" 'grep -qx "rc=1" "$work/out" && grep -qF "docs/guide.md:1:Try GENUI." "$work/out"'

# The committed tree counts, not the disk: a fix not committed yet still
# fails, a new mention not committed yet does not.
printf 'Try it.\n' > "$repo/docs/guide.md"
run
check "a mention fixed on disk but not committed still fails" 'grep -qx "rc=1" "$work/out" && grep -qF "docs/guide.md:1" "$work/out"'
commit fixed
printf 'Export JSX here.\n' > "$repo/docs/draft.md"
run
check "a mention on disk only (not committed) passes" 'grep -qx "rc=0" "$work/out"'
run HEAD~1
check "REV picks the tree searched" 'grep -qx "rc=1" "$work/out" && grep -qF "docs/guide.md:1" "$work/out"'
rm "$repo/docs/draft.md"

# A search that cannot run fails, never passes.
run no-such-rev
check "a missing REV fails (could not search)" 'grep -qx "rc=1" "$work/out" && grep -q "could not search" "$work/out"'
STALE_NAMES="$work/missing.txt" run
check "a missing list fails" 'grep -qx "rc=1" "$work/out" && grep -q "no list" "$work/out"'
printf '# only comments\nallow CHANGELOG.md\n' > "$work/empty.txt"
STALE_NAMES="$work/empty.txt" run
check "a list with no name fails" 'grep -qx "rc=1" "$work/out" && grep -q "lists no name" "$work/out"'
printf 'gen(ui\n' > "$work/bad.txt"
STALE_NAMES="$work/bad.txt" run
check "a pattern git grep cannot read fails" 'grep -qx "rc=1" "$work/out" && grep -q "could not search" "$work/out"'
printf '  docs/x.md\ngenui\n' > "$work/orphan.txt"
STALE_NAMES="$work/orphan.txt" run
check "an allowed file before any name fails" 'grep -qx "rc=1" "$work/out" && grep -q "before any name" "$work/out"'
outside="$work/outside"
mkdir -p "$outside/scripts"
cp "$script" "$repo/scripts/stale-names.txt" "$outside/scripts/"
(cd "$outside" && GIT_CEILING_DIRECTORIES="$work" scripts/stale-names.sh) > "$work/out" 2>&1
echo "rc=$?" >> "$work/out"
check "outside a git repository fails (could not search)" 'grep -qx "rc=1" "$work/out" && grep -q "could not search" "$work/out"'

# This repository, with the real list: no removed name outside its files.
"$script" > "$work/out" 2>&1
echo "rc=$?" >> "$work/out"
check "this repository names no removed feature outside the allowed files" 'grep -qx "rc=0" "$work/out"'

[ "$failures" -eq 0 ] && echo "stale names: all checks passed" || { echo "stale names: $failures failed"; exit 1; }
