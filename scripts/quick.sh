#!/usr/bin/env bash
# `make quick`: the fast check while you work. fmt for everything, then
# clippy and the tests of only the crates your branch changes (against
# origin/main, plus uncommitted and untracked files) and the workspace
# crates that depend on them directly. `make check` stays the gate before
# review, and CI runs the rest (docs/development.md, Which check when).
#
# content/, bridges/, od-content's prompts and the READMEs check the crates
# whose tests read them (`readers`). A change to the build itself
# (Cargo.toml, Cargo.lock, .cargo/, rust-toolchain, .config/nextest.toml)
# checks every crate. A change to no crate runs fmt only. A changed .rs file
# also runs the tests of other crates that scan every crate's sources
# (`guards`): only CI ran them, and pull requests went red there.
# Uses cargo-nextest when installed, `cargo test` otherwise.
#   QUICK_BASE=<ref>   compare with another ref than origin/main
# Usage: scripts/quick.sh               (or `make quick`)
#        scripts/quick.sh --packages FILE…   print the crates FILEs select
#        scripts/quick.sh --guards FILE…     print those guards, one per
#          line, as in --ci below
#        scripts/quick.sh --ci FILE…   what CI's test job runs for a pull
#          request changing FILEs (ci.yml, `changed paths`), as lines:
#            packages=A B…      the changed crates and every crate that
#                               depends on them, however far; "*" for all
#            doc-packages=A…    those of them with a library (doc tests)
#            guards=P:T[:M]…    tests of other crates that scan every
#                               crate's sources (package:test binary, and
#                               the file's module in a binary of several)
#            macos-packages=A…  the changed crates and their direct
#                               dependents only (as make quick), "*" for
#                               all: the light macOS job
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

# packages MODE FILE…: MODE "quick" prints the workspace packages to check,
# one per line, "*" for all; MODE "guards" the guards outside them; MODE
# "ci" prints the --ci lines.
packages() {
  local meta
  meta="$(cargo metadata --format-version 1 --no-deps --offline)" || return
  printf '%s' "$meta" |
    python3 -c '
import json, os, sys
meta = json.load(sys.stdin)
root = os.path.realpath(sys.argv[1])
ci = sys.argv[2] == "ci"
files = sys.argv[3:]
build = ("Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml",
         ".config/nextest.toml")
everything = any(f in build or f.startswith(".cargo/") for f in files)
dirs = {}
for p in meta["packages"]:
    d = os.path.relpath(os.path.dirname(os.path.realpath(p["manifest_path"])), root)
    dirs[d] = p["name"]
changed = set()
for f in files:
    for d, name in dirs.items():
        if f.startswith(d + "/"):
            changed.add(name)
# Files outside a crate that the tests of another crate read (a crate
# depending on none of the readers would miss it).
readers = {
    "content/": ["od-content", "od-preview", "od-cli", "od-server", "od-export",
                 "od-render-cdp", "od-ui-library", "od-ui-model"],
    "bridges/": ["od-preview", "od-render-cdp"],
    "crates/od-content/prompts/": ["od-render-cdp"],
    # od-ui-model: i18n and intent tests read the strings and the guide of od-ui.
    # od-ui-studio: a chat_view test reads the strings too.
    "crates/od-ui/locales/": ["od-ui-model", "od-ui-studio"],
    "crates/od-ui/docs/": ["od-ui-model"],
    # The source scans of the UI read all four UI crates (#581): the scans in
    # od-ui-core (tasks, focus) read the screens, the one in od-ui-model
    # (skill_suggest) reads them all.
    "crates/od-ui/src/": ["od-ui-core", "od-ui-model"],
    "crates/od-ui-library/src/": ["od-ui-core", "od-ui-model"],
    "crates/od-ui-studio/src/": ["od-ui-core", "od-ui-model"],
    "crates/od-ui-core/src/": ["od-ui-model"],
    # od-runtime: the_readmes_count_every_built_in_agent.
    "README.md": ["od-runtime"],
    "README.vi.md": ["od-runtime"],
    "docs/STATUS.md": ["od-runtime"],
    "docs/getting-started.md": ["od-runtime"],
    # od-server: license_files_are_served_from_next_to_the_content reads all
    # three; od-content: bundled.rs checks every third-party source is in NOTICE.
    "LICENSE": ["od-server"],
    "NOTICE": ["od-content", "od-server"],
    "THIRD-PARTY-LICENSES": ["od-server"],
}
readers_hit = set()
for prefix, names in readers.items():
    if any(f == prefix or (prefix.endswith("/") and f.startswith(prefix)) for f in files):
        readers_hit.update(names)
# Who depends on whom (dev-dependencies too: their tests use them).
dependents = {}
for p in meta["packages"]:
    for dep in p["dependencies"]:
        if dep.get("path"):
            dependents.setdefault(dep["name"], set()).add(p["name"])
picked = set(changed)
# The changed crates and their direct dependents (make quick, and the light
# macOS test job).
direct = set(changed)
for n in changed:
    direct.update(dependents.get(n, ()))
if ci:
    # Every crate that depends on a changed one, however far.
    todo = list(changed)
    while todo:
        for n in dependents.get(todo.pop(), ()):
            if n not in picked:
                picked.add(n); todo.append(n)
else:
    # make quick: the direct dependents only.
    picked = direct
# A reader alone: its dependents do not read the file.
picked |= readers_hit
direct |= readers_hit
if sys.argv[2] == "quick":
    print("*" if everything else "\n".join(sorted(picked)))
    sys.exit()
# Tests that scan the sources of every crate and app (a guard for a whole
# class of bug), in the crates below the ones that change.
guards = [
    ("od-store", "name_key"), ("od-store", "list_files_sites"), ("od-server", "it:cors_sites"),
    ("od-server", "it:reference_downloads"), ("od-mcp", "stdio_entry"),
    # CLAUDE.md notes name tests in every crate: a renamed test fails here, not on main (#543).
    ("od-server", "it:docs_point_to_real_tests"),
]
libs = {p["name"] for p in meta["packages"] if any("lib" in t["kind"] for t in p["targets"])}
if everything:
    if not ci: sys.exit()  # the whole workspace runs them
    print("packages=*"); print("doc-packages=*"); print("guards="); print("macos-packages=*")
    sys.exit()
scans = any(f.endswith(".rs") and f.startswith(("crates/", "apps/")) for f in files)
outside = [f"{p}:{t}" for p, t in guards if scans and p not in picked]
if not ci:
    print("\n".join(outside))
    sys.exit()
print("packages=" + " ".join(sorted(picked)))
print("doc-packages=" + " ".join(sorted(picked & libs)))
print("guards=" + " ".join(outside))
print("macos-packages=" + " ".join(sorted(direct)))
' "$root" "$@"
}

