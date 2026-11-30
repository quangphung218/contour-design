//! Engine and process behaviour with a real mock process (spec 5.7 M2).

#![allow(clippy::unwrap_used)] // tests fail loudly by design
#![cfg(unix)]

use od_contracts::{FailureCategory, RunStatus, sse};
use od_runs::{RunMeta, Runs};
use od_runtime::def::{CLAUDE, OPENCODE};
use od_runtime::process::{self, SpawnSpec, group_alive, reap_orphan};
use od_runtime::{EngineConfig, LaunchSpec, PermissionMode, RunEngine};
use std::path::Path;
use std::time::Duration;

/// macOS `ps` is setuid root: inside `sandbox-exec` (how the maintainer's pre-merge check runs
/// `make check`) it cannot be executed, so the process-tree cleanup these
/// tests check has nothing to list. They skip there and run everywhere else.
fn ps_unavailable() -> bool {
    std::process::Command::new("ps")
        .args(["-p", "1"])
        .output()
        .is_err()
}

fn write_mock(dir: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn daemon_restart_mid_run_ends_it_failed_and_reaps_the_orphan() {
    if ps_unavailable() {
        eprintln!("skipping: ps cannot run in this sandbox");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    write_mock(
        &mocks,
        "claude",
        r#"case "$1" in --version|-p) [ "$2" = "--help" ] && exit 0;; esac
IFS= read -r line
printf '{"type":"system","subtype":"init","session_id":"s","model":"mock"}\n'
sleep 300
"#,
    );
    let runs_dir = tmp.path().join("runs");
    let pgid;
    {
        let runs = Runs::new(&runs_dir);
        let (run, _) = runs
            .create_or_reuse(RunMeta {
                run_id: "r1".into(),
                agent_id: "claude".into(),
                ..RunMeta::default()
            })
            .unwrap();
        let engine = RunEngine::new(EngineConfig::from_env().with_path_prefix(&mocks));
        let handle = engine.launch(LaunchSpec {
            run: run.clone(),
            def: &CLAUDE,
            cwd: tmp.path().to_path_buf(),
            prompt: "go".into(),
            fallback_prompt: None,
            model: None,
            reasoning: None,
            service_tier: None,
            bin: None,
            extra_dirs: Vec::new(),
            resume_session_id: None,
            permission: PermissionMode::Auto,
            env: vec![("PATH".into(), engine.config().path.clone())],
            project_id: None,
            byok: None,
            mcp: od_runtime::McpLaunch::default(),
            next_step_key: None,
        });
        let mut sub = run.subscribe(0);
        while let Some(ev) = sub.next().await {
            if ev.event == sse::AGENT {
                break;
            }
        }
        let state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(runs_dir.join("r1/state.json")).unwrap())
                .unwrap();
        pgid = i32::try_from(state["pgid"].as_i64().unwrap()).unwrap();
        assert!(group_alive(pgid));
        // The daemon dies: its tasks vanish, the agent keeps running.
        handle.abort();
        let _ = handle.await;
        run.flush_if_due();
    }
    assert!(group_alive(pgid), "the agent outlived the daemon");

    let (runs, report) = Runs::load(&runs_dir).unwrap();
    assert_eq!(report.interrupted.len(), 1);
    let orphan = report.interrupted[0].1.clone().unwrap();
    assert_eq!(orphan.pgid, pgid);
    assert!(reap_orphan(orphan.pgid, orphan.bin.as_deref()));
    assert!(process::wait_group_gone(pgid, Duration::from_secs(3)).await);
    let run = runs.get("r1").unwrap();
    assert_eq!(run.status(), RunStatus::Failed);
    assert_eq!(
        run.end_payload().unwrap().failure_category,
        Some(FailureCategory::DaemonRestart)
    );
    let mut sub = run.subscribe(0);
    let mut names = Vec::new();
    while let Some(ev) = sub.next().await {
        names.push(ev.event.clone());
    }
    assert_eq!(names.first().map(String::as_str), Some(sse::START));
    assert_eq!(&names[names.len() - 2..], [sse::ERROR, sse::END]);
}

#[tokio::test]
async fn reap_orphan_spares_a_group_running_something_else() {
    if ps_unavailable() {
        eprintln!("skipping: ps cannot run in this sandbox");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut child = process::spawn(&SpawnSpec {
        program: "/bin/sleep".into(),
        args: vec!["30".into()],
        cwd: tmp.path().to_path_buf(),
        env: Vec::new(),
    })
    .unwrap();
    let pgid = i32::try_from(child.id().unwrap()).unwrap();
    assert!(!reap_orphan(pgid, Some("/usr/local/bin/claude")));
    assert!(group_alive(pgid));
    assert!(!reap_orphan(pgid, None));
    assert!(reap_orphan(pgid, Some("/bin/sleep")));
    let status = child.wait().await.unwrap();
    assert!(!status.success());
}

#[tokio::test]
async fn processes_left_in_the_group_die_with_the_run() {
    let tmp = tempfile::tempdir().unwrap();
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    let pid_file = tmp.path().join("bg.pid");
    // Starts a background child that keeps nothing open, then exits 0.
    write_mock(
        &mocks,
        "claude",
        &format!(
            r#"case "$1" in --version|-p) [ "$2" = "--help" ] && exit 0;; esac
IFS= read -r line
sleep 300 </dev/null >/dev/null 2>&1 &
echo $! > "{pid}"
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
"#,
            pid = pid_file.display()
        ),
    );
    let runs = Runs::new(tmp.path().join("runs"));
    let (run, _) = runs
        .create_or_reuse(RunMeta {
            run_id: "bg".into(),
            agent_id: "claude".into(),
            ..RunMeta::default()
        })
        .unwrap();
    let mut config = EngineConfig::from_env().with_path_prefix(&mocks);
    config.kill_grace = Duration::from_millis(500);
    let engine = RunEngine::new(config);
    let outcome = engine
        .launch(LaunchSpec {
            run: run.clone(),
            def: &CLAUDE,
            cwd: tmp.path().to_path_buf(),
            prompt: "go".into(),
            fallback_prompt: None,
            model: None,
            reasoning: None,
            service_tier: None,
            bin: None,
            extra_dirs: Vec::new(),
            resume_session_id: None,
            permission: PermissionMode::Auto,
            env: vec![("PATH".into(), engine.config().path.clone())],
            project_id: None,
            byok: None,
            mcp: od_runtime::McpLaunch::default(),
            next_step_key: None,
        })
        .await
        .unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded);
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let alive = std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .unwrap()
        .success();
    if alive {
        let _ = std::process::Command::new("kill")
            .arg(pid.to_string())
            .status();
    }
    assert!(
        !alive,
        "the agent's background child {pid} outlived the run"
    );
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(tmp.path().join("runs/bg/state.json")).unwrap())
            .unwrap();
    assert!(state["pgid"].is_null(), "{state}");
}

