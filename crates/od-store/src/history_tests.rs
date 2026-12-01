//! Every `Store` operation that touches a page's version history, in every
//! state that history can be in ([`crate::versions`]): one assert per cell,
//! so a fix for one cell cannot leave its neighbour broken (QA-102, QA-103).

#![cfg(unix)]

use crate::data_dir::DataDir;
use crate::error::StoreError;
use crate::store::Store;
use crate::versions::{self, VERSION_ROOT};
use od_contracts::{CreateProjectRequest, CreateVersionRequest};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const PAGE: &str = "page.html";
/// Where the page went in [`State::Away`].
const AWAY: &str = "page.md";

/// The state of `page.html`'s history before the operation.
#[derive(Clone, Copy, Debug)]
enum State {
    /// The page put there outside the app: no history yet.
    Absent,
    /// Two versions; the page holds the second.
    Open,
    /// Two versions; the page changed outside the app since.
    OpenChanged,
    /// The page deleted in the app, then made again outside it.
    ClosedDeleted,
    /// Renamed to `page.md`, replaced there outside the app, renamed back.
    ClosedReplaced,
    /// `.file-versions` is a link the agent made.
    LinkedRoot,
    /// The page's own history folder is a link.
    LinkedPage,
    /// Two versions; the agent's shell wrote the page since in an encoding
    /// that is not UTF-8 (Windows-1258).
    OpenNotUtf8,
    /// Two versions; renamed to `page.md`, which holds its history now
    /// (no file at the page's name).
    Away,
}

const STATES: [State; 9] = [
    State::Absent,
    State::Open,
    State::OpenChanged,
    State::ClosedDeleted,
    State::ClosedReplaced,
    State::LinkedRoot,
    State::LinkedPage,
    State::OpenNotUtf8,
    State::Away,
];

/// What a cell expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    /// Succeeds; then the op's history lists this many versions (`None`:
    /// not checked, it cannot be read).
    Ok(Option<usize>),
    FileNotFound,
    VersionNotFound,
    /// Refused as a linked history folder.
    Refused,
    /// Refused: the page is not UTF-8 text, which no version can hold.
    NotUtf8,
    FileExists,
}

use Want::{
    FileExists as Fe, FileNotFound as Fnf, NotUtf8 as U, Ok as Y, Refused as R,
    VersionNotFound as Vnf,
};

struct Case {
    store: Store,
    project: String,
    dir: PathBuf,
    elsewhere: PathBuf,
    /// The id of the page's first version, when it had one.
    old: Option<String>,
    _tmp: tempfile::TempDir,
}

fn unwrap<T, E: std::fmt::Display>(res: Result<T, E>) -> T {
    res.unwrap_or_else(|e| panic!("{e}"))
}

impl Case {
    fn new(state: State) -> Self {
        let tmp = unwrap(tempfile::tempdir());
        let store = unwrap(Store::open(DataDir::new(tmp.path())));
        let (project, _) = unwrap(store.create_project(CreateProjectRequest {
            name: "p".into(),
            ..CreateProjectRequest::default()
        }));
        let dir = unwrap(store.project_root(&project)).dir;
        let elsewhere = tmp.path().join("elsewhere");
        unwrap(fs::create_dir(&elsewhere));
        let mut case = Self {
            store,
            project: project.id,
            dir,
            elsewhere,
            old: None,
            _tmp: tmp,
        };
        case.setup(state);
        case
    }

    fn write(&self, name: &str, text: &str) {
        unwrap(
            self.store
                .write_file(&self.project, name, text.as_bytes(), true, None),
        );
    }

    fn shell(&self, name: &str, text: &str) {
        unwrap(fs::write(self.dir.join(name), text));
    }

