//! History while an agent writes the page during its turn, through the
//! real daemon and a mock `claude`: the page it wrote is kept as AI, not
//! Manual (QA-127), and "current" is the page on disk, so Restore of an
//! older version stays open (QA-128). And a test's daemon dropped with a
//! run going leaves no agent behind (agents polling a temp folder already
//! removed for hours, 04/12).

#![cfg(unix)] // the mock agent is a `sh` script

use crate::common;

use common::{Daemon, PARENT_ALIVE, PROBES, daemon, pid_alive, write_mock};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Far above what a loaded CI runner takes.
const WAIT: Duration = Duration::from_secs(20);

/// A claude that writes `index.html` (`<p>agent</p>` in its cwd), notes
/// its pid in `<mocks>/pid-$$`, then holds its turn until `<mocks>/go`.
fn writing_claude(mocks: &Path) -> String {
    format!(
        r#"{PROBES}
IFS= read -r line
printf '<p>agent</p>' > index.html
: > "{m}/pid-$$"
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
while [ ! -f "{m}/go" ]; do {PARENT_ALIVE}; sleep 0.05; done
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
cat >/dev/null
"#,
        m = mocks.display()
    )
}

fn project_dir(d: &Daemon, id: &str) -> PathBuf {
    let project = d.state.store.get_project(id).unwrap();
    d.state.store.project_root(&project).unwrap().dir
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn versions(d: &Daemon, project: &str) -> Vec<Value> {
    let body = d
        .get_json(&format!(
            "/api/projects/{project}/files/index.html/versions"
        ))
        .await;
    body["versions"].as_array().cloned().unwrap_or_default()
}

/// Starts a run of the writing claude in `project` and waits until its
/// page is on disk.
async fn agent_writing(d: &Daemon, project: &str, conversation: &str) -> String {
    let run = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "make a page"}))
        .await;
    let page = project_dir(d, project).join("index.html");
    until("the agent wrote its page", || {
        std::fs::read(&page).is_ok_and(|b| b == b"<p>agent</p>")
    })
    .await;
    run.run_id
}

/// History opened while the agent writes its first page: v1 is the
/// agent's (AI), current. A page of another project written outside
/// meanwhile, and one written once the turn ended, are Manual.
#[tokio::test]
async fn history_opened_during_a_turn_keeps_the_agents_page_as_ai() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &writing_claude(&d.mocks));
    let (other, _) = d.project().await;
    let (project, conversation) = d.project().await;
    let run = agent_writing(&d, &project, &conversation).await;
    std::fs::write(project_dir(&d, &other).join("index.html"), "<p>mine</p>").unwrap();

    let list = versions(&d, &project).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["source"], "ai", "{list:?}");
    assert_eq!(list[0]["current"], true, "{list:?}");
    let list = versions(&d, &other).await;
    assert_eq!(
        list[0]["source"], "manual",
        "another project's page: {list:?}"
    );

    std::fs::write(d.mocks.join("go"), "").unwrap();
    d.events(&run, None).await;
    let dir = project_dir(&d, &project);
    std::fs::write(dir.join("late.html"), "<p>after the turn</p>").unwrap();
    let body = d
        .get_json(&format!("/api/projects/{project}/files/late.html/versions"))
        .await;
    assert_eq!(
        body["versions"][0]["source"], "manual",
        "after the turn: {body}"
    );
}

/// A page there before the turn, never written by its agent, opened
/// during it: Manual (the run did not write it).
#[tokio::test]
async fn a_page_the_agent_did_not_write_stays_manual_during_a_turn() {
    let d = daemon().await;
    write_mock(
        &d.mocks,
        "claude",
        &writing_claude(&d.mocks).replace("> index.html", "> other.html"),
    );
    let (project, conversation) = d.project().await;
    std::fs::write(
        project_dir(&d, &project).join("index.html"),
        "<p>imported</p>",
    )
    .unwrap();
    // The page's time is before the run's start.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "make a page"}))
        .await;
    let other = project_dir(&d, &project).join("other.html");
    until("the agent wrote", || other.exists()).await;
    let list = versions(&d, &project).await;
    assert_eq!(list[0]["source"], "manual", "{list:?}");
    std::fs::write(d.mocks.join("go"), "").unwrap();
    d.events(&run.run_id, None).await;
}