/// The help probe timeout of the probe tests: long enough that a mock
/// which answers does so on a machine under heavy load (the default 5 s
/// was not, with the load at 35), shorter than the mocks that hang.
const LOADED_PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// The first help probe times out (a first exec can be slow under load):
/// that run goes without the optional flag, the next one probes again.
#[tokio::test]
async fn a_help_probe_that_timed_out_is_tried_again() {
    let tmp = tempfile::tempdir().unwrap();
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    let (marker, argv) = (tmp.path().join("probed"), tmp.path().join("argv.log"));
    write_mock(
        &mocks,
        "claude",
        &format!(
            r#"if [ "$1" = "-p" ] && [ "$2" = "--help" ]; then
  if [ ! -f "{marker}" ]; then touch "{marker}"; exec sleep 60; fi
  echo "--include-partial-messages"; exit 0
fi
echo "$@" >> "{argv}"
IFS= read -r line
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
"#,
            marker = marker.display(),
            argv = argv.display()
        ),
    );
    let runs = Runs::new(tmp.path().join("runs"));
    let mut config = EngineConfig::from_env().with_path_prefix(&mocks);
    config.probe_retry_after = Duration::ZERO;
    config.probe_timeout = LOADED_PROBE_TIMEOUT;
    let engine = RunEngine::new(config);
    for id in ["first", "second"] {
        let (run, _) = runs
            .create_or_reuse(RunMeta {
                run_id: id.into(),
                agent_id: "claude".into(),
                ..RunMeta::default()
            })
            .unwrap();
        let outcome = engine
            .launch(LaunchSpec {
                run: run.clone(),
                def: &CLAUDE,
                cwd: tmp.path().to_path_buf(),
                prompt: "go".into(),
                fallback_prompt: None,
                model: None,
                reasoning: None,
                service_tier: None,
                bin: None,
                extra_dirs: Vec::new(),
                resume_session_id: None,
                permission: PermissionMode::Auto,
                env: vec![("PATH".into(), engine.config().path.clone())],
                project_id: None,
                byok: None,
                mcp: od_runtime::McpLaunch::default(),
                next_step_key: None,
            })
            .await
            .unwrap();
        assert_eq!(outcome.status, RunStatus::Succeeded, "{id}");
    }
    let lines: Vec<String> = std::fs::read_to_string(&argv)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        !lines[0].contains("--include-partial-messages"),
        "{lines:?}"
    );
    assert!(lines[1].contains("--include-partial-messages"), "{lines:?}");
}

