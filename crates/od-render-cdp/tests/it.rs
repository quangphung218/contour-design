//! The integration tests of od-render-cdp, one test binary for all of them
//! (each would link the whole dependency tree again: disk and link time).
//! A test is `<file>::<name>`: `cargo test -p od-render-cdp --test it <file>::`.
//! A new file in tests/ needs its `mod` here (Cargo.toml: `autotests = false`;
//! scripts/tests/test_targets_test.sh checks it).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

mod common;

mod a11y;
mod animations;
mod bridge_selectors;
mod chrome;
mod deck_framework;
mod deck_templates;
mod films;
mod interrupted;
mod late_content;
mod launch_flags;
mod long_page;
mod motion_runtime;
mod motion_templates;
mod no_escape;
mod page_files;
mod pptx_editable;
