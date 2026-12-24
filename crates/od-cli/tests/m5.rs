//! M5 end to end (spec 5.7): `od mcp` driven by a real MCP client over
//! stdio, `od mcp install`, and `od export` against a running daemon.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use od_content::ContentRoots;
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, ReadResourceRequestParams};
use rmcp::service::RunningService;
use rmcp::transport::TokioChildProcess;
use serde_json::{Map, Value, json};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const OD: &str = env!("CARGO_BIN_EXE_od");

#[path = "support/serve.rs"]
mod serve;

/// The real daemon router over a temp data dir, in this process.
async fn real_daemon(tmp: &Path) -> String {
    real_daemon_with(tmp, od_runtime::EngineConfig::from_env()).await
}

/// Same, with the run engine's `PATH` set to `mocks` plus system tools, so
/// the mock CLIs there are the only agents found.
#[cfg(unix)]
async fn real_daemon_with_agents(tmp: &Path, mocks: &Path) -> String {
    let mut engine = od_runtime::EngineConfig::from_env();
    engine.path = std::env::join_paths([mocks, Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    real_daemon_with(tmp, engine).await
}

async fn real_daemon_with(tmp: &Path, engine: od_runtime::EngineConfig) -> String {
    let empty = tmp.join("content");
    let roots = ContentRoots::bundled(&empty);
    serve::serve(&tmp.join("data"), roots, empty, engine)
        .await
        .0
}

type Client = RunningService<rmcp::RoleClient, ()>;

async fn mcp(daemon_url: &str) -> Client {
    let mut cmd = tokio::process::Command::new(OD);
    // A data folder with no `daemon.lock`: an unreachable URL must not fall
    // back to the app running on this machine (its real projects).
    let no_data = std::env::temp_dir().join(format!("od-m5-no-data-{}", std::process::id()));
    cmd.args(["--daemon-url", daemon_url, "mcp"])
        .env("OD_DATA_DIR", no_data)
        .stderr(Stdio::null());
    ().serve(TokioChildProcess::new(cmd).unwrap())
        .await
        .unwrap()
}

/// Calls a tool; returns (isError, text blocks joined, structured content).
async fn call(client: &Client, name: &str, args: Value) -> (bool, String, Value) {
    let args: Map<String, Value> = args.as_object().cloned().unwrap_or_default();
    let res = client
        .call_tool(CallToolRequestParams::new(name.to_owned()).with_arguments(args))
        .await
        .unwrap();
    let v = serde_json::to_value(&res).unwrap();
    let text = v["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (v["isError"] == true, text, v["structuredContent"].clone())
}

async fn ok(client: &Client, name: &str, args: Value) -> Value {
    let (err, text, structured) = call(client, name, args).await;
    assert!(!err, "{name} failed: {text}");
    structured
}

/// QA-032: `write_file` keeps renaming "trang chủ.html" to "trang-chủ.html"
/// (as the original app does) but says so, and the agent's own name still
/// reads and deletes the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_file_written_under_a_spaced_name_reads_back_under_it() {
    let tmp = tempfile::tempdir().unwrap();
    let url = real_daemon(tmp.path()).await;
    let client = mcp(&url).await;
    let created = ok(&client, "create_project", json!({ "name": "Trang chủ" })).await;
    let id = created["project"]["id"].as_str().unwrap().to_owned();

    let (err, text, wrote) = call(
        &client,
        "write_file",
        json!({ "project": id, "path": "trang chủ.html", "content": "<h1>Xin chào</h1>" }),
    )
    .await;
    assert!(!err, "{text}");
    assert_eq!(wrote["file"]["name"], "trang-chủ.html");
    assert_eq!(wrote["savedAs"], "trang-chủ.html", "{text}");

    let (err, text, _) = call(
        &client,
        "get_file",
        json!({ "project": id, "path": "trang chủ.html" }),
    )
    .await;
    assert!(
        !err,
        "wrote \"trang chủ.html\", reading it back says: {text}"
    );
    assert!(text.ends_with("<h1>Xin chào</h1>"), "{text}");

    let deleted = ok(
        &client,
        "delete_file",
        json!({ "project": id, "path": "trang chủ.html" }),
    )
    .await;
    assert_eq!(deleted["deleted"], "trang-chủ.html");
    let (err, _, _) = call(
        &client,
        "get_file",
        json!({ "project": id, "path": "trang-chủ.html" }),
    )
    .await;
    assert!(err, "the file is still there after delete_file");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_file_tools_and_active_project_over_stdio() {
    let tmp = tempfile::tempdir().unwrap();
    let url = real_daemon(tmp.path()).await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let client = mcp(&url).await;

    let tools = client.list_all_tools().await.unwrap();
    assert_eq!(tools.len(), 21);
    for name in [
        "list_projects",
        "write_file",
        "get_file",
        "start_run",
        "collect_brief",
    ] {
        assert!(tools.iter().any(|t| t.name == name), "{name} missing");
    }

    let created = ok(&client, "create_project", json!({ "name": "MCP Demo" })).await;
    let id = created["project"]["id"].as_str().unwrap().to_owned();
    let listed = ok(&client, "list_projects", json!({})).await;
    assert_eq!(listed["projects"][0]["id"], id.as_str());

    let wrote = ok(
        &client,
        "write_file",
        json!({ "project": id, "path": "site/index.html", "content": "<h1>one</h1>\n<p>two</p>\n<p>three</p>" }),
    )
    .await;
    assert_eq!(wrote["file"]["name"], "site/index.html");
    // Projects resolve by name too.
    let (err, text, _) = call(
        &client,
        "get_file",
        json!({ "project": "mcp demo", "path": "site/index.html" }),
    )
    .await;
    assert!(!err, "{text}");
    assert!(
        text.ends_with("<h1>one</h1>\n<p>two</p>\n<p>three</p>"),
        "{text}"
    );
    let (_, window, _) = call(
        &client,
        "get_file",
        json!({ "project": id, "path": "site/index.html", "offset": 1, "limit": 1 }),
    )
    .await;
    assert!(window.contains("[od:file-window offset=1 returnedLines=1 totalLines=3; call get_file again with offset=2"), "{window}");
    assert!(window.ends_with("<p>two</p>"), "{window}");

    let found = ok(
        &client,
        "search_files",
        json!({ "project": id, "query": "TWO" }),
    )
    .await;
    assert_eq!(
        found["matches"],
        json!([{ "file": "site/index.html", "line": 2, "col": 4, "snippet": "<p>two</p>" }])
    );
    // The daemon's search: accents fold, a regex is one, a bad one says so.
    let (err, text, _) = call(
        &client,
        "write_file",
        json!({ "project": id, "path": "site/vi.md", "content": "Ngân hàng" }),
    )
    .await;
    assert!(!err, "{text}");
    let found = ok(
        &client,
        "search_files",
        json!({ "project": id, "query": "ngan hang" }),
    )
    .await;
    assert_eq!(
        found["matches"],
        json!([{ "file": "site/vi.md", "line": 1, "col": 1, "snippet": "Ngân hàng" }])
    );
    let found = ok(
        &client,
        "search_files",
        json!({ "project": id, "query": "t(wo|hree)", "regex": true }),
    )
    .await;
    assert_eq!(found["matches"].as_array().unwrap().len(), 2, "{found}");
    let (err, text, _) = call(
        &client,
        "search_files",
        json!({ "project": id, "query": "(x", "regex": true }),
    )
    .await;
    assert!(err && text.contains("regular expression"), "{text}");

    // No active project: a clear error naming the 5-minute expiry.
    let (err, text, _) = call(
        &client,
        "write_file",
        json!({ "path": "x.html", "content": "x" }),
    )
    .await;
    assert!(err);
    assert!(
        text.contains("no active project") && text.contains("5 minutes"),
        "{text}"
    );

    // The UI marks the project active; omitted `project` now uses it.
    http.post(format!("{url}/api/active"))
        .json(&json!({ "projectId": id, "fileName": "site/index.html" }))
        .send()
        .await
        .unwrap();
    let wrote = ok(
        &client,
        "write_file",
        json!({ "path": "notes.md", "content": "# active" }),
    )
    .await;
    assert_eq!(wrote["usedActiveContext"]["projectId"], id.as_str());
    let (err, text, _) = call(&client, "get_file", json!({})).await;
    assert!(!err, "{text}");
    assert!(
        text.starts_with("[od:active-context project=\"MCP Demo\" file=\"site/index.html\"]"),
        "{text}"
    );

    let active = ok(&client, "get_active_context", json!({})).await;
    assert_eq!(active["projectName"], "MCP Demo");
    let focus = client
        .read_resource(ReadResourceRequestParams::new(od_mcp::server::FOCUS_URI))
        .await
        .unwrap();
    let focus = serde_json::to_value(&focus).unwrap();
    assert!(focus["contents"][0]["text"].as_str().unwrap().contains(&id));

    // Clearing the context (what expiry does after 5 minutes) brings the
    // error back.
    http.post(format!("{url}/api/active"))
        .json(&json!({ "active": false }))
        .send()
        .await
        .unwrap();
    let (err, text, _) = call(&client, "get_file", json!({ "path": "notes.md" })).await;
    assert!(err && text.contains("5 minutes"), "{text}");

    let bundle = ok(
        &client,
        "get_artifact",
        json!({ "project": id, "entry": "site/index.html" }),
    )
    .await;
    assert_eq!(bundle["files"][0]["path"], "site/index.html");

    let (err, text, _) = call(
        &client,
        "create_artifact",
        json!({ "project": id, "name": "notes.md", "content": "dup" }),
    )
    .await;
    assert!(err && text.contains("409"), "{text}");
    ok(
        &client,
        "create_artifact",
        json!({ "project": id, "name": "deck.html", "content": "<p>d</p>" }),
    )
    .await;
    let files = ok(&client, "list_files", json!({ "project": id })).await;
    let deck = files["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "deck.html")
        .unwrap()
        .clone();
    assert_eq!(deck["artifactManifest"]["kind"], "html");

    ok(
        &client,
        "delete_file",
        json!({ "project": id, "path": "deck.html" }),
    )
    .await;
    let (err, text, _) = call(&client, "delete_project", json!({ "project": id })).await;
    assert!(err && text.contains("confirm"), "{text}");
    ok(
        &client,
        "delete_project",
        json!({ "project": id, "confirm": true }),
    )
    .await;
    assert_eq!(
        ok(&client, "list_projects", json!({})).await["projects"],
        json!([])
    );

    client.cancel().await.unwrap();
}

/// Mock `claude` CLI: writes index.html in its cwd (the project folder) and
/// says so; a prompt containing "take your time" sleeps until canceled.
/// A shell script, so the run-engine test is Unix-only.
#[cfg(unix)]
const MOCK_CLAUDE: &str = r#"#!/bin/sh
case "$1" in --version) echo "mock 1.0"; exit 0;; esac
if [ "$1" = "-p" ] && [ "$2" = "--help" ]; then echo "usage"; exit 0; fi
IFS= read -r line
case "$line" in *"take your time"*) sleep 30;; esac
case "$line" in *"nested page"*)
  mkdir -p site && printf '<h1>nested</h1>' > site/page.html
  printf '{"type":"assistant","message":{"id":"m0","content":[{"type":"tool_use","id":"t1","name":"Write","input":{"file_path":"%s/site/page.html"}}]}}\n' "$PWD"
  printf '{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}\n'
  cat >/dev/null; exit 0;;
esac
printf '<h1>landing</h1>' > index.html
printf '{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"Made a landing page."}]}}\n'
printf '{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}\n'
cat >/dev/null
"#;

#[cfg(unix)]
async fn wait_run(client: &Client, run_id: &str, status: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let run = ok(client, "get_run", json!({ "runId": run_id })).await;
        if run["status"] == status {
            return run;
        }
        assert!(
            Instant::now() < deadline,
            "run never reached {status}: {run}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_run_tools_against_the_real_run_engine() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    let claude = mocks.join("claude");
    std::fs::write(&claude, MOCK_CLAUDE).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let url = real_daemon_with_agents(tmp.path(), &mocks).await;
    let client = mcp(&url).await;

    let agents = ok(&client, "list_agents", json!({})).await;
    let ids: Vec<&str> = agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["id"].as_str())
        .collect();
    assert_eq!(ids, ["claude"]);
    let all = ok(
        &client,
        "list_agents",
        json!({ "includeUnavailable": true }),
    )
    .await;
    assert!(all["agents"].as_array().unwrap().len() > 1, "{all}");

    let created = ok(&client, "create_project", json!({ "name": "Landing" })).await;
    let project = created["project"]["id"].as_str().unwrap().to_owned();

    // No agent given: the first installed one runs; requestId is idempotent.
    let started = ok(
        &client,
        "start_run",
        json!({ "project": "landing", "prompt": "A landing page", "requestId": "req-1" }),
    )
    .await;
    let run_id = started["runId"].as_str().unwrap().to_owned();
    assert_eq!(started["projectId"], project.as_str());
    assert_eq!(started["resolvedProject"]["via"], "exact");
    let again = ok(
        &client,
        "start_run",
        json!({ "project": project, "prompt": "A landing page", "requestId": "req-1" }),
    )
    .await;
    assert_eq!(again["runId"], run_id.as_str());
    assert_eq!(again["reused"], true);

    let run = wait_run(&client, &run_id, "succeeded").await;
    assert_eq!(run["agentId"], "claude");
    assert_eq!(run["projectId"], project.as_str());
    assert_eq!(run["agentMessage"], "Made a landing page.");
    // A new project has no entryFile: the preview falls back to index.html.
    let preview = run["previewUrl"].as_str().unwrap_or_default();
    assert!(preview.ends_with("/raw/index.html"), "{run}");
    assert_eq!(run["artifactRef"]["entryFile"], "index.html");
    let (err, text, _) = call(
        &client,
        "get_file",
        json!({ "project": project, "path": "index.html" }),
    )
    .await;
    assert!(!err && text.ends_with("<h1>landing</h1>"), "{text}");

    // A run that wrote another HTML file previews that file.
    let nested = ok(
        &client,
        "start_run",
        json!({ "project": project, "prompt": "a nested page", "agent": "claude" }),
    )
    .await;
    let nested_id = nested["runId"].as_str().unwrap().to_owned();
    let run = wait_run(&client, &nested_id, "succeeded").await;
    let preview = run["previewUrl"].as_str().unwrap_or_default();
    assert!(preview.ends_with("/raw/site/page.html"), "{run}");

    // Cancel stops an in-flight run.
    let slow = ok(
        &client,
        "start_run",
        json!({ "project": project, "prompt": "take your time", "agent": "claude" }),
    )
    .await;
    let slow_id = slow["runId"].as_str().unwrap().to_owned();
    wait_run(&client, &slow_id, "running").await;
    ok(&client, "cancel_run", json!({ "runId": slow_id })).await;
    wait_run(&client, &slow_id, "canceled").await;

    // The brief pair needs no daemon.
    let brief = ok(
        &client,
        "collect_brief",
        json!({ "artifactType": "presentation" }),
    )
    .await;
    let done = ok(
        &client,
        "confirm_brief",
        json!({ "briefDraftId": brief["briefDraftId"], "nonce": brief["nonce"], "answers": { "length": "5" } }),
    )
    .await;
    assert_eq!(done["answers"]["length"], "5");

    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_lists_tools_with_the_daemon_down() {
    // Port 0: no process can listen there, so the connect fails at once.
    // A port picked free and released before use: a daemon of a
    // test running beside this one could take it and answer ("daemon
    // request failed", not "cannot reach"); a held socket that does not
    // listen makes macOS wait for the connect timeout instead.
    let url = "http://127.0.0.1:0".to_owned();
    let client = mcp(&url).await;
    assert_eq!(client.list_all_tools().await.unwrap().len(), 21);
    let (err, text, _) = call(&client, "list_projects", json!({})).await;
    assert!(err && text.contains("cannot reach"), "{text}");
    let resources = client.list_all_resources().await.unwrap();
    assert_eq!(resources.len(), 1);
    client.cancel().await.unwrap();
}

// ---------------------------------------------------------------------------
// od mcp install

fn od_home(home: &Path, args: &[&str]) -> Output {
    Command::new(OD)
        .args(args)
        .env("HOME", home)
        .env_remove("OD_DAEMON_URL")
        .output()
        .unwrap()
}

#[test]
fn mcp_install_cursor_merges_and_prints_json() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".cursor/mcp.json");
    let od_path = std::fs::canonicalize(OD).unwrap();

    // --print on a fresh home: valid JSON, nothing written.
    let out = od_home(home.path(), &["mcp", "install", "cursor", "--print"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        printed,
        json!({ "mcpServers": { "contour": { "type": "stdio", "command": od_path, "args": ["mcp"] } } })
    );
    assert!(!config.exists());

    // Real install into a config that has other servers and settings.
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(
        &config,
        r#"{"mcpServers":{"github":{"command":"gh-mcp"},"open-design":{"command":"old-od"}},"editor":{"tabSize":2}}"#,
    )
    .unwrap();
    let out = od_home(home.path(), &["mcp", "install", "cursor"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let merged: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
    assert_eq!(
        merged["mcpServers"]["github"],
        json!({ "command": "gh-mcp" })
    );
    assert_eq!(merged["mcpServers"]["contour"]["args"], json!(["mcp"]));
    // The entry an older version installed under its old name is gone.
    assert!(
        merged["mcpServers"].get("open-design").is_none(),
        "{merged}"
    );
    assert_eq!(merged["editor"], json!({ "tabSize": 2 }));

    // A non-default daemon URL is carried into the entry.
    let out = od_home(
        home.path(),
        &[
            "--daemon-url",
            "http://127.0.0.1:9999",
            "--json",
            "mcp",
            "install",
            "cursor",
            "--print",
        ],
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        result["preview"]["mcpServers"]["contour"]["args"],
        json!(["mcp", "--daemon-url", "http://127.0.0.1:9999"])
    );

    // Uninstall removes only our entry.
    let out = od_home(home.path(), &["mcp", "install", "cursor", "--uninstall"]);
    assert!(out.status.success());
    let left: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
    assert_eq!(
        left,
        json!({ "mcpServers": { "github": { "command": "gh-mcp" } }, "editor": { "tabSize": 2 } })
    );

    // A broken config is left alone.
    std::fs::write(&config, "{ not json").unwrap();
    let out = od_home(home.path(), &["mcp", "install", "cursor"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("refusing to overwrite"));
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "{ not json");
}

/// Uninstall after an upgrade, before any reinstall: only the entry an
/// older version wrote as open-design is there, and it goes.
#[test]
fn mcp_uninstall_removes_the_old_entry_too() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".cursor/mcp.json");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(
        &config,
        r#"{"mcpServers":{"open-design":{"command":"old-od"},"github":{"command":"gh-mcp"}}}"#,
    )
    .unwrap();
    let out = od_home(home.path(), &["mcp", "install", "cursor", "--uninstall"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let left: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
    assert_eq!(
        left,
        json!({ "mcpServers": { "github": { "command": "gh-mcp" } } })
    );
}

/// The same with claude, whose `mcp remove` fails for a name it does not
/// have: the old entry still goes and the uninstall succeeds.
#[cfg(unix)]
#[test]
fn mcp_uninstall_from_claude_removes_the_old_entry() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".claude.json"),
        r#"{"mcpServers":{"open-design":{"command":"old-od"}}}"#,
    )
    .unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(
        &claude,
        "#!/bin/sh\necho \"$*\" >> \"$HOME/claude.log\"\ncase \"$*\" in *contour*) exit 1;; esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(OD)
        .args(["mcp", "install", "claude", "--uninstall"])
        .env("HOME", home.path())
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env_remove("OD_DAEMON_URL")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let log = std::fs::read_to_string(home.path().join("claude.log")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            "mcp remove --scope user contour",
            "mcp remove --scope user open-design"
        ]
    );
}

