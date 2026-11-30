#![allow(clippy::unwrap_used)] // tests fail loudly by design

use super::*;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// A `claude` that logs each start in `runs.log` beside it and prints
/// `version`.
fn mock(dir: &Path, version: &str) {
    let bin = dir.join("claude");
    let log = dir.join("runs.log");
    // Written aside then renamed, as an installer does: never a half file.
    let tmp = dir.join(".claude.tmp");
    std::fs::write(
        &tmp,
        format!(
            "#!/bin/sh\necho \"$1\" >> '{}'\necho '{version}'\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&tmp, bin).unwrap();
}

/// A `claude` that logs its start, then takes 300 ms to answer.
fn mock_slow(dir: &Path) {
    let bin = dir.join("claude");
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\necho \"$1\" >> '{}'\n/bin/sleep 0.3\necho 'mock 1.0'\n",
            dir.join("runs.log").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn starts(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("runs.log"))
        .map(|s| s.lines().count())
        .unwrap_or(0)
}

fn claude(agents: &[AgentInfo]) -> &AgentInfo {
    agents.iter().find(|a| a.id == "claude").unwrap()
}

fn no_env() -> Arc<Vec<(OsString, OsString)>> {
    Arc::new(Vec::new())
}

/// Same `PATH`, same binary: the second request starts no process.
#[tokio::test]
async fn an_unchanged_binary_is_not_probed_again() {
    let dir = tempfile::tempdir().unwrap();
    mock(dir.path(), "mock 1.0");
    let cache = AgentCache::default();
    let path = dir.path().as_os_str();
    let first = cache.detect_all(path, &no_env(), false).await;
    assert!(!first.cached);
    assert_eq!(claude(&first.agents).version.as_deref(), Some("mock 1.0"));
    let probed = starts(dir.path());
    assert!(probed >= 1, "{probed}");
    let again = cache.detect_all(path, &no_env(), false).await;
    assert!(again.cached);
    assert_eq!(starts(dir.path()), probed);
    assert_eq!(claude(&again.agents).version.as_deref(), Some("mock 1.0"));
    assert_eq!(
        again
            .agents
            .iter()
            .map(|a| a.id.clone())
            .collect::<Vec<_>>(),
        ALL.iter().map(|d| d.id.to_owned()).collect::<Vec<_>>(),
        "every agent, in order"
    );
}

/// An upgrade in place (another size and time): probed again.
#[tokio::test]
async fn a_binary_replaced_is_probed_again() {
    let dir = tempfile::tempdir().unwrap();
    mock(dir.path(), "mock 1.0");
    let cache = AgentCache::default();
    let path = dir.path().as_os_str();
    cache.detect_all(path, &no_env(), false).await;
    let probed = starts(dir.path());
    mock(dir.path(), "mock 2.0.1");
    let after = cache.detect_all(path, &no_env(), false).await;
    assert!(!after.cached);
    assert!(starts(dir.path()) > probed);
    assert_eq!(claude(&after.agents).version.as_deref(), Some("mock 2.0.1"));
}

/// Same size, only the time changed (an upgrade of one digit): probed again.
#[tokio::test]
async fn a_binary_touched_is_probed_again() {
    let dir = tempfile::tempdir().unwrap();
    mock(dir.path(), "mock 1.0");
    let cache = AgentCache::default();
    let path = dir.path().as_os_str();
    cache.detect_all(path, &no_env(), false).await;
    let probed = starts(dir.path());
    let bin = dir.path().join("claude");
    let earlier = SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&bin)
        .unwrap()
        .set_modified(earlier)
        .unwrap();
    let after = cache.detect_all(path, &no_env(), false).await;
    assert!(!after.cached);
    assert!(starts(dir.path()) > probed);
}

/// Installed after the first request, then removed: found, then not.
#[tokio::test]
async fn an_agent_installed_or_removed_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    let cache = AgentCache::default();
    let path = dir.path().as_os_str();
    let none = cache.detect_all(path, &no_env(), false).await;
    assert!(!claude(&none.agents).available);
    assert!(cache.detect_all(path, &no_env(), false).await.cached);
    mock(dir.path(), "mock 1.0");
    let found = cache.detect_all(path, &no_env(), false).await;
    assert!(!found.cached);
    assert!(claude(&found.agents).available);
    std::fs::remove_file(dir.path().join("claude")).unwrap();
    let gone = cache.detect_all(path, &no_env(), false).await;
    assert!(!gone.cached);
    assert!(!claude(&gone.agents).available);
}

