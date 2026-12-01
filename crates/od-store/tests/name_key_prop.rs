//! A name sent in another spelling of one the disk has (`STRASSE.html`
//! for `Straße.html`, `MẨU` NFD for `mẩu`) is that file, on every disk, as
//! APFS takes it: what the store records under the name (history,
//! comments) never splits in two, and nothing lands beside the file.
//! Properties over `od_testkit::alike_pair`; the examples per op are
//! `src/name_key_tests.rs`. Each property replays a fix: ed43f357 (a
//! write), a7fb4ce7 (a history read), 0a5e9b67 (a rename or move).
//!
//! Only the store's public API, as it was before those fixes: the test
//! builds on that code too.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use od_contracts::{CreateCommentRequest, CreateProjectRequest};
use od_store::{DataDir, Store};
use proptest::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};

/// Cases per property: each opens a store and writes a project.
const CASES: u32 = 32;

/// Where a rename or move goes: a `-` no `od_testkit::stem` holds, so no
/// name generated is (or is alike) the target.
const MOVED_PAGE: &str = "moved-page.html";
const MOVED_DIR: &str = "moved-dir";

struct Project {
    _tmp: tempfile::TempDir,
    store: Store,
    id: String,
    conversation: String,
    dir: PathBuf,
}

fn project() -> Project {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(DataDir::new(tmp.path())).unwrap();
    let (project, conversation) = store
        .create_project(CreateProjectRequest {
            name: "p".into(),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    let dir = store.project_root(&project).unwrap().dir;
    fs::create_dir_all(&dir).unwrap();
    Project {
        _tmp: tmp,
        store,
        id: project.id,
        conversation,
        dir,
    }
}

impl Project {
    /// A file put there outside the app (Finder, the agent's shell).
    fn put(&self, rel: &str, bytes: &[u8]) {
        let path = self.dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// Page `rel` put on disk (so its name keeps its form), then written
    /// by the app twice: it has a history and a comment.
    fn page_with_history(&self, rel: &str) -> usize {
        self.put(rel, b"<p>0</p>");
        for bytes in [b"<p>1</p>", b"<p>2</p>"] {
            self.store
                .write_file(&self.id, rel, bytes, true, None)
                .unwrap();
        }
        self.store
            .create_comment(
                &self.id,
                &self.conversation,
                CreateCommentRequest {
                    file_path: rel.into(),
                    selector: "p".into(),
                    label: "p".into(),
                    note: "Make it red".into(),
                    ..CreateCommentRequest::default()
                },
            )
            .unwrap();
        self.versions(rel)
    }

    fn versions(&self, rel: &str) -> usize {
        self.store
            .list_versions(&self.id, rel)
            .map(|v| v.versions.len())
            .unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    /// The names in folder `rel` as on disk, sorted, hidden ones left out.
    fn names(&self, rel: &str) -> Vec<String> {
        names_in(&self.dir.join(rel))
    }

    fn bytes(&self, rel: &str) -> Vec<u8> {
        fs::read(self.dir.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    /// How many page histories the project keeps (`.file-versions/*`).
    fn histories(&self) -> usize {
        fs::read_dir(self.dir.join(".file-versions"))
            .map(|d| {
                d.filter(|e| e.as_ref().is_ok_and(|e| e.path().is_dir()))
                    .count()
            })
            .unwrap_or(0)
    }

    fn commented(&self) -> Vec<String> {
        self.store
            .list_comments(&self.id, &self.conversation)
            .unwrap()
            .into_iter()
            .map(|c| c.file_path)
            .collect()
    }
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();
    names
}

/// Whether this disk keeps `x` and `X` as two files (Linux, a
/// case-sensitive APFS volume as `TMPDIR`).
fn disk_tells_case_apart() -> bool {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("x"), b"").unwrap();
    !tmp.path().join("X").exists()
}

proptest! {
    #![proptest_config(od_testkit::config_cases(CASES))]

    /// A write sent by a name alike writes the page on disk and records
    /// it in that page's history (ed43f357).
    #[test]
    fn a_write_by_a_name_alike_is_the_page_on_disk((a, b) in od_testkit::alike_pair()) {
        let p = project();
        let (a, b) = (format!("{a}.html"), format!("{b}.html"));
        let had = p.page_with_history(&a);
        p.store.write_file(&p.id, &b, b"<p>3</p>", true, None)
            .unwrap_or_else(|e| panic!("{b}: {e}"));
        prop_assert_eq!(p.names(""), [a.clone()], "{:?} beside {:?}", b, a);
        prop_assert_eq!(p.bytes(&a), b"<p>3</p>");
        prop_assert_eq!(p.histories(), 1, "a second history for {:?}", b);
        prop_assert_eq!(p.versions(&a), had + 1);
    }

    /// The history listed and read by a name alike is the page's
    /// (a7fb4ce7): no second one starts under the name sent.
    #[test]
    fn a_history_read_by_a_name_alike_is_the_pages((a, b) in od_testkit::alike_pair()) {
        let p = project();
        let (a, b) = (format!("{a}.html"), format!("{b}.html"));
        let had = p.page_with_history(&a);
        let listed = p.store.list_versions(&p.id, &b)
            .unwrap_or_else(|e| panic!("{b}: {e}"));
        prop_assert_eq!(&listed.file.path, &a);
        prop_assert_eq!(listed.versions.len(), had, "{:?}: another history", b);
        for v in &listed.versions {
            p.store.read_version(&p.id, &b, &v.id)
                .unwrap_or_else(|e| panic!("{b} {}: {e}", v.id));
        }
        prop_assert_eq!(p.histories(), 1);
    }

    /// A rename sent by a name alike takes the page's history and comments
    /// to the new name (0a5e9b67).
    #[test]
    fn a_rename_by_a_name_alike_takes_the_history((a, b) in od_testkit::alike_pair()) {
        let p = project();
        let (a, b) = (format!("{a}.html"), format!("{b}.html"));
        let had = p.page_with_history(&a);
        p.store.rename_file(&p.id, &b, MOVED_PAGE).unwrap_or_else(|e| panic!("{b}: {e}"));
        prop_assert_eq!(p.names(""), [MOVED_PAGE]);
        prop_assert_eq!(p.versions(MOVED_PAGE), had, "{:?}: the history stayed behind", b);
        prop_assert_eq!(p.commented(), [MOVED_PAGE]);
    }

    /// A folder moved by a name alike takes the histories in it (0a5e9b67).
    #[test]
    fn a_move_by_a_name_alike_takes_the_histories((a, b) in od_testkit::alike_pair()) {
        let p = project();
        let page = format!("{a}/x.html");
        let had = p.page_with_history(&page);
        p.store.move_folder(&p.id, &b, MOVED_DIR).unwrap_or_else(|e| panic!("{b}: {e}"));
        prop_assert_eq!(p.names(""), [MOVED_DIR]);
        prop_assert_eq!(p.versions(&format!("{MOVED_DIR}/x.html")), had, "{:?}: the history stayed behind", b);
        prop_assert_eq!(p.commented(), [format!("{MOVED_DIR}/x.html")]);
    }

    /// A file renamed to its own name in another case or folding takes
    /// that name, its history along (`Straße.html` → `STRASSE.html`).
    #[test]
    fn a_rename_to_its_own_name_alike_takes_it((a, b) in od_testkit::case_pair()) {
        let p = project();
        let (a, b) = (format!("{a}.html"), format!("{b}.html"));
        let had = p.page_with_history(&a);
        let file = p.store.rename_file(&p.id, &a, &b).unwrap_or_else(|e| panic!("{a} → {b}: {e}"));
        prop_assert_eq!(&file.path, &b);
        prop_assert_eq!(p.names(""), [b.clone()]);
        prop_assert_eq!(p.bytes(&b), b"<p>2</p>");
        prop_assert_eq!(p.versions(&b), had);
    }

    /// A folder moved to its own name in another case or folding takes it.
    #[test]
    fn a_move_to_its_own_name_alike_takes_it((a, b) in od_testkit::case_pair()) {
        let p = project();
        let had = p.page_with_history(&format!("{a}/x.html"));
        let (folder, moved) = p.store.move_folder(&p.id, &a, &b)
            .unwrap_or_else(|e| panic!("{a} → {b}: {e}"));
        prop_assert_eq!((folder.as_str(), moved), (b.as_str(), 1));
        prop_assert_eq!(p.names(""), [b.clone()]);
        prop_assert_eq!(p.versions(&format!("{b}/x.html")), had);
    }

    /// Where the disk already holds both names (Linux), the one sent byte
    /// for byte is the one renamed, and the other keeps its history.
    #[test]
    fn of_two_names_alike_on_disk_the_one_sent_is_renamed((a, b) in od_testkit::case_pair()) {
        if !disk_tells_case_apart() {
            return Ok(());
        }
        let p = project();
        let (a, b) = (format!("{a}.html"), format!("{b}.html"));
        let had = p.page_with_history(&a);
        p.put(&b, b"<p>b</p>");
        p.store.rename_file(&p.id, &b, MOVED_PAGE).unwrap_or_else(|e| panic!("{b}: {e}"));
        let mut want = vec![a.clone(), MOVED_PAGE.to_owned()];
        want.sort();
        prop_assert_eq!(p.names(""), want);
        prop_assert_eq!(p.bytes(MOVED_PAGE), b"<p>b</p>");
        prop_assert_eq!(p.bytes(&a), b"<p>2</p>");
        prop_assert_eq!(p.versions(&a), had);
    }
}

/// The targets of the renames and moves above hold a `-`, which no
/// generated name does: a target alike a name generated (`c` for `C`)
/// failed a few runs in a hundred (`FileExists`, "cannot move into itself").
#[test]
fn no_name_generated_is_a_target() {
    use proptest::strategy::ValueTree as _;
    assert!(MOVED_PAGE.contains('-') && MOVED_DIR.contains('-'));
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let pairs = (od_testkit::alike_pair(), od_testkit::case_pair());
    for _ in 0..2000 {
        let ((a, b), (c, d)) = pairs.new_tree(&mut runner).unwrap().current();
        for name in [a, b, c, d] {
            assert!(!name.contains('-'), "{name:?}");
        }
    }
}

/// One op of a test, by its name.
type Op<'a> = (&'a str, &'a dyn Fn(&Project));

/// The app's own folders, spelled so that only full case folding finds
/// them (`ſ` is `s`, `ﬁ` is `fi` on APFS): no write, upload, rename, move
/// or new folder lands in them, on any disk. (A write may land beside,
/// as `_open-deſign`: a leading dot becomes `_`.)
#[test]
fn nothing_lands_in_an_app_folder_spelled_by_folding() {
    for folder in [".open-deſign", ".ﬁle-versions", ".OPEN-DEſIGN"] {
        let target = format!("{folder}/x.html");
        let ops: [Op; 6] = [
            ("write", &|p| {
                drop(p.store.write_file(&p.id, &target, b"x", true, None))
            }),
            ("upload", &|p| {
                drop(
                    p.store
                        .upload_files(&p.id, Some(folder), &[("x.png", b"x")], None),
                );
            }),
            ("rename", &|p| {
                drop(p.store.rename_file(&p.id, "a.html", &target))
            }),
            ("new folder", &|p| {
                drop(p.store.create_folder(&p.id, &format!("{folder}/sub")))
            }),
            ("move into", &|p| {
                drop(p.store.move_folder(&p.id, "dir", &format!("{folder}/dir")))
            }),
            ("move onto", &|p| {
                drop(p.store.move_folder(&p.id, "dir", folder))
            }),
        ];
        for (op, run) in ops {
            let p = project();
            p.page_with_history("a.html");
            p.put("dir/b.png", b"b");
            let manifest = p.bytes(".open-design/project.json");
            run(&p);
            for app in [".open-design", ".file-versions"] {
                for name in ["x.html", "x.png", "sub", "dir"] {
                    let path = p.dir.join(app).join(name);
                    assert!(!path.exists(), "{op} {folder}: {}", path.display());
                }
            }
            assert_eq!(
                p.bytes(".open-design/project.json"),
                manifest,
                "{op} {folder}"
            );
        }
    }
}
