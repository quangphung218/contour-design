//! `od mcp` picks its daemon like `<app> mcp` (`od_mcp::locate`): a
//! `--daemon-url` or `OD_DAEMON_URL` with no daemon behind it gives way to
//! the running app's in `<data>/daemon.lock`, and says so on stderr.

#![allow(clippy::unwrap_used)] // tests fail loudly by design

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::Duration;

const OD: &str = env!("CARGO_BIN_EXE_od");

/// Held while a listener is made and while a child is spawned. On macOS
/// std makes a socket and only then marks it close-on-exec, and spawns do
/// not close the other descriptors: an `od mcp` another test spawned in
/// between kept a copy of the listener. A port the test closed then took
/// connections and reset them when that child went (4 runs in 120 under load).
static FDS: Mutex<()> = Mutex::new(());

/// A loopback listener on a free port, never copied into a child.
fn listener() -> TcpListener {
    let _fds = FDS.lock().unwrap_or_else(PoisonError::into_inner);
    TcpListener::bind("127.0.0.1:0").unwrap()
}

fn spawn(cmd: &mut Command) -> Child {
    let _fds = FDS.lock().unwrap_or_else(PoisonError::into_inner);
    cmd.spawn().unwrap()
}

/// Runs `od <args>` on `data` (with `env` set), calls `list_projects` and
/// returns its result and the server's stderr.
fn list_projects(data: &Path, args: &[&str], env: Option<&str>) -> (Value, String) {
    let mut cmd = Command::new(OD);
    cmd.args(args)
        .env("OD_DATA_DIR", data)
        .env_remove("OD_DAEMON_URL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(url) = env {
        cmd.env("OD_DAEMON_URL", url);
    }
    let mut child = spawn(&mut cmd);
    let mut stdin = child.stdin.take().unwrap();
    for msg in [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "test", "version": "1"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "list_projects", "arguments": {}}}),
    ] {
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
    let result = loop {
        let Ok(line) = rx.recv_timeout(Duration::from_secs(60)) else {
            let _ = child.kill();
            panic!("no list_projects answer within 60 s");
        };
        let msg: Value = serde_json::from_str(&line).unwrap();
        if msg["id"] == 2 {
            break msg["result"].clone();
        }
    };
    // Closing stdin ends the server; then its stderr is complete.
    drop(stdin);
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    child.wait().unwrap();
    assert_ne!(result["isError"], true, "{result}");
    (result, stderr)
}

/// A daemon that answers every request with `body` (JSON).
fn stub_daemon(body: Value) -> String {
    let listener = listener();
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
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

/// A loopback URL with nothing listening: a port that was free a moment ago.
fn dead_url() -> String {
    // Nothing can listen on port 0. A port picked free and released
    // could be taken by a daemon of a test running beside this one.
    "http://127.0.0.1:0".to_owned()
}

/// The running app, its URL in `data`'s `daemon.lock`.
fn running_app(data: &Path) -> String {
    let url = stub_daemon(json!({"projects": [{"id": "p-from-the-lock", "name": "Lock"}]}));
    std::fs::write(data.join("daemon.lock"), &url).unwrap();
    url
}

#[test]
fn a_dead_daemon_url_flag_falls_back_on_daemon_lock() {
    let data = tempfile::tempdir().unwrap();
    let lock = running_app(data.path());
    let dead = dead_url();
    let (result, stderr) = list_projects(data.path(), &["mcp", "--daemon-url", &dead], None);
    assert!(result.to_string().contains("p-from-the-lock"), "{result}");
    assert!(
        stderr.contains(&format!(
            "no daemon at {dead}; using the running app's {lock}"
        )),
        "{stderr}"
    );
}

#[test]
fn a_dead_od_daemon_url_falls_back_on_daemon_lock() {
    let data = tempfile::tempdir().unwrap();
    running_app(data.path());
    let (result, _) = list_projects(data.path(), &["mcp"], Some(&dead_url()));
    assert!(result.to_string().contains("p-from-the-lock"), "{result}");
}

#[test]
fn a_live_daemon_url_wins_over_daemon_lock() {
    let data = tempfile::tempdir().unwrap();
    running_app(data.path());
    let flag = stub_daemon(json!({"projects": [{"id": "p-from-the-flag", "name": "Flag"}]}));
    // The global flag before the subcommand, as `od --daemon-url X mcp`.
    let (result, stderr) = list_projects(data.path(), &["--daemon-url", &flag, "mcp"], None);
    assert!(result.to_string().contains("p-from-the-flag"), "{result}");
    assert!(!stderr.contains("no daemon at"), "{stderr}");
}

#[test]
fn without_a_url_od_mcp_reaches_the_running_app() {
    let data = tempfile::tempdir().unwrap();
    running_app(data.path());
    let (result, _) = list_projects(data.path(), &["mcp"], None);
    assert!(result.to_string().contains("p-from-the-lock"), "{result}");
}

/// `od mcp` started on `data` with stdin kept open, initialized; its
/// stdout lines and the child.
fn started(data: &Path, env: &[(&str, &str)]) -> (std::process::Child, mpsc::Receiver<String>) {
    let mut cmd = Command::new(OD);
    cmd.arg("mcp")
        .env("OD_DATA_DIR", data)
        .env_remove("OD_DAEMON_URL")
        .env_remove("OD_MCP_IDLE_EXIT_SECS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = spawn(&mut cmd);
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    let stdin = child.stdin.as_mut().unwrap();
    for msg in [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "test", "version": "1"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    ] {
        writeln!(stdin, "{msg}").unwrap();
    }
    stdin.flush().unwrap();
    (child, rx)
}

/// The answer to request `id` (sent with `params` to `tools/call`).
fn call(
    child: &mut std::process::Child,
    rx: &mpsc::Receiver<String>,
    id: u64,
    params: &Value,
) -> Value {
    let stdin = child.stdin.as_mut().unwrap();
    let msg = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params});
    writeln!(stdin, "{msg}").unwrap();
    stdin.flush().unwrap();
    loop {
        let line = rx.recv_timeout(Duration::from_secs(60)).unwrap();
        let msg: Value = serde_json::from_str(&line).unwrap();
        if msg["id"] == id {
            return msg["result"].clone();
        }
    }
}

