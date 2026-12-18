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

/// Whether `compact` (a source with no white space) names `item` in
/// `module`: `module::item` or a `module::{…}` group that holds `item`,
/// renamed or not.
fn names(compact: &str, module: &str, item: &str) -> bool {
    if compact.contains(&format!("{module}::{item}")) {
        return true;
    }
    let group = format!("{module}::{{");
    compact.match_indices(&group).any(|(at, _)| {
        let rest = &compact[at + group.len()..];
        let end = rest.find('}').unwrap_or(rest.len());
        rest[..end]
            .split(',')
            .any(|part| part == item || part.starts_with(&format!("{item}as")))
    })
}

/// Whether the call at `at` is bare: no method call (`.name(`) and no
/// longer name (`serve_stdio(`) ends there.
fn bare_at(compact: &str, at: usize) -> bool {
    compact[..at]
        .chars()
        .next_back()
        .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.'))
}

/// Whether `compact` calls a bare `name(…)`, as an import or a module
/// path such as `io::name()` writes it.
fn calls(compact: &str, name: &str) -> bool {
    compact
        .match_indices(&format!("{name}("))
        .any(|(at, _)| bare_at(compact, at))
}

/// Whether the file reads the async stdin, the read that keeps a runtime
/// alive (#390). The blocking `std::io::stdin()` keeps none.
fn reads_async_stdin(compact: &str) -> bool {
    names(compact, "tokio::io", "stdin")
        || (compact.contains("tokio")
            && compact
                .match_indices("stdin(")
                .any(|(at, _)| bare_at(compact, at) && !compact[..at].ends_with("std::io::")))
}

/// What a file outside `od-mcp`'s own runner breaks, if anything.
fn breaks(text: &str) -> Option<&'static str> {
    let runs_a_server = text.contains("serve_stdio");
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    // `stdio_pipes` reads the same stdin (blocking mode on macOS and
    // Windows): the class of #390 too.
    if ["stdio", "stdio_pipes"]
        .iter()
        .any(|f| names(&compact, "transport", f) || calls(&compact, f))
        || names(&compact, "transport", "io")
    {
        return Some("opens the MCP stdio transport outside od-mcp");
    }
    if reads_async_stdin(&compact) {
        return Some("reads the async stdin outside od-mcp");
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
    ["od-mcp/src/lib.rs", "od-mcp/src/server.rs"]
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
        if text.contains("serve_stdio") {
            found += 1;
        }
        if let Some(why) = breaks(&text) {
            bad.push(format!("{}: {why}", path.display()));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
    // `<app> mcp` and `od mcp`.
    assert!(found >= 2, "found {found} entry points");
}

#[test]
fn the_scan_catches_each_way_of_writing_it() {
    let plain = "rt.block_on(async { od_mcp::serve_stdio(&url, None).await })";
    let wrapped = "runtime\n    .block_on(od_mcp::serve_stdio(\n        url,\n    ))";
    let aliased = "use od_mcp::serve_stdio as serve;\nlet r = rt;\nr.block_on(serve(&u, None))";
    let full_path = "rt.block_on(od_mcp::server::serve_stdio(&u, None))";
    let no_runner = "let _ = od_mcp::serve_stdio(&u, None);";
    let transport = "server.serve(rmcp::transport::stdio()).await";
    let mixed = "od_mcp::run_stdio(a)?;\nrt.block_on(od_mcp::serve_stdio(u))";
    let grouped = "use rmcp::transport::{self, stdio};\nserver.serve(stdio()).await";
    let renamed = "use rmcp::transport::{\n    stdio as pipe,\n};\nserver.serve(pipe()).await";
    let module = "use rmcp::transport::io;\nserver.serve(io::stdio()).await";
    let split = "rmcp::transport\n    ::stdio()";
    let tokio_stdin = "server.serve((tokio::io::stdin(), tokio::io::stdout())).await";
    let tokio_grouped = "use tokio::io::{stdin, stdout};\nserver.serve((stdin(), stdout())).await";
    let tokio_module = "use tokio::io;\nserver.serve((io::stdin(), io::stdout())).await";
    let pipes_grouped =
        "use rmcp::transport::{self, stdio_pipes};\nserver.serve(stdio_pipes()).await";
    let pipes_glob = "use rmcp::transport::*;\nserver.serve(stdio_pipes()).await";
    let pipes_path = "server.serve(rmcp::transport::stdio_pipes()).await";
    let io_renamed = "use rmcp::transport::io::stdio as pipe;\nserver.serve(pipe()).await";
    for text in [
        plain,
        wrapped,
        aliased,
        full_path,
        no_runner,
        transport,
        mixed,
        grouped,
        renamed,
        module,
        split,
        tokio_stdin,
        tokio_grouped,
        tokio_module,
        pipes_grouped,
        pipes_glob,
        pipes_path,
        io_renamed,
    ] {
        assert!(breaks(text).is_some(), "missed: {text}");
    }
    let good = "od_mcp::run_stdio(async { od_mcp::serve_stdio(&url, lock).await })";
    assert_eq!(breaks(good), None);
    // Child processes and the blocking std stdin open no transport.
    let child = "Command::new(bin).stdin(Stdio::piped()).stdout(Stdio::null())";
    let std_stdin = "use tokio::process::Command;\nstd::io::stdin().read_to_end(&mut buf)?;";
    for text in [child, std_stdin] {
        assert_eq!(breaks(text), None, "{text}");
    }
}