/// claude fails to remove a contour entry that is really there: removing
/// the old entry does not turn that into a success.
#[cfg(unix)]
#[test]
fn mcp_uninstall_fails_while_the_contour_entry_stays() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".claude.json"),
        r#"{"mcpServers":{"contour":{"command":"od"},"open-design":{"command":"old-od"}}}"#,
    )
    .unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(
        &claude,
        "#!/bin/sh\ncase \"$*\" in *contour*) echo 'config locked' >&2; exit 1;; esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(OD)
        .args(["mcp", "install", "claude", "--uninstall"])
        .env("HOME", home.path())
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env_remove("OD_DAEMON_URL")
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "uninstall reported success with contour still installed"
    );
}

#[test]
fn mcp_install_cli_agents_print_their_commands() {
    let home = tempfile::tempdir().unwrap();
    let od_path = std::fs::canonicalize(OD).unwrap();
    let out = od_home(home.path(), &["mcp", "install", "claude", "--print"]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!(
            "would run: claude mcp add --scope user contour -- {} mcp",
            od_path.display()
        )
    );
    let out = od_home(
        home.path(),
        &[
            "--json",
            "mcp",
            "install",
            "codex",
            "--print",
            "--uninstall",
        ],
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["command"], "codex mcp remove contour");
    let out = od_home(home.path(), &["mcp", "install", "vim"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("expected one of: claude codex cursor"));
}

// ---------------------------------------------------------------------------
// od export against the real daemon binary

#[path = "support/daemon.rs"]
mod daemon;

use daemon::Daemon;

fn start_daemon() -> Daemon {
    daemon::start(
        1,
        &["daemon", "start", "--port", "0"],
        |cmd, tmp| {
            std::fs::create_dir_all(tmp.join("resources/skills")).unwrap();
            // Inside another sandbox (the maintainer's pre-merge check runs `make check` under
            // sandbox-exec) Chrome cannot start its own and PDF export hangs; the
            // test opts out there, as a user would with OD_CHROME_NO_SANDBOX=1.
            if !od_render_cdp::find_chrome().is_ok_and(|c| od_render_cdp::chrome_sandbox_works(&c))
            {
                cmd.env(od_render_cdp::NO_SANDBOX_ENV, "1");
            }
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

fn od_ok(d: &Daemon, args: &[&str]) -> Output {
    let out = od(d, args);
    assert!(
        out.status.success(),
        "od {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

const DECK: &str = r#"<!doctype html><html><head><link rel="stylesheet" href="deck.css"></head><body>
<section class="slide" style="background:#c00"><img src="img/logo.png"></section>
<section class="slide" style="background:#0c0"></section>
<section class="slide" style="background:#00c"></section>
<section class="slide" style="background:#cc0"></section>
<section class="slide" style="background:#c0c"></section>
</body></html>"#;

#[test]
fn export_cli_writes_every_format() {
    let d = start_daemon();
    let created = od_ok(
        &d,
        &[
            "--json",
            "project",
            "create",
            "--name",
            "Export Demo",
            "--kind",
            "deck",
        ],
    );
    let id = serde_json::from_slice::<Value>(&created.stdout).unwrap()["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let work = d.tmp.path();
    let png = od_export::image::solid_png(8, 8, [1, 2, 3]).unwrap();
    std::fs::write(work.join("logo.png"), &png).unwrap();
    od_ok(
        &d,
        &["files", "write", &id, "index.html", "--content", DECK],
    );
    od_ok(
        &d,
        &[
            "files",
            "write",
            &id,
            "deck.css",
            "--content",
            ".slide{width:100vw;height:100vh}",
        ],
    );
    od_ok(
        &d,
        &[
            "files",
            "write",
            &id,
            "img/logo.png",
            "--from",
            work.join("logo.png").to_str().unwrap(),
        ],
    );

    // HTML: self-contained; default name from the server.
    let out = Command::new(OD)
        .current_dir(work)
        .args(["--daemon-url", &d.url, "export", &id, "index.html"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let html = std::fs::read_to_string(work.join("index.html")).unwrap();
    assert!(
        !html.contains("img/logo.png")
            && !html.contains("\"deck.css\"")
            && html.contains("data:image/png;base64,")
    );

    // A picture that is not there (#693): the file is made, the exit code is
    // that of success, and stderr names the picture; `--json` has it too.
    let page = "<h1>Tea shop</h1><img src='img/tea.png'>";
    od_ok(&d, &["files", "write", &id, "tea.html", "--content", page]);
    let tea = work.join("tea.html");
    let args = ["export", &id, "tea.html", "--out", tea.to_str().unwrap()];
    let out = od_ok(&d, &args);
    let said = String::from_utf8_lossy(&out.stderr);
    let note = "note: the page uses files that are not in the project: img/tea.png";
    assert_eq!(said.trim(), note);
    assert!(std::fs::read_to_string(&tea).unwrap().contains("Tea shop"));
    let out = od_ok(&d, &[&["--json"], &args[..]].concat());
    let line: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(line["absentFiles"]["files"], json!(["img/tea.png"]));
    assert!(line["missingFiles"].is_null(), "{line}");
    od_ok(&d, &["files", "delete", &id, "tea.html"]);

    // ZIP.
    let zip_path = work.join("p.zip");
    od_ok(
        &d,
        &[
            "export",
            &id,
            "--format",
            "zip",
            "--out",
            zip_path.to_str().unwrap(),
        ],
    );
    let mut names: Vec<String> = zip::ZipArchive::new(std::fs::File::open(&zip_path).unwrap())
        .unwrap()
        .file_names()
        .map(|n| n.unwrap().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["deck.css", "img/logo.png", "index.html"]);

    // Missing entry: a clear error and a non-zero exit.
    let out = od(&d, &["export", &id, "nope.html", "--out", "-"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("404"));

    if std::env::var("OD_SKIP_CHROME_TESTS").as_deref() == Ok("1") {
        eprintln!("OD_SKIP_CHROME_TESTS=1: skipping browser exports");
        return;
    }
    // Browser formats go daemon → Chrome: 5 slides → 5 pages / 5 slides.
    let pdf = work.join("deck.pdf");
    od_ok(
        &d,
        &[
            "export",
            &id,
            "index.html",
            "--format",
            "pdf",
            "--out",
            pdf.to_str().unwrap(),
        ],
    );
    assert_eq!(lopdf::Document::load(&pdf).unwrap().get_pages().len(), 5);
    let pptx = work.join("deck.pptx");
    od_ok(
        &d,
        &[
            "export",
            &id,
            "index.html",
            "--format",
            "pptx",
            "--out",
            pptx.to_str().unwrap(),
        ],
    );
    assert_eq!(
        od_export::pptx::count_slides(&std::fs::read(&pptx).unwrap()).unwrap(),
        (5, 5)
    );
    let png_out = work.join("slide.png");
    od_ok(
        &d,
        &[
            "export",
            &id,
            "index.html",
            "--format",
            "image",
            "--index",
            "0",
            "--out",
            png_out.to_str().unwrap(),
        ],
    );
    assert_eq!(
        od_export::image::png_size(&std::fs::read(&png_out).unwrap()),
        Some((1920, 1080))
    );

    // A page past the image limit (#450): the note on stderr, the image
    // alone on stdout, `pageFit` in the one JSON line.
    let long = "<!doctype html><body style='margin:0'><div style='height:30000px;background:#123456'></div></body>";
    od_ok(&d, &["files", "write", &id, "long.html", "--content", long]);
    let out = od_ok(
        &d,
        &[
            "export",
            &id,
            "long.html",
            "--format",
            "image",
            "--out",
            "-",
        ],
    );
    assert_eq!(
        od_export::image::png_size(&out.stdout),
        Some((1280, 20_000)),
        "scaled to 2/3, whole"
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("page is 30,000 px tall: image scaled to 67% to fit"),
        "{err}"
    );
    let long_out = work.join("long.png");
    let out = od_ok(
        &d,
        &[
            "--json",
            "export",
            &id,
            "long.html",
            "--format",
            "image",
            "--out",
            long_out.to_str().unwrap(),
        ],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let v: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        v["pageFit"],
        serde_json::json!({ "pageHeight": 30_000, "scalePercent": 67 })
    );
    assert_eq!(v["lateContent"], false);

    // A page that never stops adding content (#691): exported all the same,
    // and said.
    let feed = "<!doctype html><body><script>setInterval(() => document.body.append(document.createElement('hr')), 100)</script></body>";
    od_ok(&d, &["files", "write", &id, "feed.html", "--content", feed]);
    let feed_out = work.join("feed.png");
    let out = od_ok(
        &d,
        &[
            "--json",
            "export",
            &id,
            "feed.html",
            "--page",
            "--format",
            "image",
            "--out",
            feed_out.to_str().unwrap(),
        ],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("still adding content"), "{err}");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["lateContent"], true);
}

/// `od export --format image` in the agent's working folder (the project).
fn od_in(d: &Daemon, cwd: &Path, look: Option<&Path>, args: &[&str]) -> Output {
    let mut cmd = Command::new(OD);
    cmd.current_dir(cwd)
        .arg("--daemon-url")
        .arg(&d.url)
        .args(args)
        .env_remove("OD_LOOK_DIR");
    if let Some(dir) = look {
        cmd.env("OD_LOOK_DIR", dir);
    }
    cmd.output().unwrap()
}

/// PO 28/11 item 5: the picture an agent takes of its render (the
/// prompt's own commands) lands in the turn's folder, never in the
/// project it works in, and takes under 12 s once Chrome runs (the turn budget is 15 s;
/// a macOS CI runner measured 5.0 s where a laptop takes 1.4 to 2.5 s).
#[test]
fn a_look_lands_in_the_turns_folder_never_in_the_project() {
    let d = start_daemon();
    let created = od_ok(
        &d,
        &[
            "--json", "project", "create", "--name", "Look", "--kind", "deck",
        ],
    );
    let project = serde_json::from_slice::<Value>(&created.stdout).unwrap()["project"].clone();
    let id = project["id"].as_str().unwrap().to_owned();
    od_ok(
        &d,
        &["files", "write", &id, "index.html", "--content", DECK],
    );
    od_ok(
        &d,
        &[
            "files",
            "write",
            &id,
            "deck.css",
            "--content",
            ".slide{width:100vw;height:100vh}",
        ],
    );
    let page = "<!doctype html><h1>Hi</h1><p style=\"height:1600px\">x</p>";
    od_ok(&d, &["files", "write", &id, "page.html", "--content", page]);
    let names = |d: &Daemon| {
        let out = od_ok(d, &["--json", "files", "list", &id]);
        let mut names: Vec<String> = serde_json::from_slice::<Value>(&out.stdout).unwrap()["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        names
    };
    let before = names(&d);
    let cwd = tempfile::tempdir().unwrap();

    // Outside a turn: an error, nothing written where the agent works.
    let deck_args = [
        "export",
        &id,
        "index.html",
        "--format",
        "image",
        "--look",
        "--deck",
        "--width",
        "1280",
        "--height",
        "720",
    ];
    let out = od_in(&d, cwd.path(), None, &deck_args);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("OD_LOOK_DIR"));
    assert_eq!(std::fs::read_dir(cwd.path()).unwrap().count(), 0);
    // An empty `OD_LOOK_DIR` counts as unset: a relative "" would put the
    // picture in the agent's cwd, which is the project.
    let out = od_in(&d, cwd.path(), Some(std::path::Path::new("")), &deck_args);
    assert!(!out.status.success(), "empty OD_LOOK_DIR is refused");
    assert!(String::from_utf8_lossy(&out.stderr).contains("OD_LOOK_DIR"));
    assert_eq!(std::fs::read_dir(cwd.path()).unwrap().count(), 0);
    let look = tempfile::tempdir().unwrap();
    // `--out` beside `--look` is refused, not written where it names.
    let out = od_in(
        &d,
        cwd.path(),
        Some(look.path()),
        &["export", &id, "index.html", "--look", "--out", "x.html"],
    );
    assert!(!out.status.success(), "--look and --out exclude each other");
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be used with"));
    assert_eq!(std::fs::read_dir(cwd.path()).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(look.path()).unwrap().count(), 0);

    if std::env::var("OD_SKIP_CHROME_TESTS").as_deref() == Ok("1") {
        eprintln!("OD_SKIP_CHROME_TESTS=1: skipping browser exports");
        return;
    }
    let page_args = [
        "export",
        &id,
        "page.html",
        "--format",
        "image",
        "--look",
        "--page",
        "--width",
        "1280",
        "--height",
        "800",
        "--image-format",
        "jpeg",
    ];
    let index_args = [
        "export",
        &id,
        "index.html",
        "--format",
        "image",
        "--look",
        "--deck",
        "--width",
        "1280",
        "--height",
        "720",
        "--index",
        "2",
    ];
    // The first export starts Chrome; the agent's look comes after the
    // lint, often after an earlier export, so each is timed warm too.
    for (args, size) in [
        (&deck_args[..], Some((1280, 720 * 5))),
        (&page_args[..], None),
        (&index_args[..], Some((1280, 720))),
    ] {
        for round in 0..2 {
            let started = Instant::now();
            let out = od_in(
                &d,
                cwd.path(),
                Some(look.path()),
                &["--json"].iter().chain(args).copied().collect::<Vec<_>>(),
            );
            let took = started.elapsed();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            eprintln!("look {:?} round {round}: {took:?}", args[2]);
            if round == 1 {
                assert!(took < Duration::from_secs(12), "{args:?} took {took:?}");
            }
            let printed: Value = serde_json::from_slice(&out.stdout).unwrap();
            let path = std::path::PathBuf::from(printed["path"].as_str().unwrap());
            assert_eq!(path.parent(), Some(look.path()), "{}", path.display());
            let bytes = std::fs::read(&path).unwrap();
            match size {
                Some(size) => assert_eq!(od_export::image::png_size(&bytes), Some(size)),
                None => assert!(bytes.starts_with(b"\xff\xd8"), "a JPEG page"),
            }
        }
    }
    assert_eq!(
        std::fs::read_dir(look.path()).unwrap().count(),
        6,
        "a new file each time"
    );
    assert_eq!(std::fs::read_dir(cwd.path()).unwrap().count(), 0);
    assert_eq!(names(&d), before, "nothing new in the project");
}

/// `--look` outside a turn is refused before the export is asked for: with
/// no daemon at all the error still names `OD_LOOK_DIR`. When the check came
/// after the render, a render that failed (Windows CI, run 47225680902:
/// "the browser gave no answer within 30 s") hid the refusal.
#[test]
fn a_look_outside_a_turn_is_refused_before_the_export() {
    // A port with nothing listening: any request fails.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let cwd = tempfile::tempdir().unwrap();
    for look in [None, Some("")] {
        let mut cmd = Command::new(OD);
        cmd.current_dir(cwd.path())
            .args(["--daemon-url", &format!("http://127.0.0.1:{port}")])
            .args(["export", "p", "index.html", "--format", "image", "--look"])
            .env_remove("OD_LOOK_DIR");
        if let Some(dir) = look {
            cmd.env("OD_LOOK_DIR", dir);
        }
        let out = cmd.output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{look:?}");
        assert!(stderr.contains("OD_LOOK_DIR"), "{look:?}: {stderr}");
        assert_eq!(std::fs::read_dir(cwd.path()).unwrap().count(), 0);
    }
}
