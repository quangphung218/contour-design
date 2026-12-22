//! Replay and restart (spec 2.2, 5.7 M2).

#![allow(clippy::unwrap_used)] // tests fail loudly by design

use od_contracts::{FailureCategory, RunEndPayload, RunStatus, sse};
use od_runs::{RING_CAPACITY, Run, RunMeta, Runs};
use serde_json::json;
use std::sync::Arc;

fn meta(id: &str) -> RunMeta {
    RunMeta {
        run_id: id.to_owned(),
        agent_id: "claude".to_owned(),
        created_at: od_runs::now_ms(),
        prompt: None,
        ..RunMeta::default()
    }
}

fn end(status: RunStatus) -> RunEndPayload {
    RunEndPayload {
        status,
        code: Some(0),
        signal: None,
        terminal_at: od_runs::now_ms(),
        artifact_paths: Vec::new(),
        resumable: false,
        retryable: false,
        failure_category: None,
        error: None,
        error_code: None,
        error_params: Vec::new(),
    }
}

async fn drain_ids(run: &Arc<Run>, after: u64) -> Vec<u64> {
    let mut sub = run.subscribe(after);
    let mut ids = Vec::new();
    while let Some(ev) = sub.next().await {
        ids.push(ev.id);
    }
    ids
}

#[tokio::test]
async fn reconnect_after_k_gets_exactly_the_rest() {
    let tmp = tempfile::tempdir().unwrap();
    let runs = Runs::new(tmp.path());
    let (run, reused) = runs.create_or_reuse(meta("r1")).unwrap();
    assert!(!reused);
    // More than the ring holds, so the replay must stitch disk + ring.
    let total = (RING_CAPACITY + 500) as u64;
    for i in 0..total {
        run.emit(
            sse::AGENT,
            json!({"type": "text_delta", "delta": i.to_string()}),
        );
    }
    run.finish(end(RunStatus::Succeeded));
    let last = total + 1;
    for k in [0, 1, 7, 499, 500, 501, total - 3, total, last] {
        let ids = drain_ids(&run, k).await;
        let want: Vec<u64> = (k + 1..=last).collect();
        assert_eq!(ids, want, "after={k}");
    }
}

#[tokio::test]
async fn live_events_during_replay_are_neither_lost_nor_duplicated() {
    let tmp = tempfile::tempdir().unwrap();
    let runs = Runs::new(tmp.path());
    let (run, _) = runs.create_or_reuse(meta("r2")).unwrap();
    for i in 0..3000 {
        run.emit(sse::STDOUT, json!({"chunk": i.to_string()}));
    }
    let producer = {
        let run = Arc::clone(&run);
        tokio::spawn(async move {
            for i in 0..3000 {
                run.emit(sse::STDOUT, json!({"chunk": i.to_string()}));
                if i % 100 == 0 {
                    tokio::task::yield_now().await;
                }
            }
            run.finish(end(RunStatus::Succeeded));
        })
    };
    // Disconnect at k, reconnect with Last-Event-ID: k while the run is live.
    let mut first = run.subscribe(0);
    let mut seen = Vec::new();
    while let Some(ev) = first.next().await {
        seen.push(ev.id);
        if ev.id == 1234 {
            break;
        }
    }
    drop(first);
    let mut second = run.subscribe(1234);
    while let Some(ev) = second.next().await {
        seen.push(ev.id);
    }
    producer.await.unwrap();
    let want: Vec<u64> = (1..=6001).collect();
    assert_eq!(seen, want);
}

#[tokio::test]
async fn restart_mid_run_ends_it_failed_and_keeps_history() {
    let tmp = tempfile::tempdir().unwrap();
    {
        let runs = Runs::new(tmp.path());
        let mut m = meta("r3");
        m.client_request_id = Some("req-1".to_owned());
        let (run, _) = runs.create_or_reuse(m).unwrap();
        run.emit(sse::START, json!({"runId": "r3"}));
        run.set_process(Some(999_999), Some("/bin/claude".to_owned()));
        for i in 0..10 {
            run.emit(
                sse::AGENT,
                json!({"type": "text_delta", "delta": i.to_string()}),
            );
        }
        // Simulated crash: no `end`. The periodic flusher got the buffered
        // lines out; then the process vanished.
        std::thread::sleep(od_runs::FLUSH_INTERVAL);
        run.flush_if_due();
    }
    let (runs, report) = Runs::load(tmp.path()).unwrap();
    assert_eq!(report.loaded, 1);
    assert_eq!(report.interrupted.len(), 1);
    let orphan = report.interrupted[0].1.clone().unwrap();
    assert_eq!(orphan.pgid, 999_999);
    let run = runs.get("r3").unwrap();
    assert_eq!(run.status(), RunStatus::Failed);
    let end = run.end_payload().unwrap();
    assert_eq!(end.failure_category, Some(FailureCategory::DaemonRestart));

    let mut sub = run.subscribe(0);
    let mut events = Vec::new();
    while let Some(ev) = sub.next().await {
        events.push((ev.id, ev.event.clone()));
    }
    let names: Vec<&str> = events.iter().map(|(_, e)| e.as_str()).collect();
    assert_eq!(names.first(), Some(&sse::START));
    assert_eq!(&names[names.len() - 2..], [sse::ERROR, sse::END]);
    let ids: Vec<u64> = events.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, (1..=13).collect::<Vec<_>>());

    // The clientRequestId index survives the restart.
    let mut again = meta("other");
    again.client_request_id = Some("req-1".to_owned());
    let (same, reused) = runs.create_or_reuse(again).unwrap();
    assert!(reused);
    assert_eq!(same.id(), "r3");

    // A second restart does not end it again.
    drop(runs);
    let (_, report) = Runs::load(tmp.path()).unwrap();
    assert!(report.interrupted.is_empty());
}

