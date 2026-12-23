#!/usr/bin/env bash
# Sets the release version. The only source is `[workspace.package] version`
# in Cargo.toml: every crate inherits it, the desktop bundle reads it (Tauri
# falls back to the Cargo version when tauri.conf.json has none), and the
# daemon reports it from CARGO_PKG_VERSION. This script also refreshes
# Cargo.lock and gathers the files of changelog.d/ (one per pull request,
# <slug>.<group>.md) and what CHANGELOG.md has under "Unreleased" into a dated
# release section, then deletes the gathered files.
#
# All checks run before anything is written. The new Cargo.toml and
# CHANGELOG.md are prepared in temporary files; if `cargo update` or a later
# step fails, every file is put back as it was, the ones in changelog.d/
# included, so the bump can simply be run again.
# Usage: scripts/version.sh 0.2.0   (or `make version V=0.2.0`)
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
v="${1:?usage: scripts/version.sh x.y.z}"
[[ "$v" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || { echo "not a semver version: $v" >&2; exit 2; }
cd "$root"
repo="https://github.com/quangphung218/contour-design"
fail() { echo "$*" >&2; exit 1; }

# 1. Checks.
old="$(awk '/^\[workspace.package\]/{p=1;next} /^\[/{p=0} p && /^version *=/{gsub(/[" ]/,"",$0); sub(/version=/,""); print; exit}' Cargo.toml)"
[ -n "$old" ] || fail "Cargo.toml has no [workspace.package] version"
[ "$old" != "$v" ] || fail "already at $v"
if grep -q '"version"' apps/desktop/tauri.conf.json; then
  fail "apps/desktop/tauri.conf.json has a \"version\"; remove it so the bundle uses Cargo.toml"
fi
grep -q '^## \[Unreleased\]' CHANGELOG.md || fail "CHANGELOG.md has no '## [Unreleased]' section"
! grep -q "^## \[$v\]" CHANGELOG.md || fail "CHANGELOG.md already has a [$v] section"
# The entries of the release: a name or a line that breaks the rules would be
# left out of the notes, so it stops the bump here.
fragments=()
if [ -d changelog.d ]; then
  scripts/changelog-lint.sh changelog.d || fail "changelog.d: fix the file(s) above, then run the bump again"
  # In byte order (LC_ALL=C), so the notes are the same on every machine.
  while IFS= read -r -d '' f; do
    case "$f" in '' | changelog.d/README.md) ;; *) fragments+=("$f") ;; esac
  done < <(LC_ALL=C; shopt -s nullglob; printf '%s\0' changelog.d/*.md)
fi
# entries: what is under [Unreleased], then each file as "### Group" and its
# lines ("fixed" in the name is "### Fixed").
entries() {
  local f group
  awk '/^## \[Unreleased\]/{p=1;next} p && (/^## \[/ || /^\[[^]]+\]: /){exit} p' CHANGELOG.md
  for f in ${fragments[@]+"${fragments[@]}"}; do
    group="${f%.md}"
    group="${group##*.}"
    printf '\n### %s%s\n\n' "$(printf '%s' "$group" | cut -c1 | tr '[:lower:]' '[:upper:]')" "${group#?}"
    awk '{ sub(/\r$/, "") } NF' "$f"
  done
}
# One block per group, in the order the released sections use. Text above the
# first group stays first, a group not in the list goes last: nothing is lost.
# A group without a line is left out.
body="$(entries | awk '
  BEGIN { n = split("Highlights Added Changed Removed Fixed Security", order, " "); for (i = 1; i <= n; i++) known[order[i]] = 1 }
  /^### / {
    group = substr($0, 5); sub(/[ \t]+$/, "", group); blank = 0
    if (!(group in known)) { known[group] = 1; order[++n] = group }
    next
  }
  /^[ \t]*$/ { blank = 1; next }
  { text[group] = text[group] (blank && text[group] != "" && !/^- / ? "\n" : "") $0 "\n"; blank = 0 }
  END {
    if (text[""] != "") printf "%s\n", text[""]
    for (i = 1; i <= n; i++) if (text[order[i]] != "") printf "### %s\n\n%s\n", order[i], text[order[i]]
  }')"
[ -n "$body" ] || fail "nothing to release: no file in changelog.d/ and no line under [Unreleased] in CHANGELOG.md"

# 2. Prepare every new file next to the original.
tmp="$(mktemp -d)"
restore=0
cleanup() {
  local f ok=1
  if [ "$restore" -eq 1 ]; then
    for f in Cargo.toml Cargo.lock CHANGELOG.md; do cp "$tmp/$f.orig" "$f" || ok=0; done
    for f in ${fragments[@]+"${fragments[@]}"}; do
      [ -e "$f" ] || cp -p "$tmp/$f" "$f" || ok=0
    done
    if [ "$ok" -eq 0 ]; then
      echo "could not put every file back; the originals are in $tmp" >&2
      return
    fi
    echo "restored Cargo.toml, Cargo.lock, CHANGELOG.md and changelog.d/; nothing changed" >&2
  fi
  rm -rf "$tmp"
}
trap cleanup EXIT

awk -v v="$v" '/^\[workspace.package\]/{p=1} /^\[/ && !/^\[workspace.package\]/{p=0}
  p && /^version *=/ {print "version = \"" v "\""; p=0; next} {print}' Cargo.toml > "$tmp/Cargo.toml"
today="$(date +%Y-%m-%d)"
printf '%s\n' "$body" > "$tmp/body"
awk -v v="$v" -v d="$today" -v old="$old" -v repo="$repo" -v body="$tmp/body" '
  /^## \[Unreleased\]/ && !done {
    print; print ""; print "## [" v "] - " d; print ""
    while ((getline line < body) > 0) print line
    print ""; done=1; skip=1; next
  }
  skip && (/^## \[/ || /^\[[^]]+\]: /) { skip=0 }
  skip { next }
  /^\[Unreleased\]:/ { print "[Unreleased]: " repo "/compare/v" v "...HEAD"; print "[" v "]: " repo "/compare/v" old "...v" v; next }
  { print }' CHANGELOG.md > "$tmp/CHANGELOG.md"
cp Cargo.toml "$tmp/Cargo.toml.orig"
cp Cargo.lock "$tmp/Cargo.lock.orig"
cp CHANGELOG.md "$tmp/CHANGELOG.md.orig"
mkdir "$tmp/changelog.d"
for f in ${fragments[@]+"${fragments[@]}"}; do cp -p "$f" "$tmp/$f"; done

# 3. Cargo.toml must be in place for `cargo update`. From here to restore=0 a
# failure puts every file back: a half-done bump would release a line twice.
restore=1
cp "$tmp/Cargo.toml" Cargo.toml
if ! { cargo update --workspace --offline --quiet 2>/dev/null || cargo update --workspace --quiet; }; then
  fail "cargo update failed; fix it and run the bump again"
fi
cp "$tmp/CHANGELOG.md" CHANGELOG.md
for f in ${fragments[@]+"${fragments[@]}"}; do rm -f "$f"; done
restore=0

echo "version $old -> $v (Cargo.toml, Cargo.lock, CHANGELOG.md; ${#fragments[@]} file(s) of changelog.d/ gathered)"
echo "next: review the [$v] notes, commit 'build(release): v$v', merge, then tag v$v (docs/release.md)"
