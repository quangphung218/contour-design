//! #390: a stdio server run with a plain `block_on` stays alive after it
//! ends, because dropping the runtime waits for the stdin read the agent's
//! open pipe never finishes. Every entry point runs it through
//! `od_mcp::run_stdio`, and only `od-mcp` opens the stdio transport.

#![allow(clippy::unwrap_used)] // tests fail loudly by design

use std::path::{Path, PathBuf};

/// The workspace's `.rs` files under `crates/` and `apps/`.
fn sources() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut out = Vec::new();
    let mut dirs = vec![root.join("crates"), root.join("apps")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().map(Result::unwrap) {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if path.is_dir() {
                if !matches!(name.as_ref(), "target" | "node_modules" | "dist" | ".git") {
                    dirs.push(path);
                }
            } else if name.ends_with(".rs") {
                out.push(path);
            }
        }
    }
    assert!(out.len() > 100, "found only {} sources", out.len());
    out
}

/// What a file outside `od-mcp`'s own runner breaks, if anything.
fn breaks(text: &str) -> Option<&'static str> {
    let runs_a_server = text.contains("serve_stdio") || text.contains("serve_live_stdio");
    if text.contains("transport::stdio") {
        return Some("opens the MCP stdio transport outside od-mcp");
    }
    if runs_a_server && text.contains("block_on") {
        return Some("runs a stdio server with block_on, not od_mcp::run_stdio");
    }
    if runs_a_server && !text.contains("run_stdio(") {
        return Some("runs a stdio server without od_mcp::run_stdio");
    }
    None
}

/// `od-mcp`'s own files that define the servers and the runner.
fn is_the_runner(path: &Path) -> bool {
    let p = path.to_string_lossy().replace('\\', "/");
    [
        "od-mcp/src/lib.rs",
        "od-mcp/src/server.rs",
        "od-mcp/src/live.rs",
    ]
    .iter()
    .any(|f| p.ends_with(f))
        || p.ends_with("od-mcp/tests/stdio_entry.rs")
}

#[test]
fn every_stdio_server_runs_through_run_stdio() {
    let mut found = 0;
    let mut bad = Vec::new();
    for path in sources().into_iter().filter(|p| !is_the_runner(p)) {
        let text = std::fs::read_to_string(&path).unwrap();
        if text.contains("serve_stdio") || text.contains("serve_live_stdio") {
            found += 1;
        }
        if let Some(why) = breaks(&text) {
            bad.push(format!("{}: {why}", path.display()));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
    // `<app> mcp` and `od mcp` (both servers).
    assert!(found >= 2, "found {found} entry points");
}

#[test]
fn the_scan_catches_each_way_of_writing_it() {
    let plain = "rt.block_on(async { od_mcp::serve_stdio(&url, None).await })";
    let wrapped = "runtime\n    .block_on(od_mcp::serve_live_stdio(\n        url,\n    ))";
    let aliased = "use od_mcp::serve_stdio as serve;\nlet r = rt;\nr.block_on(serve(&u, None))";
    let full_path = "rt.block_on(od_mcp::server::serve_stdio(&u, None))";
    let no_runner = "let _ = od_mcp::serve_stdio(&u, None);";
    let transport = "server.serve(rmcp::transport::stdio()).await";
    let mixed = "od_mcp::run_stdio(a)?;\nrt.block_on(od_mcp::serve_live_stdio(u))";
    for text in [
        plain, wrapped, aliased, full_path, no_runner, transport, mixed,
    ] {
        assert!(breaks(text).is_some(), "missed: {text}");
    }
    let good = "od_mcp::run_stdio(async { od_mcp::serve_stdio(&url, lock).await })";
    assert_eq!(breaks(good), None);
}
