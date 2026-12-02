//! The property every atomic write of the workspace holds: a file written
//! over is read, and found after the writer is killed, as the old bytes or
//! the new bytes, whole.
//!
//! Writers checked: `od-fs` `nofollow::replace_file` and
//! `nofollow::replace_private_file` (every app file outside a project:
//! app config, media and MCP configs, an agent's MCP config, a live
//! artifact, a staged prompt), `od-store` `files::write_atomic` (a
//! project's files, through descriptors opened from the project folder).
//!
//! A crate checks its own (private) function from its `mod tests`:
//!
//! ```ignore
//! #[test]
//! fn write_atomic_writes_when_asked() {
//!     od_testkit::atomic::child(write_atomic);
//! }
//!
//! #[test]
//! fn write_atomic_is_found_whole() {
//!     od_testkit::atomic::check(module_path!(), "write_atomic_writes_when_asked", 16, write_atomic)
//!         .unwrap_or_else(|e| panic!("{e}"));
//! }
//! ```
//!
//! The first test does nothing unless [`CHILD`] is set: [`check`] runs it
//! (the test binary again, that one test) as the writer it kills.

use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The folder a [`child`] writes in: `a`, `b` the two contents, `target`
/// the file written over, `started` made once it writes.
pub const CHILD: &str = "OD_ATOMIC_CHILD";

/// Two contents of 64 KiB to 2 MiB, each one byte repeated (`a`, `b`): a
/// read cut short or mixed is neither.
fn contents() -> impl Strategy<Value = (Vec<u8>, Vec<u8>)> {
    (1_usize << 16..2 << 20, 1_usize << 16..2 << 20)
        .prop_map(|(n, m)| (vec![b'a'; n], vec![b'b'; m]))
}

/// What `read` is: `a`, `b`, or how it is neither.
fn whole(read: &[u8], a: &[u8], b: &[u8]) -> Result<(), String> {
    if read == a || read == b {
        return Ok(());
    }
    let mixed = read.contains(&b'a') && read.contains(&b'b');
    Err(format!(
        "found {} bytes{}, wrote {} or {}",
        read.len(),
        if mixed {
            ", the old and the new mixed"
        } else {
            ""
        },
        a.len(),
        b.len()
    ))
}

/// The writer [`check`] kills, when [`CHILD`] names its folder: writes
/// `b` and `a` over `target` in turn until killed (an error ends the
/// process with code 2). Without [`CHILD`] it returns at once.
pub fn child(write: impl Fn(&Path, &[u8]) -> std::io::Result<()>) {
    let Some(dir) = std::env::var_os(CHILD) else {
        return;
    };
    let dir = Path::new(&dir);
    let run = || -> std::io::Result<()> {
        let (a, b) = (std::fs::read(dir.join("a"))?, std::fs::read(dir.join("b"))?);
        let target = dir.join("target");
        write(&target, &b)?;
        std::fs::write(dir.join("started"), b"")?;
        loop {
            write(&target, &a)?;
            write(&target, &b)?;
        }
    };
    if let Err(e) = run() {
        eprintln!("atomic child: {e}");
        std::process::exit(2);
    }
}

/// Every read of `target` while `write` puts `a` and `b` over it in turn
/// (`rounds` writes) is one of them, whole.
fn read_while_written(
    target: &Path,
    a: &[u8],
    b: &[u8],
    rounds: usize,
    write: &(impl Fn(&Path, &[u8]) -> std::io::Result<()> + Sync),
) -> Result<(), String> {
    write(target, a).map_err(|e| format!("first write: {e}"))?;
    let done = AtomicBool::new(false);
    let reads = AtomicUsize::new(0);
    std::thread::scope(|s| {
        let reader = s.spawn(|| -> Result<(), String> {
            while !done.load(Ordering::Acquire) {
                match std::fs::read(target) {
                    Ok(read) => whole(&read, a, b).map_err(|e| format!("a read: {e}"))?,
                    // Windows: opened while a rename replaced it; read again.
                    Err(e) if e.kind() == ErrorKind::PermissionDenied => {}
                    Err(e) => return Err(format!("a read: {e}")),
                }
                reads.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        });
        let wrote = (0..rounds).try_for_each(|i| {
            let bytes = if i % 2 == 0 { b } else { a };
            write(target, bytes).map_err(|e| format!("write {i}: {e}"))
        });
        done.store(true, Ordering::Release);
        let read = reader
            .join()
            .unwrap_or_else(|_| Err("the reader panicked".to_owned()));
        wrote.and(read)
    })
}

/// `target` after the test binary's test `child_test` (one that calls
/// [`child`]), writing over it in a loop, is killed `delay` after it
/// started: `a` or `b`, whole.
fn killed_while_writing(
    child_test: &str,
    dir: &Path,
    a: &[u8],
    b: &[u8],
    delay: Duration,
) -> Result<(), String> {
    fn io(what: &str) -> impl Fn(std::io::Error) -> String + '_ {
        move |e| format!("{what}: {e}")
    }
    std::fs::write(dir.join("a"), a).map_err(io("a"))?;
    std::fs::write(dir.join("b"), b).map_err(io("b"))?;
    let exe = std::env::current_exe().map_err(io("the test binary"))?;
    let mut writer = std::process::Command::new(exe)
        .args([child_test, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, dir)
        .stdout(std::process::Stdio::null())
        .spawn()
        .map_err(io("the writer"))?;
    let until = Instant::now() + Duration::from_secs(60);
    while std::fs::symlink_metadata(dir.join("started")).is_err() {
        if Instant::now() > until || writer.try_wait().map_err(io("wait"))?.is_some() {
            let _ = writer.kill();
            let _ = writer.wait();
            return Err(format!("{child_test} never started writing"));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(delay);
    let running = writer.try_wait().map_err(io("wait"))?.is_none();
    writer.kill().map_err(io("kill"))?;
    writer.wait().map_err(io("wait"))?;
    if !running {
        return Err(format!("{child_test} stopped before it was killed"));
    }
    let found = std::fs::read(dir.join("target")).map_err(io("the target"))?;
    whole(&found, a, b).map_err(|e| format!("killed after {delay:?}: {e}"))
}

/// The property of `write` (`path`, `bytes`: put `bytes` at `path`), for
/// `cases` cases (`PROPTEST_CASES` asks for another number): written over
/// while a thread reads it, the file is read whole every time; its writer
/// killed at a random moment, it is found whole. `child` is the test in
/// `module` (its `module_path!()`) that calls [`child`] with the same
/// `write`.
///
/// # Errors
/// The first case that failed, shrunk, and how.
pub fn check(
    module: &str,
    child: &str,
    cases: u32,
    write: impl Fn(&Path, &[u8]) -> std::io::Result<()> + Sync,
) -> Result<(), String> {
    // The test binary names a test by its path in the crate.
    let in_crate = module.split_once("::").map_or("", |(_, m)| m);
    let child_test = &format!("{in_crate}::{child}");
    let mut runner = TestRunner::new(crate::config_cases(cases));
    let case = (contents(), 0_u64..40);
    runner
        .run(&case, |((a, b), delay)| {
            let tmp = tempfile::tempdir().map_err(|e| TestCaseError::fail(e.to_string()))?;
            let target = tmp.path().join("read");
            read_while_written(&target, &a, &b, 6, &write).map_err(TestCaseError::fail)?;
            killed_while_writing(child_test, tmp.path(), &a, &b, Duration::from_millis(delay))
                .map_err(TestCaseError::fail)?;
            Ok(())
        })
        .map_err(|e| e.to_string())
}