case "${1-}" in
  --packages) shift; packages quick "$@"; exit ;;
  --guards) shift; packages guards "$@"; exit ;;
  --ci) shift; packages ci "$@"; exit ;;
esac

base_ref="${QUICK_BASE:-origin/main}"
base="$(git merge-base "$base_ref" HEAD)" || { echo "quick: no merge base with $base_ref (git fetch origin?)" >&2; exit 2; }
files=()
while IFS= read -r f; do [ -z "$f" ] || files+=("$f"); done < <(
  # core.quotepath=off: names outside ASCII as they are, not quoted.
  { git -c core.quotepath=off diff --name-only "$base"
    git -c core.quotepath=off ls-files --others --exclude-standard; } | sort -u)

started=$(date +%s)
echo "quick: ${#files[@]} file(s) changed since $base_ref"
cargo fmt --all --check

# Assigned, not read from <(…): there a cargo that fails would look like a
# change to no crate, and pass.
crates="$(packages quick ${files[@]+"${files[@]}"})"
outside="$(packages guards ${files[@]+"${files[@]}"})"
picked=()
while IFS= read -r p; do [ -z "$p" ] || picked+=("$p"); done <<< "$crates"
if [ "${#picked[@]}" -eq 0 ]; then
  echo "quick: no crate changed; fmt only ($(($(date +%s) - started)) s)"
  exit 0
fi
if [ "${picked[0]}" = "*" ]; then
  echo "quick: the build changed (Cargo.toml, Cargo.lock, .cargo or the toolchain): every crate"
  args=(--workspace)
else
  echo "quick: ${picked[*]}"
  args=()
  for p in "${picked[@]}"; do args+=(-p "$p"); done
fi

cargo clippy "${args[@]}" --all-targets -- -D warnings
# clippy lints only the crates named with -p: the four UI crates (#581).
if [ "${picked[0]}" = "*" ] || [[ " ${picked[*]} " =~ \ od-ui(-core|-library|-studio)?\  ]]; then
  cargo clippy -p od-ui -p od-ui-core -p od-ui-library -p od-ui-studio --target wasm32-unknown-unknown -- -D warnings
fi
if cargo nextest --version > /dev/null 2>&1; then
  nextest=1
  cargo nextest run "${args[@]}"
else
  nextest=''
  cargo test "${args[@]}"
fi
# The guards of other crates, as in ci.yml (Tests): one build for all, and
# only the scans of each binary (package:binary or package:binary:module).
args=()
filter=''
while IFS=: read -r p t m; do
  [ -n "$p" ] || continue
  echo "quick: source guard $p $t${m:+ $m}"
  args+=(-p "$p" --test "$t")
  f="package($p) & binary($t)"
  if [ -n "$m" ]; then f="$f & test(/^$m::/)"; fi
  filter="${filter:+$filter | }($f)"
  [ -n "$nextest" ] || cargo test -p "$p" --test "$t" ${m:+"$m::"} < /dev/null
done <<< "$outside"
if [ -n "$nextest" ] && [ "${#args[@]}" -gt 0 ]; then cargo nextest run "${args[@]}" -E "$filter"; fi
echo "quick: passed in $(($(date +%s) - started)) s; \`make check\` before review"
