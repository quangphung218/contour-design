//! The command Integrations ▸ Install registers (`<app> mcp`) is an MCP
//! stdio server: it answers `initialize` and `tools/list` without opening a
//! window or starting a daemon, and without `--daemon-url` it reaches the
//! running app's daemon through `<data>/daemon.lock`.

#![allow(clippy::unwrap_used)] // tests fail loudly by design

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// Starts `<app> mcp <args>` on `data`, sends `initialize` and `requests`
/// (ids from 2), and returns the answers by id once all have come.
fn session(data: &Path, args: &[&str], requests: &[Value]) -> HashMap<u64, Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_od-desktop"))
        .arg("mcp")
        .args(args)
        .env("OD_DATA_DIR", data)
        .env_remove("OD_DAEMON_URL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut msgs = vec![
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "test", "version": "1"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    ];
    for (id, req) in (2u64..).zip(requests) {
        let mut req = req.clone();
        req["jsonrpc"] = json!("2.0");
        req["id"] = json!(id);
        msgs.push(req);
    }
    for msg in &msgs {
        writeln!(stdin, "{msg}").unwrap();
    }
    stdin.flush().unwrap();

    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    let mut replies = HashMap::new();
    while replies.len() < 1 + requests.len() {
        let Ok(line) = rx.recv_timeout(Duration::from_secs(60)) else {
            let _ = child.kill();
            panic!("no JSON-RPC answer within 60 s; got {replies:?}");
        };
        let msg: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("stdout is not JSON-RPC ({e}): {line}"));
        if let Some(id) = msg["id"].as_u64() {
            replies.insert(id, msg);
        }
    }

    // Closing stdin ends the server.
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < deadline,
            "still running after stdin closed"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    replies
}

/// A daemon that answers every request with `body` (JSON).
fn stub_daemon(body: Value) -> String {
    stub_server("200 OK", body)
}