    fn setup(&mut self, state: State) {
        self.write("style.css", "a{}");
        self.write("pages/p.html", "<p>p</p>");
        self.write("pages/n.txt", "n");
        let two = |case: &mut Self| {
            case.write(PAGE, "<p>one</p>");
            case.write(PAGE, "<p>two</p>");
            case.old = Some(
                unwrap(versions::list_versions(&case.dir, PAGE))[0]
                    .id
                    .clone(),
            );
        };
        match state {
            State::Absent => self.shell(PAGE, "<p>shell</p>"),
            State::Open => two(self),
            State::OpenChanged => {
                two(self);
                self.shell(PAGE, "<p>shell</p>");
            }
            State::ClosedDeleted => {
                two(self);
                unwrap(self.store.delete_file(&self.project, PAGE));
                self.shell(PAGE, "<p>shell</p>");
            }
            State::ClosedReplaced => {
                two(self);
                unwrap(self.store.rename_file(&self.project, PAGE, "page.md"));
                self.shell("page.md", "<p>shell</p>");
                unwrap(self.store.rename_file(&self.project, "page.md", PAGE));
            }
            State::LinkedRoot => {
                two(self);
                let root = self.dir.join(VERSION_ROOT);
                unwrap(fs::remove_dir_all(&root));
                unwrap(std::os::unix::fs::symlink(&self.elsewhere, &root));
            }
            State::LinkedPage => {
                two(self);
                let history = self.history_dir(PAGE);
                unwrap(fs::remove_dir_all(&history));
                unwrap(std::os::unix::fs::symlink(&self.elsewhere, &history));
            }
            State::OpenNotUtf8 => {
                two(self);
                unwrap(fs::write(self.dir.join(PAGE), b"<p>c\xe0 ph\xea</p>"));
            }
            State::Away => {
                two(self);
                unwrap(self.store.rename_file(&self.project, PAGE, AWAY));
            }
        }
    }

    /// The page deleted outside the app (in [`State::Away`] it is not there).
    fn page_gone(&self) {
        match fs::remove_file(self.dir.join(PAGE)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            res => unwrap(res),
        }
    }

    fn history_dir(&self, name: &str) -> PathBuf {
        let digest = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(name.as_bytes()));
        self.dir.join(VERSION_ROOT).join(&digest[..24])
    }

    /// The project's files and their bytes, histories left out.
    fn disk(&self) -> BTreeMap<String, Vec<u8>> {
        fn walk(base: &Path, at: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for entry in unwrap(fs::read_dir(at)) {
                let path = unwrap(entry).path();
                if path.file_name().is_some_and(|n| n == VERSION_ROOT) {
                    continue;
                }
                if path.is_dir() {
                    walk(base, &path, out);
                } else {
                    let rel = unwrap(path.strip_prefix(base))
                        .to_string_lossy()
                        .into_owned();
                    out.insert(rel, unwrap(fs::read(&path)));
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.dir, &self.dir, &mut out);
        out
    }

    /// Every snapshot under `.file-versions` (a linked one is not ours).
    fn snapshots(&self) -> std::collections::BTreeSet<String> {
        let root = self.dir.join(VERSION_ROOT);
        let mut out = std::collections::BTreeSet::new();
        if fs::symlink_metadata(&root).is_ok_and(|m| m.is_symlink()) {
            return out;
        }
        for history in fs::read_dir(&root).into_iter().flatten().flatten() {
            if history.file_type().is_ok_and(|t| t.is_symlink()) {
                continue;
            }
            for file in fs::read_dir(history.path()).into_iter().flatten().flatten() {
                let name = file.file_name().to_string_lossy().into_owned();
                if name.ends_with(".html") {
                    out.insert(name);
                }
            }
        }
        out
    }

    /// The snapshots in the history folder of the page.
    fn page_snapshots(&self) -> std::collections::BTreeSet<String> {
        fs::read_dir(self.history_dir(PAGE))
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| f.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".html"))
            .collect()
    }

    fn old_id(&self) -> String {
        self.old
            .clone()
            .unwrap_or_else(|| "0000-no-such-version".to_owned())
    }
}

type Run = fn(&Case) -> Result<(), StoreError>;

struct Op {
    name: &'static str,
    /// Done outside the app just before the op (not part of what an error
    /// must leave unchanged).
    before: Option<fn(&Case)>,
    run: Run,
    /// The history counted after a success.
    check: Option<&'static str>,
    /// Per state, in [`STATES`] order.
    want: [Want; 9],
}

