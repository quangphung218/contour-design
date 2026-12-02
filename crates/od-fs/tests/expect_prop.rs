//! Property of `od_fs::user_store::Guard::write`'s compare (`Expect`):
//! over a random run of reads, writes, and an agent writing or removing
//! the file behind the store's back, a write lands exactly when what is
//! there is what it expects, and one refused (`Stale`) leaves every byte:
//!
//! - `Expect::Tag(t)`: the file is there and its content's tag is `t`; a
//!   tag read before an agent wrote the file is refused, unless the agent
//!   wrote the same bytes back (the tag is of the content, not a version);
//!   `Tag::UNREADABLE` matches a file there that cannot be read (too large);
//! - `Expect::Absent`: no file;
//! - `Expect::Any`: always.
//!
//! A write that lands returns the tag a read finds next.
//! `PROPTEST_CASES` cases (64 by default).

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_fs::user_store::{Expect, Found, Tag, UserRoot, WriteError};
use proptest::prelude::*;
use std::path::Path;

const LIMIT: u64 = 64;
const NAMES: [&str; 2] = ["SKILL.md", "notes.md"];

/// Contents, few so that a write puts back bytes seen before; the last is
/// past the root's limit (unreadable).
fn content(i: usize) -> Vec<u8> {
    match i {
        0 => Vec::new(),
        1 => b"one".to_vec(),
        2 => b"two".to_vec(),
        _ => vec![b'x'; usize::try_from(LIMIT).unwrap() + 1],
    }
}
const CONTENTS: usize = 4;

#[derive(Debug, Clone)]
enum Pick {
    Any,
    Absent,
    /// The `n`-th tag seen (modulo how many), any file, any time.
    Seen(usize),
    Unreadable,
}

#[derive(Debug, Clone)]
enum Op {
    Read(usize),
    Write(usize, usize, Pick),
    /// An agent writes the file, outside the store.
    AgentWrite(usize, usize),
    AgentRemove(usize),
}

fn pick() -> impl Strategy<Value = Pick> {
    prop_oneof![
        1 => Just(Pick::Any),
        2 => Just(Pick::Absent),
        6 => any::<usize>().prop_map(Pick::Seen),
        1 => Just(Pick::Unreadable),
    ]
}

fn op() -> impl Strategy<Value = Op> {
    let name = 0..NAMES.len();
    // Through the store, only what a form may send: never the large one.
    prop_oneof![
        3 => name.clone().prop_map(Op::Read),
        5 => (name.clone(), 0..CONTENTS - 1, pick()).prop_map(|(n, c, p)| Op::Write(n, c, p)),
        2 => (name.clone(), 0..CONTENTS).prop_map(|(n, c)| Op::AgentWrite(n, c)),
        1 => name.prop_map(Op::AgentRemove),
    ]
}

/// The file as it is on disk: its bytes, `None` when missing.
fn on_disk(root: &Path, name: &str) -> Option<Vec<u8>> {
    match std::fs::read(root.join(name)) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("{name}: {e}"),
    }
}

fn check(ops: &[Op]) -> Result<(), TestCaseError> {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("root");
    let root = UserRoot::open(&path, LIMIT);
    root.make_root().unwrap();
    // Every tag seen, with the content it stands for (`None`: unreadable).
    let mut seen: Vec<(Tag, Option<Vec<u8>>)> = Vec::new();
    let unreadable = |b: &[u8]| b.len() as u64 > LIMIT;
    for (i, op) in ops.iter().enumerate() {
        let at = format!("step {i}: {op:?}");
        match op {
            Op::Read(n) => {
                let now = on_disk(&path, NAMES[*n]);
                let found = root.lock().read(Path::new(NAMES[*n]));
                match (&found, &now) {
                    (Found::Missing, None) => {}
                    (Found::File(read), Some(b)) if !unreadable(b) => {
                        prop_assert_eq!(&read.bytes, b, "{}", at);
                    }
                    (Found::Unreadable(_), Some(b)) if unreadable(b) => {}
                    _ => return Err(TestCaseError::fail(format!("{at}: read {found:?}"))),
                }
                if let Expect::Tag(t) = found.expect() {
                    let stands_for = now.filter(|b| !unreadable(b));
                    seen.push((t, stands_for));
                }
            }
            Op::Write(n, c, p) => {
                let name = NAMES[*n];
                let before = on_disk(&path, name);
                let (expect, fits) = match p {
                    Pick::Any => (Expect::Any, true),
                    Pick::Absent => (Expect::Absent, before.is_none()),
                    Pick::Unreadable => (
                        Expect::Tag(Tag::parse(Tag::UNREADABLE)),
                        before.as_deref().is_some_and(unreadable),
                    ),
                    Pick::Seen(k) if seen.is_empty() => {
                        let _ = k;
                        (Expect::Absent, before.is_none())
                    }
                    Pick::Seen(k) => {
                        let (tag, stands_for) = seen[k % seen.len()].clone();
                        let fits = match (&stands_for, &before) {
                            (Some(b), Some(now)) => b == now,
                            (None, Some(now)) => unreadable(now),
                            (_, None) => false,
                        };
                        (Expect::Tag(tag), fits)
                    }
                };
                let bytes = content(*c);
                let done = root.lock().write(Path::new(name), &bytes, expect.clone());
                let now = on_disk(&path, name);
                match done {
                    Ok(tag) => {
                        prop_assert!(fits, "{}: {:?} wrote over {:?}", at, expect, before);
                        prop_assert_eq!(now.as_ref(), Some(&bytes), "{}", at);
                        let Found::File(read) = root.lock().read(Path::new(name)) else {
                            return Err(TestCaseError::fail(format!("{at}: not read back")));
                        };
                        prop_assert_eq!(
                            &read.tag,
                            &tag,
                            "{}: the tag returned is not the one read",
                            at
                        );
                        seen.push((tag, Some(bytes)));
                    }
                    Err(WriteError::Stale) => {
                        prop_assert!(!fits, "{}: {:?} refused over {:?}", at, expect, before);
                        prop_assert_eq!(now, before, "{}: refused, yet changed", at);
                    }
                    Err(WriteError::Io(e)) => {
                        return Err(TestCaseError::fail(format!("{at}: {e}")));
                    }
                }
            }
            Op::AgentWrite(n, c) => std::fs::write(path.join(NAMES[*n]), content(*c)).unwrap(),
            Op::AgentRemove(n) => match std::fs::remove_file(path.join(NAMES[*n])) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("{e}"),
                _ => {}
            },
        }
    }
    Ok(())
}

#[test]
fn a_write_lands_only_over_what_it_expects() {
    let config = od_testkit::config_cases(64);
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let result = runner.run(&prop::collection::vec(op(), 1..24), |ops| check(&ops));
    if let Err(e) = result {
        panic!("{e}");
    }
}