/// A CLI whose `--help` hangs costs one probe timeout, not one per run:
/// the failure is remembered for a while.
#[tokio::test]
async fn a_failed_help_probe_is_not_retried_at_once() {
    let tmp = tempfile::tempdir().unwrap();
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    let probes = tmp.path().join("probes.log");
    write_mock(
        &mocks,
        "claude",
        &format!(
            r#"if [ "$1" = "-p" ] && [ "$2" = "--help" ]; then
  echo probe >> "{probes}"; exec sleep 30
fi
IFS= read -r line
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
"#,
            probes = probes.display()
        ),
    );
    let runs = Runs::new(tmp.path().join("runs"));
    // A long probe timeout: a short one can end the probe under load
    // before the mock has even started, and then nothing was probed at all.
    let mut config = EngineConfig::from_env().with_path_prefix(&mocks);
    config.probe_timeout = LOADED_PROBE_TIMEOUT;
    let engine = RunEngine::new(config);
    for id in ["first", "second"] {
        let (run, _) = runs
            .create_or_reuse(RunMeta {
                run_id: id.into(),
                agent_id: "claude".into(),
                ..RunMeta::default()
            })
            .unwrap();
        let outcome = engine
            .launch(LaunchSpec {
                run: run.clone(),
                def: &CLAUDE,
                cwd: tmp.path().to_path_buf(),
                prompt: "go".into(),
                fallback_prompt: None,
                model: None,
                reasoning: None,
                service_tier: None,
                bin: None,
                extra_dirs: Vec::new(),
                resume_session_id: None,
                permission: PermissionMode::Auto,
                env: vec![("PATH".into(), engine.config().path.clone())],
                project_id: None,
                byok: None,
                mcp: od_runtime::McpLaunch::default(),
                next_step_key: None,
            })
            .await
            .unwrap();
        assert_eq!(outcome.status, RunStatus::Succeeded, "{id}");
    }
    let probed = std::fs::read_to_string(&probes).unwrap();
    assert_eq!(probed.lines().count(), 1, "probed again at once");
}

