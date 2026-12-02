//! SIGTERM while a project is being duplicated (#439): the daemon stops at
//! once instead of holding the process and `daemon.lock` until the copy
//! ends, and the copy leaves nothing behind. Alone in its binary: it
//! signals itself.

#![cfg(unix)]
#![allow(clippy::unwrap_used)] // tests fail loudly by design

use od_server::{ServeOptions, serve};
use od_store::{DataDir, Store};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

async fn wait_for_url(data: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = std::fs::read_to_string(data.join("daemon.lock"))
            && text.contains("http://")
        {
            return text.trim().to_owned();
        }
        assert!(Instant::now() < deadline, "daemon never came up");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn copying(projects: &Path) -> bool {
    std::fs::read_dir(projects).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".copying-"))
    })
}

#[tokio::test]
async fn sigterm_during_a_copy_stops_at_once_and_leaves_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let daemon = tokio::spawn(serve(ServeOptions {
        host: "127.0.0.1".to_owned(),
        port: 0,
        data_dir: DataDir::new(&data),
        resource_root: tmp.path().join("no-content"),
        api_token: None,
        allowed_origins: Vec::new(),
        login_path: false,
    }));
    let base = wait_for_url(&data).await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let made: Value = http
        .post(format!("{base}/api/projects"))
        .json(&json!({"name": "Large"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = made["project"]["id"].as_str().unwrap().to_owned();
    // Many small files, as an agent writes them: the copy takes a while.
    let projects = data.join("projects");
    for d in 0..50 {
        let dir = projects.join(&id).join(format!("d{d}"));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..200 {
            std::fs::write(dir.join(format!("{f}.txt")), b"x").unwrap();
        }
    }
    let copy = {
        let http = http.clone();
        let url = format!("{base}/api/projects/{id}/duplicate");
        tokio::spawn(async move { http.post(url).json(&json!({})).send().await })
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while !copying(&projects) {
        assert!(
            Instant::now() < deadline,
            "the copy never started off the list"
        );
        assert!(!copy.is_finished(), "the copy ended before it was seen");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Off the list while it copies.
    let listed: Value = http
        .get(format!("{base}/api/projects"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed["projects"].as_array().unwrap().len(), 1);

    let signalled = Instant::now();
    nix::sys::signal::kill(nix::unistd::Pid::this(), nix::sys::signal::Signal::SIGTERM).unwrap();
    // The copy stops at its next file; before #439 it ran to its end
    // (~60 s for 10 000 files on a Mac).
    let stopped = tokio::time::timeout(Duration::from_secs(20), daemon).await;
    assert!(stopped.is_ok(), "the daemon waited for the copy");
    let took = signalled.elapsed();
    let answer = copy.await.unwrap();
    assert!(
        answer.as_ref().map_or(true, |r| !r.status().is_success()),
        "the copy was made anyway: {answer:?}"
    );
    assert!(!copying(&projects), "the copy's folder stayed");
    let store = Store::open(DataDir::new(&data)).unwrap();
    assert_eq!(store.list_projects().unwrap().len(), 1, "a copy was listed");
    assert_eq!(
        std::fs::read_dir(&projects).unwrap().count(),
        1,
        "only the original's folder"
    );
    eprintln!("stopped {took:?} after SIGTERM");
}
