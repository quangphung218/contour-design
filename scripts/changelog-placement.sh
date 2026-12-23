#!/usr/bin/env bash
# Only a release writes entries into CHANGELOG.md: `make version` gathers
# them from changelog.d/, where each pull request adds a file of its own.
# Lines added straight to CHANGELOG.md conflict on GitHub (it ignores
# `merge=union`) and could land in a section already released (#231, #260,
# beta.47), which never reaches a release page.
# Fails when a bullet this branch adds to CHANGELOG.md is outside a
# `## [x.y.z]` section that this branch adds too. A release PR passes, with
# the Highlights it writes in its own section (beta.93, beta.94); it fails
# when changelog.d/ still has files, which its notes would miss.
# Usage: scripts/changelog-placement.sh <base> <head> [CHANGELOG.md]
set -uo pipefail
base="${1:?base}"; head="${2:?head}"; file="${3:-CHANGELOG.md}"
fail() { echo "changelog-placement: $*" >&2; exit 1; }
fork="$(git merge-base "$base" "$head")" || fail "cannot compare $base with $head"
work="$(mktemp -d)" || fail "no temporary directory"
trap 'rm -rf "$work"' EXIT

git diff --no-color --no-ext-diff -U0 "$fork" "$head" -- "$file" > "$work/diff" || fail "cannot diff $file"
[ -s "$work/diff" ] || exit 0
git show "$head:$file" > "$work/head.md" || fail "cannot read $file at $head"
# A file that is new on this branch has no released section yet.
git show "$fork:$file" > "$work/fork.md" 2> /dev/null || : > "$work/fork.md"
bad=0

# Line numbers, in head, of the bullets added.
awk '
  /^@@/ { split($3, a, ","); sub(/^\+/, "", a[1]); n = a[1]; hunk = 1; next }
  hunk && /^\+/ { if ($0 ~ /^\+[ \t]*[-*+][ \t]/) print n; n++ }
' "$work/diff" > "$work/added"
# The bullets outside a section this branch adds, to stdout; the versions of
# the sections it adds, to $work/new.
: > "$work/new"
awk -v file="$file" -v new="$work/new" '
  function version(line) { sub(/^## \[/, "", line); sub(/\].*/, "", line); return line }
  FILENAME == ARGV[1] { if (/^## \[/) released[version($0)] = 1; next }
  FILENAME == ARGV[2] { added[$1] = 1; next }
  /^## / {
    ours = /^## \[[0-9]+\.[0-9]+\.[0-9]+[^]]*\]/ && !(version($0) in released)
    if (ours) print version($0) > new
  }
  (FNR in added) && !ours { printf "%s:%d: entry added by hand: %s\n", file, FNR, substr($0, 1, 80); bad = 1 }
  END { exit bad }
' "$work/fork.md" "$work/added" "$work/head.md" || {
  bad=1
  cat >&2 <<TXT
changelog-placement: only a release PR (make version) adds entries to $file. To fix it:
  1. Write the line(s) to changelog.d/<slug>.<group>.md, for example changelog.d/export-timeout.fixed.md
     (groups: highlights, added, changed, removed, fixed, security; CONTRIBUTING.md, "Changelog lines").
  2. Put $file back: git checkout "\$(git merge-base origin/main HEAD)" -- $file
TXT
}

# A release PR that merges main after `make version` can bring in more files:
# their code is in this release, their lines would wait for the next one. A
# version that has its tag is out (a hotfix merged back into main): the files
# of main are then for the next release.
while IFS= read -r v; do
  git rev-parse -q --verify "refs/tags/v$v" > /dev/null && continue
  while IFS= read -r -d '' f; do
    [ "$f" != changelog.d/README.md ] || continue
    echo "$f: not in the notes of $v"
    bad=2
  done < <(git ls-tree -r -z --name-only "$head" -- changelog.d/)
  [ "$bad" -ne 2 ] || cat >&2 <<TXT
changelog-placement: these files came after make version. To fix it: move their lines into the
  section [$v] of $file, under the heading of their group, then delete the files (git rm).
TXT
done < "$work/new"
[ "$bad" -eq 0 ] || exit 1