/// A first `--version` and help probe that time out (a new binary's first
/// exec can pass the limit under load) are tried once more, so the agent
/// list still shows the version and flags.
#[tokio::test]
async fn detection_tries_a_timed_out_probe_again() {
    let tmp = tempfile::tempdir().unwrap();
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    write_mock(
        &mocks,
        "claude",
        &format!(
            r#"[ "$1" = warm ] && exit 0
marker="{dir}/probed-$1-$2"
if [ ! -f "$marker" ]; then /usr/bin/touch "$marker"; exec /bin/sleep 6; fi
case "$1" in --version) echo "mock 1.0"; exit 0;; esac
if [ "$1" = "-p" ] && [ "$2" = "--help" ]; then echo "--include-partial-messages"; exit 0; fi
"#,
            dir = tmp.path().display()
        ),
    );
    // The mock's first exec, which macOS may scan for longer than the
    // probe's limit on a loaded machine, happens here: the first probe
    // must reach its marker, or the retry would be the one that sleeps.
    let warm = std::process::Command::new(mocks.join("claude"))
        .arg("warm")
        .status()
        .unwrap();
    assert!(warm.success());
    let info = od_runtime::detect::detect(&CLAUDE, mocks.as_os_str(), false).await;
    assert!(info.available);
    assert_eq!(info.version.as_deref(), Some("mock 1.0"));
    assert_eq!(info.capabilities, ["--include-partial-messages"]);
}

/// An OpenCode mock: `help` is its `run --help` text (empty: the probe
/// hangs), `version` its `--version`; a run logs its argv.
fn write_opencode(dir: &Path, help: &str, version: &str, argv: &Path) {
    let help = if help.is_empty() {
        "exec sleep 30".to_owned()
    } else {
        format!("echo '{help}'; exit 0")
    };
    write_mock(
        dir,
        "opencode-cli",
        &format!(
            r#"if [ "$1" = "run" ] && [ "$2" = "--help" ]; then {help}; fi
if [ "$1" = "--version" ]; then echo "{version}"; exit 0; fi
echo "$@" >> "{argv}"
cat > /dev/null
printf '{{"type":"text","sessionID":"ses_1","part":{{"id":"p1","type":"text","text":"ok"}}}}\n'
printf '{{"type":"step_finish","sessionID":"ses_1","part":{{"id":"p2","type":"step-finish","reason":"stop"}}}}\n'
"#,
            argv = argv.display()
        ),
    );
}

async fn run_opencode(engine: &RunEngine, runs: &Runs, id: &str, cwd: &Path) {
    let (run, _) = runs
        .create_or_reuse(RunMeta {
            run_id: id.into(),
            agent_id: "opencode".into(),
            ..RunMeta::default()
        })
        .unwrap();
    engine
        .launch(LaunchSpec {
            run: run.clone(),
            def: &OPENCODE,
            cwd: cwd.to_path_buf(),
            prompt: "go".into(),
            fallback_prompt: None,
            model: None,
            reasoning: None,
            service_tier: None,
            bin: None,
            extra_dirs: Vec::new(),
            resume_session_id: None,
            permission: PermissionMode::Auto,
            env: vec![("PATH".into(), engine.config().path.clone())],
            project_id: None,
            byok: None,
            mcp: od_runtime::McpLaunch::default(),
            next_step_key: None,
        })
        .await
        .unwrap();
}

