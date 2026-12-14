//! The integration tests of od-ui-model, one test binary for all of them.
//! A test is `<file>::<name>`: `cargo test -p od-ui-model --test it <file>::`.
//! A new file in tests/ needs its `mod` here (Cargo.toml: `autotests = false`;
//! scripts/tests/test_targets_test.sh checks it).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

mod skill_suggest;
mod template_suggest;
mod tweaks_contract;
