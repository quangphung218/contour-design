//! Property of the boundary of a user root (`od_fs::user_store`, class P2
//! of the fix history): over a root drawn at random (`od_testkit::tree`:
//! folders, files, FIFOs and links at any depth, out of the root, in a
//! loop, nowhere, the entry the user's own link), a run of 1 to 8
//! [`Guard`] calls on paths of that root (through its links too):
//!
//! - no call waits on a FIFO (each one done within 3 s);
//! - the folder outside keeps every byte and every mtime;
//! - a read finds what a reader that follows the entry and no link below
//!   it finds: a regular file as it is, nothing as [`Found::Missing`],
//!   anything else never as a file; no answer holds a byte from outside;
//! - a write lands exactly when every folder on its way is a folder (the
//!   entry may be the user's link) and its name is no folder, and is
//!   then read back; a remove, a new folder, go only where no link is on
//!   the way; removing an entry that links to the user's folder keeps it.
//!
//! `PROPTEST_CASES` cases (64 by default).

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_fs::nofollow::{ReadFile, Tree};
use od_fs::user_store::{Expect, Found, UserRoot};
use od_testkit::tree::{Planted, Seen, Way, entries, leaks, within};
use proptest::prelude::*;
use std::path::{Path, PathBuf};

/// A call, on the path of index `at` in [`Planted::paths`] (modulo).
#[derive(Debug, Clone, Copy)]
enum Op {
    Read(usize),
    Write(usize),
    Remove(usize),
    RemoveFile(usize),
    MakeDir(usize),
    PutCopy(usize),
    Restore(usize),
    Recover,
}

fn op() -> impl Strategy<Value = Op> {
    let at = || 0..64_usize;
    prop_oneof![
        4 => at().prop_map(Op::Read),
        4 => at().prop_map(Op::Write),
        1 => at().prop_map(Op::Remove),
        2 => at().prop_map(Op::RemoveFile),
        1 => at().prop_map(Op::MakeDir),
        1 => at().prop_map(Op::PutCopy),
        1 => at().prop_map(Op::Restore),
        1 => Just(Op::Recover),
    ]
}

/// What a call answered, as text for the leak check and the asserts.
#[derive(Debug)]
enum Answer {
    Read(Found),
    Done(std::io::Result<()>),
}

fn tree() -> Tree {
    Tree {
        dirs: vec![PathBuf::from("assets")],
        files: vec![
            (
                PathBuf::from("assets/a.css"),
                ReadFile {
                    bytes: b"put".to_vec(),
                    mode: 0o644,
                },
            ),
            (
                PathBuf::from("SKILL.md"),
                ReadFile {
                    bytes: b"put".to_vec(),
                    mode: 0o644,
                },
            ),
        ],
    }
}

fn entry_of(rel: &Path) -> PathBuf {
    rel.components().take(1).collect()
}

fn run(root: &UserRoot, op: Op, rel: &Path) -> Answer {
    if let Op::Recover = op {
        return Answer::Done(root.recover().map(drop));
    }
    let g = root.lock();
    let entry = entry_of(rel);
    let kept = Path::new(".previous").join(&entry);
    match op {
        Op::Read(_) => Answer::Read(g.read(rel)),
        Op::Write(_) => Answer::Done(g.write(rel, b"written", Expect::Any).map(drop).map_err(
            |e| match e {
                od_fs::user_store::WriteError::Io(e) => e,
                od_fs::user_store::WriteError::Stale => std::io::Error::other("stale"),
            },
        )),
        Op::Remove(_) => Answer::Done(g.remove(&entry)),
        Op::RemoveFile(_) => Answer::Done(g.remove_file(rel)),
        Op::MakeDir(_) => Answer::Done(g.make_dir(rel)),
        Op::PutCopy(_) => Answer::Done(g.put_copy(&entry, Some(&kept), &tree(), None)),
        Op::Restore(_) => Answer::Done(g.restore(&entry, &kept)),
        Op::Recover => unreachable!(),
    }
}

fn index(op: Op) -> usize {
    match op {
        Op::Read(i)
        | Op::Write(i)
        | Op::Remove(i)
        | Op::RemoveFile(i)
        | Op::MakeDir(i)
        | Op::PutCopy(i)
        | Op::Restore(i) => i,
        Op::Recover => 0,
    }
}

#[test]
fn no_guard_call_reaches_out_of_the_root_or_waits_on_a_fifo() {
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config_cases(64));
    let result = runner.run(
        &(entries(), prop::collection::vec(op(), 1..8)),
        |(entries, ops)| {
            let p = Planted::new(entries, "");
            let root = UserRoot::open(&p.root, 1 << 20);
            let paths = p.paths();
            let outside = p.outside_now();
            for op in ops {
                let rel = paths[index(op) % paths.len()].clone();
                let at = format!("{op:?} on {}", rel.display());
                let before = p.seen(&rel);
                let answer = {
                    let (root, rel) = (root.clone(), rel.clone());
                    within(3, move || run(&root, op, &rel))
                };
                let Some(answer) = answer else {
                    p.release_fifos();
                    panic!("{at}: still running after 3 s (waits on a FIFO)");
                };
                prop_assert_eq!(
                    &p.outside_now(),
                    &outside,
                    "{}: changed outside the root",
                    at
                );
                prop_assert!(
                    !leaks(&format!("{answer:?}")),
                    "{}: read outside: {:?}",
                    at,
                    answer
                );
                // Every folder on the way is one a writer goes through.
                let way = !matches!(before, Seen::Way(_));
                match (op, &answer) {
                    (Op::Read(_), Answer::Read(found)) => match (&before, found) {
                        (Seen::File(b), Found::File(r)) => prop_assert_eq!(b, &r.bytes, "{}", at),
                        (Seen::File(_), f) => prop_assert!(false, "{}: a file read as {:?}", at, f),
                        (Seen::Missing | Seen::Way(Way::Missing), f) => {
                            prop_assert!(
                                matches!(f, Found::Missing),
                                "{}: nothing read as {:?}",
                                at,
                                f
                            );
                        }
                        (s, Found::File(_)) => {
                            prop_assert!(false, "{}: {:?} read as a file", at, s)
                        }
                        _ => {}
                    },
                    (Op::Write(_), Answer::Done(r)) => {
                        let lands = way && before != Seen::Dir;
                        prop_assert_eq!(r.is_ok(), lands, "{}: {:?} (was {:?})", at, r, before);
                        if r.is_ok() {
                            prop_assert_eq!(
                                p.seen(&rel),
                                Seen::File(b"written".to_vec()),
                                "{}",
                                at
                            );
                        }
                    }
                    (Op::RemoveFile(_) | Op::MakeDir(_), Answer::Done(Ok(()))) => {
                        prop_assert!(way, "{}: done with {:?}", at, before);
                    }
                    (Op::Remove(_), Answer::Done(_)) => {
                        // A file below it may go (the entry's link is followed), the
                        // folder never.
                        prop_assert!(
                            p.own().join("assets").is_dir(),
                            "{}: removed the user's folder",
                            at
                        );
                    }
                    _ => {}
                }
            }
            Ok(())
        },
    );
    result.unwrap_or_else(|e| panic!("{e}"));
}