fn logged(argv: &Path) -> Vec<String> {
    std::fs::read_to_string(argv)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// OpenCode upgraded from 1 to 2 while the app runs: the replaced binary
/// is probed again, so the next run drops OpenCode 1's `--dir`.
#[tokio::test]
async fn an_agent_upgraded_in_place_is_probed_again() {
    let tmp = tempfile::tempdir().unwrap();
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    let argv = tmp.path().join("argv.log");
    let runs = Runs::new(tmp.path().join("runs"));
    let engine = RunEngine::new(EngineConfig::from_env().with_path_prefix(&mocks));

    write_opencode(
        &mocks,
        "--dangerously-skip-permissions --dir",
        "1.14.3",
        &argv,
    );
    run_opencode(&engine, &runs, "v1", tmp.path()).await;
    write_opencode(&mocks, "--standalone --auto", "2.0.25", &argv);
    run_opencode(&engine, &runs, "v2", tmp.path()).await;

    let lines = logged(&argv);
    assert!(lines[0].contains("--dir"), "{lines:?}");
    let last = lines.last().unwrap();
    assert!(last.contains("--standalone"), "{lines:?}");
    assert!(!last.contains("--dir"), "{lines:?}");
    // OpenCode 2's help without `--thinking`: the probe, not the version,
    // decides, so the flag is left out.
    assert!(!last.contains("--thinking"), "{lines:?}");
}

/// The help probe is the path a real OpenCode 2 takes: `--thinking` comes
/// from its help, so its reasoning is shown (QA-116).
#[tokio::test]
async fn opencode_2s_help_turns_thinking_on() {
    let tmp = tempfile::tempdir().unwrap();
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    let argv = tmp.path().join("argv.log");
    write_opencode(&mocks, "--standalone --auto --thinking", "2.0.25", &argv);
    let runs = Runs::new(tmp.path().join("runs"));
    let engine = RunEngine::new(EngineConfig::from_env().with_path_prefix(&mocks));

    run_opencode(&engine, &runs, "first", tmp.path()).await;

    let lines = logged(&argv);
    assert!(lines[0].contains("--thinking"), "{lines:?}");
    assert!(lines[0].contains("--standalone"), "{lines:?}");
}

/// The help probe of OpenCode 2 fails (a slow first exec): its version
/// still picks OpenCode 2's argv, not the `--dir` it rejects.
#[tokio::test]
async fn a_failed_help_probe_falls_back_to_the_version() {
    let tmp = tempfile::tempdir().unwrap();
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    let argv = tmp.path().join("argv.log");
    write_opencode(&mocks, "", "2.0.25", &argv);
    let runs = Runs::new(tmp.path().join("runs"));
    let mut config = EngineConfig::from_env().with_path_prefix(&mocks);
    config.probe_timeout = Duration::from_secs(3);
    let engine = RunEngine::new(config);

    run_opencode(&engine, &runs, "first", tmp.path()).await;

    let lines = logged(&argv);
    assert!(lines[0].contains("--standalone"), "{lines:?}");
    assert!(lines[0].contains("--auto"), "{lines:?}");
    assert!(lines[0].contains("--thinking"), "{lines:?}");
    assert!(!lines[0].contains("--dir"), "{lines:?}");
}

/// QA-116: OpenCode 2 takes its working directory from `$PWD`, not from
/// the process cwd. The daemon's own `PWD` must not reach the agent, or
/// OpenCode works (and writes) in the folder the daemon started in.
/// `env` prints what it was given; a shell mock would fix `PWD` itself.
#[tokio::test]
async fn the_agent_sees_its_cwd_in_pwd() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let child = process::spawn(&SpawnSpec {
        program: "/usr/bin/env".into(),
        args: Vec::new(),
        cwd: project.clone(),
        // The daemon's env, started from another folder.
        env: vec![("PWD".into(), tmp.path().as_os_str().to_owned())],
    })
    .unwrap();
    let out = child.wait_with_output().await.unwrap();
    let env = String::from_utf8(out.stdout).unwrap();
    let pwd: Vec<&str> = env.lines().filter(|l| l.starts_with("PWD=")).collect();
    assert_eq!(pwd, [format!("PWD={}", project.display())], "{env}");
}

