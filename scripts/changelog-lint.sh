#!/usr/bin/env bash
# Keeps CHANGELOG entries to one short line each, so the release page reads
# as a list a user can scan (CONTRIBUTING.md, "Changelog lines"). Every bullet
# must:
#   - fit on one line (no wrapped continuation lines),
#   - have at most MAX_WORDS words (default 25), PR references not counted.
# Details belong in the pull request and in docs/, not in the CHANGELOG.
# In CHANGELOG.md this holds above the `<!-- changelog-lint: stop -->` marker.
#
# A directory (changelog.d) holds the lines of the next release, one file per
# pull request, which scripts/version.sh gathers. Each entry in it must:
#   - be a regular file named <slug>.<group>.md, the group one of $groups,
#     without a character that git quotes (", \, control): ci-changes.sh reads
#     a quoted name as code, and the release PR would run every job,
#   - hold at least one bullet, and nothing but bullets and blank lines,
#   - link only to https:// addresses: a relative link breaks when the line
#     moves from changelog.d/ to CHANGELOG.md.
# README.md (it keeps the directory in git) and .DS_Store are skipped.
# Usage: scripts/changelog-lint.sh [FILE|DIRECTORY…]
#   (default: CHANGELOG.md changelog.d)
set -uo pipefail
max="${MAX_WORDS:-25}"
groups="highlights added changed removed fixed security"
bad=0

# lint_lines FILE ENTRIES_ONLY: the line rules; with ENTRIES_ONLY=1 any line
# that is no bullet is an error too. The name goes through the environment:
# awk -v would read a backslash in it as an escape.
lint_lines() {
  LINT_FILE="$1" awk -v max="$max" -v only="$2" '
  BEGIN { file = ENVIRON["LINT_FILE"] }
  { sub(/\r$/, "") }
  !only && /<!-- changelog-lint: stop -->/ { exit }
  !only && /^## / { inbullet = 0; next }
  /^- / {
    inbullet = 1; entries++
    text = substr($0, 3)
    gsub(/\(#[0-9]+(, #[0-9]+)*\)/, "", text)
    n = split(text, w, /[ \t]+/); words = 0
    for (i = 1; i <= n; i++) if (w[i] ~ /[[:alnum:]]/) words++
    if (words > max) {
      printf "%s:%d: %d words (max %d): %s\n", file, NR, words, max, substr($0, 1, 80) "…"
      bad++
    } else if (only && text !~ /[^[:space:][:punct:]]/) {
      printf "%s:%d: an entry with no text\n", file, NR
      bad++
    }
    if (only) {
      gsub(/`[^`]*`/, "", text)
      while (match(text, /\]\([ \t]*<?|(src|href)="/)) {
        text = substr(text, RSTART + RLENGTH)
        if (text !~ /^https?:\/\//) {
          printf "%s:%d: a relative link breaks in CHANGELOG.md; use an https:// address\n", file, NR
          bad++
        }
      }
    }
    next
  }
  /^[ \t]+[^ \t]/ && inbullet {
    printf "%s:%d: a CHANGELOG entry is one line; continuation found\n", file, NR
    bad++; next
  }
  /^[ \t]*$/ { inbullet = 0; next }
  only {
    printf "%s:%d: not an entry, each line starts with \"- \": %s\n", file, NR, substr($0, 1, 80)
    bad++
  }
  END {
    if (only && !entries && !bad) { printf "%s: empty, it has no \"- \" line\n", file; bad++ }
    if (bad) exit 1
  }' < "$1"
}

# lint_dir DIR: every entry of a changelog.d.
lint_dir() {
  local f name group known
  if [ ! -r "$1" ] || [ ! -x "$1" ]; then
    echo "$1: cannot read this directory"
    bad=1
    return
  fi
  while IFS= read -r -d '' f; do
    name="${f##*/}"
    case "$name" in README.md | .DS_Store) continue ;; esac
    if [ -L "$f" ] || [ ! -f "$f" ]; then
      echo "$f: not a regular file; an entry is a file directly in $1/"
      bad=1
      continue
    fi
    # <slug>.<group>.md; a leading dot would hide the file from a glob.
    known=0
    for group in $groups; do
      case "$name" in
        .* | *[\"\\[:cntrl:]]*) ;;
        *".$group.md") known=1 ;;
      esac
    done
    if [ "$known" -eq 0 ]; then
      echo "$f: the name must be <slug>.<group>.md, the group one of: $groups (no \", \\ or control character)"
      bad=1
    fi
    lint_lines "$f" 1 || bad=1
  done < <(find "$1" -mindepth 1 -maxdepth 1 -print0)
}

[ $# -gt 0 ] || set -- CHANGELOG.md changelog.d
for target in "$@"; do
  if [ -d "$target" ]; then
    lint_dir "${target%/}"
  elif [ -f "$target" ]; then
    lint_lines "$target" 0 || bad=1
  else
    echo "$target: no such file or directory"
    bad=1
  fi
done
if [ "$bad" -ne 0 ]; then
  cat >&2 <<'TXT'
changelog-lint: fix the problem(s) above.
  Each entry is one short line: "- ", a verb, what a user notices, then (#PR). Details go in the PR.
  A pull request writes its entries to changelog.d/<slug>.<group>.md, for example
  changelog.d/export-timeout.fixed.md (CONTRIBUTING.md, "Changelog lines").
TXT
  exit 1
fi