/// The page recorded, then the agent writes it again: no version is
/// current (none holds the page), and Restore of v1 keeps the agent's
/// page first, as AI.
#[tokio::test]
async fn during_a_turn_current_is_the_page_on_disk_and_restore_keeps_the_agents_page() {
    let d = daemon().await;
    write_mock(
        &d.mocks,
        "claude",
        &writing_claude(&d.mocks).replace(
            "while [ ! -f",
            &format!(
                "while [ ! -f \"{m}/again\" ]; do {PARENT_ALIVE}; sleep 0.05; done\nprintf '<p>agent v2</p>' > index.html\n: > \"{m}/wrote-again\"\nwhile [ ! -f",
                m = d.mocks.display()
            ),
        ),
    );
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    std::fs::write(dir.join("index.html"), "<p>one</p>").unwrap();
    // v1: the page before the turn.
    let v1 = versions(&d, &project).await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    agent_writing(&d, &project, &conversation).await;
    std::fs::write(d.mocks.join("again"), "").unwrap();
    until("the agent wrote again", || {
        d.mocks.join("wrote-again").exists()
    })
    .await;

    let list = versions(&d, &project).await;
    assert!(
        list.iter().all(|v| v["current"] == false),
        "a version is current while the page on disk is the agent's: {list:?}"
    );

    let res = d
        .post(
            &format!("/api/projects/{project}/files/index.html/versions/{v1}/restore"),
            &json!({}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200, "{}", res.text().await.unwrap());
    let list = versions(&d, &project).await;
    let mut kept = None;
    for v in &list {
        let id = v["id"].as_str().unwrap();
        let body = d
            .get_json(&format!(
                "/api/projects/{project}/files/index.html/versions/{id}"
            ))
            .await;
        if body["content"] == "<p>agent v2</p>" {
            kept = Some(v["source"].clone());
        }
    }
    assert_eq!(
        kept,
        Some(json!("ai")),
        "the agent's page kept before the restore: {list:?}"
    );
    std::fs::write(d.mocks.join("go"), "").unwrap();
}

/// A test that ends (or fails) with a run going drops its daemon, and its
/// runtime stops right after: no task is left to stop the agent, so the
/// drop itself kills it (its loop has a parent check, but the test
/// process lives on).
#[test]
fn a_daemon_dropped_mid_run_leaves_no_agent_running() {
    use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
    // One thread: no task runs between the drop and the shutdown (a worker
    // would take the cancel and send SIGTERM itself).
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = rt.block_on(daemon());
    write_mock(&d.mocks, "claude", &writing_claude(&d.mocks));
    let pid = rt.block_on(async {
        let (project, conversation) = d.project().await;
        agent_writing(&d, &project, &conversation).await;
        let pids: Vec<i32> = std::fs::read_dir(&d.mocks)
            .unwrap()
            .filter_map(|e| {
                e.ok()?
                    .file_name()
                    .to_str()?
                    .strip_prefix("pid-")?
                    .parse()
                    .ok()
            })
            .collect();
        assert_eq!(pids.len(), 1, "{pids:?}");
        pids[0]
    });
    drop(d);
    rt.shutdown_background();
    // The agent is this process's child: reaped here once it is gone.
    let gone = || {
        !matches!(
            waitpid(nix::unistd::Pid::from_raw(pid), Some(WaitPidFlag::WNOHANG)),
            Ok(WaitStatus::StillAlive)
        )
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !gone() {
        assert!(
            Instant::now() < deadline,
            "agent {pid} still running after its daemon was dropped"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(!pid_alive(pid.unsigned_abs()), "agent {pid} still there");
}