fn ops() -> Vec<Op> {
    vec![
        Op {
            name: "write page",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.write_file(p, PAGE, b"<p>new</p>", true, None).map(drop)
            },
            check: Some(PAGE),
            // What the page held is kept first (decision #8): the page made
            // outside the app, its change since, a closed history's new v1.
            // A page that is not UTF-8 cannot be kept, so it is not written.
            want: [
                Y(Some(2)),
                Y(Some(3)),
                Y(Some(4)),
                Y(Some(2)),
                Y(Some(2)),
                R,
                R,
                U,
                Y(Some(1)),
            ],
        },
        Op {
            name: "write non-UTF-8 over page",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.write_file(p, PAGE, b"<p>c\xe0</p>", true, None)
                    .map(drop)
            },
            check: Some(PAGE),
            // Bytes that are no text record no version, yet what the page
            // held is kept as for any write.
            want: [
                Y(Some(1)),
                Y(Some(2)),
                Y(Some(3)),
                Y(Some(1)),
                Y(Some(1)),
                R,
                R,
                U,
                Y(Some(0)),
            ],
        },
        Op {
            name: "write page no overwrite",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.write_file(p, PAGE, b"<p>new</p>", false, None).map(drop)
            },
            check: Some(PAGE),
            want: [Fe, Fe, Fe, Fe, Fe, R, R, Fe, Y(Some(1))],
        },
        Op {
            name: "write new txt",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.write_file(p, "notes.txt", b"n", true, None).map(drop)
            },
            check: None,
            want: [Y(None); 9],
        },
        Op {
            name: "create page",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.create_file_exact(p, "other.html", b"<p>o</p>").map(drop)
            },
            check: Some("other.html"),
            want: [
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
                R,
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
            ],
        },
        Op {
            name: "create txt",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.create_file_exact(p, "c.txt", b"c").map(drop)
            },
            check: None,
            want: [Y(None); 9],
        },
        Op {
            name: "upload page",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.upload_file(p, None, "up.html", b"<p>u</p>").map(drop)
            },
            check: Some("up.html"),
            want: [
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
                R,
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
            ],
        },
        Op {
            name: "upload image",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.upload_file(p, None, "img.png", b"\x89PNG\r\n\x1a\n")
                    .map(drop)
            },
            check: None,
            want: [Y(None); 9],
        },
        Op {
            name: "replace page",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.replace_file(p, PAGE, b"<p>rep</p>", "Edit").map(drop)
            },
            check: Some(PAGE),
            want: [
                Y(Some(2)),
                Y(Some(3)),
                Y(Some(4)),
                Y(Some(2)),
                Y(Some(2)),
                R,
                R,
                U,
                Fnf,
            ],
        },
        Op {
            name: "replace txt",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.replace_file(p, "style.css", b"b{}", "Edit").map(drop)
            },
            check: None,
            want: [Y(None); 9],
        },
        Op {
            name: "rename page",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.rename_file(p, PAGE, "moved.html").map(drop)
            },
            check: Some("moved.html"),
            want: [
                Y(Some(0)),
                Y(Some(2)),
                Y(Some(2)),
                Y(Some(0)),
                Y(Some(0)),
                R,
                R,
                Y(Some(2)),
                Fnf,
            ],
        },
        Op {
            name: "move folder",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.move_folder(p, "pages", "site/pages").map(drop)
            },
            check: Some("site/pages/p.html"),
            want: [
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
                R,
                Y(Some(1)),
                Y(Some(1)),
                Y(Some(1)),
            ],
        },
        Op {
            name: "delete page",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.delete_file(p, PAGE)
            },
            check: Some(PAGE),
            want: [
                Y(Some(0)),
                Y(Some(0)),
                Y(Some(0)),
                Y(Some(0)),
                Y(Some(0)),
                Y(None),
                Y(None),
                Y(Some(0)),
                Fnf,
            ],
        },
        Op {
            name: "delete page gone",
            before: Some(Case::page_gone),
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.delete_file(p, PAGE)
            },
            check: None,
            want: [Fnf; 9],
        },
        Op {
            name: "rename page gone",
            before: Some(Case::page_gone),
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.rename_file(p, PAGE, "moved.html").map(drop)
            },
            check: None,
            want: [Fnf; 9],
        },
        Op {
            name: "move folder gone",
            before: Some(|c| unwrap(fs::remove_dir_all(c.dir.join("pages")))),
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.move_folder(p, "pages", "site/pages").map(drop)
            },
            check: None,
            want: [Fnf; 9],
        },
        Op {
            name: "delete folder",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.delete_folder(p, "pages").map(drop)
            },
            check: Some("pages/p.html"),
            want: [
                Y(Some(0)),
                Y(Some(0)),
                Y(Some(0)),
                Y(Some(0)),
                Y(Some(0)),
                Y(None),
                Y(Some(0)),
                Y(Some(0)),
                Y(Some(0)),
            ],
        },
        Op {
            name: "list",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.list_versions(p, PAGE).map(drop)
            },
            check: Some(PAGE),
            want: [
                Y(Some(1)),
                Y(Some(2)),
                Y(Some(2)),
                Y(Some(1)),
                Y(Some(1)),
                R,
                R,
                Y(Some(2)),
                Fnf,
            ],
        },
        Op {
            name: "read old",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.read_version(p, PAGE, &c.old_id()).map(drop)
            },
            check: None,
            want: [Vnf, Y(None), Y(None), Vnf, Vnf, R, R, Y(None), Vnf],
        },
        Op {
            name: "restore old",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.restore_version(p, PAGE, &c.old_id(), None).map(drop)
            },
            check: Some(PAGE),
            want: [Vnf, Y(Some(3)), Y(Some(4)), Vnf, Vnf, R, R, U, Vnf],
        },
        Op {
            name: "create version",
            before: None,
            run: |c| {
                let (st, p) = (&c.store, c.project.as_str());
                st.create_version(p, PAGE, CreateVersionRequest::default())
                    .map(drop)
            },
            check: Some(PAGE),
            want: [
                Y(Some(1)),
                Y(Some(3)),
                Y(Some(3)),
                Y(Some(1)),
                Y(Some(1)),
                R,
                R,
                U,
                Fnf,
            ],
        },
    ]
}

