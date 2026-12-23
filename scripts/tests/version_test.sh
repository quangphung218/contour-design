#!/usr/bin/env bash
# Tests for scripts/version.sh in a throwaway copy of the files it edits,
# with a fake `cargo` on PATH. A failed bump must leave every file as it was.
# Usage: scripts/tests/version_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
script="$here/../version.sh"
failures=0

setup() {
  work="$(mktemp -d)"
  mkdir -p "$work/scripts" "$work/apps/desktop" "$work/bin"
  cp "$script" "$here/../changelog-lint.sh" "$work/scripts/"
  mkdir "$work/changelog.d"
  echo '# How to write a file here' > "$work/changelog.d/README.md"
  printf '[workspace]\nmembers = []\n\n[workspace.package]\nversion = "0.1.0"\nedition = "2024"\n' > "$work/Cargo.toml"
  printf 'lock for 0.1.0\n' > "$work/Cargo.lock"
  printf '{\n  "productName": "Contour"\n}\n' > "$work/apps/desktop/tauri.conf.json"
  cat > "$work/CHANGELOG.md" <<'MD'
# Changelog

## [Unreleased]

### Fixed

- Something.

## [0.1.0] - 2026-10-24

- First.

[Unreleased]: https://example.test/compare/v0.1.0...HEAD
[0.1.0]: https://example.test/releases/tag/v0.1.0
MD
  # Fake cargo: FAKE_CARGO=fail fails, otherwise rewrites the lock file.
  cat > "$work/bin/cargo" <<'SH'
#!/bin/sh
[ "${FAKE_CARGO:-ok}" = fail ] && { echo "fake cargo: network down" >&2; exit 101; }
echo "lock updated" > Cargo.lock
SH
  chmod +x "$work/bin/cargo"
}