#[tokio::test]
async fn client_request_id_with_other_request_conflicts() {
    let tmp = tempfile::tempdir().unwrap();
    let runs = Runs::new(tmp.path());
    let mut a = meta("a");
    a.client_request_id = Some("k".to_owned());
    a.request_hash = Some("h1".to_owned());
    runs.create_or_reuse(a).unwrap();
    let mut b = meta("b");
    b.client_request_id = Some("k".to_owned());
    b.request_hash = Some("h2".to_owned());
    assert!(matches!(
        runs.create_or_reuse(b),
        Err(od_runs::RunsError::IdempotencyConflict)
    ));
}

#[tokio::test]
async fn nothing_follows_end() {
    let tmp = tempfile::tempdir().unwrap();
    let runs = Runs::new(tmp.path());
    let (run, _) = runs.create_or_reuse(meta("e")).unwrap();
    run.finish(end(RunStatus::Canceled));
    assert!(run.finish(end(RunStatus::Succeeded)).is_none());
    assert!(run.emit(sse::AGENT, json!({})).is_none());
    assert_eq!(run.status(), RunStatus::Canceled);
}

#[test]
fn a_run_saved_with_the_whole_message_lists_only_its_first_line() {
    let tmp = tempfile::tempdir().unwrap();
    let asked = "\nA tea shop landing page\nWarm colours, a menu, opening hours.";
    {
        let runs = Runs::new(tmp.path());
        let mut m = meta("old");
        m.prompt = Some(asked.to_owned());
        let (run, _) = runs.create_or_reuse(m).unwrap();
        assert_eq!(
            run.info().prompt.as_deref(),
            Some("A tea shop landing page")
        );
        run.finish(end(RunStatus::Succeeded));
    }
    // A daemon from before kept the whole message in state.json.
    let state = tmp.path().join("old/state.json");
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    v["prompt"] = json!(asked);
    std::fs::write(&state, serde_json::to_vec(&v).unwrap()).unwrap();
    let (runs, _) = Runs::load(tmp.path()).unwrap();
    let run = runs.get("old").unwrap();
    assert_eq!(
        run.info().prompt.as_deref(),
        Some("A tea shop landing page")
    );
    assert_eq!(
        run.meta().prompt.as_deref(),
        Some("A tea shop landing page")
    );
}

/// Writes run `id` with three events and, when `finished`, an `end`; the
/// log is flushed as at a crash or a clean stop.
fn saved_run(root: &std::path::Path, id: &str, finished: bool) -> std::path::PathBuf {
    let runs = Runs::new(root);
    let (run, _) = runs.create_or_reuse(meta(id)).unwrap();
    run.emit(sse::START, json!({"runId": id}));
    for i in 0..2 {
        run.emit(
            sse::AGENT,
            json!({"type": "text_delta", "delta": i.to_string()}),
        );
    }
    if finished {
        run.finish(end(RunStatus::Succeeded));
    } else {
        std::thread::sleep(od_runs::FLUSH_INTERVAL);
        run.flush_if_due();
    }
    root.join(id).join("events.jsonl")
}