/// A fast write: the parser names the file every kilobyte (31 times here),
/// the engine lets the first through and then at most four a second.
#[tokio::test]
async fn tool_in_flight_goes_out_at_most_four_times_a_second() {
    use serde_json::json;
    let tmp = tempfile::tempdir().unwrap();
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    let frame = |event: serde_json::Value| {
        json!({"type": "stream_event", "event": event, "parent_tool_use_id": null}).to_string()
    };
    let delta = |partial: &str| {
        frame(json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "input_json_delta", "partial_json": partial}}))
    };
    let mut lines = vec![
        json!({"type": "system", "subtype": "init", "session_id": "s", "model": "mock"})
            .to_string(),
        frame(json!({"type": "message_start", "message": {"id": "m1"}})),
        frame(json!({"type": "content_block_start", "index": 0,
            "content_block": {"type": "tool_use", "id": "t1", "name": "Write", "input": {}}})),
        delta("{\"file_path\": \"page.html\", \"content\": \""),
    ];
    let chunk = "x".repeat(1100);
    lines.extend((0..30).map(|_| delta(&chunk)));
    lines.push(delta("\"}"));
    lines.push(frame(json!({"type": "content_block_stop", "index": 0})));
    lines.push(frame(
        json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}}),
    ));
    lines.push(
        json!({"type": "result", "subtype": "success", "is_error": false,
            "stop_reason": "end_turn", "usage": {"input_tokens": 1}})
        .to_string(),
    );
    let stream = tmp.path().join("stream.jsonl");
    std::fs::write(&stream, lines.join("\n") + "\n").unwrap();
    write_mock(
        &mocks,
        "claude",
        &format!(
            r#"case "$1" in --version|-p) [ "$2" = "--help" ] && exit 0;; esac
IFS= read -r line
cat "{}"
"#,
            stream.display()
        ),
    );
    let runs = Runs::new(tmp.path().join("runs"));
    let (run, _) = runs
        .create_or_reuse(RunMeta {
            run_id: "fast".into(),
            agent_id: "claude".into(),
            ..RunMeta::default()
        })
        .unwrap();
    let engine = RunEngine::new(EngineConfig::from_env().with_path_prefix(&mocks));
    let started = std::time::Instant::now();
    let outcome = engine
        .launch(LaunchSpec {
            run: run.clone(),
            def: &CLAUDE,
            cwd: tmp.path().to_path_buf(),
            prompt: "go".into(),
            fallback_prompt: None,
            model: None,
            reasoning: None,
            service_tier: None,
            bin: None,
            extra_dirs: Vec::new(),
            resume_session_id: None,
            permission: PermissionMode::Auto,
            env: vec![("PATH".into(), engine.config().path.clone())],
            project_id: None,
            byok: None,
            mcp: od_runtime::McpLaunch::default(),
            next_step_key: None,
        })
        .await
        .unwrap();
    let took = started.elapsed();
    assert_eq!(outcome.status, RunStatus::Succeeded);
    let mut sub = run.subscribe(0);
    let mut rows = Vec::new();
    while let Some(ev) = sub.next().await {
        if ev.event == sse::AGENT && ev.data["type"] == "tool_in_flight" {
            rows.push(ev.data.clone());
        }
    }
    assert!(!rows.is_empty(), "no tool_in_flight");
    assert_eq!(rows[0]["path"], "page.html");
    assert_eq!(rows[0]["id"], "t1");
    // The first, plus one per 250 ms the run took at most.
    let allowed = 1 + took.as_millis() / 250;
    assert!(
        (rows.len() as u128) <= allowed && rows.len() < 31,
        "{} updates in {took:?}",
        rows.len()
    );
}

/// What one mock Claude run of the #391 table did.
struct Ended {
    outcome: od_runtime::RunOutcome,
    took: Duration,
    /// The run's `error` events.
    errors: Vec<String>,
    /// The mock's process group is gone after the run.
    group_gone: bool,
}

