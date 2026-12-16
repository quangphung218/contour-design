//! Property of a run's life over the real daemon, model-based: a random
//! list of starts, Stops (before the launch and after), agent output, ends
//! (success, failure) and project deletes (#497), on two projects, with a
//! mock `claude` driven step by step through files in the mocks folder.
//! After each step every run is where the model says (`GET /api/runs/{id}`)
//! and:
//!
//! - a run that ended never changes status again, and its stream holds one
//!   `end`, last (`od_runs::Run::emit` drops what comes after);
//! - a run stopped between its registration and its launch ends canceled
//!   and its agent never starts (`RunContext::pending_cancels`, checked in
//!   `prepare_and_launch` under the same lock as `RunEngine::launch`);
//! - the rule the daemon holds on who may run: one agent process at most
//!   per run, and none once the run has ended (the engine ends a run after
//!   `terminate_group`). The daemon holds no lock per project or folder:
//!   two runs of one project run side by side, and the composer's queue,
//!   which holds a message while a run goes, lives in the UI
//!   (`od-ui-studio/src/chat_view.rs`);
//! - a deleted project has no run going, and its folder gets no file after
//!   the delete: the copy in the Trash stays as it was, a folder deleted
//!   for good never comes back (`RunContext::stop_project`).
//!
//! `PROPTEST_CASES` cases, 16 by default (each starts agent processes).

#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design
#![cfg(unix)] // the mock agent is a `sh` script

use crate::common;

use axum::body::Body;
use axum::http::{Request, header};
use common::{Daemon, PARENT_ALIVE, PROBES, write_mock};
use od_contracts::RunStatus;
use proptest::prelude::*;
use rusqlite::OptionalExtension;
use serde_json::json;
use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;
use tower::ServiceExt;

/// How long a step waits for what it expects (a run's end, an agent's
/// answer) before it fails: far above what a loaded CI runner takes.
const WAIT: Duration = Duration::from_secs(20);

/// The mock agent. It notes each start (`up-<run>-<pid>`), then reads its
/// orders from `cmd-<run>`: `write` writes a file in its cwd, says so on
/// stdout and answers `ack-<run>-<n>`; `ok` ends the turn; `fail` exits 1.
fn agent(mocks: &Path) -> String {
    format!(
        r#"{PROBES}
IFS= read -r line
m="{mocks}"
: > "$m/up-$OD_RUN_ID-$$"
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
n=0
while :; do
  {PARENT_ALIVE}
  c="$m/cmd-$OD_RUN_ID"
  if [ -f "$c" ]; then
    cmd=$(cat "$c"); rm -f "$c"
    case "$cmd" in
      write)
        n=$((n+1))
        echo x > "out-$OD_RUN_ID-$n.txt"
        printf '{{"type":"assistant","message":{{"id":"m%s","content":[{{"type":"text","text":"wrote %s"}}]}}}}\n' "$n" "$n"
        : > "$m/ack-$OD_RUN_ID-$n";;
      ok)
        printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
        exit 0;;
      fail)
        echo "boom" >&2
        exit 1;;
    esac
  fi
  sleep 0.02
done
"#,
        mocks = mocks.display()
    )
}

#[derive(Debug, Clone)]
enum Op {
    /// `POST /api/runs` in project `0` or `1`.
    Start(usize),
    /// `POST /api/runs`, with a Stop between its registration and launch.
    StartStopped(usize),
    /// `POST /api/runs/{id}/cancel` on the n-th run started (modulo).
    Stop(usize),
    /// The n-th run's agent writes a file.
    Write(usize),
    /// The n-th run's agent ends its turn.
    Succeed(usize),
    /// The n-th run's agent exits 1.
    Fail(usize),
    /// `DELETE /api/projects/{id}`, to the Trash or for good.
    Delete(usize, bool),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (0..2usize).prop_map(Op::Start),
        1 => (0..2usize).prop_map(Op::StartStopped),
        2 => any::<usize>().prop_map(Op::Stop),
        2 => any::<usize>().prop_map(Op::Write),
        2 => any::<usize>().prop_map(Op::Succeed),
        1 => any::<usize>().prop_map(Op::Fail),
        1 => (0..2usize, any::<bool>()).prop_map(|(p, f)| Op::Delete(p, f)),
    ]
}

