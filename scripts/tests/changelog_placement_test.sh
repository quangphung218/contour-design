#!/usr/bin/env bash
# Tests for scripts/changelog-placement.sh on a throwaway git repo.
# Usage: scripts/tests/changelog_placement_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
check="$here/../changelog-placement.sh"
failures=0
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work" && git init -q . && git config user.email t@t && git config user.name t
cat > CHANGELOG.md <<'MD'
# Changelog

## [Unreleased]

## [0.2.0] - 2026-11-20

### Fixed

- An old line (#1).
MD
git add . && git commit -qm base && base=$(git rev-parse HEAD)

expect() { # expect <0|1> <name>
  "$check" "$base" HEAD > out 2>&1; rc=$?
  if [ "$rc" -ne "$1" ]; then echo "FAIL: $2 (rc $rc, want $1)"; cat out; failures=$((failures + 1)); else echo "ok: $2"; fi
  git reset -q --hard "$base"
}

perl -0pi -e 's/## \[Unreleased\]\n/## [Unreleased]\n\n### Fixed\n\n- A new line (#2).\n/' CHANGELOG.md && git commit -qam new
expect 1 "a line under [Unreleased] fails: it goes to changelog.d"
for want in "CHANGELOG.md:7: entry added by hand: - A new line (#2)." "changelog.d/<slug>.<group>.md" "git checkout"; do
  if grep -qF -- "$want" out; then echo "ok:   and says: $want"; else echo "FAIL: the output does not say: $want"; cat out; failures=$((failures + 1)); fi
done

mkdir changelog.d && echo '- A new line (#2).' > changelog.d/a.fixed.md && git add . && git commit -qm fragment
expect 0 "a file in changelog.d passes"

perl -0pi -e 's/## \[Unreleased\]\n/## [Unreleased]\n\n* A new line (#2)./' CHANGELOG.md && git commit -qam star
expect 1 "another bullet sign fails too"

perl -0pi -e 's/All notes/Notes/; s/# Changelog\n/# Changelog\n\nHow to read it.\n/' CHANGELOG.md && git commit -qam text
expect 0 "a change to the text around the entries passes"

perl -0pi -e 's/- An old line \(#1\)\.\n/- An old line (#1).\n- A new line in the released section (#2).\n/' CHANGELOG.md && git commit -qam misplaced
expect 1 "a line added to a released section fails"

perl -0pi -e 's/## \[Unreleased\]\n/## [Unreleased]\n\n## [0.2.1] - 2026-11-21\n/' CHANGELOG.md && git commit -qam release
expect 0 "a release (new heading, no new bullets) passes"

perl -0pi -e 's/## \[Unreleased\]\n/## [Unreleased]\n\n- Too late (#5).\n\n## [0.2.1] - 2026-11-21\n/' CHANGELOG.md && git commit -qam release-unreleased
expect 1 "a release branch fails a line it leaves under [Unreleased]"

perl -0pi -e 's/2026-11-20/2026-11-22/; s/- An old line \(#1\)\.\n/- An old line (#1).\n- Under an old release (#4).\n/' CHANGELOG.md && git commit -qam redated
expect 1 "a released section with its heading edited is not a new release"

perl -0pi -e 's/## \[Unreleased\]\n/## [Unreleased]\n\n## [Next]\n\n- A line (#4).\n/' CHANGELOG.md && git commit -qam next
expect 1 "a new heading that is no version is not a release"

perl -0pi -e 's/## \[Unreleased\]\n/## [Unreleased]\n\n## [0.2.1] - 2026-11-21\n\n### Highlights\n\n- A release highlight (#3).\n/' CHANGELOG.md && git commit -qam highlights
expect 0 "a bullet in the release section this branch adds passes"

perl -0pi -e 's/## \[Unreleased\]\n/## [Unreleased]\n\n## [0.2.1] - 2026-11-21\n/; s/- An old line \(#1\)\.\n/- An old line (#1).\n- Misplaced under an old release (#4).\n/' CHANGELOG.md && git commit -qam release-and-misplaced
expect 1 "a release branch still fails a bullet in an older section"

echo "x" > other && git add other && git commit -qm other
expect 0 "a branch that does not touch the CHANGELOG passes"

release() { # the release section, and a file that came in after it
  mkdir -p changelog.d && echo '# Changelog lines' > changelog.d/README.md
  perl -0pi -e 's/## \[Unreleased\]\n/## [Unreleased]\n\n## [0.2.1] - 2026-11-21\n\n### Fixed\n\n- A line (#3).\n/' CHANGELOG.md
}
release && git add . && git commit -qm release
expect 0 "a release with only README.md left in changelog.d passes"

release && echo '- Late (#6).' > "changelog.d/đến muộn.fixed.md" && git add . && git commit -qm late
expect 1 "a release with a file left in changelog.d fails"
if grep -qF "changelog.d/đến muộn.fixed.md: not in the notes of 0.2.1" out; then echo "ok:   and names the file"; else echo "FAIL: the file is not named"; cat out; failures=$((failures + 1)); fi

release && echo '- For the next release (#6).' > changelog.d/next.fixed.md && git add . && git commit -qm hotfix && git tag v0.2.1
expect 0 "a hotfix already tagged, merged back beside files of the next release, passes"
git tag -d v0.2.1 > /dev/null

"$check" no-such-commit HEAD > out 2>&1; rc=$?
if [ "$rc" -ne 0 ]; then echo "ok: a base that is not in the clone fails"; else echo "FAIL: a base that is not in the clone passed"; failures=$((failures + 1)); fi

[ "$failures" -eq 0 ] || { echo "$failures failure(s)"; exit 1; }