fn append(path: &std::path::Path, text: &str) {
    use std::io::Write as _;
    std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

/// Start-up with a long history: a finished run's id comes from its
/// `state.json`, its log is not read (a line after `end`, which no daemon
/// writes, shows whether it was).
#[tokio::test]
async fn a_finished_runs_log_is_not_read_at_start_up() {
    let tmp = tempfile::tempdir().unwrap();
    let log = saved_run(tmp.path(), "done", true);
    append(&log, "{\"id\":999,\"event\":\"agent\",\"data\":{}}\n");
    let (runs, report) = Runs::load(tmp.path()).unwrap();
    assert!(report.interrupted.is_empty());
    let run = runs.get("done").unwrap();
    assert_eq!(run.status(), RunStatus::Succeeded);
    assert_eq!(run.info().last_event_id, 4);
    assert_eq!(drain_ids(&run, 0).await, [1, 2, 3, 4]);
}

/// A finished run whose log ends in a cut line gets the line ended; its
/// events stay as they were.
#[tokio::test]
async fn a_finished_run_with_a_torn_last_line_gets_it_ended() {
    let tmp = tempfile::tempdir().unwrap();
    let log = saved_run(tmp.path(), "torn", true);
    append(&log, "{\"id\":5,\"ev");
    let (runs, _) = Runs::load(tmp.path()).unwrap();
    let bytes = std::fs::read(&log).unwrap();
    assert!(bytes.ends_with(b"{\"id\":5,\"ev\n"), "{bytes:?}");
    let run = runs.get("torn").unwrap();
    assert_eq!(run.info().last_event_id, 4);
    assert_eq!(drain_ids(&run, 0).await, [1, 2, 3, 4]);
    // Ended once: a second start-up adds nothing.
    drop(runs);
    Runs::load(tmp.path()).unwrap();
    assert_eq!(std::fs::read(&log).unwrap(), bytes);
}

/// A finished run with an empty log, or none, loads as it is.
#[tokio::test]
async fn a_finished_run_with_no_log_loads() {
    let tmp = tempfile::tempdir().unwrap();
    let log = saved_run(tmp.path(), "empty", true);
    std::fs::write(&log, b"").unwrap();
    saved_run(tmp.path(), "none", true);
    std::fs::remove_file(tmp.path().join("none").join("events.jsonl")).unwrap();
    let (runs, report) = Runs::load(tmp.path()).unwrap();
    assert_eq!(report.loaded, 2);
    assert_eq!(std::fs::read(&log).unwrap(), b"");
    assert_eq!(runs.get("none").unwrap().info().last_event_id, 4);
}

/// A run still running at a crash, its last line cut: the log is still
/// read whole, the line ended, and `error` + `end` follow its last id.
#[tokio::test]
async fn a_running_run_with_a_torn_last_line_is_read_whole_and_ended() {
    let tmp = tempfile::tempdir().unwrap();
    let log = saved_run(tmp.path(), "live", false);
    // A full line past `state.json`'s id (written on `start` only), then a cut one.
    append(
        &log,
        "{\"id\":4,\"event\":\"agent\",\"data\":{}}\n{\"id\":5,\"ev",
    );
    let (runs, report) = Runs::load(tmp.path()).unwrap();
    assert_eq!(report.interrupted.len(), 1);
    let run = runs.get("live").unwrap();
    assert_eq!(run.status(), RunStatus::Failed);
    assert_eq!(drain_ids(&run, 0).await, [1, 2, 3, 4, 5, 6]);
}

/// Turns a finished run's `state.json` back to what the daemon left when it
/// stopped after flushing `end` but before writing the state: `running`.
fn unsave_end(root: &std::path::Path, id: &str, status: &str) {
    let state = root.join(id).join("state.json");
    let text = std::fs::read_to_string(&state).unwrap();
    let needle = format!("\"status\": \"{status}\"");
    assert!(text.contains(&needle), "setup: {text}");
    std::fs::write(&state, text.replacen(&needle, "\"status\": \"running\"", 1)).unwrap();
}

fn end_lines(root: &std::path::Path, id: &str) -> usize {
    std::fs::read_to_string(root.join(id).join("events.jsonl"))
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str::<od_runs::RunEvent>(l).ok())
        .filter(|ev| ev.event == sse::END)
        .count()
}