/// Runs `body` as a mock `claude` (after the help probes) with short
/// limits; `steer` is sent once stdin is open.
async fn run_claude_mock(
    body: &str,
    tune: impl FnOnce(&mut EngineConfig),
    steer: Option<&str>,
) -> Ended {
    let tmp = tempfile::tempdir().unwrap();
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    let pid_file = tmp.path().join("pid");
    write_mock(
        &mocks,
        "claude",
        &format!(
            "case \"$1\" in --version|-p) [ \"$2\" = \"--help\" ] && exit 0;; esac\n\
             echo $$ > \"{}\"\n{body}",
            pid_file.display()
        ),
    );
    let runs = Runs::new(tmp.path().join("runs"));
    let (run, _) = runs
        .create_or_reuse(RunMeta {
            run_id: "r391".into(),
            agent_id: "claude".into(),
            ..RunMeta::default()
        })
        .unwrap();
    let mut config = EngineConfig::from_env().with_path_prefix(&mocks);
    config.kill_grace = Duration::from_millis(300);
    tune(&mut config);
    let engine = RunEngine::new(config);
    let started = std::time::Instant::now();
    let handle = engine.launch(LaunchSpec {
        run: run.clone(),
        def: &CLAUDE,
        cwd: tmp.path().to_path_buf(),
        prompt: "go".into(),
        fallback_prompt: None,
        model: None,
        reasoning: None,
        service_tier: None,
        bin: None,
        extra_dirs: Vec::new(),
        resume_session_id: None,
        permission: PermissionMode::Auto,
        env: vec![("PATH".into(), engine.config().path.clone())],
        project_id: None,
        byok: None,
        mcp: od_runtime::McpLaunch::default(),
        next_step_key: None,
    });
    if let Some(message) = steer {
        // Stdin opens right after the spawn.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while engine.steer(&run, message).await.is_err() {
            assert!(std::time::Instant::now() < deadline, "stdin never opened");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    let outcome = handle.await.unwrap();
    let took = started.elapsed();
    let mut sub = run.subscribe(0);
    let mut errors = Vec::new();
    while let Some(ev) = sub.next().await {
        if ev.event == "error" {
            errors.push(ev.data.to_string());
        }
    }
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    Ended {
        outcome,
        took,
        errors,
        group_gone: !group_alive(pid),
    }
}

const INIT: &str = r#"{"type":"system","subtype":"init","session_id":"s","model":"mock"}"#;

fn tool_use_line(id: &str) -> String {
    serde_json::json!({"type": "assistant", "message": {"id": format!("m-{id}"), "content": [
        {"type": "tool_use", "id": id, "name": "Bash", "input": {"command": "make test"}}]}})
    .to_string()
}

fn tool_result_line(id: &str) -> String {
    serde_json::json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": id, "content": "ok"}]}})
    .to_string()
}

fn result_line(stop_reason: &str) -> String {
    serde_json::json!({"type": "result", "subtype": "success", "is_error": false,
        "stop_reason": stop_reason, "usage": {"input_tokens": 1}})
    .to_string()
}

/// `printf` lines for a `sh` mock.
fn print(lines: &[String]) -> String {
    lines
        .iter()
        .map(|l| format!("printf '%s\\n' '{l}'\n"))
        .collect()
}

/// #391: Claude answers, then stays alive and silent (a background task it
/// waits for). The run ends succeeded soon after the answer, not on the
/// idle timeout, and the agent's group is stopped.
#[tokio::test]
async fn a_claude_that_stays_after_its_answer_ends_succeeded() {
    let body = format!(
        "IFS= read -r line\n{}sleep 60\n",
        print(&[
            INIT.to_owned(),
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"done"}]}}"#
                .to_owned(),
            result_line("end_turn"),
        ])
    );
    let idle = Duration::from_secs(20);
    let ended = run_claude_mock(
        &body,
        |c| {
            c.idle_timeout = Some(idle);
            c.exit_after_result = Duration::from_millis(300);
        },
        None,
    )
    .await;
    assert_eq!(
        ended.outcome.status,
        RunStatus::Succeeded,
        "{:?}",
        ended.errors
    );
    assert_eq!(ended.outcome.failure_category, None);
    assert!(ended.errors.is_empty(), "{:?}", ended.errors);
    assert_eq!(ended.outcome.text, "done");
    assert!(
        ended.took < idle,
        "waited for the idle timeout: {:?}",
        ended.took
    );
    assert!(ended.group_gone, "the agent was left running");
}

/// A Bash call with no result yet is a command still running: silence past
/// the idle timeout but within the open-tool grace does not stop it.
#[tokio::test]
async fn a_long_foreground_command_is_not_taken_for_a_hang() {
    let body = format!(
        "IFS= read -r line\n{}sleep 2\n{}",
        print(&[INIT.to_owned(), tool_use_line("t1")]),
        print(&[tool_result_line("t1"), result_line("end_turn")])
    );
    let ended = run_claude_mock(
        &body,
        |c| {
            c.idle_timeout = Some(Duration::from_millis(500));
            c.open_tool_grace = Duration::from_secs(20);
        },
        None,
    )
    .await;
    assert_eq!(
        ended.outcome.status,
        RunStatus::Succeeded,
        "{:?}",
        ended.errors
    );
    assert!(ended.errors.is_empty(), "{:?}", ended.errors);
}