fn got(res: &Result<(), StoreError>) -> Option<Want> {
    match res {
        Ok(()) => None,
        Err(StoreError::FileNotFound) => Some(Fnf),
        Err(StoreError::VersionNotFound) => Some(Vnf),
        Err(StoreError::FileExists) => Some(Fe),
        Err(StoreError::BadRequest(msg)) if msg.contains(VERSION_ROOT) => Some(R),
        Err(StoreError::BadRequest(msg)) if msg.contains("UTF-8") => Some(U),
        Err(_) => Some(Y(Some(usize::MAX))),
    }
}

#[test]
fn every_operation_in_every_history_state() {
    let mut failures = Vec::new();
    for op in ops() {
        for (state, want) in STATES.iter().zip(op.want) {
            let case = Case::new(*state);
            if let Some(before) = op.before {
                before(&case);
            }
            let disk = case.disk();
            let kept = case.snapshots();
            let res = (op.run)(&case);
            let cell = format!("{} × {state:?}", op.name);
            let fail = match (want, got(&res)) {
                (Y(count), None) => count.zip(op.check).and_then(|(n, name)| {
                    let len = versions::list_versions(&case.dir, name).map(|l| l.len());
                    (len.as_ref().ok() != Some(&n)).then(|| format!("{len:?} versions, want {n}"))
                }),
                (_, Some(err)) if err == want => {
                    (case.disk() != disk).then(|| "refused, yet the disk changed".to_owned())
                }
                _ => Some(format!("{res:?}, want {want:?}")),
            };
            let leaked = unwrap(fs::read_dir(&case.elsewhere)).next().is_some();
            if let Some(fail) = fail {
                failures.push(format!("{cell}: {fail}"));
            }
            // No op names `page.md`: the history it holds stays the page's.
            if matches!(state, State::Away) && !versions::renamed_away(&case.dir, AWAY) {
                failures.push(format!("{cell}: the history away was lost"));
            }
            if leaked {
                failures.push(format!("{cell}: written through the link"));
            }
            // A history keeps every version (invariant 14): no op removes
            // a snapshot, a closed history's included (decision #8).
            let now = case.snapshots();
            let lost: Vec<_> = kept.difference(&now).collect();
            if !lost.is_empty() {
                failures.push(format!("{cell}: snapshots removed {lost:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// A page changed outside the app since its last version, then restored:
/// what it held is kept in a version, not lost to the restore.
#[test]
fn a_restore_keeps_what_the_page_held() {
    let case = Case::new(State::OpenChanged);
    unwrap(
        case.store
            .restore_version(&case.project, PAGE, &case.old_id(), None),
    );
    let kept = unwrap(versions::list_versions(&case.dir, PAGE))
        .iter()
        .filter_map(|v| versions::read_version(&case.dir, PAGE, &v.id).ok())
        .any(|(_, text)| text == "<p>shell</p>");
    assert!(kept, "the change made outside the app is in no version");
    assert_eq!(
        unwrap(fs::read_to_string(case.dir.join(PAGE))),
        "<p>one</p>"
    );
}

/// A closed history is not the page's now: listed, it holds only the page
/// as it is (QA-102).
#[test]
fn a_closed_history_lists_only_the_page_now() {
    for state in [State::ClosedDeleted, State::ClosedReplaced] {
        let case = Case::new(state);
        let list = unwrap(case.store.list_versions(&case.project, PAGE)).versions;
        assert_eq!(list.len(), 1, "{state:?}");
        let (_, text) = unwrap(case.store.read_version(&case.project, PAGE, &list[0].id));
        assert_eq!(text, "<p>shell</p>", "{state:?}");
    }
}

/// The history cannot be written (its folder read-only) after the disk
/// changed: the write or delete is reported done, not failed, since the
/// file is written or gone already.
#[test]
fn a_history_that_cannot_update_does_not_fail_what_is_done() {
    use std::os::unix::fs::PermissionsExt;
    let case = Case::new(State::Open);
    let history = case.history_dir(PAGE);
    let mode = |m| unwrap(fs::set_permissions(&history, fs::Permissions::from_mode(m)));
    mode(0o555);
    let write = case
        .store
        .write_file(&case.project, PAGE, b"<p>three</p>", true, None);
    let delete = case.store.delete_file(&case.project, PAGE);
    mode(0o755);
    assert!(write.is_ok(), "write: {write:?}");
    assert!(delete.is_ok(), "delete: {delete:?}");
    assert!(!case.dir.join(PAGE).exists());
}

/// What is recorded by path (a draft's row, the comments) cannot be
/// forgotten (its table gone) after the disk changed: the operation is
/// reported done, not failed, since the file is written or gone already,
/// and a history still closes.
#[test]
fn a_record_that_cannot_update_does_not_fail_what_is_done() {
    let mut failures = Vec::new();
    for table in ["draft_uploads", "preview_comments"] {
        let case = Case::new(State::Open);
        let (st, p) = (&case.store, case.project.as_str());
        unwrap(st.with_conn(|c| Ok(c.execute_batch(&format!("DROP TABLE {table}"))?)));
        let gone = |name: &str| !case.dir.join(name).exists();
        let closed = |name: &str| unwrap(versions::list_versions(&case.dir, name)).is_empty();
        let ops: [(&str, Result<(), StoreError>, bool); 6] = [
            (
                "write",
                st.write_file(p, "w.txt", b"w", false, None).map(drop),
                case.dir.join("w.txt").exists(),
            ),
            (
                "create",
                st.create_file_exact(p, "c.txt", b"c").map(drop),
                case.dir.join("c.txt").exists(),
            ),
            (
                "upload",
                st.upload_file(p, None, "u.png", b"\x89PNG\r\n\x1a\n")
                    .map(drop),
                case.dir.join("u.png").exists(),
            ),
            (
                "replace",
                st.replace_file(p, "style.css", b"b{}", "Edit").map(drop),
                unwrap(fs::read(case.dir.join("style.css"))) == b"b{}",
            ),
            (
                "delete",
                st.delete_file(p, PAGE),
                gone(PAGE) && closed(PAGE),
            ),
            (
                "delete folder",
                st.delete_folder(p, "pages").map(drop),
                gone("pages") && closed("pages/p.html"),
            ),
        ];
        for (name, res, done) in ops {
            if res.is_err() || !done {
                failures.push(format!("{name} × {table}: {res:?}, done: {done}"));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// The version a restore or an edit returns cannot be recorded (its
/// history folder read-only) after the page was written: the page goes
/// back to what it held, so the error reported is true and a retry does
/// not apply the edit twice.
#[test]
fn a_restore_or_edit_whose_version_cannot_be_recorded_leaves_the_page() {
    use std::os::unix::fs::PermissionsExt;
    let case = Case::new(State::Open);
    let history = case.history_dir(PAGE);
    let mode = |m| unwrap(fs::set_permissions(&history, fs::Permissions::from_mode(m)));
    let page = || unwrap(fs::read_to_string(case.dir.join(PAGE)));
    mode(0o555);
    let restore = case
        .store
        .restore_version(&case.project, PAGE, &case.old_id(), None);
    let after_restore = page();
    let edit = case
        .store
        .replace_file(&case.project, PAGE, b"<p>edited</p>", "Edit");
    let after_edit = page();
    // The page deleted outside the app (its history still open): the
    // restore made it again, and it goes again.
    unwrap(fs::remove_file(case.dir.join(PAGE)));
    let remake = case
        .store
        .restore_version(&case.project, PAGE, &case.old_id(), None);
    let after_remake = case.dir.join(PAGE).exists();
    mode(0o755);
    assert!(restore.is_err(), "restore: {restore:?}");
    assert_eq!(after_restore, "<p>two</p>", "restore");
    assert!(edit.is_err(), "edit: {edit:?}");
    assert_eq!(after_edit, "<p>two</p>", "edit");
    assert!(remake.is_err(), "restore of a page gone: {remake:?}");
    assert!(!after_remake, "the page restored stayed");
    assert_eq!(unwrap(versions::list_versions(&case.dir, PAGE)).len(), 2);
}

/// The history a page took to a name that is not a page's goes with that
/// file when it is deleted, even with its manifest broken: it is not read
/// first. The next file at that name is then renamed freely.
#[test]
fn a_broken_history_goes_with_a_file_that_is_not_a_page() {
    let case = Case::new(State::Open);
    unwrap(case.store.rename_file(&case.project, PAGE, "page.md"));
    let history = case.history_dir("page.md");
    unwrap(fs::write(history.join("manifest.json"), "{not json"));
    unwrap(case.store.delete_file(&case.project, "page.md"));
    assert!(!history.exists(), "the broken history stayed");
    case.shell("page.md", "# new");
    unwrap(case.store.rename_file(&case.project, "page.md", PAGE));
}

/// A write over a page changed outside the app (`od files write`, MCP
/// `write_file`, whose overwrite defaults to true) keeps what the page
/// held, as restore and edit do (decision #8).
#[test]
fn a_write_keeps_what_the_page_held() {
    let case = Case::new(State::OpenChanged);
    unwrap(
        case.store
            .write_file(&case.project, PAGE, b"<p>new</p>", true, None),
    );
    let kept = unwrap(versions::list_versions(&case.dir, PAGE))
        .iter()
        .filter_map(|v| versions::read_version(&case.dir, PAGE, &v.id).ok())
        .any(|(_, text)| text == "<p>shell</p>");
    assert!(kept, "the change made outside the app is in no version");
    assert_eq!(
        unwrap(fs::read_to_string(case.dir.join(PAGE))),
        "<p>new</p>"
    );
}

/// A page that is not UTF-8 cannot be kept in a version, so a write over
/// it is refused and the page stays, byte for byte (decision #8).
#[test]
fn a_write_over_a_page_that_is_not_utf8_leaves_it() {
    let case = Case::new(State::OpenNotUtf8);
    let res = case
        .store
        .write_file(&case.project, PAGE, b"<p>new</p>", true, None);
    assert!(
        matches!(&res, Err(StoreError::BadRequest(m)) if m.contains("UTF-8")),
        "{res:?}"
    );
    assert_eq!(
        unwrap(fs::read(case.dir.join(PAGE))),
        b"<p>c\xe0 ph\xea</p>"
    );
}

/// The page changed outside the app cannot be kept (its history folder
/// cannot be written): the write is refused before the disk changes, so
/// that change is not lost.
#[test]
fn a_write_whose_page_cannot_be_kept_leaves_it() {
    use std::os::unix::fs::PermissionsExt;
    let case = Case::new(State::OpenChanged);
    let history = case.history_dir(PAGE);
    let mode = |m| unwrap(fs::set_permissions(&history, fs::Permissions::from_mode(m)));
    mode(0o555);
    let res = case
        .store
        .write_file(&case.project, PAGE, b"<p>new</p>", true, None);
    mode(0o755);
    assert!(res.is_err(), "{res:?}");
    assert_eq!(
        unwrap(fs::read_to_string(case.dir.join(PAGE))),
        "<p>shell</p>"
    );
}

/// Listing a closed history (a GET of the Versions panel) hides it and
/// keeps its snapshots on disk (decision #8, invariant 14).
#[test]
fn listing_a_closed_history_keeps_its_snapshots() {
    for state in [State::ClosedDeleted, State::ClosedReplaced] {
        let case = Case::new(state);
        let before = case.page_snapshots();
        assert_eq!(before.len(), 2, "setup {state:?}");
        let list = unwrap(case.store.list_versions(&case.project, PAGE)).versions;
        assert_eq!(list.len(), 1, "{state:?}");
        let after = case.page_snapshots();
        assert!(
            after.is_superset(&before),
            "{state:?}: {before:?} -> {after:?}"
        );
        assert_eq!(after.len(), 3, "{state:?}");
    }
}

/// A hidden entry is no version of the page now: not read, not restored
/// by its id (#211), yet a comment's page is found by its digest.
#[test]
fn a_hidden_entry_is_read_only_by_its_digest() {
    let case = Case::new(State::ClosedDeleted);
    unwrap(case.store.list_versions(&case.project, PAGE));
    let old = case.old_id();
    assert!(matches!(
        case.store.read_version(&case.project, PAGE, &old),
        Err(StoreError::VersionNotFound)
    ));
    assert!(matches!(
        case.store.restore_version(&case.project, PAGE, &old, None),
        Err(StoreError::VersionNotFound)
    ));
    assert_eq!(
        unwrap(fs::read_to_string(case.dir.join(PAGE))),
        "<p>shell</p>"
    );
    let digest = versions::content_digest("<p>one</p>");
    assert_eq!(
        unwrap(versions::read_by_digest(&case.dir, PAGE, &digest)).as_deref(),
        Some("<p>one</p>")
    );
}

/// Closed and opened again twice: what each closing hid is kept, appended.
#[test]
fn a_history_closed_twice_keeps_both_hidden() {
    let case = Case::new(State::ClosedDeleted);
    case.write(PAGE, "<p>three</p>");
    unwrap(case.store.delete_file(&case.project, PAGE));
    case.shell(PAGE, "<p>four</p>");
    let list = unwrap(case.store.list_versions(&case.project, PAGE)).versions;
    assert_eq!(list.len(), 1);
    for text in ["<p>one</p>", "<p>two</p>", "<p>shell</p>", "<p>three</p>"] {
        let digest = versions::content_digest(text);
        assert_eq!(
            unwrap(versions::read_by_digest(&case.dir, PAGE, &digest)).as_deref(),
            Some(text),
            "{text}"
        );
    }
    assert_eq!(case.page_snapshots().len(), 5);
}

/// A manifest whose own entries are gone (none it can read) but that hid a
/// closed history: the next version starts the page again and keeps what
/// was hidden.
#[test]
fn a_history_with_no_entries_keeps_what_it_hid() {
    let case = Case::new(State::ClosedDeleted);
    unwrap(case.store.list_versions(&case.project, PAGE));
    let manifest = case.history_dir(PAGE).join("manifest.json");
    let mut json: serde_json::Value =
        unwrap(serde_json::from_str(&unwrap(fs::read_to_string(&manifest))));
    json["entries"] = serde_json::json!([]);
    unwrap(fs::write(&manifest, json.to_string()));
    case.write(PAGE, "<p>after</p>");
    let digest = versions::content_digest("<p>one</p>");
    assert_eq!(
        unwrap(versions::read_by_digest(&case.dir, PAGE, &digest)).as_deref(),
        Some("<p>one</p>")
    );
}

/// A page that is a link: the write is refused (no write through a link),
/// and what the link points to is never taken into the page's history.
#[test]
fn a_write_over_a_page_that_is_a_link_keeps_nothing_of_its_target() {
    let case = Case::new(State::Open);
    // In the project (one outside is refused as escaping it, before).
    let target = case.dir.join("other.html");
    unwrap(fs::write(&target, "<p>elsewhere</p>"));
    unwrap(fs::remove_file(case.dir.join(PAGE)));
    unwrap(std::os::unix::fs::symlink(&target, case.dir.join(PAGE)));
    let res = case
        .store
        .write_file(&case.project, PAGE, b"<p>new</p>", true, None);
    assert!(matches!(res, Err(StoreError::BadRequest(_))), "{res:?}");
    let digest = versions::content_digest("<p>elsewhere</p>");
    assert_eq!(
        unwrap(versions::read_by_digest(&case.dir, PAGE, &digest)),
        None
    );
    assert_eq!(unwrap(fs::read_to_string(&target)), "<p>elsewhere</p>");
}
