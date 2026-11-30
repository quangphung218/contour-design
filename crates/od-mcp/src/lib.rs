//! `od mcp`: an MCP stdio server whose every tool proxies to the daemon's
//! HTTP API (spec 2.5), `od mcp live-artifacts` (the second server), and
//! `od mcp install` for claude, codex and cursor.

pub mod brief;
pub mod client;
pub mod install;
pub mod live;
pub mod locate;
pub mod server;
pub mod tools;

pub use client::{DEFAULT_DAEMON_URL, Daemon};
pub use live::{LiveMcp, serve_live_stdio};
pub use server::{OdMcp, serve_stdio};

use std::time::Duration;

/// How long [`run_stdio`] lets the runtime's tasks wind down on exit.
const SHUTDOWN_WITHIN: Duration = Duration::from_millis(100);

/// Runs a stdio server (`serve` is [`serve_stdio`] or [`serve_live_stdio`])
/// on its own runtime and returns once it ends, whether the agent closed
/// stdin, the server idled out or it failed.
///
/// The stdio transport reads stdin on a blocking-pool thread. The agent
/// keeps the pipe open, so that read never returns, and dropping the
/// runtime would wait for it forever (#390): the runtime is shut down
/// without waiting for it.
///
/// # Errors
/// The runtime not starting, or what `serve` returns.
pub fn run_stdio<F>(serve: F) -> anyhow::Result<()>
where
    F: Future<Output = anyhow::Result<()>>,
{
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| anyhow::anyhow!("starting the async runtime: {e}"))?;
    let result = runtime.block_on(serve);
    runtime.shutdown_timeout(SHUTDOWN_WITHIN);
    result
}
