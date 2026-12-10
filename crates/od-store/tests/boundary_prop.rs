//! Property of the boundary of a project folder (`od_store::Store`, class
//! P2 of the fix history): over a project whose folder holds a tree drawn
//! at random (`od_testkit::tree`: folders, files, FIFOs and links at any
//! depth, out of the project, in a loop, nowhere), at times with its
//! history folder `.file-versions` a link out of it, a run of 1 to 8 file
//! calls (read, write, create, rename, delete, folder make, delete, move)
//! on paths of that tree, through its links too:
//!
//! - no call waits on a FIFO (each one done within 3 s);
//! - the folder outside keeps every byte and every mtime;
//! - no read answers a byte from outside (a read follows a link only
//!   inside the project);
//! - a call that fails leaves every file of the project as it was
//!   (refused first, then the disk changed: invariant 5);
//! - a page written or made while `.file-versions` is a link is refused,
//!   before it is written (invariant 3; 52a9122a).
//!
//! `PROPTEST_CASES` cases (64 by default).

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_contracts::CreateProjectRequest;
use od_store::{DataDir, Store};
use od_testkit::tree::{Link, Node, Planted, entries, leaks, snapshot, within};
use proptest::prelude::*;
use std::path::Path;
use std::sync::Arc;

/// A call, on the paths of index `a` (and `b`) in [`Planted::paths`].
#[derive(Debug, Clone, Copy)]
enum Op {
    Read(usize),
    Write(usize, bool),
    Create(usize, bool),
    Rename(usize, usize),
    Delete(usize),
    MakeFolder(usize),
    DeleteFolder(usize),
    MoveFolder(usize, usize),
}

fn op() -> impl Strategy<Value = Op> {
    let at = || 0..64_usize;
    prop_oneof![
        3 => at().prop_map(Op::Read),
        4 => (at(), any::<bool>()).prop_map(|(a, html)| Op::Write(a, html)),
        2 => (at(), any::<bool>()).prop_map(|(a, html)| Op::Create(a, html)),
        2 => (at(), at()).prop_map(|(a, b)| Op::Rename(a, b)),
        2 => at().prop_map(Op::Delete),
        1 => at().prop_map(Op::MakeFolder),
        1 => at().prop_map(Op::DeleteFolder),
        1 => (at(), at()).prop_map(|(a, b)| Op::MoveFolder(a, b)),
    ]
}

/// A page (it records a version) or a stylesheet, as the path asks.
fn name_of(rel: &Path, html: bool) -> String {
    let s = rel.to_string_lossy().into_owned();
    if html && !s.ends_with(".html") {
        format!("{s}.html")
    } else {
        s
    }
}

/// What a call answered, as text: its bytes too, for the leak check.
fn run(store: &Store, id: &str, op: Op, a: &str, b: &str) -> Result<String, String> {
    let e = |e: od_store::StoreError| e.to_string();
    match op {
        Op::Read(_) => store
            .read_file(id, a)
            .map(|(_, bytes)| String::from_utf8_lossy(&bytes).into_owned())
            .map_err(e),
        Op::Write(..) => store
            .write_file(id, a, b"<p>written</p>", true, None)
            .map(|f| format!("{f:?}"))
            .map_err(e),
        Op::Create(..) => store
            .create_file_exact(id, a, b"<p>created</p>")
            .map(|f| format!("{f:?}"))
            .map_err(e),
        Op::Rename(..) => store
            .rename_file(id, a, b)
            .map(|f| format!("{f:?}"))
            .map_err(e),
        Op::Delete(_) => store.delete_file(id, a).map(|()| String::new()).map_err(e),
        Op::MakeFolder(_) => store.create_folder(id, a).map_err(e),
        Op::DeleteFolder(_) => store.delete_folder(id, a).map_err(e),
        Op::MoveFolder(..) => store
            .move_folder(id, a, b)
            .map(|r| format!("{r:?}"))
            .map_err(e),
    }
}

/// Every file of the project but its histories, no link followed.
fn files_of(dir: &Path) -> Vec<(std::path::PathBuf, &'static str, Vec<u8>)> {
    snapshot(dir)
        .into_iter()
        .filter(|(p, ..)| !p.starts_with(".file-versions"))
        .map(|(p, kind, bytes, _)| (p, kind, bytes))
        .collect()
}

