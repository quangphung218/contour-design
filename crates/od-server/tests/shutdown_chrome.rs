//! SIGTERM stops the daemon and the browser it keeps running between
//! exports with it, while the daemon's state still lives (the desktop app
//! exits the process without dropping it, so nothing but the shutdown ends
//! that browser). Alone in its binary: it signals itself.
//!
//! Needs Chrome like od-render-cdp's tests; `OD_SKIP_CHROME_TESTS=1` skips it.

#![cfg(unix)]
#![allow(clippy::unwrap_used)] // tests fail loudly by design

mod common;

use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

/// Whether process `pid` is there. Not through `ps`: it is setuid root on
/// macOS and cannot run inside `sandbox-exec` (the pre-merge check). The
/// browser is our child, and closing it `wait`s for it, so it does not
/// linger unreaped.
fn runs(pid: &str) -> bool {
    let pid = nix::unistd::Pid::from_raw(pid.parse().unwrap());
    !matches!(
        nix::sys::signal::kill(pid, None),
        Err(nix::errno::Errno::ESRCH)
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sigterm_ends_the_browser_kept_between_exports() {
    if std::env::var("OD_SKIP_CHROME_TESTS").as_deref() == Ok("1") {
        return eprintln!("OD_SKIP_CHROME_TESTS=1: skipping browser exports");
    }
    let chrome = od_render_cdp::find_chrome().expect("Chrome/Edge/Chromium is required");
    let tmp = tempfile::tempdir().unwrap();
    // `exec` keeps the pid: the one written is the browser's own.
    let starts = tmp.path().join("starts");
    let wrapper = tmp.path().join("chrome-with-pid");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\necho $$ >> '{}'\nexec '{}' \"$@\"\n",
            starts.display(),
            chrome.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut state = common::state_in(tmp.path());
    let renderer = od_render_cdp::CdpRenderer::with_executable(&wrapper);
    state.platform.renderer = if od_render_cdp::chrome_sandbox_works(&chrome) {
        renderer
    } else {
        renderer.without_chrome_sandbox()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let stop = od_server::shutdown_signal().unwrap();
    let served = tokio::spawn(od_server::serve_until(listener, state.clone(), stop));

    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let project: Value = http
        .post(format!("{base}/api/projects"))
        .json(&json!({"name": "Warm"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = project["project"]["id"].as_str().unwrap().to_owned();
    state
        .store
        .write_file(&id, "page.html", b"<!doctype html><h1>Hi</h1>", true, None)
        .unwrap();
    let pdf = http
        .post(format!("{base}/api/projects/{id}/export/pdf"))
        .json(&json!({"fileName": "page.html"}))
        .send()
        .await
        .unwrap();
    assert!(pdf.status().is_success(), "{}", pdf.text().await.unwrap());
    let pids = std::fs::read_to_string(&starts).unwrap();
    let pids: Vec<&str> = pids.split_whitespace().collect();
    let [pid] = pids[..] else { panic!("{pids:?}") };
    assert!(runs(pid), "the browser was not kept running");

    nix::sys::signal::kill(nix::unistd::Pid::this(), nix::sys::signal::Signal::SIGTERM).unwrap();
    let _stopped = tokio::time::timeout(Duration::from_secs(30), served)
        .await
        .expect("the daemon did not stop")
        .unwrap()
        .unwrap();
    // The shutdown waited for it; a helper may still be on its way out.
    let until = Instant::now() + Duration::from_secs(3);
    while runs(pid) && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let ran_on = runs(pid);
    if ran_on {
        let _ = std::process::Command::new("kill")
            .args(["-9", pid])
            .status();
    }
    assert!(!ran_on, "the browser outlived the daemon");
    drop(state);
}
