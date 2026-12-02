#!/usr/bin/env python3
"""Every integration test file runs.

A crate with `autotests = false` builds only the `[[test]]` targets its
Cargo.toml lists (one `tests/it.rs` holding the files as modules, and the
few that need a process of their own): a new `tests/foo.rs` that no target
lists and no target takes as `mod foo;` would never build or run, silently.
This lists each such file and exits 1.

Usage: scripts/test-targets.py [ROOT]   (scripts/tests/test_targets_test.sh)
"""
import re
import sys
import tomllib
from pathlib import Path

root = Path(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).parent.parent)
workspace = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]
manifests = []
for member in workspace["members"]:
    manifests += sorted(root.glob(f"{member}/Cargo.toml"))

# A module declared in a target's root file: `mod x;` at the start of a line,
# not inside a block (`mod common { pub mod engine; }` holds tests/common/).
MOD = re.compile(r"^(?:#\[path = \"([^\"]+)\"\]\n)?(?:pub(?:\([a-z]+\))? )?mod (\w+);", re.M)

missing = []
for manifest in manifests:
    crate = manifest.parent
    package = tomllib.loads(manifest.read_text())
    if package.get("package", {}).get("autotests", True):
        continue
    tests = crate / "tests"
    taken = set()
    for target in package.get("test", []):
        path = crate / target.get("path", f"tests/{target['name']}.rs")
        taken.add(path.resolve())
        for m in MOD.finditer(path.read_text()):
            file = m.group(1) or f"{m.group(2)}.rs"
            taken.add((path.parent / file).resolve())
            taken.add((path.parent / m.group(2) / "mod.rs").resolve())
    for file in sorted(tests.glob("*.rs")):
        if file.resolve() not in taken:
            missing.append(file.relative_to(root))

for file in missing:
    print(f"{file}: no [[test]] target and no `mod` in tests/it.rs: it never runs "
          "(add `mod {0};` to tests/it.rs)".format(file.stem))
sys.exit(1 if missing else 0)
