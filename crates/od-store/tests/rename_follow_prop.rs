//! Model-based property of what follows a file renamed or moved
//! (od-store invariants 7 and 8): a project of pages and images in folders
//! whose names share a prefix (`a`, `ab`, `a/x`) or carry diacritics, with
//! comments on the pages (images attached), an entry file and draft
//! images; then a random run of `rename_file` and `move_folder`, some
//! onto a name taken, into themselves, or with one table of records
//! refusing the update (the database busy). After each one:
//!
//! - done: every file holds its bytes at its new name, and every comment,
//!   image, entry and draft row names the file where it is now;
//! - refused: every file and every record is as before, under its old name.
//!
//! `PROPTEST_CASES` cases (48 by default).

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_contracts::{
    CreateCommentRequest, CreateProjectRequest, ProjectMetadata, UpdateProjectRequest,
};
use od_store::{DataDir, Store};
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const DIRS: [&str; 6] = ["", "a/", "ab/", "a/x/", "Ảnh/", "comments/"];
const STEMS: [&str; 3] = ["p", "q", "ảnh"];
/// Tables of what follows a rename; one may refuse the update.
const TABLES: [&str; 4] = [
    "preview_comments",
    "preview_comment_images",
    "draft_uploads",
    "projects",
];

#[derive(Debug, Clone)]
enum Op {
    /// The `file`-th file (by id) to `DIRS[dir]` + `STEMS[stem]`, its kind kept.
    Rename {
        file: usize,
        dir: usize,
        stem: usize,
        refuse: Option<usize>,
    },
    /// Folder `DIRS[from]` to `DIRS[to]`.
    Move {
        from: usize,
        to: usize,
        refuse: Option<usize>,
    },
}

fn refuse() -> impl Strategy<Value = Option<usize>> {
    prop_oneof![3 => Just(None), 1 => (0..TABLES.len()).prop_map(Some)]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (0..8_usize, 0..DIRS.len(), 0..STEMS.len(), refuse()).prop_map(
            |(file, dir, stem, refuse)| Op::Rename {
                file,
                dir,
                stem,
                refuse
            }
        ),
        (1..DIRS.len(), 1..DIRS.len(), refuse()).prop_map(|(from, to, refuse)| Op::Move {
            from,
            to,
            refuse
        }),
    ]
}

/// The files at the start: folder, stem and kind (page or image).
fn files() -> impl Strategy<Value = BTreeSet<(usize, usize, bool)>> {
    prop::collection::btree_set((0..DIRS.len(), 0..STEMS.len(), any::<bool>()), 2..7)
}

/// What the project holds, by file id (its bytes are `f<id>`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Model {
    path: BTreeMap<usize, String>,
    /// Each comment: its page and its image, by id.
    comments: Vec<(usize, Option<usize>)>,
    entry: Option<usize>,
    drafts: BTreeSet<usize>,
}

impl Model {
    fn name(&self, id: usize) -> String {
        self.path[&id].clone()
    }

