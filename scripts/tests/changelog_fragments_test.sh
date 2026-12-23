#!/usr/bin/env bash
# Why changelog.d exists: two pull requests that each add a changelog line
# must merge without a conflict on GitHub, which ignores `merge=union` in
# .gitattributes. Merges branches of a throwaway repository the way GitHub
# does (git merge-tree, no attributes), a release between them included.
# Usage: scripts/tests/changelog_fragments_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
failures=0
repo="$(mktemp -d)"
out="$(mktemp)"
trap 'rm -rf "$repo" "$out"' EXIT
# No attributes from the machine; the repository has no .gitattributes.
export GIT_ATTR_NOSYSTEM=1
cd "$repo" || exit 1
git init -q -b main
git config user.email t@t
git config user.name t
git config commit.gpgsign false
git config core.attributesFile /dev/null

mkdir -p changelog.d scripts apps/desktop bin
echo '# Changelog lines' > changelog.d/README.md
cp "$here/../check-links.sh" "$here/../version.sh" "$here/../changelog-lint.sh" "$here/../changelog-placement.sh" scripts/
printf '[workspace.package]\nversion = "0.1.0"\n' > Cargo.toml
echo lock > Cargo.lock
echo '{}' > apps/desktop/tauri.conf.json
printf '#!/bin/sh\necho "lock updated" > Cargo.lock\n' > bin/cargo
chmod +x bin/cargo
printf '# Changelog\n\n## [Unreleased]\n\n## [0.1.0] - 2026-10-24\n\n### Fixed\n\n- First (#1).\n' > CHANGELOG.md
printf -- '- Fix the first thing (#2).\n' > changelog.d/first.fixed.md
git add -A && git commit -qm base

branch() { git checkout -q -B "$1" "${2:-main}"; }
commit() { git add -A && git commit -qm "$1"; }
check() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; sed 's/^/     /' "$out"; failures=$((failures + 1)); fi
}
# merges A B: 0 when A and B merge without a conflict; 1 with one.
merges() { git merge-tree --write-tree --name-only "$1" "$2" > "$out" 2>&1; }

branch pr-a; printf -- '- Fix a (#3).\n' > changelog.d/pr-a.fixed.md; commit a
branch pr-b; printf -- '- Fix b (#4).\n' > changelog.d/pr-b.fixed.md; commit b
check "two pull requests with a file each merge without a conflict" 'merges pr-a pr-b'

# The old way, to show that this repository would conflict.
branch old-a; perl -0pi -e 's/## \[Unreleased\]\n/## [Unreleased]\n\n- Fix a (#3).\n/' CHANGELOG.md; commit a
branch old-b; perl -0pi -e 's/## \[Unreleased\]\n/## [Unreleased]\n\n- Fix b (#4).\n/' CHANGELOG.md; commit b
merges old-a old-b; rc=$?
check "two lines added to CHANGELOG.md conflict (no merge=union)" '[ $rc -eq 1 ] && grep -qx CHANGELOG.md "$out"'

# A release while pr-b is open: its line stays for the next release.
branch release
PATH="$repo/bin:$PATH" scripts/version.sh 0.2.0 > "$out" 2>&1; rc=$?
scripts/check-links.sh >> "$out" 2>&1; links=$?
check "the link check reads the tree before the release is committed" '[ $links -eq 0 ]'
commit release
check "the release gathers and deletes the file" '[ $rc -eq 0 ] && grep -qF -- "- Fix the first thing (#2)." CHANGELOG.md && [ "$(git ls-files changelog.d)" = changelog.d/README.md ]'
scripts/changelog-placement.sh main release > "$out" 2>&1; rc=$?
check "the release passes changelog-placement" '[ $rc -eq 0 ]'
check "a pull request open during a release merges without a conflict" 'merges release pr-b'
git merge -q --no-edit pr-b > "$out" 2>&1
check "its file is still there for the next release, not in the released section" '[ -f changelog.d/pr-b.fixed.md ] && ! grep -q "Fix b" CHANGELOG.md'

# CI runs both checks (the pre-push hook: pre_push_test.sh).
grep -E '^ +(- )?run: scripts/changelog-' "$here/../../.github/workflows/docs.yml" > "$out"
check "docs.yml runs changelog-lint and changelog-placement" 'grep -q "run: scripts/changelog-lint.sh$" "$out" && grep -qF "run: scripts/changelog-placement.sh \"\$BASE\" \"\$HEAD\"" "$out"'

[ "$failures" -eq 0 ] || { echo "changelog.d: $failures check(s) failed"; exit 1; }
echo "changelog.d: all checks passed"
