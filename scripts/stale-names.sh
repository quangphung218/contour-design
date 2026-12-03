#!/usr/bin/env bash
# Fails when a file still names a feature Contour removed: a guide, a README
# or a UI string that kept "Export JSX" after the export went (#500).
# The names, and the files allowed to keep each one, are in
# scripts/stale-names.txt (its header says how to read it). Searches the
# committed tree at REV (default HEAD), not the files on disk: what a push
# sends. Case is ignored; a name matches whole words only.
# Usage: scripts/stale-names.sh [REV]   (pre-push hook, docs.yml)
#   STALE_NAMES=<file>   another list (scripts/tests/stale_names_test.sh)
set -uo pipefail
cd "$(dirname "$0")/.."
rev="${1:-HEAD}"
list="${STALE_NAMES:-scripts/stale-names.txt}"
if [ ! -f "$list" ]; then
  echo "stale-names: FAIL no list at $list" >&2
  exit 1
fi

# trim TEXT: without leading and trailing blanks.
trim() { local s="$1"; s="${s#"${s%%[![:space:]]*}"}"; printf '%s' "${s%"${s##*[![:space:]]}"}"; }

# Parallel arrays (bash 3.2 on macOS has no associative ones): names[i] and
# the pathspecs that exclude the files allowed to name it, allowed[i].
names=()
allowed=()
# The guard itself names them all.
everywhere=(":(exclude)scripts/stale-names.sh" ":(exclude)scripts/stale-names.txt")
while IFS= read -r raw || [ -n "$raw" ]; do
  line="$(trim "${raw%%#*}")"
  [ -n "$line" ] || continue
  case "$raw" in
    allow[[:space:]]*) everywhere+=(":(exclude,glob)$(trim "${line#allow}")") ;;
    [[:space:]]*)
      if [ "${#names[@]}" -eq 0 ]; then
        echo "stale-names: FAIL $list: an indented allowed file before any name: $line" >&2
        exit 1
      fi
      allowed[${#names[@]} - 1]+=" :(exclude,glob)$line" ;;
    *) names+=("$line"); allowed+=("") ;;
  esac
done < "$list"
if [ "${#names[@]}" -eq 0 ]; then
  echo "stale-names: FAIL $list lists no name" >&2
  exit 1
fi

fail=0
for i in "${!names[@]}"; do
  # Word-split on purpose: one pathspec per allowed file (globs hold no space).
  # shellcheck disable=SC2206
  excludes=(${allowed[$i]})
  # git grep: 0 = matches, 1 = none, anything else (a bad pattern, no
  # repository, no REV) = could not search, which fails.
  hits="$(git -c core.quotepath=off grep -n -I -i -w -E -e "${names[$i]}" "$rev" -- . \
    ${everywhere[@]+"${everywhere[@]}"} ${excludes[@]+"${excludes[@]}"})"
  rc=$?
  if [ "$rc" -gt 1 ]; then
    echo "stale-names: FAIL could not search for \"${names[$i]}\" in $rev (git grep rc $rc)" >&2
    fail=1
    continue
  fi
  [ -n "$hits" ] || continue
  fail=1
  echo "stale-names: \"${names[$i]}\" was removed, but is still named in:" >&2
  printf '%s\n' "$hits" | sed "s|^$rev:||" | cut -c1-200 | sed 's/^/  /' >&2
done
if [ "$fail" -ne 0 ]; then
  echo "stale-names: reword those lines; a file that must keep the name (it records the removal, or reads old data) goes under the name in $list, with the reason" >&2
  exit 1
fi
echo "stale-names: ${#names[@]} removed names, none left outside the allowed files"