/// Another `PATH` (a rescan): probed again on it, even for the same binary.
#[tokio::test]
async fn another_path_is_probed_again() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    mock(dir.path(), "mock 1.0");
    let cache = AgentCache::default();
    cache
        .detect_all(dir.path().as_os_str(), &no_env(), false)
        .await;
    let probed = starts(dir.path());
    let longer = std::env::join_paths([dir.path(), other.path()]).unwrap();
    let after = cache.detect_all(&longer, &no_env(), false).await;
    assert!(!after.cached);
    assert!(starts(dir.path()) > probed);
}

/// A link moved to another binary of the same size and time (npm's link
/// to `cli.js`): probed again.
#[tokio::test]
async fn a_link_moved_to_another_binary_is_probed_again() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    mock(&a, "mock 1.0");
    mock(&b, "mock 1.1");
    let at = SystemTime::now() - std::time::Duration::from_secs(60);
    for bin in [a.join("claude"), b.join("claude")] {
        std::fs::File::options()
            .write(true)
            .open(&bin)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }
    let on_path = dir.path().join("bin");
    std::fs::create_dir_all(&on_path).unwrap();
    std::os::unix::fs::symlink(a.join("claude"), on_path.join("claude")).unwrap();
    let cache = AgentCache::default();
    let path = on_path.as_os_str();
    cache.detect_all(path, &no_env(), false).await;
    std::fs::remove_file(on_path.join("claude")).unwrap();
    std::os::unix::fs::symlink(b.join("claude"), on_path.join("claude")).unwrap();
    let after = cache.detect_all(path, &no_env(), false).await;
    assert!(!after.cached);
    assert_eq!(claude(&after.agents).version.as_deref(), Some("mock 1.1"));
}

/// The refresh after a cached answer probes every agent again, and only
/// one runs at a time.
#[tokio::test]
async fn a_refresh_probes_again_one_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    mock(dir.path(), "mock 1.0");
    let cache = AgentCache::default();
    let path = dir.path().as_os_str();
    cache.detect_all(path, &no_env(), false).await;
    let probed = starts(dir.path());
    let fresh = cache.refresh_if_idle(path, &no_env(), false).await.unwrap();
    assert!(claude(&fresh).available);
    assert!(starts(dir.path()) > probed);
    let held = cache.gate.lock().await;
    assert!(
        cache
            .refresh_if_idle(path, &no_env(), false)
            .await
            .is_none()
    );
    drop(held);
}

/// A request that finds a key changed while a detection runs waits for it
/// and reads its result: the binary is probed once, not twice.
#[tokio::test]
async fn a_request_during_a_detection_waits_for_it() {
    let dir = tempfile::tempdir().unwrap();
    mock_slow(dir.path());
    let cache = Arc::new(AgentCache::default());
    let path = dir.path().as_os_str().to_owned();
    let warm = {
        let cache = Arc::clone(&cache);
        let path = path.clone();
        tokio::spawn(async move { cache.refresh(&path, &no_env(), false).await })
    };
    // Start-up's detection holds the gate before the request comes.
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while starts(dir.path()) == 0 {
        assert!(
            Instant::now() < deadline,
            "the first detection never started"
        );
        tokio::task::yield_now().await;
    }
    let asked = cache.detect_all(&path, &no_env(), false).await;
    warm.await.unwrap();
    // Just probed: not `cached`, so the handler does not start a 2nd probe.
    assert!(!asked.cached, "read the first detection's result as fresh");
    assert!(claude(&asked.agents).available);
    let once = starts(dir.path());
    AgentCache::default()
        .detect_all(&path, &no_env(), false)
        .await;
    assert_eq!(
        starts(dir.path()),
        2 * once,
        "one detection's worth of starts"
    );
}