/// #390: `od mcp` ends after its idle exit although the agent keeps
/// stdin open (it used to wait forever for the blocking stdin read).
#[test]
fn an_idle_od_mcp_exits_while_stdin_stays_open() {
    let data = tempfile::tempdir().unwrap();
    let (mut child, _rx) = started(data.path(), &[("OD_MCP_IDLE_EXIT_SECS", "1")]);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("od mcp still running 20 s after its 1 s idle exit");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(child.stdin.is_some(), "stdin was kept open");
}

/// #390: the app restarted on another port. The next tool call reaches the
/// daemon `daemon.lock` names now.
#[test]
fn od_mcp_follows_the_app_to_its_new_port() {
    let data = tempfile::tempdir().unwrap();
    // A's port: a listener that answers one request, then closes.
    let a = listener();
    let a_url = format!("http://{}", a.local_addr().unwrap());
    std::fs::write(data.path().join("daemon.lock"), &a_url).unwrap();
    let served = std::thread::spawn(move || {
        let (mut conn, _) = a.accept().unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") && conn.read(&mut byte).is_ok_and(|n| n == 1) {
            head.push(byte[0]);
        }
        let body = json!({"projects": [{"id": "p-on-a", "name": "A"}]}).to_string();
        let _ = write!(
            conn,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
    });
    let (mut child, rx) = started(data.path(), &[]);
    let list = json!({"name": "list_projects", "arguments": {}});
    let first = call(&mut child, &rx, 2, &list);
    assert!(first.to_string().contains("p-on-a"), "{first}");
    served.join().unwrap(); // A's listener is closed now.

    let b = stub_daemon(json!({"projects": [{"id": "p-on-b", "name": "B"}]}));
    std::fs::write(data.path().join("daemon.lock"), &b).unwrap();
    let next = call(&mut child, &rx, 3, &list);
    let _ = child.kill();
    let _ = child.wait();
    assert_ne!(next["isError"], true, "{next}");
    assert!(next.to_string().contains("p-on-b"), "{next}");
}

/// Every listener and every spawn in this file goes through [`listener`]
/// and [`spawn`], or a closed port may still answer (see [`FDS`]).
#[test]
fn listeners_and_spawns_take_the_fd_lock() {
    let src = include_str!("mcp_fallback.rs");
    let (bind, spawn) = (concat!("TcpListener::", "bind("), concat!(".", "spawn()"));
    assert_eq!(
        src.matches(bind).count(),
        1,
        "a listener made outside `listener()`"
    );
    assert_eq!(
        src.matches(spawn).count(),
        1,
        "a child spawned outside `spawn()`"
    );
}