#[test]
fn no_file_call_reaches_out_of_the_project_or_waits_on_a_fifo() {
    let config = proptest::test_runner::Config {
        max_shrink_iters: 64,
        ..od_testkit::config_cases(64)
    };
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let result = runner.run(
        &(entries(), any::<bool>(), prop::collection::vec(op(), 1..8)),
        |(mut entries, linked_history, ops)| {
            if linked_history {
                entries.insert(".file-versions".to_owned(), Node::Link(Link::OutsideDir));
            }
            let mut made = None;
            let p = Planted::with_root(entries, |base| {
                let store = Store::open(DataDir::new(base.join("data"))).unwrap();
                let (project, _) = store
                    .create_project(CreateProjectRequest {
                        name: "p".into(),
                        ..CreateProjectRequest::default()
                    })
                    .unwrap();
                let dir = store.project_root(&project).unwrap().dir;
                made = Some((Arc::new(store), project.id));
                dir
            });
            let (store, id) = made.unwrap();
            let paths = p.paths();
            let outside = p.outside_now();
            for op in ops {
                let (a, b, html) = match op {
                    Op::Write(a, html) | Op::Create(a, html) => (a, a, html),
                    Op::Rename(a, b) | Op::MoveFolder(a, b) => (a, b, false),
                    Op::Read(a) | Op::Delete(a) | Op::MakeFolder(a) | Op::DeleteFolder(a) => {
                        (a, a, false)
                    }
                };
                let a = name_of(&paths[a % paths.len()], html);
                let b = name_of(&paths[b % paths.len()], false);
                let at = format!("{op:?} on {a} ({b})");
                let before = files_of(&p.root);
                let answer = {
                    let (store, id, a, b) = (store.clone(), id.clone(), a.clone(), b.clone());
                    within(3, move || run(&store, &id, op, &a, &b))
                };
                let Some(answer) = answer else {
                    p.release_fifos();
                    panic!("{at}: still running after 3 s (waits on a FIFO)");
                };
                prop_assert_eq!(
                    &p.outside_now(),
                    &outside,
                    "{}: changed outside the project",
                    at
                );
                prop_assert!(
                    !leaks(&format!("{answer:?}")),
                    "{}: read outside: {:?}",
                    at,
                    answer
                );
                // A page records a version: with the folder of all
                // histories a link, it is refused before it is written.
                if linked_history && matches!(op, Op::Write(_, true) | Op::Create(_, true)) {
                    prop_assert!(
                        answer.is_err(),
                        "{}: a page written with its history a link",
                        at
                    );
                }
                if answer.is_err() {
                    prop_assert_eq!(
                        files_of(&p.root),
                        before,
                        "{}: failed ({:?}) yet changed the project",
                        at,
                        answer
                    );
                }
            }
            Ok(())
        },
    );
    result.unwrap_or_else(|e| panic!("{e}"));
}

/// A turn's checkpoint over the same trees (#525): an agent's turn adds,
/// changes and deletes files at the top of the project, then the turn is
/// undone and redone. Taking the turn reads no FIFO and no link, and its
/// undo and redo never change the folder outside; with the old
/// `.checkpoints` (before #565) a link out of the project, nothing is read
/// or written through it and it stays a link.
#[test]
fn a_turns_checkpoint_never_reaches_out_of_the_project_or_waits_on_a_fifo() {
    let config = proptest::test_runner::Config {
        max_shrink_iters: 64,
        ..od_testkit::config_cases(48)
    };
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let result = runner.run(
        &(
            entries(),
            any::<bool>(),
            prop::collection::vec((0..64_usize, any::<bool>()), 1..6),
        ),
        |(mut entries, linked, changes)| {
            if linked {
                entries.insert(".checkpoints".to_owned(), Node::Link(Link::OutsideDir));
            }
            let mut made = None;
            let p = Planted::with_root(entries, |base| {
                let store = Store::open(DataDir::new(base.join("data"))).unwrap();
                let (project, _) = store
                    .create_project(CreateProjectRequest {
                        name: "p".into(),
                        ..CreateProjectRequest::default()
                    })
                    .unwrap();
                let conversation = store
                    .create_conversation(
                        &project.id,
                        od_contracts::CreateConversationRequest::default(),
                    )
                    .unwrap()
                    .id;
                store
                    .begin_turn(&od_store::NewTurn {
                        conversation_id: &conversation,
                        user_message_id: "u1",
                        assistant_message_id: "a1",
                        content: "go",
                        prepared_message: None,
                        attachments: &[],
                        agent_id: "claude",
                        run_id: "run1",
                        skills: &[],
                    })
                    .unwrap();
                let dir = store.project_root(&project).unwrap().dir;
                made = Some((Arc::new(store), project.id));
                dir
            });
            let (store, id) = made.unwrap();
            let outside = p.outside_now();
            let step = |what: &str, f: Box<dyn FnOnce() -> String + Send>| {
                let Some(answer) = within(3, f) else {
                    p.release_fifos();
                    panic!("{what}: still running after 3 s (waits on a FIFO)");
                };
                answer
            };
            {
                let (store, id) = (store.clone(), id.clone());
                step(
                    "begin",
                    Box::new(move || {
                        store.begin_checkpoint(&id, "run1");
                        String::new()
                    }),
                );
            }
            // The agent: regular files at the top only (a link on the way
            // would be the agent's own write outside).
            let top: Vec<std::path::PathBuf> = std::fs::read_dir(&p.root)
                .unwrap()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.path())
                .collect();
            for (i, (at, delete)) in changes.iter().enumerate() {
                match top.get(at % top.len().max(1)) {
                    Some(file) if *delete => {
                        let _ = std::fs::remove_file(file);
                    }
                    Some(file) => std::fs::write(file, b"agent").unwrap(),
                    None => {}
                }
                std::fs::write(p.root.join(format!("agent-{i}.css")), b"new").unwrap();
            }
            for (what, call) in [("end", 0), ("undo", 1), ("redo", 2)] {
                let (store, id) = (store.clone(), id.clone());
                let answer = step(
                    what,
                    Box::new(move || match call {
                        0 => {
                            store.end_checkpoint(&id, "run1");
                            String::new()
                        }
                        1 => format!("{:?}", store.undo_turn("run1", None)),
                        _ => format!("{:?}", store.redo_turn("run1", None)),
                    }),
                );
                prop_assert_eq!(
                    &p.outside_now(),
                    &outside,
                    "{}: changed outside the project",
                    what
                );
                prop_assert!(!leaks(&answer), "{}: read outside: {}", what, answer);
                if linked {
                    prop_assert!(
                        std::fs::symlink_metadata(p.root.join(".checkpoints"))
                            .is_ok_and(|m| m.is_symlink()),
                        "{}: the old store is no longer a link",
                        what
                    );
                }
            }
            Ok(())
        },
    );
    result.unwrap_or_else(|e| panic!("{e}"));
}
