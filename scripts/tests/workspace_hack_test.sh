#!/usr/bin/env bash
# Tests for scripts/workspace-hack.py on a made-up workspace (path crates
# only, no network): --check fails when the hack misses a feature, asks for
# one too many, or Cargo.lock is stale, and never changes the checkout.
# The repo itself is checked by CI's lint job (it takes ~35 s).
# Usage: scripts/tests/workspace_hack_test.sh   (or `make test-scripts`)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
script="$here/../workspace-hack.py"
failures=0
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
check() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; cat "$work/out" 2>/dev/null; failures=$((failures + 1)); fi
}

ws="$work/ws"
hack="$ws/crates/od-workspace-hack/Cargo.toml"
# crate DIR NAME [DEPENDENCIES]: a library crate taking the hack as a dev-dependency.
crate() {
  mkdir -p "$ws/$1/src"
  touch "$ws/$1/src/lib.rs"
  printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\n%b\n[dev-dependencies]\nod-workspace-hack.workspace = true\n' \
    "$2" "${3:-}" > "$ws/$1/Cargo.toml"
}
mkdir -p "$ws/crates/od-workspace-hack/src"
touch "$ws/crates/od-workspace-hack/src/lib.rs"
cat > "$ws/Cargo.toml" <<'EOF'
[workspace]
members = ["crates/*"]
resolver = "2"

[workspace.package]
version = "0.1.0"
edition = "2021"
rust-version = "1.70"
license = "MIT"

[workspace.dependencies]
od-workspace-hack = { path = "crates/od-workspace-hack" }
EOF
# dep and vdep (outside crates/; a member too, as a path dependency inside
# the workspace): a asks for a feature of each, b for none, so b alone
# builds them otherwise.
crate crates/dep dep '[features]\nx = []\ny = []\n'
crate crates/a a '[dependencies]\ndep = { path = "../dep", features = ["x"] }\nvdep = { path = "../../vendor/vdep", features = ["p"] }\n'
crate crates/b b '[dependencies]\ndep = { path = "../dep" }\nvdep = { path = "../../vendor/vdep" }\n'
crate vendor/vdep vdep '[features]\np = []\nq = []\n'
printf '[package]\nname = "od-workspace-hack"\nversion = "0.1.0"\nedition = "2021"\n' > "$hack"
git -C "$ws" init -q
(cd "$ws" && cargo generate-lockfile --offline -q) || { echo "FAIL cargo generate-lockfile"; exit 1; }

# keep: save the hack's Cargo.toml and Cargo.lock; same: both still byte for byte.
keep() { cp "$hack" "$work/hack.saved"; cp "$ws/Cargo.lock" "$work/lock.saved"; }
same() { cmp -s "$hack" "$work/hack.saved" && cmp -s "$ws/Cargo.lock" "$work/lock.saved"; }
restore() { cp "$work/hack.saved" "$hack"; cp "$work/lock.saved" "$ws/Cargo.lock"; }

check "without --check it writes the features a and the workspace build" \
  '"$script" "$ws" > "$work/out" 2>&1 && grep -qx "dep = { path = \"../dep\", features = \[\"x\"\] }" "$hack" && grep -qx "vdep = { path = \"../../vendor/vdep\", features = \[\"p\"\] }" "$hack"'
check "it updates Cargo.lock with the hack's dependencies" \
  'awk "/name = \"od-workspace-hack\"/,/^\$/" "$ws/Cargo.lock" | grep -q "\"vdep\""'
keep
check "--check passes on what it wrote, and changes nothing" '"$script" --check "$ws" > "$work/out" 2>&1 && same'

sed -i.bak 's/features = \["x"\]/features = ["x", "y"]/' "$hack"; keep
check "a feature too many in the hack fails, with the diff" \
  '! "$script" --check "$ws" > "$work/out" 2>&1 && grep -q "^-dep = .*\"y\"" "$work/out" && grep -q "^+dep = { path = \"../dep\", features = \[\"x\"\] }" "$work/out"'
check "and leaves the hack's Cargo.toml and Cargo.lock as they were" 'same'
restore
"$script" "$ws" > /dev/null 2>&1

sed -i.bak 's/^dep = .*/dep = { path = "..\/dep" }/' "$hack"; keep
check "a feature missing from the hack fails" '! "$script" --check "$ws" > "$work/out" 2>&1 && grep -q "^+dep = .*\"x\"" "$work/out" && same'
"$script" "$ws" > /dev/null 2>&1

# The probe of #475's review: a crate stops asking for a feature, the hack
# still asks for it.
cp "$ws/crates/a/Cargo.toml" "$work/a.saved"
sed -i.bak 's/vdep = { path = "..\/..\/vendor\/vdep", features = \["p"\] }/vdep = { path = "..\/..\/vendor\/vdep" }/' "$ws/crates/a/Cargo.toml"
check "a crate that no longer asks for a feature fails" '! "$script" --check "$ws" > "$work/out" 2>&1 && grep -q "^-vdep" "$work/out"'
cp "$work/a.saved" "$ws/crates/a/Cargo.toml"

keep
awk '/name = "od-workspace-hack"/ { inhack = 1 } inhack && /"vdep",/ { next } /^$/ { inhack = 0 } { print }' "$work/lock.saved" > "$ws/Cargo.lock"
check "the right hack with a stale Cargo.lock fails" '! "$script" --check "$ws" > "$work/out" 2>&1 && grep -q "^+ \"vdep\"," "$work/out"'
restore

cp "$ws/crates/b/Cargo.toml" "$work/b.saved"
printf '[package]\nname = "b"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\ndep = { path = "../dep" }\nvdep = { path = "../../vendor/vdep" }\n' > "$ws/crates/b/Cargo.toml"
check "a crate without the dev-dependency fails, named" '! "$script" --check "$ws" > "$work/out" 2>&1 && grep -q "^b: no dev-dependency on od-workspace-hack" "$work/out"'
cp "$work/b.saved" "$ws/crates/b/Cargo.toml"

check "after all that the workspace passes again" '"$script" --check "$ws" > "$work/out" 2>&1'

if [ "$failures" -gt 0 ]; then echo "$failures failed"; exit 1; fi
echo "all passed"
