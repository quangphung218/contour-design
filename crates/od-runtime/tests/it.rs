//! The integration tests of od-runtime, one test binary for all of them
//! (each would link the whole dependency tree again: disk and link time).
//! A test is `<file>::<name>`: `cargo test -p od-runtime --test it <file>::`.
//! A new file in tests/ needs its `mod` here (Cargo.toml: `autotests = false`;
//! scripts/tests/test_targets_test.sh checks it).

// Test helpers fail loudly by design (unwrap). Each file takes its own
// copy of tests/common/engine.rs and golden.rs (`#[path]`): engine_c3.rs and engine_m6.rs add methods of the same name to
// the harness, which one shared copy would hold twice.
#![allow(clippy::unwrap_used, clippy::duplicate_mod, clippy::module_inception)]

mod byok_redirect;
mod engine;
mod engine_c3;
mod engine_m6;
mod golden;
mod golden_c3;
mod golden_m6;
mod in_flight;
