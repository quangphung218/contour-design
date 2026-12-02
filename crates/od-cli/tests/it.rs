//! The integration tests of od-cli, one test binary for all of them
//! (each would link the whole dependency tree again: disk and link time).
//! A test is `<file>::<name>`: `cargo test -p od-cli --test it <file>::`.
//! A new file in tests/ needs its `mod` here (Cargo.toml: `autotests = false`;
//! scripts/tests/test_targets_test.sh checks it).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

#[path = "support/daemon.rs"]
mod daemon;
#[path = "support/serve.rs"]
mod serve;

mod cli;
mod client_fallback;
mod content_contract;
mod hyperframes_cli;
mod m5;
mod mcp_fallback;
mod media_reference;
mod media_reference_link;
mod motion_cli;
mod subcommand_prop;
mod tools_cli;
mod w2_media;
mod w3_cli;