/// What the model knows of one run.
#[derive(Debug)]
struct ModelRun {
    id: String,
    project: usize,
    status: RunStatus,
    /// Stopped before its launch: its agent must never start.
    never_launched: bool,
    /// Files its agent wrote (acknowledged).
    writes: usize,
}

#[derive(Debug, Default)]
struct Model {
    runs: Vec<ModelRun>,
    deleted: [bool; 2],
}

/// A project of the case: its id and folder.
struct Project {
    id: String,
    dir: PathBuf,
}

type Pending = Pin<
    Box<dyn Future<Output = Result<axum::response::Response, std::convert::Infallible>> + Send>,
>;

/// Sends `POST /api/runs` in process and polls it only until a run not in
/// `known` is registered: the half-done request and the new run's id.
async fn create_until_registered(
    d: &Daemon,
    project: &str,
    known: &HashSet<String>,
) -> (Pending, String) {
    let body = json!({"agentId": "claude", "projectId": project, "message": "go"});
    let mut req = Request::post("/api/runs")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    req.extensions_mut().insert(axum::extract::ConnectInfo(
        "127.0.0.1:1".parse::<std::net::SocketAddr>().unwrap(),
    ));
    let mut fut: Pending = Box::pin(od_server::router(d.state.clone()).oneshot(req));
    let deadline = tokio::time::Instant::now() + WAIT;
    while tokio::time::Instant::now() < deadline {
        let polled = std::future::poll_fn(|cx| Poll::Ready(fut.as_mut().poll(cx))).await;
        assert!(polled.is_pending(), "the request finished before the test");
        if let Some(run) = d
            .state
            .runs
            .registry
            .list()
            .into_iter()
            .find(|r| !known.contains(r.id()))
        {
            return (fut, run.id().to_owned());
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("the run was never registered");
}

/// Waits until the daemon has no store write still to come for any run it
/// has: a run going has every event it streamed stored
/// (`persist_run` writes a batch at most 250 ms after an event), and a run
/// that ended has its turn settled (`persist_run` ends with that write).
///
/// The Stop-before-launch step holds a write lock on the whole database.
/// A store write that meets the lock keeps the store's one connection for
/// up to its busy timeout (5 s), and every read waits behind it, the new
/// run's own reads before its registration too. Several such writes added
/// up past `WAIT` on a busy macOS runner (CI 10/12 and 16/12).
async fn writes_settled(d: &Daemon, db: &rusqlite::Connection) -> Result<(), TestCaseError> {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let mut waiting = Vec::new();
        for run in d.state.runs.registry.list() {
            let Some(msg) = run.meta().assistant_message_id.as_deref() else {
                continue;
            };
            let row: Option<(Option<String>, Option<i64>)> = db
                .query_row(
                    "SELECT run_status, last_run_event_id FROM messages WHERE id = ?1",
                    [msg],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .unwrap();
            let settled = match &row {
                // Not recorded (yet, or no more: its project is gone).
                None => run.status().is_terminal(),
                Some((status, _)) if run.status().is_terminal() => {
                    status.as_deref() != Some("running")
                }
                Some((_, stored)) => {
                    let streamed = agent_last_id(&run);
                    streamed == 0 || stored.and_then(|l| u64::try_from(l).ok()) >= Some(streamed)
                }
            };
            if !settled {
                waiting.push((run.id().to_owned(), run.status(), row));
            }
        }
        if waiting.is_empty() {
            return Ok(());
        }
        prop_assert!(
            tokio::time::Instant::now() < deadline,
            "store writes still to come: {:?}",
            waiting
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The id of the last `agent` event `run` streamed so far (0: none), the
/// kind `persist_run` stores.
fn agent_last_id(run: &std::sync::Arc<od_runs::Run>) -> u64 {
    use futures_util::FutureExt;
    let mut sub = run.subscribe(0);
    let mut last = 0;
    while let Some(Some(ev)) = sub.next().now_or_never() {
        if ev.event == "agent" {
            last = ev.id;
        }
    }
    last
}

async fn status_of(d: &Daemon, run: &str) -> RunStatus {
    let v = d.get_json(&format!("/api/runs/{run}")).await;
    serde_json::from_value(v["run"]["status"].clone()).unwrap()
}

/// Waits until `run` has ended; its status then.
async fn ended(d: &Daemon, run: &str) -> Option<RunStatus> {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let status = d.state.runs.registry.get(run).unwrap().status();
        if status.is_terminal() {
            return Some(status);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Waits until `path` is there.
async fn appears(path: &Path) -> bool {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !path.exists() {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    true
}

/// Waits until no process of the group `pgid` is left.
async fn group_gone(pgid: i32) -> bool {
    let deadline = tokio::time::Instant::now() + WAIT;
    while od_runtime::process::group_alive(pgid) {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    true
}

/// The pids of the agents started for `run` (`up-<run>-<pid>`).
fn agents_of(mocks: &Path, run: &str) -> Vec<u32> {
    let prefix = format!("up-{run}-");
    std::fs::read_dir(mocks)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_prefix(&prefix)?.parse().ok())
        .collect()
}

/// Gives an order to `run`'s agent (renamed in whole: never read half).
fn order(mocks: &Path, run: &str, cmd: &str) {
    let tmp = mocks.join(format!(".cmd-{run}"));
    std::fs::write(&tmp, cmd).unwrap();
    std::fs::rename(tmp, mocks.join(format!("cmd-{run}"))).unwrap();
}

/// Every file under `dir`, with its size.
fn tree(dir: &Path) -> BTreeMap<PathBuf, u64> {
    let mut out = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            out.extend(tree(&path));
        } else {
            out.insert(path, meta.len());
        }
    }
    out
}

fn project_dir(d: &Daemon, id: &str) -> PathBuf {
    let project = d.state.store.get_project(id).unwrap();
    d.state.store.project_root(&project).unwrap().dir
}

/// A run's whole stream, once it has ended: one `end`, last, of `status`.
async fn one_end(d: &Daemon, run: &str, status: RunStatus) -> Result<(), TestCaseError> {
    let events = d.events(run, None).await;
    let ends = events.iter().filter(|e| e.event == "end").count();
    prop_assert_eq!(ends, 1, "run {}: {:?}", run, events);
    let last = events.last().unwrap();
    prop_assert_eq!(&last.event, "end", "run {}: {:?}", run, events);
    prop_assert_eq!(
        last.data["status"].as_str(),
        Some(status.as_str()),
        "run {}",
        run
    );
    Ok(())
}

/// One step: what it does to the daemon and to the model.
async fn step(
    d: &Daemon,
    projects: &[Project; 2],
    model: &mut Model,
    op: &Op,
) -> Result<(), TestCaseError> {
    let pick = |n: usize, model: &Model| (!model.runs.is_empty()).then(|| n % model.runs.len());
    match *op {
        Op::Start(p) | Op::StartStopped(p) if model.deleted[p] => {
            let res = d
                .post(
                    "/api/runs",
                    &json!({"agentId": "claude", "projectId": projects[p].id, "message": "go"}),
                )
                .await;
            prop_assert_eq!(res.status().as_u16(), 404, "a run in a deleted project");
        }
        Op::Start(p) => {
            let run = d
                .start(json!({"agentId": "claude", "projectId": projects[p].id, "message": "go"}))
                .await
                .run_id;
            // Launched when the answer comes: its agent starts.
            let up = async {
                while agents_of(&d.mocks, &run).is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            prop_assert!(
                tokio::time::timeout(WAIT, up).await.is_ok(),
                "run {} never started its agent",
                run
            );
            model.runs.push(ModelRun {
                id: run,
                project: p,
                status: RunStatus::Running,
                never_launched: false,
                writes: 0,
            });
        }
        Op::StartStopped(p) => {
            // The launch runs in a task of its own, whoever polls the
            // request: a write lock on the store holds it at its first
            // write (`begin_turn`) until the Stop is in. Reads go on (WAL)
            // only while no store write waits on it (`writes_settled`).
            let db = rusqlite::Connection::open(d.state.store.data_dir().root().join("app.sqlite"))
                .unwrap();
            writes_settled(d, &db).await?;
            db.execute_batch("BEGIN EXCLUSIVE").unwrap();
            // Every run the daemon has, earlier cases' too.
            let known: HashSet<String> = d
                .state
                .runs
                .registry
                .list()
                .iter()
                .map(|r| r.id().to_owned())
                .collect();
            let (create, run) = create_until_registered(d, &projects[p].id, &known).await;
            let res = d.post(&format!("/api/runs/{run}/cancel"), &json!({})).await;
            prop_assert_eq!(res.status().as_u16(), 200);
            prop_assert!(
                d.state.runs.pending_cancels().contains(&run),
                "no Stop waits for the launch step (status {:?}, agents {:?})",
                d.state.runs.registry.get(&run).unwrap().status(),
                agents_of(&d.mocks, &run)
            );
            db.execute_batch("COMMIT").unwrap();
            drop(db);
            let _ = create.await;
            let status = ended(d, &run).await;
            prop_assert_eq!(status, Some(RunStatus::Canceled), "stopped before launch");
            one_end(d, &run, RunStatus::Canceled).await?;
            model.runs.push(ModelRun {
                id: run,
                project: p,
                status: RunStatus::Canceled,
                never_launched: true,
                writes: 0,
            });
        }
        Op::Stop(n) => {
            let Some(i) = pick(n, model) else {
                return Ok(());
            };
            let run = model.runs[i].id.clone();
            let res = d.post(&format!("/api/runs/{run}/cancel"), &json!({})).await;
            prop_assert_eq!(res.status().as_u16(), 200);
            if model.runs[i].status == RunStatus::Running {
                prop_assert_eq!(ended(d, &run).await, Some(RunStatus::Canceled));
                model.runs[i].status = RunStatus::Canceled;
                one_end(d, &run, RunStatus::Canceled).await?;
            }
        }
        Op::Write(n) => {
            let Some(i) = pick(n, model) else {
                return Ok(());
            };
            let run = model.runs[i].id.clone();
            // Given to an ended run too: an agent left running would write.
            order(&d.mocks, &run, "write");
            if model.runs[i].status == RunStatus::Running {
                let ack = d
                    .mocks
                    .join(format!("ack-{run}-{}", model.runs[i].writes + 1));
                prop_assert!(appears(&ack).await, "run {} never wrote", run);
                model.runs[i].writes += 1;
            }
        }
        Op::Succeed(n) | Op::Fail(n) => {
            let Some(i) = pick(n, model) else {
                return Ok(());
            };
            let run = model.runs[i].id.clone();
            let (cmd, expected) = match op {
                Op::Succeed(_) => ("ok", RunStatus::Succeeded),
                _ => ("fail", RunStatus::Failed),
            };
            order(&d.mocks, &run, cmd);
            if model.runs[i].status == RunStatus::Running {
                prop_assert_eq!(ended(d, &run).await, Some(expected), "run {}", run);
                model.runs[i].status = expected;
                one_end(d, &run, expected).await?;
            }
        }
        Op::Delete(p, for_good) => {
            if model.deleted[p] {
                return Ok(());
            }
            let query = if for_good { "?permanent=true" } else { "" };
            let res = d
                .http
                .delete(format!("{}/api/projects/{}{query}", d.base, projects[p].id))
                .send()
                .await
                .unwrap();
            prop_assert_eq!(res.status().as_u16(), 200);
            model.deleted[p] = true;
            // Ended before the answer: stopped, not only asked to.
            for run in model.runs.iter_mut().filter(|r| r.project == p) {
                if run.status == RunStatus::Running {
                    let now = d.state.runs.registry.get(&run.id).unwrap().status();
                    prop_assert_eq!(now, RunStatus::Canceled, "run {} after the delete", run.id);
                    run.status = RunStatus::Canceled;
                    one_end(d, &run.id, RunStatus::Canceled).await?;
                }
            }
        }
    }
    Ok(())
}

/// What holds after every step.
async fn check(
    d: &Daemon,
    projects: &[Project; 2],
    model: &Model,
    trash: &BTreeMap<PathBuf, u64>,
) -> Result<(), TestCaseError> {
    for run in &model.runs {
        prop_assert_eq!(status_of(d, &run.id).await, run.status, "run {}", run.id);
        let agents = agents_of(&d.mocks, &run.id);
        if run.never_launched {
            prop_assert!(agents.is_empty(), "run {} stopped before launch", run.id);
        } else {
            prop_assert_eq!(agents.len(), 1, "run {}: one agent", run.id);
        }
        if run.status.is_terminal() {
            // The shell leads its own process group (pgid = pid): `group_alive`
            // is what the engine itself waits on, and a process not reaped
            // yet still counts. An agent that ended by itself may leave its
            // `sleep` a moment: wait, bounded.
            for pid in agents {
                prop_assert!(
                    group_gone(i32::try_from(pid).unwrap()).await,
                    "run {} ended, agent {} still runs",
                    run.id,
                    pid
                );
            }
        }
        if model.deleted[run.project] {
            prop_assert!(
                run.status.is_terminal(),
                "run {} of a deleted project",
                run.id
            );
        }
    }
    for (p, project) in projects.iter().enumerate() {
        if model.deleted[p] {
            prop_assert!(!project.dir.exists(), "{} came back", project.dir.display());
        }
    }
    let trash_now = tree(&d.data.join(od_store::TEST_TRASH));
    prop_assert_eq!(&trash_now, trash, "a file changed in the Trash");
    Ok(())
}

async fn case(d: &Daemon, ops: &[Op]) -> Result<(), TestCaseError> {
    let mut ids = Vec::new();
    for _ in 0..2 {
        let (id, _) = d.project().await;
        let dir = project_dir(d, &id);
        ids.push(Project { id, dir });
    }
    let projects: [Project; 2] = ids.try_into().ok().unwrap();
    let mut model = Model::default();
    let mut trash = tree(&d.data.join(od_store::TEST_TRASH));
    for (i, op) in ops.iter().enumerate() {
        step(d, &projects, &mut model, op)
            .await
            .map_err(|e| TestCaseError::fail(format!("step {i} {op:?}: {e}")))?;
        if matches!(op, Op::Delete(..)) {
            trash = tree(&d.data.join(od_store::TEST_TRASH));
        }
        check(d, &projects, &model, &trash)
            .await
            .map_err(|e| TestCaseError::fail(format!("after step {i} {op:?}: {e}")))?;
    }
    // An agent still going after its run ended would answer an order
    // within its 20 ms poll: give it ten times that, then look again.
    tokio::time::sleep(Duration::from_millis(200)).await;
    check(d, &projects, &model, &trash).await?;
    for run in &model.runs {
        if run.status.is_terminal() {
            one_end(d, &run.id, run.status).await?;
            let late = d.mocks.join(format!("ack-{}-{}", run.id, run.writes + 1));
            prop_assert!(!late.exists(), "run {} wrote after its end", run.id);
        }
    }
    // Ends what is left so the next case starts with no agent going.
    for run in model.runs.iter().filter(|r| !r.status.is_terminal()) {
        d.state
            .runs
            .stop(&d.state.runs.registry.get(&run.id).unwrap());
        prop_assert!(
            ended(d, &run.id).await.is_some(),
            "run {} never ended",
            run.id
        );
    }
    Ok(())
}

#[test]
fn a_runs_life_follows_the_model() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let d = rt.block_on(common::daemon());
    write_mock(&d.mocks, "claude", &agent(&d.mocks));
    let config = od_testkit::config_cases(16);
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let result = runner.run(&prop::collection::vec(op(), 1..10), |ops| {
        rt.block_on(case(&d, &ops))
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}
