//! `DELETE /api/projects/{id}` stops the project's runs before its folder
//! goes: an agent's cwd follows the folder into the Trash, so one left
//! running would write on into the copy the user may restore.

#![allow(clippy::unwrap_used)] // tests fail loudly by design
#![cfg(unix)] // the mock agent is a `sh` script

use crate::common;

use common::*;
use od_contracts::RunStatus;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Writes `late.txt` in its cwd a second after it starts, unless stopped
/// first. On SIGTERM it takes a second and a half to end, noting it in the
/// mocks folder (`term-<pid>`) and in its cwd (`stopped.txt`): a delete
/// that does not wait would move the folder while it still writes, and one
/// that stops a run started meanwhile only once the first has ended would
/// let it write `late.txt`.
fn agent(mocks: &Path) -> String {
    format!(
        r#"{PROBES}
IFS= read -r line
trap 'echo x > "{mocks}/term-$$"; sleep 1.5; echo stopped > stopped.txt; exit 0' TERM
( sleep 1; echo late > late.txt ) &
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
sleep 300 &
wait
"#,
        mocks = mocks.display()
    )
}

/// Every file named `name` under `dir`, at any depth.
fn found(dir: &Path, name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(found(&path, name));
        } else if entry.file_name() == name {
            out.push(path);
        }
    }
    out
}

/// Starts a run in `project` and waits until its agent is up.
async fn running(d: &Daemon, project: &str) -> String {
    let run = d
        .start(json!({"agentId": "claude", "projectId": project, "message": "go"}))
        .await;
    let mut reader = d.stream(&run.run_id, None).await;
    let up = async {
        while let Some(ev) = reader.next().await {
            if ev.event == "agent" && ev.data["type"] == "status" {
                return;
            }
        }
        panic!("the run ended before its agent was up");
    };
    tokio::time::timeout(Duration::from_secs(30), up)
        .await
        .expect("the agent never came up");
    run.run_id
}

fn status(d: &Daemon, run: &str) -> RunStatus {
    d.state.runs.registry.get(run).unwrap().status()
}

async fn delete(d: &Daemon, project: &str, query: &str) -> u16 {
    d.http
        .delete(format!("{}/api/projects/{project}{query}", d.base))
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

/// Waits past the moment the agent would have written `late.txt`.
async fn past_the_late_write() {
    tokio::time::sleep(Duration::from_millis(1500)).await;
}

#[tokio::test]
async fn a_project_sent_to_the_trash_gets_no_file_after_it_went() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &agent(&d.mocks));
    let (project, _) = d.project().await;
    let run = running(&d, &project).await;

    assert_eq!(delete(&d, &project, "").await, 200);
    // Ended before the folder moved, not only asked to.
    assert_eq!(status(&d, &run), RunStatus::Canceled);
    let trash = d.data.join(od_store::TEST_TRASH);
    let stopped = found(&trash, "stopped.txt");
    assert_eq!(
        stopped.len(),
        1,
        "the agent's last write is in the copy moved"
    );
    past_the_late_write().await;
    assert!(found(d.tmp.path(), "late.txt").is_empty());
    assert_eq!(found(&trash, "stopped.txt"), stopped);
}

#[tokio::test]
async fn a_project_deleted_for_good_has_no_agent_left_writing() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &agent(&d.mocks));
    let (project, _) = d.project().await;
    let run = running(&d, &project).await;

    assert_eq!(delete(&d, &project, "?permanent=true").await, 200);
    assert_eq!(status(&d, &run), RunStatus::Canceled);
    past_the_late_write().await;
    assert!(found(d.tmp.path(), "late.txt").is_empty());
    assert!(found(d.tmp.path(), "stopped.txt").is_empty());
}

#[tokio::test]
async fn a_run_started_while_the_delete_waits_is_stopped_too() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &agent(&d.mocks));
    let (project, _) = d.project().await;
    let first = running(&d, &project).await;

    let deleting = {
        let (http, url) = (d.http.clone(), format!("{}/api/projects/{project}", d.base));
        tokio::spawn(async move { http.delete(url).send().await.unwrap().status().as_u16() })
    };
    // The delete has stopped the first run and waits for it to end.
    let term = async {
        while std::fs::read_dir(&d.mocks)
            .unwrap()
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().starts_with("term-"))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), term)
        .await
        .expect("the first run was never stopped");
    // Not waited on: it is stopped as soon as the delete sees it, maybe
    // before its agent is up.
    let second = d
        .start(json!({"agentId": "claude", "projectId": project, "message": "go"}))
        .await
        .run_id;

    assert_eq!(deleting.await.unwrap(), 200);
    assert_eq!(status(&d, &first), RunStatus::Canceled);
    assert_eq!(status(&d, &second), RunStatus::Canceled);
    past_the_late_write().await;
    assert!(found(d.tmp.path(), "late.txt").is_empty());
}

#[tokio::test]
async fn a_run_not_launched_yet_is_stopped_by_its_launch_step() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &agent(&d.mocks));
    let (project, _) = d.project().await;
    let (create, run) = crate::run_create_drop::create_until_registered(&d, &project).await;

    // Stopped as soon as it is registered: the launch step (its own task)
    // finds the Stop and ends it, or the engine stops it if it got there.
    let left = d
        .state
        .runs
        .stop_project(&project, Duration::from_secs(10))
        .await;
    assert_eq!(left, 0);
    assert_eq!(status(&d, &run), RunStatus::Canceled);
    let _ = create.await;
    assert_eq!(status(&d, &run), RunStatus::Canceled);
}

#[tokio::test]
async fn another_projects_run_keeps_going() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &agent(&d.mocks));
    let (gone, _) = d.project().await;
    let (kept, _) = d.project().await;
    let run = running(&d, &kept).await;

    assert_eq!(delete(&d, &gone, "").await, 200);
    assert_eq!(status(&d, &run), RunStatus::Running);
    let res = d.post(&format!("/api/runs/{run}/cancel"), &json!({})).await;
    assert_eq!(res.status().as_u16(), 200);
}

#[tokio::test]
async fn a_delete_whose_client_goes_while_it_waits_still_happens() {
    // An agent deleting its own project through `od mcp`: stopping the run
    // ends that client too, before the answer.
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &agent(&d.mocks));
    let (project, _) = d.project().await;
    let run = running(&d, &project).await;

    let res = d
        .http
        .delete(format!("{}/api/projects/{project}", d.base))
        .timeout(Duration::from_millis(200))
        .send()
        .await;
    assert!(
        res.is_err_and(|e| e.is_timeout()),
        "answered before the run ended"
    );
    let gone = async {
        while d.get_json(&format!("/api/projects/{project}")).await["project"].is_object() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), gone)
        .await
        .expect("the project was never deleted");
    assert_eq!(status(&d, &run), RunStatus::Canceled);
}
