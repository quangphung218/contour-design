//! End to end: start the real `od` binary as a daemon, drive it with the
//! client subcommands.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use serde_json::Value;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const OD: &str = env!("CARGO_BIN_EXE_od");

use crate::daemon;

use daemon::Daemon;

/// `bare`: run `od` with no subcommand (port from `OD_PORT`).
fn start(bare: bool) -> Daemon {
    start_with_path(bare, None)
}

/// Like [`start`], with `dir` first on the daemon's `PATH` (mock agents).
fn start_with_path(bare: bool, dir: Option<&std::path::Path>) -> Daemon {
    start_with(bare, dir, &[], &[])
}

/// Like [`start_with_path`], with more `daemon start` arguments and env.
fn start_with(
    bare: bool,
    dir: Option<&std::path::Path>,
    args: &[&str],
    env: &[(&str, &str)],
) -> Daemon {
    let mut all = Vec::new();
    if !bare {
        all.extend(["daemon", "start", "--port", "0"]);
        all.extend_from_slice(args);
    }
    // The free port is released before the daemon binds it, so a test running
    // alongside can take it first; the daemon then exits. Retry on a new port.
    daemon::start(
        3,
        &all,
        |cmd, tmp| {
            let resources = tmp.join("resources");
            std::fs::create_dir_all(resources.join("skills/demo")).unwrap();
            std::fs::write(
                resources.join("skills/demo/SKILL.md"),
                "---\nname: demo\ndescription: Demo skill.\n---\nBody",
            )
            .unwrap();
            if let Some(dir) = dir {
                cmd.env("PATH", daemon::path_with(dir));
            }
            cmd.env("OD_PORT", "0")
                .env_remove("OD_LOG_FILE")
                .envs(env.iter().copied());
        },
        |d| od(d, &["daemon", "status"]).status.success(),
    )
}

fn od(d: &Daemon, args: &[&str]) -> Output {
    Command::new(OD)
        .arg("--daemon-url")
        .arg(&d.url)
        .args(args)
        .output()
        .unwrap()
}