    /// What the store says, by name.
    fn by_name(&self) -> Seen {
        let mut comments: Vec<(String, Vec<String>)> = self
            .comments
            .iter()
            .map(|(page, img)| {
                (
                    self.name(*page),
                    img.iter().map(|i| self.name(*i)).collect(),
                )
            })
            .collect();
        comments.sort();
        Seen {
            files: self
                .path
                .iter()
                .map(|(id, p)| (p.clone(), format!("f{id}").into_bytes()))
                .collect(),
            comments,
            entry: self.entry.map(|e| self.name(e)),
            drafts: self.drafts.iter().map(|d| self.name(*d)).collect(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Seen {
    files: BTreeMap<String, Vec<u8>>,
    comments: Vec<(String, Vec<String>)>,
    entry: Option<String>,
    drafts: BTreeSet<String>,
}

/// Every file of the project but hidden ones (histories), with its bytes.
fn files_of(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        for e in std::fs::read_dir(&at).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                todo.push(p);
            } else {
                let rel = p.strip_prefix(dir).unwrap().to_string_lossy().into_owned();
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

fn seen(s: &Store, p: &str, c: &str, dir: &Path) -> Seen {
    let mut comments: Vec<(String, Vec<String>)> = s
        .list_comments(p, c)
        .unwrap()
        .into_iter()
        .map(|c| {
            (
                c.file_path,
                c.attachments.into_iter().map(|a| a.path).collect(),
            )
        })
        .collect();
    comments.sort();
    let entry = s
        .get_project(p)
        .unwrap()
        .metadata
        .and_then(|m| m.entry_file);
    Seen {
        files: files_of(dir),
        comments,
        entry,
        drafts: s.unclaimed_draft_uploads(p).unwrap().into_iter().collect(),
    }
}

fn run(
    start: &BTreeSet<(usize, usize, bool)>,
    drafts: usize,
    ops: &[Op],
) -> Result<(), TestCaseError> {
    let tmp = tempfile::tempdir().unwrap();
    let s = Store::open(DataDir::new(tmp.path())).unwrap();
    let (project, c) = s
        .create_project(CreateProjectRequest {
            name: "p".into(),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    let p = project.id.clone();
    let dir = s.project_root(&project).unwrap().dir;
    let mut m = Model {
        path: BTreeMap::new(),
        comments: Vec::new(),
        entry: None,
        drafts: BTreeSet::new(),
    };
    for (id, &(d, stem, page)) in start.iter().enumerate() {
        let name = format!(
            "{}{}.{}",
            DIRS[d],
            STEMS[stem],
            if page { "html" } else { "png" }
        );
        s.write_file(&p, &name, format!("f{id}").as_bytes(), true, None)
            .unwrap();
        m.path.insert(id, name);
    }
    let pages: Vec<usize> = m
        .path
        .iter()
        .filter(|(_, n)| n.ends_with(".html"))
        .map(|(i, _)| *i)
        .collect();
    let images: Vec<usize> = m
        .path
        .iter()
        .filter(|(_, n)| n.ends_with(".png"))
        .map(|(i, _)| *i)
        .collect();
    for (k, &page) in pages.iter().enumerate() {
        let img = images.get(k).copied();
        s.create_comment(
            &p,
            &c,
            CreateCommentRequest {
                file_path: m.name(page),
                selector: "h1".into(),
                note: format!("on {page}"),
                attachments: img.iter().map(|i| m.name(*i)).collect(),
                ..CreateCommentRequest::default()
            },
        )
        .unwrap();
        m.comments.push((page, img));
    }
    if let Some(&page) = pages.first() {
        s.update_project(
            &p,
            UpdateProjectRequest {
                metadata: Some(Some(ProjectMetadata {
                    entry_file: Some(m.name(page)),
                    ..ProjectMetadata::default()
                })),
                ..UpdateProjectRequest::default()
            },
        )
        .unwrap();
        m.entry = Some(page);
    }
    for k in 0..drafts {
        let id = m.path.len();
        let up = s
            .upload_files(
                &p,
                Some("comments"),
                &[(format!("d{k}.png"), format!("f{id}"))],
                Some("s1"),
            )
            .unwrap();
        m.path.insert(id, up[0].path.clone());
        m.drafts.insert(id);
    }
    prop_assert_eq!(seen(&s, &p, &c, &dir), m.by_name(), "at the start");

    for op in ops {
        let refused = match *op {
            Op::Rename { refuse, .. } | Op::Move { refuse, .. } => refuse,
        };
        if let Some(t) = refused {
            let sql = format!(
                "CREATE TRIGGER busy BEFORE UPDATE ON {} BEGIN SELECT RAISE(ABORT, 'busy'); END;",
                TABLES[t]
            );
            s.with_conn(|conn| Ok(conn.execute_batch(&sql)?)).unwrap();
        }
        let before = m.by_name();
        let (result, next) = match *op {
            Op::Rename {
                file, dir: d, stem, ..
            } => {
                let ids: Vec<usize> = m.path.keys().copied().collect();
                let id = ids[file % ids.len()];
                let from = m.name(id);
                let ext = from.rsplit('.').next().unwrap();
                let to = format!("{}{}.{ext}", DIRS[d], STEMS[stem]);
                if to == from {
                    // Not a rename: nothing to check.
                    s.with_conn(|conn| Ok(conn.execute_batch("DROP TRIGGER IF EXISTS busy;")?))
                        .unwrap();
                    continue;
                }
                let mut next = m.clone();
                next.path.insert(id, to.clone());
                // Onto a file there (itself too): refused.
                let free = !dir.join(&to).exists();
                (
                    s.rename_file(&p, &from, &to).map(|_| ()),
                    free.then_some(next),
                )
            }
            Op::Move { from, to, .. } => {
                let (from, to) = (
                    DIRS[from].trim_end_matches('/'),
                    DIRS[to].trim_end_matches('/'),
                );
                let mut next = m.clone();
                for path in next.path.values_mut() {
                    if let Some(rest) = path.strip_prefix(&format!("{from}/")) {
                        *path = format!("{to}/{rest}");
                    }
                }
                let into_itself = to == from || to.starts_with(&format!("{from}/"));
                let ok = dir.join(from).is_dir() && !dir.join(to).exists() && !into_itself;
                (s.move_folder(&p, from, to).map(|_| ()), ok.then_some(next))
            }
        };
        if refused.is_some() {
            s.with_conn(|conn| Ok(conn.execute_batch("DROP TRIGGER busy;")?))
                .unwrap();
        }
        let now = seen(&s, &p, &c, &dir);
        match (result, next) {
            (Ok(()), Some(next)) => {
                prop_assert_eq!(&now, &next.by_name(), "{:?} done", op);
                m = next;
            }
            (Err(e), Some(next)) => {
                // Refused only by a table holding a record that moves.
                let after = next.by_name();
                let moves = match refused {
                    Some(0) => before
                        .comments
                        .iter()
                        .map(|c| &c.0)
                        .ne(after.comments.iter().map(|c| &c.0)),
                    Some(1) => before
                        .comments
                        .iter()
                        .map(|c| &c.1)
                        .ne(after.comments.iter().map(|c| &c.1)),
                    Some(2) => before.drafts != after.drafts,
                    Some(_) => before.entry != after.entry,
                    None => false,
                };
                prop_assert!(moves, "{:?} refused with no record to move: {}", op, e);
                prop_assert_eq!(&now, &before, "{:?} refused ({}): something moved", op, e);
            }
            (Err(_), None) => {
                prop_assert_eq!(&now, &before, "{:?} refused: something moved", op);
            }
            (Ok(()), None) => {
                return Err(TestCaseError::fail(format!(
                    "{op:?} done onto a name taken or into itself"
                )));
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(od_testkit::config_cases(48))]

    #[test]
    fn records_follow_each_file_renamed_or_moved_or_keep_its_old_name(
        start in files(),
        drafts in 0..3_usize,
        ops in prop::collection::vec(op(), 1..10),
    ) {
        run(&start, drafts, &ops)?;
    }
}