/// A probe that began earlier never replaces one that began later (the
/// background refresh ending after the setup dialog's Detect).
#[test]
fn an_older_probe_never_replaces_a_newer_one() {
    let cache = AgentCache::default();
    let key = Key {
        path: OsString::from("/x"),
        bin: None,
        setup: None,
    };
    let info = |v: &str| AgentInfo {
        version: Some(v.to_owned()),
        ..crate::detect::unavailable(&crate::def::CLAUDE, None)
    };
    let early = Instant::now();
    let late = early + std::time::Duration::from_millis(5);
    cache.put(
        "claude",
        Entry {
            key: key.clone(),
            info: info("new"),
            started: late,
        },
    );
    cache.put(
        "claude",
        Entry {
            key: key.clone(),
            info: info("old"),
            started: early,
        },
    );
    assert_eq!(
        cache
            .hit(&crate::def::CLAUDE, &key)
            .unwrap()
            .version
            .as_deref(),
        Some("new")
    );
}

/// Another size at the same time (a copy that kept the time, `cp -p`):
/// probed again.
#[tokio::test]
async fn a_binary_of_another_size_is_probed_again() {
    let dir = tempfile::tempdir().unwrap();
    mock(dir.path(), "mock 1.0");
    let cache = AgentCache::default();
    let path = dir.path().as_os_str();
    cache.detect_all(path, &no_env(), false).await;
    let bin = dir.path().join("claude");
    let was = std::fs::metadata(&bin).unwrap().modified().unwrap();
    mock(dir.path(), "mock 1.0.1");
    std::fs::File::options()
        .write(true)
        .open(&bin)
        .unwrap()
        .set_modified(was)
        .unwrap();
    let after = cache.detect_all(path, &no_env(), false).await;
    assert!(!after.cached);
    assert_eq!(claude(&after.agents).version.as_deref(), Some("mock 1.0.1"));
}

/// DeepSeek Harness also needs its `open-design` profile: removed or set
/// up again with the binary as it was, it is probed again.
#[tokio::test]
async fn a_dsh_profile_removed_or_set_up_is_probed_again() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let bin = dir.path().join("dsh");
    std::fs::write(
        &bin,
        "#!/bin/sh\ncase \"$*\" in *--probe*) echo '{\"v\":1,\"type\":\"probe\",\"runtime\":\"open-design\",\"protocol_version\":1,\"plugin_version\":\"0.1.0\"}';; *) echo 'dsh 1.0';; esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let profile = home.path().join("profiles").join("open-design");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(profile.join("package.json"), "{}").unwrap();
    let env = Arc::new(vec![(
        OsString::from("DSH_HOME"),
        home.path().as_os_str().to_owned(),
    )]);
    let dsh = |agents: &[AgentInfo]| agents.iter().find(|a| a.id == DSH.id).unwrap().clone();
    let cache = AgentCache::default();
    let path = dir.path().as_os_str();
    let ready = cache.detect_all(path, &env, false).await;
    assert!(dsh(&ready.agents).available, "{:?}", dsh(&ready.agents));
    assert!(cache.detect_all(path, &env, false).await.cached);
    std::fs::remove_dir_all(home.path().join("profiles")).unwrap();
    let gone = cache.detect_all(path, &env, false).await;
    assert!(!gone.cached);
    assert!(dsh(&gone.agents).needs_setup);
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(profile.join("package.json"), "{}").unwrap();
    let again = cache.detect_all(path, &env, false).await;
    assert!(!again.cached);
    assert!(dsh(&again.agents).available);
}