snapshot() { (cd "$work" && { cat Cargo.toml Cargo.lock CHANGELOG.md apps/desktop/tauri.conf.json; for f in changelog.d/*; do echo "$f"; cat "$f"; done; } | shasum); }
# fragment NAME TEXT: a file of changelog.d, written as it is (no newline added).
fragment() { printf '%s' "$2" > "$work/changelog.d/$1"; }
# section V: the body of that release section, between its heading and the next.
section() { awk -v h="## [$1]" 'index($0, h) == 1 {p=1; next} p && (/^## \[/ || /^\[[^]]+\]: /) {exit} p' "$work/CHANGELOG.md"; }
left() { (cd "$work/changelog.d" && ls -A | tr '\n' ' '); }
run() { (cd "$work" && PATH="$work/bin:$PATH" scripts/version.sh "$@") >"$work/out" 2>&1; }
check() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; sed 's/^/     /' "$work/out"; failures=$((failures + 1)); fi
}
no_leftovers() { [ -z "$(cd "$work" && find . -name '*.tmp' -o -name '*.bak' | head -1)" ]; }

setup
printf '{\n  "productName": "Contour",\n  "version": "9.9.9"\n}\n' > "$work/apps/desktop/tauri.conf.json"
before="$(snapshot)"; run 0.2.0; rc=$?
check "a version in tauri.conf.json stops the bump before any write" '[ $rc -ne 0 ] && [ "$(snapshot)" = "$before" ] && no_leftovers'
rm -rf "$work"

setup
before="$(snapshot)"; FAKE_CARGO=fail run 0.2.0; rc=$?
check "a failing cargo update leaves Cargo.toml, Cargo.lock and CHANGELOG.md as they were" '[ $rc -ne 0 ] && [ "$(snapshot)" = "$before" ] && no_leftovers'
FAKE_CARGO=ok run 0.2.0; rc=$?
check "the same bump succeeds once cargo works again" '[ $rc -eq 0 ] && grep -q "^version = \"0.2.0\"" "$work/Cargo.toml"'
rm -rf "$work"

setup
perl -0 -i -pe 's/### Fixed\n\n- Something.\n\n//' "$work/CHANGELOG.md"
before="$(snapshot)"; run 0.2.0; rc=$?
check "an empty Unreleased section stops the bump" '[ $rc -ne 0 ] && [ "$(snapshot)" = "$before" ]'
rm -rf "$work"

setup
run 0.2.0; rc=$?
check "a bump updates Cargo.toml, Cargo.lock and CHANGELOG.md" '[ $rc -eq 0 ] \
  && grep -q "^version = \"0.2.0\"" "$work/Cargo.toml" && grep -q "edition = \"2024\"" "$work/Cargo.toml" \
  && grep -q "lock updated" "$work/Cargo.lock" \
  && grep -q "^## \[0.2.0\] - " "$work/CHANGELOG.md" && grep -q "^## \[Unreleased\]" "$work/CHANGELOG.md" \
  && grep -q "compare/v0.2.0...HEAD" "$work/CHANGELOG.md" && no_leftovers'
run 0.2.0; rc=$?
check "bumping to the current version is refused" '[ $rc -ne 0 ]'
run 1.x; rc=$?
check "a non-semver version is refused" '[ $rc -eq 2 ]'
rm -rf "$work"

# changelog.d: gathered with [Unreleased], in the order of the groups.
setup
fragment b.fixed.md '- Fix b (#2).
'
fragment a.fixed.md '- Fix a (#1).'
fragment "two words.changed.md" $'\n- Change one (#3).\r\n\n- Change two (#3).\n'
fragment sửa-lỗi.added.md '- Thêm một dòng (#4).'
fragment dots.in.name.security.md '- Close a hole (#5).'
fragment gone.removed.md '- Remove a thing (#6).'
fragment top.highlights.md '- **Big.** A highlight (#7).'
cp "$work/CHANGELOG.md" "$work/before.md"
run 0.2.0; rc=$?
section 0.2.0 > "$work/got"
cat > "$work/want" <<'MD'

### Highlights

- **Big.** A highlight (#7).

### Added

- Thêm một dòng (#4).

### Changed

- Change one (#3).
- Change two (#3).

### Removed

- Remove a thing (#6).

### Fixed

- Something.
- Fix a (#1).
- Fix b (#2).

### Security

- Close a hole (#5).

MD
diff "$work/want" "$work/got" >> "$work/out"
check "every group is gathered with [Unreleased], in order; names with a space, Unicode or dots, CRLF and no final newline" \
  '[ $rc -eq 0 ] && cmp -s "$work/want" "$work/got"'
check "the gathered files are deleted, README.md keeps the directory" '[ "$(left)" = "README.md " ]'
section Unreleased > "$work/got"
check "[Unreleased] is left empty" '! grep -q "[^[:space:]]" "$work/got"'
sed -n '/^## \[0.1.0\]/,/^$/p; /^- First/p' "$work/before.md" > "$work/want"
sed -n '/^## \[0.1.0\]/,/^$/p; /^- First/p' "$work/CHANGELOG.md" > "$work/got"
check "the released section below is not touched" '[ -s "$work/want" ] && cmp -s "$work/want" "$work/got"'
rm -rf "$work"

setup
perl -0 -i -pe 's/### Fixed\n\n- Something.\n\n//' "$work/CHANGELOG.md"
fragment only.fixed.md '- Only a file (#1).'
run 0.2.0; rc=$?
check "a file in changelog.d is enough with [Unreleased] empty" '[ $rc -eq 0 ] && section 0.2.0 | grep -qx -- "- Only a file (#1)." && [ "$(left)" = "README.md " ]'
rm -rf "$work"

setup
perl -0 -i -pe 's/- Something.\n\n//' "$work/CHANGELOG.md"
before="$(snapshot)"; run 0.2.0; rc=$?
check "a heading without a line is nothing to release" '[ $rc -ne 0 ] && grep -q "nothing to release" "$work/out" && [ "$(snapshot)" = "$before" ]'
rm -rf "$work"

setup
perl -0 -i -pe 's/### Fixed\n\n- Something.\n/A note on top.\n\n### Deprecated\n\n- An old thing.\n\n### Fixed\n\n- One.\n  wrapped\n\n### Added\n\n- New.\n\n### Fixed\n\n- Two.\n/' "$work/CHANGELOG.md"
run 0.2.0; rc=$?
section 0.2.0 > "$work/got"
printf '\nA note on top.\n\n### Added\n\n- New.\n\n### Fixed\n\n- One.\n  wrapped\n- Two.\n\n### Deprecated\n\n- An old thing.\n\n' > "$work/want"
diff "$work/want" "$work/got" >> "$work/out"
check "[Unreleased] keeps every line: text above the groups, a group twice, an unknown group" '[ $rc -eq 0 ] && cmp -s "$work/want" "$work/got"'
rm -rf "$work"

setup
fragment a.fixed.md '- Fix a (#1).'
fragment "b c.added.md" '- Add b (#2).'
before="$(snapshot)"; FAKE_CARGO=fail run 0.2.0; rc=$?
check "a failing cargo update leaves changelog.d as it was" '[ $rc -ne 0 ] && [ "$(snapshot)" = "$before" ] && no_leftovers'
# An rm that deletes the first file, then fails on the second.
cat > "$work/bin/rm" <<'SH'
#!/bin/sh
case "$*" in *changelog.d/b*) echo "fake rm: no" >&2; exit 1 ;; esac
exec /bin/rm "$@"
SH
chmod +x "$work/bin/rm"
run 0.2.0; rc=$?
check "a failure while the files are deleted puts everything back" '[ $rc -ne 0 ] && grep -q "fake rm" "$work/out" && [ "$(snapshot)" = "$before" ]'
rm -rf "$work"

for bad in a.fixes.md a.md notes.txt; do
  setup
  fragment "$bad" '- Fix a (#1).'
  before="$(snapshot)"; run 0.2.0; rc=$?
  check "a misnamed file ($bad) stops the bump, naming it" '[ $rc -ne 0 ] && grep -q "changelog.d/$bad" "$work/out" && [ "$(snapshot)" = "$before" ]'
  rm -rf "$work"
done

[ "$failures" -eq 0 ] && echo "version.sh: all checks passed" || { echo "version.sh: $failures failed"; exit 1; }