/// A steer written before the first `result` gets its own turn: the run
/// waits for the second `result` instead of stopping after the first.
#[tokio::test]
async fn a_steer_before_the_answer_gets_its_turn() {
    let body = format!(
        "IFS= read -r line\n{}IFS= read -r steer\n{}sleep 1\n{}sleep 60\n",
        print(&[INIT.to_owned()]),
        print(&[result_line("end_turn")]),
        print(&[
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"second"}]}}"#
                .to_owned(),
            result_line("end_turn"),
        ])
    );
    let ended = run_claude_mock(
        &body,
        |c| {
            c.idle_timeout = Some(Duration::from_secs(20));
            c.exit_after_result = Duration::from_millis(200);
        },
        Some("also add a footer"),
    )
    .await;
    assert_eq!(
        ended.outcome.status,
        RunStatus::Succeeded,
        "{:?}",
        ended.errors
    );
    assert_eq!(ended.outcome.text, "second");
    assert!(ended.took < Duration::from_secs(20), "{:?}", ended.took);
}

/// The #391 table: last `result` (none, `tool_use`, `end_turn`) × the
/// process exits or stays silent × a tool call left open or closed.
#[tokio::test]
async fn how_a_claude_run_ends_for_each_last_frame() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Want {
        /// Ends as the process exits (the old behaviour).
        Exits(RunStatus),
        /// Stopped after its answer: succeeded, well before the idle timeout.
        StoppedAfterAnswer,
        /// Idle timeout, without the open-tool grace.
        Idle,
        /// Idle timeout after the open-tool grace.
        IdlePlusGrace,
    }
    let idle = Duration::from_millis(400);
    let grace = Duration::from_secs(4);
    let mut failures = Vec::new();
    for result in [None, Some("tool_use"), Some("end_turn")] {
        for exits in [true, false] {
            for open in [true, false] {
                let mut lines = vec![INIT.to_owned(), tool_use_line("t1")];
                if !open {
                    lines.push(tool_result_line("t1"));
                }
                if let Some(stop) = result {
                    lines.push(result_line(stop));
                }
                let tail = if exits { "exit 0\n" } else { "sleep 60\n" };
                let body = format!("IFS= read -r line\n{}{tail}", print(&lines));
                let want = match (result, exits, open) {
                    (_, true, _) => Want::Exits(RunStatus::Succeeded),
                    (Some("end_turn"), false, _) => Want::StoppedAfterAnswer,
                    // A `usage` ends the turn's tool calls.
                    (Some(_), false, _) | (None, false, false) => Want::Idle,
                    (None, false, true) => Want::IdlePlusGrace,
                };
                let ended = run_claude_mock(
                    &body,
                    |c| {
                        c.idle_timeout = Some(idle);
                        c.open_tool_grace = grace;
                        c.exit_after_result = Duration::from_millis(100);
                    },
                    None,
                )
                .await;
                let timed_out = ended.outcome.failure_category == Some(FailureCategory::Timeout);
                let got = match (ended.outcome.status, timed_out) {
                    (RunStatus::Failed, true) if ended.took >= idle + grace => Want::IdlePlusGrace,
                    (RunStatus::Failed, true) => Want::Idle,
                    (RunStatus::Succeeded, _) if !exits && ended.took < idle + grace => {
                        Want::StoppedAfterAnswer
                    }
                    (status, _) => Want::Exits(status),
                };
                if got != want || !ended.group_gone {
                    failures.push(format!(
                        "result={result:?} exits={exits} open={open}: want {want:?}, got {got:?} \
                         in {:?}, group gone {}, errors {:?}",
                        ended.took, ended.group_gone, ended.errors
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
