#!/usr/bin/env bash
# Tests for scripts/changelog-lint.sh, then runs it on the real CHANGELOG.md
# and changelog.d.
# Usage: scripts/tests/changelog_lint_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
lint="$here/../changelog-lint.sh"
failures=0
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

expect() { # expect <0|1> <name> <file>
  "$lint" "$3" > "$work/out" 2>&1; rc=$?
  if [ "$rc" -ne "$1" ]; then
    echo "FAIL: $2 (rc $rc, want $1)"; cat "$work/out"; failures=$((failures + 1))
  else
    echo "ok: $2"
  fi
}

cat > "$work/good.md" <<'MD'
## [Unreleased]

### Fixed

- Exports fail within a minute instead of hanging when Chrome quits (#270).

<!-- changelog-lint: stop -->

## [0.1.0]

- An old entry that is long and wraps
  onto a second line, from before the rule, one two three four five six seven eight nine ten.
MD
expect 0 "short one-line entries pass; entries below the marker are not checked" "$work/good.md"

cat > "$work/long.md" <<'MD'
## [Unreleased]

- One two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty twenty-one twenty-two twenty-three twenty-four twenty-five twenty-six.
MD
expect 1 "an entry over 25 words fails" "$work/long.md"

cat > "$work/wrap.md" <<'MD'
## [Unreleased]

- A short entry
  that wraps.
MD
expect 1 "a wrapped entry fails" "$work/wrap.md"

cat > "$work/refs.md" <<'MD'
## [Unreleased]

- One two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty twenty-one twenty-two twenty-three twenty-four twenty-five (#1, #2).
MD
expect 0 "PR references are not counted" "$work/refs.md"

expect 0 "the repository CHANGELOG.md passes" "$here/../../CHANGELOG.md"
expect 0 "the repository changelog.d passes" "$here/../../changelog.d"
expect 1 "a file that does not exist fails" "$work/missing.md"
expect 1 "a directory that does not exist fails" "$work/missing.d"

# changelog.d: one directory per case, always with its README.md.
d="$work/changelog.d"
fresh() { rm -rf "$d"; mkdir "$d"; echo '# Not an entry' > "$d/README.md"; }
says() { # says <text>: the last run printed it
  if grep -qF -- "$1" "$work/out"; then echo "ok:   and says: $1"; else
    echo "FAIL: the output does not say: $1"; cat "$work/out"; failures=$((failures + 1)); fi
}

fresh
expect 0 "a changelog.d with only README.md passes" "$d"
rm "$d/README.md"
expect 0 "an empty directory passes" "$d"

fresh
for g in highlights added changed removed fixed security; do printf -- '- Do a thing (#1).\n' > "$d/a.$g.md"; done
printf -- '- Do a thing (#1).\n\n- Do another (#1, #2).' > "$d/two words.fixed.md"
printf -- '- Sửa lỗi (#1).\r\n' > "$d/sửa-lỗi.fixed.md"
printf -- '- 修正 (#1).\n' > "$d/v1.2.fixed.md"
touch "$d/.DS_Store"
expect 0 "every group passes; a name with a space, Unicode or dots, CRLF, no final newline" "$d"

for name in a.fix.md a.Fixed.md a.md fixed.md .fixed.md a.fixed.txt a.fixed "a.added changed.md" \
  'q"x.fixed.md' 'q\x.fixed.md' $'q\tx.fixed.md' $'q\nx.fixed.md'; do
  fresh
  printf -- '- Do a thing (#1).\n' > "$d/$name"
  expect 1 "the name $name fails" "$d"
  says "$d/$name: the name must be <slug>.<group>.md"
done
says "changelog.d/export-timeout.fixed.md"

fresh
: > "$d/a.fixed.md"
expect 1 "an empty file fails" "$d"
says "a.fixed.md: empty"
printf '\n  \n' > "$d/a.fixed.md"
expect 1 "a file with only blank lines fails" "$d"

line_fails() { # line_fails <name> <text>: that text as a file of its own
  fresh
  printf '%s' "$2" > "$d/a b.fixed.md"
  expect 1 "$1" "$d"
}
line_fails "a wrapped entry in a file fails" $'- A short entry\n  that wraps.\n'
line_fails "a heading in a file fails" $'### Fixed\n\n- A short entry (#1).\n'
line_fails "text without a bullet fails" 'A short entry (#1).'
line_fails "another bullet sign fails" '* A short entry (#1).'
line_fails "a bullet without text fails" $'- (#1).\n- A short entry (#1).\n'
line_fails "a stop marker does not end the check in a file" $'- A short entry (#1).\n<!-- changelog-lint: stop -->\n- Another (#2).\n'
line_fails "an entry over 25 words, without a final newline, fails" "- $(printf 'word %.0s' 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26)"
says "a b.fixed.md:1: 26 words (max 25)"

line_fails "a relative link in a file fails" '- See [release](../docs/release.md) (#1).'
says "a relative link breaks in CHANGELOG.md"
line_fails "a relative link after a full one fails" '- See [a](https://a.test/) and [b](docs/b.md) (#1).'
fresh
printf -- '- See [a](https://a.test/x), `[b](c)` and [d](<https://d.test>) (#1).\n' > "$d/a.fixed.md"
expect 0 "a full link and a link in code pass" "$d"

fresh
mkdir "$d/sub.fixed.md"
expect 1 "a directory inside fails" "$d"
says "sub.fixed.md: not a regular file"
fresh
printf -- '- Do a thing (#1).\n' > "$work/target.md"
ln -s ../target.md "$d/a.fixed.md"
expect 1 "a link inside fails" "$d"
says "a.fixed.md: not a regular file"

# Without arguments: both, from the current directory.
fresh
cp "$work/good.md" "$work/CHANGELOG.md"
default() { # default <0|1> <name>
  (cd "$work" && "$lint") > "$work/out" 2>&1; rc=$?
  if [ "$rc" -eq "$1" ]; then echo "ok: $2"; else echo "FAIL: $2 (rc $rc, want $1)"; cat "$work/out"; failures=$((failures + 1)); fi
}
default 0 "no argument: CHANGELOG.md and changelog.d pass"
: > "$d/a.fixed.md"
default 1 "no argument: a bad file in changelog.d fails"
fresh
cp "$work/long.md" "$work/CHANGELOG.md"
default 1 "no argument: a bad line in CHANGELOG.md fails"
cp "$work/good.md" "$work/CHANGELOG.md"
rm -rf "$d"
default 1 "no argument: a missing changelog.d fails"

[ "$failures" -eq 0 ] || { echo "$failures failure(s)"; exit 1; }
