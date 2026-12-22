//! The integration tests of od-server, one test binary for all of them
//! (each would link the whole dependency tree again: disk and link time).
//! A test is `<file>::<name>`: `cargo test -p od-server --test it <file>::`.
//! A new file in tests/ needs its `mod` here (Cargo.toml: `autotests = false`;
//! scripts/tests/test_targets_test.sh checks it).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

mod byok_pages;
mod common;
#[path = "common/scan.rs"]
mod scan;

mod agent_env_prop;
mod c1_preview;
mod c2;
mod chat_ops;
mod checkpoints;
mod cors_sites;
mod daemon_lock;
mod design_tokens;
mod docs_point_to_real_tests;
mod drafts;
mod export;
mod export_chrome;
mod file_ops;
mod form_cas;
mod get_is_safe;
mod history_live;
mod http;
mod library;
mod linked_entries;
mod lint_a11y;
mod lock_kept;
mod manage;
mod media;
mod media_c3;
mod mock_loops;
mod motion;
mod no_path_reads;
mod old_data_dir;
mod old_data_dir_agents;
mod origin_prop;
mod panic_log;
mod platform_mcp;
mod platform_routines;
mod platform_terminals;
mod plugin_runs;
mod preview;
mod preview_tools;
mod project_delete_runs;
mod put_reads_if_match;
mod reference_downloads;
mod run_create_drop;
mod run_lifecycle_prop;
mod run_request;
mod runs;
mod runtimes_c3;
mod runtimes_m6;
mod search;
mod shutdown_streams;
mod slide_follow_prop;
mod slide_follow_sites;
mod spawn_in_span;
mod ui;
mod user_file_writes;
mod w2_ui;
mod w3_agent;
mod w3_content;