/// An HTTP server that answers every request with `status` and `body`.
fn stub_server(status: &'static str, body: Value) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut conn in listener.incoming().map_while(Result::ok) {
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && conn.read(&mut byte).is_ok_and(|n| n == 1) {
                head.push(byte[0]);
            }
            let body = body.to_string();
            let _ = write!(
                conn,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

#[test]
fn mcp_answers_initialize_and_tools_list_over_stdio() {
    let data = tempfile::tempdir().unwrap();
    let replies = session(
        data.path(),
        &["--daemon-url", "http://127.0.0.1:9"],
        &[json!({"method": "tools/list", "params": {}})],
    );
    assert_eq!(replies[&1]["result"]["serverInfo"]["name"], "contour");
    let tools = replies[&2]["result"]["tools"].as_array().unwrap();
    assert!(
        tools.iter().any(|t| t["name"] == "list_projects"),
        "{tools:?}"
    );
}

/// No `--daemon-url` (what Install registers in the app): the URL in
/// `daemon.lock` is the running app's daemon.
#[test]
fn without_a_flag_mcp_reaches_the_daemon_in_daemon_lock() {
    let data = tempfile::tempdir().unwrap();
    let url = stub_daemon(json!({"projects": [{"id": "p-from-the-lock", "name": "Lock"}]}));
    std::fs::write(data.path().join("daemon.lock"), &url).unwrap();
    let replies = session(
        data.path(),
        &[],
        &[json!({"method": "tools/call", "params": {"name": "list_projects", "arguments": {}}})],
    );
    let result = &replies[&2]["result"];
    assert_ne!(result["isError"], true, "{result}");
    assert!(result.to_string().contains("p-from-the-lock"), "{result}");
}

/// A loopback URL with nothing listening: a port that was free a moment ago.
fn dead_url() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", listener.local_addr().unwrap())
}

fn list_projects(data: &Path, args: &[&str]) -> Value {
    let replies = session(
        data,
        args,
        &[json!({"method": "tools/call", "params": {"name": "list_projects", "arguments": {}}})],
    );
    let result = replies[&2]["result"].clone();
    assert_ne!(result["isError"], true, "{result}");
    result
}

/// What beta ≤4 registered: `--daemon-url` with the port of an earlier
/// launch. No daemon there, so the running app's in `daemon.lock` answers.
#[test]
fn a_dead_daemon_url_falls_back_on_daemon_lock() {
    let data = tempfile::tempdir().unwrap();
    let url = stub_daemon(json!({"projects": [{"id": "p-from-the-lock", "name": "Lock"}]}));
    std::fs::write(data.path().join("daemon.lock"), &url).unwrap();
    let result = list_projects(data.path(), &["--daemon-url", &dead_url()]);
    assert!(result.to_string().contains("p-from-the-lock"), "{result}");
}

/// A `--daemon-url` with a daemon behind it still wins over `daemon.lock`.
#[test]
fn a_live_daemon_url_wins_over_daemon_lock() {
    let data = tempfile::tempdir().unwrap();
    let lock = stub_daemon(json!({"projects": [{"id": "p-from-the-lock", "name": "Lock"}]}));
    std::fs::write(data.path().join("daemon.lock"), &lock).unwrap();
    let flag = stub_daemon(json!({"projects": [{"id": "p-from-the-flag", "name": "Flag"}]}));
    let result = list_projects(data.path(), &["--daemon-url", &flag]);
    assert!(result.to_string().contains("p-from-the-flag"), "{result}");
}

/// The old port taken by another HTTP program: `/api/health` answers 404,
/// so it is not the daemon and `daemon.lock` answers.
#[test]
fn a_daemon_url_that_is_not_a_daemon_falls_back_on_daemon_lock() {
    let data = tempfile::tempdir().unwrap();
    let url = stub_daemon(json!({"projects": [{"id": "p-from-the-lock", "name": "Lock"}]}));
    std::fs::write(data.path().join("daemon.lock"), &url).unwrap();
    let stranger = stub_server("404 Not Found", json!({"error": "not here"}));
    let result = list_projects(data.path(), &["--daemon-url", &stranger]);
    assert!(result.to_string().contains("p-from-the-lock"), "{result}");
}

/// `<app> mcp` driven one request at a time; stdin stays open until drop.
struct Mcp {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    lines: mpsc::Receiver<String>,
    next: u64,
}

impl Mcp {
    /// Starts `<app> mcp <args>` on `data` with `env`, and initializes.
    fn start(data: &Path, args: &[&str], env: &[(&str, &str)]) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_od-desktop"));
        cmd.arg("mcp")
            .args(args)
            .env("OD_DATA_DIR", data)
            .env_remove("OD_DAEMON_URL")
            .env_remove("OD_MCP_IDLE_EXIT_SECS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        let mut mcp = Self {
            stdin: child.stdin.take(),
            child,
            lines,
            next: 1,
        };
        mcp.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": {"name": "test", "version": "1"}}),
        );
        mcp.write(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        mcp
    }

    fn write(&mut self, msg: &Value) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
    }

    /// Sends `method` and returns its `result`.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let Ok(line) = self.lines.recv_timeout(Duration::from_secs(60)) else {
                let _ = self.child.kill();
                panic!("no answer to {method} within 60 s");
            };
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg["id"] == id {
                return msg["result"].clone();
            }
        }
    }

    fn list_projects(&mut self) -> Value {
        self.request(
            "tools/call",
            json!({"name": "list_projects", "arguments": {}}),
        )
    }

    /// Whether the process ended within `within`, stdin still open.
    fn exits_within(&mut self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if self.child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// How long a test lets an exiting server take: the 1 s idle limit plus
/// its check, with room for a slow CI runner.
const EXIT_WITHIN: Duration = Duration::from_secs(20);

/// #390: after the idle exit the server must end although the agent keeps
/// stdin open; it used to wait forever for the blocking stdin read.
#[test]
fn an_idle_server_exits_while_the_agent_keeps_stdin_open() {
    let data = tempfile::tempdir().unwrap();
    let mut mcp = Mcp::start(
        data.path(),
        &["--daemon-url", "http://127.0.0.1:9"],
        &[("OD_MCP_IDLE_EXIT_SECS", "1")],
    );
    assert!(mcp.stdin.is_some());
    assert!(
        mcp.exits_within(EXIT_WITHIN),
        "still running {EXIT_WITHIN:?} after the idle exit"
    );
}

/// A daemon stub that stops listening (its port refuses connections) when
/// the returned flag is set; see [`stop`].
fn stoppable_daemon(body: Value) -> (String, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    std::thread::spawn(move || {
        while !stopped.load(Ordering::SeqCst) {
            let Ok((mut conn, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            conn.set_nonblocking(false).unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && conn.read(&mut byte).is_ok_and(|n| n == 1) {
                head.push(byte[0]);
            }
            let body = body.to_string();
            let _ = write!(
                conn,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, stop)
}

/// Stops the daemon at `url` and waits until its port refuses connections.
fn stop(url: &str, flag: &AtomicBool) {
    flag.store(true, Ordering::SeqCst);
    let addr = url.trim_start_matches("http://");
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(addr).is_ok() {
        assert!(Instant::now() < deadline, "{url} still listening");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn projects(id: &str) -> Value {
    json!({"projects": [{"id": id, "name": id}]})
}

/// Where the first daemon's URL came from.
#[derive(Debug, Clone, Copy)]
enum UrlFrom {
    Flag,
    Env,
    Lock,
}

/// A daemon A, and `<app> mcp` on it (its URL given as `from`, with
/// `daemon.lock` naming `b` for a flag or env), a tool call checked to
/// reach A. Returns the server, A's URL and A's stop flag.
fn on_daemon_a(data: &Path, from: UrlFrom, b: &str) -> (Mcp, String, Arc<AtomicBool>) {
    let (a, stop_a) = stoppable_daemon(projects("p-on-a"));
    let lock = data.join("daemon.lock");
    let mut mcp = match from {
        UrlFrom::Flag => {
            std::fs::write(&lock, b).unwrap();
            Mcp::start(data, &["--daemon-url", &a], &[])
        }
        UrlFrom::Env => {
            std::fs::write(&lock, b).unwrap();
            Mcp::start(data, &[], &[("OD_DAEMON_URL", &a)])
        }
        UrlFrom::Lock => {
            std::fs::write(&lock, &a).unwrap();
            Mcp::start(data, &[], &[])
        }
    };
    let first = mcp.list_projects();
    assert!(first.to_string().contains("p-on-a"), "{from:?}: {first}");
    (mcp, a, stop_a)
}

/// #390: the app restarted on another port. Daemon A is gone and
/// `daemon.lock` names B: the next tool call reaches B, whichever way A's
/// URL was given.
#[test]
fn a_daemon_gone_gives_way_to_the_one_daemon_lock_names_now() {
    for from in [UrlFrom::Flag, UrlFrom::Env, UrlFrom::Lock] {
        let data = tempfile::tempdir().unwrap();
        let (b, _keep_b) = stoppable_daemon(projects("p-on-b"));
        let (mut mcp, a, stop_a) = on_daemon_a(data.path(), from, &b);
        stop(&a, &stop_a);
        std::fs::write(data.path().join("daemon.lock"), format!("{b}\n")).unwrap();
        let next = mcp.list_projects();
        assert_ne!(next["isError"], true, "{from:?}: {next}");
        assert!(next.to_string().contains("p-on-b"), "{from:?}: {next}");
        // And it stays on B.
        let after = mcp.list_projects();
        assert!(after.to_string().contains("p-on-b"), "{from:?}: {after}");
    }
}

/// A daemon still answering keeps its server, whatever `daemon.lock` says.
#[test]
fn a_daemon_still_answering_keeps_its_server() {
    for from in [UrlFrom::Flag, UrlFrom::Env, UrlFrom::Lock] {
        let data = tempfile::tempdir().unwrap();
        let (b, _keep_b) = stoppable_daemon(projects("p-on-b"));
        let (mut mcp, _a, _keep_a) = on_daemon_a(data.path(), from, &b);
        std::fs::write(data.path().join("daemon.lock"), &b).unwrap();
        let next = mcp.list_projects();
        assert!(next.to_string().contains("p-on-a"), "{from:?}: {next}");
    }
}

/// A daemon gone with `daemon.lock` naming that same daemon (or no lock):
/// the call fails as before, and the server keeps answering.
#[test]
fn a_daemon_gone_with_nowhere_to_go_is_an_error() {
    for remove_lock in [false, true] {
        let data = tempfile::tempdir().unwrap();
        let (mut mcp, a, stop_a) = on_daemon_a(data.path(), UrlFrom::Lock, "unused");
        stop(&a, &stop_a);
        if remove_lock {
            std::fs::remove_file(data.path().join("daemon.lock")).unwrap();
        }
        let next = mcp.list_projects();
        assert_eq!(next["isError"], true, "lock removed {remove_lock}: {next}");
        assert!(
            next.to_string().contains("cannot reach"),
            "lock removed {remove_lock}: {next}"
        );
        let tools = mcp.request("tools/list", json!({}));
        assert!(tools["tools"].is_array(), "{tools}");
    }
}

/// A server that fails (here an unparsable URL) ends with an error,
/// stdin still open.
#[test]
fn a_failing_server_exits_with_an_error_while_stdin_stays_open() {
    let data = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_od-desktop"))
        .args(["mcp", "--daemon-url", "not a url"])
        .env("OD_DATA_DIR", data.path())
        .env_remove("OD_DAEMON_URL")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + EXIT_WITHIN;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("still running {EXIT_WITHIN:?} after failing");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(child.stdin.is_some());
    assert!(!status.success(), "{status}");
}
