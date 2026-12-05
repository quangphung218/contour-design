//! A mock agent's loop that waits on a file (`while [ ! -f go ]`,
//! `while :`) ends when the test that started it is gone
//! ([`crate::common::PARENT_ALIVE`]). A test killed (nextest's `terminate-after`,
//! Ctrl-C) runs no `Drop`, and its agent, in a process group of its own,
//! polled a folder nobody writes any more: 41 of them for 9 hours on
//! 04/12, load 20. A loop bounded by a count (`while [ $i -lt 60 ]`) or
//! by stdin (`while read`) ends by itself and is not checked.

use std::path::{Path, PathBuf};

/// The test sources that write mock agents.
const ROOTS: &[&str] = &[
    "crates/od-server/tests",
    "crates/od-cli/tests",
    "crates/od-runtime/tests",
    "crates/od-runtime/src",
    "apps/desktop/src",
];

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// A shell loop with no end of its own: `while :`, `while true`, or a
/// wait on a path (`[ ! -f …`, `[ ! -e …`, `[ ! -d …`, `until [ -f …`).
fn waits_for_good(line: &str) -> bool {
    let l = line.trim_start();
    let cond = l
        .strip_prefix("while ")
        .or_else(|| l.strip_prefix("until "))
        .map(str::trim_start);
    let Some(cond) = cond else {
        return false;
    };
    cond.starts_with(":;")
        || cond.starts_with(": ;")
        || cond.starts_with("true")
        || [
            "[ ! -f",
            "[ ! -e",
            "[ ! -d",
            "[ -f",
            "[ -e",
            "[ -d",
            "test ! -f",
            "test -f",
        ]
        .iter()
        .any(|p| cond.starts_with(p))
}

/// The loops found in `text`: (line number, line) of each that does not
/// check its parent on that line or the two after.
fn unchecked(text: &str) -> Vec<(usize, String)> {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .iter()
        .enumerate()
        .filter(|(_, l)| waits_for_good(l))
        .filter(|(i, _)| {
            !lines[*i..lines.len().min(i + 3)]
                .iter()
                .any(|l| l.contains("PARENT_ALIVE") || l.contains("$PPID"))
        })
        .map(|(i, l)| (i + 1, l.trim().to_owned()))
        .collect()
}

#[test]
fn every_mock_loop_that_waits_ends_with_its_test() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for root in ROOTS {
        rs_files(&repo.join(root), &mut files);
    }
    assert!(
        files.len() > 100,
        "the scan lost its input: {} files",
        files.len()
    );
    let mut found = 0;
    let mut bad = Vec::new();
    for file in &files {
        if file.ends_with("mock_loops.rs") {
            continue;
        }
        let text = std::fs::read_to_string(file).unwrap();
        found += text.lines().filter(|l| waits_for_good(l)).count();
        let rel = file
            .strip_prefix(&repo)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/");
        for (n, line) in unchecked(&text) {
            bad.push(format!("{rel}:{n}: {line}"));
        }
    }
    assert!(
        found >= 4,
        "the scan found {found} loops: it lost its input"
    );
    assert!(
        bad.is_empty(),
        "mock loops with no end once their test is gone (add `{{PARENT_ALIVE}};`):\n{}",
        bad.join("\n")
    );
}

/// The scan above is only as good as what it matches.
#[test]
fn the_scan_finds_every_form_of_an_endless_wait() {
    for (text, bad) in [
        ("while [ ! -f \"{gate}\" ]; do sleep 0.05; done", 1),
        ("  while :; do\n  c=1\n  sleep 1\ndone", 1),
        ("while true; do sleep 1; done", 1),
        ("until [ -f go ]; do sleep 1; done", 1),
        ("while [ ! -e x ]\ndo\n  sleep 1\ndone", 1),
        ("while [ ! -f go ]; do {PARENT_ALIVE}; sleep 0.05; done", 0),
        ("while :; do\n  {PARENT_ALIVE}\n  c=1", 0),
        (
            "while [ ! -f go ]; do kill -0 \"$PPID\" || exit 1; sleep 1; done",
            0,
        ),
        ("while [ $i -lt 60 ]; do sleep 0.1; done", 0),
        ("while IFS= read -r line; do :; done", 0),
        ("while let Some(x) = it.next() {", 0),
    ] {
        assert_eq!(unchecked(text).len(), bad, "{text}");
    }
}

/// [`crate::common::PARENT_ALIVE`] ends a loop once the process that started it is
/// killed: the loop's shell is the child of a shell killed with SIGKILL.
#[cfg(unix)]
#[test]
fn a_mock_loop_ends_once_its_parent_is_killed() {
    use crate::common::{PARENT_ALIVE, pid_alive};
    use std::time::{Duration, Instant};
    let tmp = tempfile::tempdir().unwrap();
    let pid_file = tmp.path().join("pid");
    let inner = format!(
        "echo $$ > '{pid}'; while [ ! -f '{go}' ]; do {PARENT_ALIVE}; sleep 0.05; done",
        pid = pid_file.display(),
        go = tmp.path().join("go").display()
    );
    let script = tmp.path().join("loop.sh");
    std::fs::write(&script, inner).unwrap();
    // The parent waits on the loop; killed, the loop is left to init.
    let mut parent = std::process::Command::new("sh")
        .args(["-c", "sh \"$0\" & wait"])
        .arg(&script)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let loop_pid = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "the loop never started");
        std::thread::sleep(Duration::from_millis(20));
    };
    // A failed check leaves no loop behind.
    struct Kill(u32);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = std::process::Command::new("kill")
                .args(["-9", &self.0.to_string()])
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    let _kill = Kill(loop_pid);
    assert!(pid_alive(loop_pid));
    parent.kill().unwrap();
    parent.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(loop_pid) {
        assert!(
            Instant::now() < deadline,
            "the loop {loop_pid} still runs after its parent was killed"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}