fn od_json(d: &Daemon, args: &[&str]) -> Value {
    let mut all = vec!["--json"];
    all.extend_from_slice(args);
    let out = od(d, &all);
    assert!(
        out.status.success(),
        "od {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

/// `od files search` folds case and accents as the app's search does,
/// prints `path:line:col: text`, and says an invalid regex.
#[test]
fn files_search_finds_text_in_every_file() {
    let d = start(false);
    let created = od_json(&d, &["project", "create", "--name", "Bank"]);
    let id = created["project"]["id"].as_str().unwrap().to_owned();
    for (path, text) in [
        ("index.html", "<h1>Ngân hàng</h1>"),
        ("css/site.css", "/* NGAN HANG */"),
    ] {
        od_json(&d, &["files", "write", &id, path, "--content", text]);
    }
    let out = od(&d, &["files", "search", &id, "ngan hang"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "css/site.css:1:4: /* NGAN HANG */\nindex.html:1:5: <h1>Ngân hàng</h1>\n"
    );
    let found = od_json(
        &d,
        &["files", "search", &id, "Ngân", "--case", "--glob", "*.html"],
    );
    assert_eq!(found["hits"].as_array().unwrap().len(), 1);
    assert_eq!(found["hits"][0]["path"], "index.html");
    let bad = od(&d, &["files", "search", &id, "(x", "--regex"]);
    assert!(!bad.status.success());
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("regular expression"),
        "{}",
        String::from_utf8_lossy(&bad.stderr)
    );
}

#[test]
fn project_and_files_commands_round_trip() {
    let d = start(false);
    let created = od_json(
        &d,
        &["project", "create", "--name", "CLI Demo", "--kind", "deck"],
    );
    let id = created["project"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["project"]["metadata"]["kind"], "deck");

    let list = od_json(&d, &["project", "list"]);
    assert_eq!(list["projects"][0]["id"], id.as_str());
    let info = od_json(&d, &["project", "info", &id]);
    assert_eq!(info["project"]["name"], "CLI Demo");

    let wrote = od_json(
        &d,
        &[
            "files",
            "write",
            &id,
            "deck/index.html",
            "--content",
            "<h1>Deck</h1>",
        ],
    );
    assert_eq!(wrote["file"]["name"], "deck/index.html");
    let files = od_json(&d, &["files", "list", &id]);
    assert_eq!(files["files"][0]["name"], "deck/index.html");
    let read = od(&d, &["files", "read", &id, "deck/index.html"]);
    assert_eq!(read.stdout, b"<h1>Deck</h1>");

    // Binary content survives (base64 on the wire).
    let bin = d.tmp.path().join("blob.bin");
    std::fs::write(&bin, [0u8, 159, 146, 150, 255]).unwrap();
    od_json(
        &d,
        &[
            "files",
            "write",
            &id,
            "blob.bin",
            "--from",
            bin.to_str().unwrap(),
        ],
    );
    let out_path = d.tmp.path().join("copy.bin");
    let read = od(
        &d,
        &[
            "files",
            "read",
            &id,
            "blob.bin",
            "--out",
            out_path.to_str().unwrap(),
        ],
    );
    assert!(read.status.success());
    assert_eq!(std::fs::read(&out_path).unwrap(), [0u8, 159, 146, 150, 255]);

    let dup = od_json(&d, &["project", "duplicate", &id, "--name", "Copy"]);
    assert_eq!(dup["project"]["name"], "Copy");
    assert_eq!(dup["copiedFiles"].as_array().unwrap().len(), 2);

    // What a copy and a ZIP leave out is said (#662).
    od_json(
        &d,
        &["files", "write", &id, "node_modules/p.js", "--content", "x"],
    );
    let dup = od_json(&d, &["project", "duplicate", &id, "--name", "Copy 2"]);
    assert_eq!(dup["leftOut"]["paths"], serde_json::json!(["node_modules"]));
    let zip = std::env::temp_dir().join(format!("{id}.zip"));
    let args = ["export", &id, "--format", "zip", "--out"];
    let said = od(&d, &[&args[..], &[zip.to_str().unwrap()]].concat());
    let _ = std::fs::remove_file(&zip);
    assert!(said.status.success());
    let said = String::from_utf8_lossy(&said.stderr).into_owned();
    assert!(said.contains("not in the ZIP: node_modules"), "{said}");

    od_json(&d, &["files", "delete", &id, "blob.bin"]);
    let missing = od(&d, &["files", "read", &id, "blob.bin"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("404"));

    let traversal = od(&d, &["files", "read", &id, "../../app.sqlite"]);
    assert!(!traversal.status.success());

    od_json(&d, &["project", "delete", &id]);
    let gone = od(&d, &["project", "info", &id]);
    assert!(String::from_utf8_lossy(&gone.stderr).contains("PROJECT_NOT_FOUND"));

    // Human output.
    let plain = od(&d, &["project", "list"]);
    assert!(String::from_utf8_lossy(&plain.stdout).contains("Copy"));
}

#[test]
fn bare_od_starts_the_daemon() {
    let d = start(true);
    let health = od_json(&d, &["daemon", "status"]);
    assert_eq!(health["ok"], true);
}

#[test]
fn unreachable_daemon_is_a_clear_error() {
    // Nothing can listen on port 0, so the connection fails at once.
    let out = Command::new(OD)
        .args(["--daemon-url", "http://127.0.0.1:0", "project", "list"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("cannot reach the daemon"), "{stderr}");
    // On a Mac `od` alone is the system's octal dump (#443).
    assert!(
        stderr.contains("open Contour, or run `od daemon start`"),
        "{stderr}"
    );
}

#[test]
fn non_loopback_bind_requires_token() {
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::new(OD)
        .args(["daemon", "start", "--host", "0.0.0.0", "--port", "0"])
        .env("OD_DATA_DIR", tmp.path())
        .env_remove("OD_API_TOKEN")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("OD_API_TOKEN"));
}

#[cfg(unix)]
#[test]
fn run_start_watch_cancel_list() {
    use std::os::unix::fs::PermissionsExt;
    let mocks = tempfile::tempdir().unwrap();
    let claude = mocks.path().join("claude");
    std::fs::write(
        &claude,
        r#"#!/bin/sh
case "$1" in --version) echo "mock"; exit 0;; -p) [ "$2" = "--help" ] && exit 0;; esac
IFS= read -r line
case "$line" in *slow*) printf '{"type":"system","subtype":"init","session_id":"s"}\n'; sleep 30;; esac
printf '{"type":"assistant","message":{"id":"m","content":[{"type":"text","text":"hi there"}]}}\n'
printf '{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}\n'
cat >/dev/null
"#,
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let d = start_with_path(false, Some(mocks.path()));
    let project = od_json(&d, &["project", "create", "--name", "Runs"])["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // start --watch streams NDJSON and exits 0 on success.
    let out = od(
        &d,
        &[
            "run",
            "start",
            "--project",
            &project,
            "--message",
            "hello",
            "--watch",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["event"], "start");
    assert!(lines.iter().any(|l| l["data"]["delta"] == "hi there"));
    let last = lines.last().unwrap();
    assert_eq!(last["event"], "end");
    assert_eq!(last["data"]["status"], "succeeded");
    let ids: Vec<u64> = lines.iter().map(|l| l["id"].as_u64().unwrap()).collect();
    assert_eq!(ids, (1..=ids.len() as u64).collect::<Vec<_>>());

    // start → cancel → watch reports the cancellation (exit 1).
    let out = od(
        &d,
        &[
            "run",
            "start",
            "--project",
            &project,
            "--message",
            "slow please",
        ],
    );
    assert!(out.status.success());
    let run_id = String::from_utf8(out.stdout).unwrap().trim().to_owned();
    std::thread::sleep(Duration::from_millis(300));
    let out = od(&d, &["run", "cancel", &run_id]);
    assert!(out.status.success());
    let out = od(&d, &["run", "watch", &run_id]);
    assert!(!out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    let end: Value = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
    assert_eq!(end["data"]["status"], "canceled");
    // watch --after replays only the tail.
    let out = od(
        &d,
        &[
            "run",
            "watch",
            &run_id,
            "--after",
            &(end["id"].as_u64().unwrap() - 1).to_string(),
        ],
    );
    assert_eq!(String::from_utf8(out.stdout).unwrap().lines().count(), 1);

    let listed = od_json(&d, &["run", "list", "--project", &project]);
    let runs = listed["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert!(
        runs.iter()
            .any(|r| r["id"] == run_id.as_str() && r["status"] == "canceled")
    );
}

#[test]
fn the_daemon_writes_a_log_file_only_when_asked() {
    let info = ("RUST_LOG", "info");
    for (args, env, wanted) in [
        (&["--log-file"][..], &[info][..], true),
        (&[][..], &[info, ("OD_LOG_FILE", "1")][..], true),
        (&[][..], &[info, ("OD_LOG_FILE", "0")][..], false),
        (&[][..], &[info][..], false),
    ] {
        let d = start_with(false, None, args, env);
        let log = d.tmp.path().join("data/logs/daemon.log");
        if wanted {
            let text = std::fs::read_to_string(&log).unwrap();
            assert!(
                text.contains("od daemon listening"),
                "{args:?} {env:?}: {text}"
            );
        } else {
            assert!(!log.exists(), "{args:?} {env:?}");
        }
    }
}

#[cfg(unix)]
#[test]
fn open_logs_shows_the_log_folder() {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::tempdir().unwrap();
    let opened = bin.path().join("opened");
    let opener = bin.path().join("opener");
    std::fs::write(
        &opener,
        format!(
            "#!/bin/sh\nprintf '%s' \"$1\" > '{0}.tmp' && mv '{0}.tmp' '{0}'\n",
            opened.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&opener, std::fs::Permissions::from_mode(0o755)).unwrap();
    let d = start_with(
        false,
        None,
        &[],
        &[("OD_OPEN_COMMAND", opener.to_str().unwrap())],
    );
    let res = reqwest::blocking::Client::new()
        .post(format!("{}/api/diagnostics/open-logs", d.url))
        .json(&serde_json::json!({}))
        .send()
        .unwrap();
    assert!(res.status().is_success(), "{}", res.status());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !opened.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let dir = std::fs::read_to_string(&opened).unwrap();
    assert!(dir.ends_with("/data/logs"), "{dir}");
    assert!(std::path::Path::new(&dir).is_dir());
}

/// `od doctor --json`: the daemon line comes first and says whether the
/// daemon answers; a failed check makes the exit code 1. Chrome is pointed
/// at a missing file so the test starts no browser and the check fails.
#[test]
fn doctor_reports_each_check_and_fails_on_any_failure() {
    // The daemon runs the checks, so its Chrome is the one pointed away.
    let d = start_with(false, None, &[], &[("OD_CHROME_PATH", "/no/chrome")]);
    let data = d.tmp.path().join("data");
    let doctor = |url: &str| {
        Command::new(OD)
            .args(["--daemon-url", url, "--json", "doctor"])
            .env("OD_DATA_DIR", &data)
            .env("OD_CHROME_PATH", d.tmp.path().join("no-chrome"))
            .output()
            .unwrap()
    };
    let out = doctor(&d.url);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["ok"], false);
    let checks = report["checks"].as_array().unwrap();
    let by_id = |id: &str| checks.iter().find(|c| c["id"] == id).unwrap().clone();
    assert_eq!(checks[0]["id"], "daemon");
    assert_eq!(by_id("daemon")["status"], "ok", "{report:#}");
    assert_eq!(by_id("data-dir")["status"], "ok", "{report:#}");
    assert_eq!(by_id("disk")["status"], "ok", "{report:#}");
    let chrome = by_id("chrome");
    assert_eq!(chrome["status"], "fail");
    assert!(chrome["fix"].as_str().unwrap().contains("OD_CHROME_PATH"));
    for c in checks {
        assert!(c["status"] == "ok" || c["fix"].is_string(), "no fix: {c}");
    }

    // The daemon gone: its line fails too, and says what to do.
    drop(d);
    let out = Command::new(OD)
        .args(["--daemon-url", "http://127.0.0.1:0", "doctor"])
        .env("OD_DATA_DIR", tempfile::tempdir().unwrap().path())
        .env("OD_CHROME_PATH", "/no/chrome")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.starts_with("✗ No Contour daemon is running"), "{text}");
    assert!(
        text.contains("  fix: Open Contour, or run `od daemon start`."),
        "{text}"
    );
}

/// A daemon of this version whose `POST /api/doctor` fails: `od doctor`
/// runs the checks itself and a warning line says they are this shell's.
#[test]
fn doctor_says_when_the_checks_are_this_shells_not_the_daemons() {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let (status, body) = if head.starts_with(b"GET /api/version") {
                let v = env!("CARGO_PKG_VERSION");
                (
                    "200 OK",
                    format!(r#"{{"version":"{v}","name":"contour","platform":"x","arch":"y"}}"#),
                )
            } else {
                ("500 Internal Server Error", "{}".to_owned())
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let mine = tempfile::tempdir().unwrap();
    let out = Command::new(OD)
        .args(["--daemon-url", &url, "--json", "doctor"])
        .env("OD_DATA_DIR", mine.path())
        .env("OD_CHROME_PATH", "/no/chrome")
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let checks = report["checks"].as_array().unwrap();
    let ids: Vec<&str> = checks.iter().filter_map(|c| c["id"].as_str()).collect();
    assert_eq!(
        ids[..3],
        ["daemon", "daemon-checks", "data-dir"],
        "{report:#}"
    );
    let note = &checks[1];
    assert_eq!(note["status"], "warn", "{note}");
    let summary = note["summary"].as_str().unwrap();
    assert!(summary.contains(&url), "{summary}");
    assert!(summary.contains("500"), "{summary}");
    assert!(
        summary.contains(&mine.path().display().to_string()),
        "{summary}"
    );
}

/// QA-119: `od doctor` against a daemon reports that daemon's data folder
/// and chosen agent, not the ones this shell's `OD_DATA_DIR` names; the
/// flag and `OD_DAEMON_URL` alike.
#[test]
fn doctor_reports_the_data_folder_of_the_daemon_it_asks() {
    let d = start_with(false, None, &[], &[("OD_CHROME_PATH", "/no/chrome")]);
    let theirs = d.tmp.path().join("data");
    std::fs::write(
        theirs.join("app-config.json"),
        r#"{"agentId": "no-such-agent"}"#,
    )
    .unwrap();
    let mine = tempfile::tempdir().unwrap();
    let by_flag = Command::new(OD)
        .args(["--daemon-url", &d.url, "--json", "doctor"])
        .env("OD_DATA_DIR", mine.path())
        .env_remove("OD_DAEMON_URL")
        .output()
        .unwrap();
    let by_env = Command::new(OD)
        .args(["--json", "doctor"])
        .env("OD_DATA_DIR", mine.path())
        .env("OD_DAEMON_URL", &d.url)
        .output()
        .unwrap();
    for out in [by_flag, by_env] {
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        let checks = report["checks"].as_array().unwrap();
        let by_id = |id: &str| checks.iter().find(|c| c["id"] == id).unwrap().clone();
        assert_eq!(by_id("daemon")["status"], "ok", "{report:#}");
        let data_dir = by_id("data-dir")["summary"].as_str().unwrap().to_owned();
        assert!(
            data_dir.contains(&theirs.display().to_string()),
            "{data_dir}"
        );
        assert!(
            !data_dir.contains(&mine.path().display().to_string()),
            "{data_dir}"
        );
        // The daemon's own choice, refused (QA-118), not this shell's.
        let agent = by_id("agent");
        assert_eq!(agent["status"], "fail", "{report:#}");
        assert!(
            agent["summary"]
                .as_str()
                .unwrap()
                .contains("`no-such-agent`"),
            "{agent}"
        );
    }
}

/// `od` is on every agent's PATH: it has no command that writes a skill
/// into an agent CLI's folders (the desktop app does, on a click).
#[test]
fn od_cannot_copy_a_skill_to_claude_code() {
    let d = start(false);
    let out = od(&d, &["skill", "export", "demo", "--to", "claude"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("unrecognized subcommand"), "{err}");
}

#[test]
fn skill_install_copies_a_folder_into_the_user_skills() {
    let d = start(false);
    let src = tempfile::tempdir().unwrap();
    let dir = src.path().join("tea");
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: tea-house\ndescription: Calm tea pages.\n---\nUse cream.\n",
    )
    .unwrap();
    std::fs::write(dir.join("assets/tokens.css"), ":root{}").unwrap();
    let out = od(&d, &["skill", "install", dir.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "installed tea-house"
    );
    let installed = d.tmp.path().join("data/skills/tea-house");
    assert!(installed.join("assets/tokens.css").is_file());
    // The same id again keeps the installed skill, unless --replace.
    let out = od(&d, &["skill", "install", dir.to_str().unwrap()]);
    assert!(
        !out.status.success(),
        "a personal skill is not replaced unasked"
    );
    let res = od_json(
        &d,
        &["skill", "install", "--replace", dir.to_str().unwrap()],
    );
    assert_eq!(res["id"], "tea-house");
    // The bundled `demo` keeps its id.
    std::fs::write(dir.join("SKILL.md"), "---\nname: demo\n---\nMine.\n").unwrap();
    let out = od(&d, &["skill", "install", dir.to_str().unwrap()]);
    assert!(!out.status.success(), "a bundled id is refused");
    let out = od(&d, &["skill", "install", "/no/such/folder"]);
    assert!(!out.status.success());
}

/// `od design-system tokens` prints a design system's tokens in the format
/// asked, or saves them with `--out` (#528).
#[test]
fn design_system_tokens_prints_each_format() {
    let d = start(false);
    let res = reqwest::blocking::Client::new()
        .post(format!("{}/api/design-systems/import", d.url))
        .json(&serde_json::json!({
            "name": "Tea",
            "css": ":root { --bg: #fffdf5; --fg: #1f2a1f; --accent: #3a7d44; --space-2: 8px; }"
        }))
        .send()
        .unwrap();
    assert!(res.status().is_success(), "{}", res.text().unwrap());
    let out = od(&d, &["design-system", "tokens", "user:tea"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let dtcg: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(dtcg["color"]["accent"]["$value"], "#3a7d44");
    let out = od(
        &d,
        &[
            "design-system",
            "tokens",
            "user:tea",
            "--format",
            "tailwind-v4",
        ],
    );
    let css = String::from_utf8_lossy(&out.stdout);
    assert!(css.contains("  --color-primary: #3a7d44;"), "{css}");
    let file = d.tmp.path().join("preset.js");
    let out = od(
        &d,
        &[
            "design-system",
            "tokens",
            "user:tea",
            "--format",
            "tailwind-v3",
            "--out",
            file.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("module.exports")
    );
    let out = od(
        &d,
        &["design-system", "tokens", "user:tea", "--format", "sass"],
    );
    assert!(!out.status.success());
    let out = od(&d, &["design-system", "tokens", "no-such"]);
    assert!(!out.status.success());
}
