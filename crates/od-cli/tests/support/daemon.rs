//! The real `od` daemon as a child process, for the tests that drive it
//! through the CLI. A test daemon started with `--port 0` binds a port of
//! its own and then writes its URL to `<data>/daemon.lock`. Reading the URL
//! from there means the test talks to its own daemon: picking a free port
//! first and passing it in leaves a gap in which another test's daemon can
//! take that port.

#![allow(dead_code)] // each test binary uses a subset

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const OD: &str = env!("CARGO_BIN_EXE_od");

/// A daemon this test started; killed when dropped.
pub struct Daemon {
    pub child: Child,
    pub url: String,
    /// `OD_DATA_DIR`: `<tmp>/data`.
    pub data: PathBuf,
    pub tmp: tempfile::TempDir,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts `od args…` in a new temp folder (`OD_DATA_DIR=<tmp>/data`,
/// `OD_RESOURCE_ROOT=<tmp>/resources`, `RUST_LOG=warn`, no output), with
/// `configure(cmd, tmp)` run last to add what the test needs. The daemon
/// is ready once `ready` says so. A try whose daemon exits first, writes
/// no URL or is not ready within 20 s is dropped and another one made, up
/// to `tries`.
pub fn start(
    tries: usize,
    args: &[&str],
    configure: impl Fn(&mut Command, &Path),
    ready: impl Fn(&Daemon) -> bool,
) -> Daemon {
    for _ in 0..tries {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let mut cmd = Command::new(OD);
        cmd.args(args)
            .env("OD_DATA_DIR", &data)
            .env("OD_RESOURCE_ROOT", tmp.path().join("resources"))
            .env("RUST_LOG", "warn")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure(&mut cmd, tmp.path());
        let mut child = cmd.spawn().unwrap();
        let Some(url) = lock_url(&data, &mut child) else {
            let _ = child.kill();
            let _ = child.wait();
            continue;
        };
        let mut d = Daemon {
            child,
            url,
            data,
            tmp,
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if ready(&d) {
                return d;
            }
            if d.child.try_wait().unwrap().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    panic!("daemon did not start after {tries} tries");
}

/// `dir` first on this process's `PATH`.
pub fn path_with(dir: &Path) -> std::ffi::OsString {
    let mut parts = vec![dir.to_path_buf()];
    parts.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(parts).unwrap()
}

/// The URL the daemon recorded in `<data>/daemon.lock`, once it is there;
/// `None` when the daemon exits first or nothing appears within 20 s.
fn lock_url(data: &Path, child: &mut Child) -> Option<String> {
    let lock = data.join("daemon.lock");
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Ok(url) = std::fs::read_to_string(&lock) {
            let url = url.trim();
            if url.starts_with("http://") {
                return Some(url.to_owned());
            }
        }
        if child.try_wait().unwrap().is_some() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}
