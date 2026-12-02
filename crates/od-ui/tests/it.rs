//! The integration tests of od-ui, one test binary for all of them
//! (each would link the whole dependency tree again: disk and link time).
//! A test is `<file>::<name>`: `cargo test -p od-ui --test it <file>::`.
//! A new file in tests/ needs its `mod` here (Cargo.toml: `autotests = false`;
//! scripts/tests/test_targets_test.sh checks it).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

mod aria_widgets;
mod badge_roles;
mod click_navigate;
mod config_saves;
mod dropped_writes;
mod failure_text;
mod min_window;
mod modal_focus;
mod mount_location;
mod nested_listeners;
mod page_header;
mod prepared_turns;
mod skill_suggest;
mod task_kinds;
mod template_suggest;
mod timer_loops;
mod tooltip_layer;
mod tweaks_contract;
