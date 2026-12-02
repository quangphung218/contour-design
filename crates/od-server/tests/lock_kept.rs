//! One process writes one data dir: a daemon that stops lets go of
//! `daemon.lock` only once its runs ended. A run still writing when the
//! shutdown gives up keeps the lock until the process exits, so the next
//! daemon (the app restarted after Update now, the Windows installer's
//! launch) cannot open the store under it.

#![allow(clippy::unwrap_used)] // tests fail loudly by design

use crate::common;

use od_content::ContentRoots;
use od_runtime::EngineConfig;
use od_server::{AppState, DaemonLock, LockError, RunContext, serve_holding};
use od_store::{DataDir, Store};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

/// A state over `data` whose shutdown waits `limit` for the runs.
fn state(data: &Path, limit: Duration) -> AppState {
    let empty = data.with_file_name("no-content");
    common::assemble(
        Store::open(DataDir::new(data)).unwrap(),
        od_content::ContentStore::load(ContentRoots::bundled(&empty).with_user_root(data)),
        common::server_config(empty, vec![7456], None),
        Arc::new(
            RunContext::new(
                Arc::new(od_runs::Runs::new(data.join("runs"))),
                EngineConfig::from_env(),
            )
            .with_stop_limit(limit),
        ),
    )
}

/// Serves `state` on a loopback port, stops at once and returns when
/// [`serve_holding`] does, as `od daemon` on SIGTERM.
async fn serve_and_stop(state: AppState, lock: DaemonLock) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    tokio::time::timeout(
        Duration::from_secs(30),
        serve_holding(listener, state, lock, async {}),
    )
    .await
    .expect("the daemon stops past its limit")
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_still_writing_at_shutdown_keeps_the_data_folder_locked() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let lock = DaemonLock::acquire(&data).unwrap();
    let state = state(&data, Duration::from_millis(200));
    // A turn's finalize still writing the store when the limit passes: the
    // runtime's drop waits for it after `serve` returned (`od daemon`).
    let (finish, finished) = mpsc::channel::<()>();
    let writing = state.runs.tasks.spawn_blocking(move || {
        let _ = finished.recv();
    });
    serve_and_stop(state, lock).await;
    assert!(!writing.is_finished());
    let next = DaemonLock::acquire(&data);
    assert!(
        matches!(next, Err(LockError::Held { .. })),
        "a second daemon took the data folder while a run still writes it: {next:?}"
    );
    finish.send(()).unwrap();
    writing.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_whose_runs_ended_lets_go_at_once() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let lock = DaemonLock::acquire(&data).unwrap();
    let state = state(&data, Duration::from_secs(8));
    serve_and_stop(state, lock).await;
    DaemonLock::acquire(&data).expect("the next daemon takes the data folder");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_still_going_is_a_run_left_though_no_engine_run_is() {
    // A launch or finalize task the tracker holds is no engine run: the
    // wait running out, not `in_flight`, says what is left.
    let tmp = tempfile::tempdir().unwrap();
    let state = state(&tmp.path().join("data"), Duration::from_millis(200));
    let (finish, finished) = mpsc::channel::<()>();
    let writing = state.runs.tasks.spawn_blocking(move || {
        let _ = finished.recv();
    });
    assert_eq!(
        state.shutdown().await,
        od_server::Stopped::Left { in_flight: 0 }
    );
    finish.send(()).unwrap();
    writing.await.unwrap();
    assert_eq!(state.shutdown().await, od_server::Stopped::All);
}

/// The desktop's quit (`AppState::shutdown`, no SIGTERM) stops a copy in
/// progress and waits until it removed its folder, so the lock is let go
/// only after (#439).
#[tokio::test]
async fn a_quit_stops_a_copy_and_waits_for_it_to_clean_up() {
    let d = common::daemon().await;
    let store = Arc::clone(&d.state.store);
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let copy = std::thread::spawn(move || {
        let mut started = Some(started_tx);
        store.create_project_staged(
            od_contracts::CreateProjectRequest {
                name: "Copy".to_owned(),
                ..Default::default()
            },
            |root, _| {
                let mut names = od_store::files::StagedNames::default();
                let deadline = std::time::Instant::now() + Duration::from_secs(20);
                for i in 0.. {
                    store.keep_going()?;
                    assert!(std::time::Instant::now() < deadline, "never asked to stop");
                    od_store::files::write_file_staged(
                        root,
                        &mut names,
                        &format!("{i}.txt"),
                        b"x",
                        None,
                    )?;
                    if let Some(tx) = started.take() {
                        tx.send(()).unwrap();
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(())
            },
        )
    });
    started_rx.recv().unwrap();
    let stopped = tokio::time::timeout(Duration::from_secs(15), d.state.shutdown())
        .await
        .expect("the quit waited past its limit");
    assert_eq!(stopped, od_server::Stopped::All);
    assert!(!d.state.store.long_work_running(), "the copy still runs");
    let copying = std::fs::read_dir(d.data.join("projects"))
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with(".copying-"));
    assert!(!copying, "the copy's folder stayed");
    assert!(copy.join().unwrap().is_err());
}
