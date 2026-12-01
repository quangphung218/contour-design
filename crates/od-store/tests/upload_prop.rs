//! Property of `Store::upload_files` (QA-105, d74a1673): a batch of
//! uploads into a folder that already holds files, one of which fails at
//! a random place (its draft row refused, or a page whose history folder
//! is a link), is all or nothing. Failed: every file there before keeps
//! its bytes, none of the batch is left, no draft row is added. Stored:
//! every upload is there with its bytes, and the files before too.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_contracts::CreateProjectRequest;
use od_store::{DataDir, Store};
use proptest::prelude::*;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

/// How the batch fails, at the upload of index `at` (none past the end).
#[derive(Debug, Clone, Copy)]
enum Fail {
    /// The draft row of the `at`-th upload refused (the database busy).
    Record { at: usize },
    /// The `at`-th upload is a page, its history folder a link.
    LinkedHistory { at: usize },
}

/// Names that take `-1` copies of each other and of what is there.
fn name() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec!["shot.png", "shot.png", "a.png", "b.jpg"])
}

fn bytes() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(any::<u8>(), 1..64)
}

/// Uploads: their names and bytes.
type Batch = Vec<(&'static str, Vec<u8>)>;

/// The files there before, the batch, a draft's or not, how it fails.
fn case() -> impl Strategy<Value = (Batch, Batch, bool, Fail)> {
    (
        prop::collection::vec((name(), bytes()), 0..3),
        prop::collection::vec((name(), bytes()), 1..5),
        any::<bool>(),
        prop_oneof![
            (0..6_usize).prop_map(|at| Fail::Record { at }),
            (0..6_usize).prop_map(|at| Fail::LinkedHistory { at }),
        ],
    )
}

/// Every file of the project but its histories, with its bytes.
fn files_of(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        for e in std::fs::read_dir(&at).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let m = std::fs::symlink_metadata(&p).unwrap();
            if name.starts_with('.') || m.is_symlink() {
                continue;
            }
            if m.is_dir() {
                todo.push(p);
            } else {
                let rel = p.strip_prefix(dir).unwrap().to_string_lossy().into_owned();
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

#[test]
fn a_batch_of_uploads_failing_anywhere_keeps_none_of_it() {
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config_cases(64));
    let result = runner.run(&case(), |(there, mut batch, draft, fail)| {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(DataDir::new(tmp.path())).unwrap();
        let (project, _) = store
            .create_project(CreateProjectRequest {
                name: "p".into(),
                ..CreateProjectRequest::default()
            })
            .unwrap();
        let dir = store.project_root(&project).unwrap().dir;
        let id = project.id.clone();
        let session = draft.then_some("s1");
        // What was uploaded before, the same way (a draft's images too).
        store
            .upload_files(&id, Some("comments"), &there, session)
            .unwrap();
        let fails_at = match fail {
            Fail::Record { at } if draft && at < batch.len() => {
                // Refused once `at` rows of this batch are in.
                let rows = store
                    .with_conn(|c| {
                        Ok(c.query_row("SELECT count(*) FROM draft_uploads", [], |r| {
                            r.get::<_, i64>(0)
                        })?)
                    })
                    .unwrap();
                let limit = rows + i64::try_from(at).unwrap();
                let refuse = format!(
                    "CREATE TRIGGER busy BEFORE INSERT ON draft_uploads \
                     WHEN (SELECT count(*) FROM draft_uploads) >= {limit} \
                     BEGIN SELECT RAISE(ABORT, 'busy'); END;"
                );
                store.with_conn(|c| Ok(c.execute_batch(&refuse)?)).unwrap();
                Some(at)
            }
            Fail::LinkedHistory { at } if at < batch.len() => {
                // A page (UTF-8: it has a history) whose history is refused.
                batch[at] = ("page.html", b"<p>page</p>".to_vec());
                let elsewhere = tmp.path().join("elsewhere");
                std::fs::create_dir(&elsewhere).unwrap();
                let _ = std::fs::remove_dir_all(dir.join(".file-versions"));
                std::os::unix::fs::symlink(&elsewhere, dir.join(".file-versions")).unwrap();
                Some(at)
            }
            _ => None,
        };
        let before = files_of(&dir);
        let rows_before = store.unclaimed_draft_uploads(&id).unwrap();
        let stored = store.upload_files(&id, Some("comments"), &batch, session);
        let after = files_of(&dir);
        let rows_after = store.unclaimed_draft_uploads(&id).unwrap();
        match (fails_at, stored) {
            (Some(at), Err(_)) => {
                prop_assert_eq!(&after, &before, "failed at {}: files changed", at);
                prop_assert_eq!(&rows_after, &rows_before, "failed at {}: rows changed", at);
            }
            (None, Ok(files)) => {
                prop_assert_eq!(files.len(), batch.len());
                for (f, (_, bytes)) in files.iter().zip(&batch) {
                    prop_assert_eq!(after.get(&f.path), Some(bytes), "{} not stored", f.path);
                }
                for (path, bytes) in &before {
                    prop_assert_eq!(after.get(path), Some(bytes), "{} changed", path);
                }
                let paths: HashSet<_> = files.iter().map(|f| f.path.clone()).collect();
                if draft {
                    prop_assert!(paths.is_subset(&rows_after), "a draft image with no row");
                }
            }
            (at, stored) => {
                return Err(TestCaseError::fail(format!(
                    "failing at {at:?}, the batch answered {stored:?}"
                )));
            }
        }
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}