/// A crash after `end` reached `events.jsonl` but before `state.json` was
/// rewritten (`Run::emit`: flush, then `write_state`) does not turn a
/// finished run into a failed one with a second `end`; whatever it ended
/// as, it stays, and the next start-up reads it from `state.json`.
#[tokio::test]
async fn a_run_ended_on_disk_stays_ended_after_restart() {
    for (status, name) in [
        (RunStatus::Succeeded, "succeeded"),
        (RunStatus::Failed, "failed"),
        (RunStatus::Canceled, "canceled"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let runs = Runs::new(tmp.path());
        let (run, _) = runs.create_or_reuse(meta("x")).unwrap();
        run.emit(sse::START, json!({"runId": "x"}));
        let mut end = end(status);
        end.terminal_at = 1_234;
        run.finish(end.clone());
        drop((run, runs));
        unsave_end(tmp.path(), "x", name);
        let (runs, report) = Runs::load(tmp.path()).unwrap();
        let run = runs.get("x").unwrap();
        assert_eq!(
            (
                report.interrupted.len(),
                &report.ended_on_disk[..],
                run.status()
            ),
            (0, &["x".to_owned()][..], status),
            "{name}"
        );
        assert_eq!(run.end_payload(), Some(end), "{name}");
        assert_eq!(run.info().ended_at, Some(1_234), "{name}");
        assert_eq!(run.info().last_event_id, 2, "{name}");
        assert_eq!(drain_ids(&run, 0).await, [1, 2], "{name}");
        assert_eq!(end_lines(tmp.path(), "x"), 1, "{name}");
        // `state.json` now says it: a second start-up reads no log.
        drop(runs);
        let (runs, report) = Runs::load(tmp.path()).unwrap();
        assert!(report.ended_on_disk.is_empty(), "{name}");
        assert_eq!(runs.get("x").unwrap().status(), status, "{name}");
        assert_eq!(end_lines(tmp.path(), "x"), 1, "{name}");
    }
}

/// The audit's case (finding C2): the run of [`saved_run`] ended on disk.
#[tokio::test]
async fn audit_a_run_ended_on_disk_stays_ended_after_restart() {
    let tmp = tempfile::tempdir().unwrap();
    saved_run(tmp.path(), "x", true);
    unsave_end(tmp.path(), "x", "succeeded");
    let (runs, report) = Runs::load(tmp.path()).unwrap();
    let run = runs.get("x").unwrap();
    assert_eq!(
        (
            report.interrupted.len(),
            run.status(),
            end_lines(tmp.path(), "x")
        ),
        (0, RunStatus::Succeeded, 1)
    );
}

/// An `end` cut mid-line is no end: the run was still in flight, so it
/// ends failed as a daemon restart, with exactly one whole `end`.
#[tokio::test]
async fn a_torn_end_line_is_no_end() {
    let tmp = tempfile::tempdir().unwrap();
    let log = saved_run(tmp.path(), "torn", false);
    append(&log, "{\"id\":4,\"event\":\"end\",\"data\":{\"stat");
    let (runs, report) = Runs::load(tmp.path()).unwrap();
    assert_eq!(report.interrupted.len(), 1);
    assert!(report.ended_on_disk.is_empty());
    let run = runs.get("torn").unwrap();
    assert_eq!(run.status(), RunStatus::Failed);
    assert_eq!(
        run.end_payload().unwrap().failure_category,
        Some(FailureCategory::DaemonRestart)
    );
    assert_eq!(end_lines(tmp.path(), "torn"), 1);
}

/// An `end` whose data is not an end payload ends the run failed, as
/// `emit` does live, and adds nothing to the log.
#[tokio::test]
async fn an_end_on_disk_that_cannot_be_read_ends_the_run_failed() {
    let tmp = tempfile::tempdir().unwrap();
    let log = saved_run(tmp.path(), "odd", false);
    append(&log, "{\"id\":4,\"event\":\"end\",\"data\":{\"what\":1}}\n");
    let (runs, report) = Runs::load(tmp.path()).unwrap();
    assert!(report.interrupted.is_empty());
    assert_eq!(report.ended_on_disk, ["odd"]);
    let run = runs.get("odd").unwrap();
    assert_eq!(run.status(), RunStatus::Failed);
    assert_eq!(run.end_payload(), None);
    assert!(run.info().ended_at.is_some());
    assert_eq!(drain_ids(&run, 0).await, [1, 2, 3, 4]);
}

/// A run ended on disk is not interrupted: its recorded process group is
/// not handed back for reaping (the engine released it before `end`).
#[tokio::test]
async fn a_run_ended_on_disk_hands_back_no_process_group() {
    let tmp = tempfile::tempdir().unwrap();
    saved_run(tmp.path(), "pg", true);
    let state = tmp.path().join("pg").join("state.json");
    let text = std::fs::read_to_string(&state).unwrap();
    assert!(text.contains("\"pgid\": null"), "setup: {text}");
    std::fs::write(&state, text.replacen("\"pgid\": null", "\"pgid\": 4242", 1)).unwrap();
    unsave_end(tmp.path(), "pg", "succeeded");
    let (runs, report) = Runs::load(tmp.path()).unwrap();
    assert!(report.interrupted.is_empty());
    assert_eq!(report.ended_on_disk, ["pg"]);
    assert_eq!(runs.get("pg").unwrap().status(), RunStatus::Succeeded);
    assert!(!std::fs::read_to_string(&state).unwrap().contains("4242"));
}
