//! The integration tests of od-render-cdp, one test binary for all of them
//! (each would link the whole dependency tree again: disk and link time).
//! A test is `<file>::<name>`: `cargo test -p od-render-cdp --test it <file>::`.
//! A new file in tests/ needs its `mod` here (Cargo.toml: `autotests = false`;
//! scripts/tests/test_targets_test.sh checks it).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

mod common;

mod animations;
mod bridge_selectors;
mod chrome;
mod deck_framework;
mod deck_templates;
mod hyperframes;
mod launch_failure;
mod launch_flags;
mod launch_services;
mod motion_runtime;
mod motion_templates;
mod no_escape;
mod outer_sandbox;
mod pptx_editable;
mod step_timeout;
mod stuck_exit;
mod tmp_clean;
