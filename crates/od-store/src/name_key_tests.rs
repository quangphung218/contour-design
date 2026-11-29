//! A project's file names compare one way on every disk: as macOS and
//! Windows do by default (case ignored, NFC and NFD one name), also where
//! the disk tells them apart (Linux, a case-sensitive volume). A file the
//! user has is never written over, nor joined by a second file that is
//! the same one on a Mac (#225, #242, #94).
//!
//! The asserts hold on every disk: no test sets up two names that one
//! disk folds, and each looks at what is on disk, not at what came back.

use crate::data_dir::DataDir;
use crate::error::StoreError;
use crate::paths::{as_on_disk, name_key};
use crate::store::Store;
use od_contracts::{CommentRect, CreateCommentRequest, CreateProjectRequest};
use std::fs;
use std::path::PathBuf;

/// `mẩu.png` composed (NFC), as Windows and the browser send it.
const MAU_NFC: &str = "m\u{1ea9}u.png";
/// `mẩu.png` decomposed (NFD), as macOS may send it.
const MAU_NFD: &str = "ma\u{302}\u{309}u.png";

struct Project {
    _tmp: tempfile::TempDir,
    store: Store,
    id: String,
    conversation: String,
    dir: PathBuf,
}

fn project() -> Project {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let store = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
    let (project, conversation) = store
        .create_project(CreateProjectRequest {
            name: "p".into(),
            ..CreateProjectRequest::default()
        })
        .unwrap_or_else(|e| panic!("{e}"));
    let dir = store
        .project_root(&project)
        .unwrap_or_else(|e| panic!("{e}"))
        .dir;
    fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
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
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|e| panic!("{e}"));
        }
        fs::write(path, bytes).unwrap_or_else(|e| panic!("{e}"));
    }

    /// The names in folder `rel` ("" for the project's), as on disk,
    /// sorted, hidden ones left out.
    fn names(&self, rel: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.dir.join(rel))
            .unwrap_or_else(|e| panic!("{e}"))
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort();
        names
    }

    fn bytes(&self, rel: &str) -> Vec<u8> {
        fs::read(self.dir.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }
}

#[test]
fn the_key_ignores_case_and_unicode_form() {
    assert_eq!(name_key("Logo.PNG"), name_key("logo.png"));
    assert_eq!(name_key(MAU_NFC), name_key(MAU_NFD));
    assert_eq!(name_key("MẨU.png"), name_key(MAU_NFD));
    assert_eq!(name_key("Assets/Logo.png"), "assets/logo.png");
    assert_ne!(name_key("màu.png"), name_key(MAU_NFC));
    assert_ne!(name_key("logo.png"), name_key("logo-1.png"));
}

#[test]
fn a_name_is_spelled_as_the_entry_on_disk() {
    let p = project();
    p.put("Assets/Logo.png", b"old");
    p.put(MAU_NFD, b"nfd");
    assert_eq!(as_on_disk(&p.dir, "assets/logo.png"), "Assets/Logo.png");
    assert_eq!(as_on_disk(&p.dir, MAU_NFC), MAU_NFD);
    assert_eq!(as_on_disk(&p.dir, "ASSETS/new.png"), "Assets/new.png");
    assert_eq!(as_on_disk(&p.dir, "other/Logo.png"), "other/Logo.png");
}

#[test]
fn an_upload_never_takes_a_name_that_differs_only_in_case() {
    let p = project();
    p.put("Logo.png", b"old");
    let up = p
        .store
        .upload_file(&p.id, None, "logo.png", b"new")
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(up.path, "logo-1.png");
    assert_eq!(p.names(""), ["Logo.png", "logo-1.png"]);
    assert_eq!(p.bytes("Logo.png"), b"old");
}

#[test]
fn an_upload_never_takes_a_name_that_differs_only_in_unicode_form() {
    let p = project();
    p.put(MAU_NFD, b"old");
    let up = p
        .store
        .upload_file(&p.id, None, MAU_NFC, b"new")
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(name_key(&up.path), name_key("mẩu-1.png"));
    assert_eq!(p.names("").len(), 2, "{:?}", p.names(""));
    assert_eq!(p.bytes(MAU_NFD), b"old");
}

#[test]
fn one_batch_with_two_names_alike_keeps_both() {
    let p = project();
    let up = p
        .store
        .upload_files(
            &p.id,
            None,
            &[
                ("Logo.png", b"one".as_slice()),
                ("logo.png", b"two"),
                (MAU_NFC, b"three"),
            ],
            None,
        )
        .unwrap_or_else(|e| panic!("{e}"));
    let paths: Vec<&str> = up.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths[..2], ["Logo.png", "logo-1.png"]);
    assert_eq!(p.bytes("Logo.png"), b"one");
    assert_eq!(p.bytes("logo-1.png"), b"two");
    // A second batch: `mẩu.png` sent decomposed is a new file.
    let again = p
        .store
        .upload_files(&p.id, None, &[(MAU_NFD, b"four")], None)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(name_key(&again[0].path), name_key("mẩu-1.png"));
    assert_eq!(p.bytes(&up[2].path), b"three");
}

#[test]
fn an_upload_into_a_folder_of_another_case_goes_into_that_folder() {
    let p = project();
    p.put("assets/a.png", b"a");
    let up = p
        .store
        .upload_file(&p.id, Some("Assets"), "b.png", b"b")
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(up.path, "assets/b.png");
    assert_eq!(p.names(""), ["assets"]);
}

#[test]
fn a_new_file_named_as_another_in_other_case_is_refused() {
    let p = project();
    p.put("Logo.png", b"old");
    p.put(MAU_NFD, b"nfd");
    for name in ["logo.png", MAU_NFC] {
        let res = p.store.write_file(&p.id, name, b"new", false, None);
        assert!(
            matches!(res, Err(StoreError::FileExists)),
            "{name}: {res:?}"
        );
        let res = p.store.create_file_exact(&p.id, name, b"new");
        assert!(
            matches!(res, Err(StoreError::FileExists)),
            "{name}: {res:?}"
        );
    }
    assert_eq!(p.bytes("Logo.png"), b"old");
    assert_eq!(p.bytes(MAU_NFD), b"nfd");
    assert_eq!(p.names("").len(), 2);
}

/// An overwrite of `logo.png` writes `Logo.png`, as the Mac does, and
/// says so: the history and comments are those of the file on disk.
#[test]
fn an_overwrite_writes_the_file_of_that_name_on_disk() {
    let p = project();
    p.put("Page.html", b"<p>old</p>");
    let file = p
        .store
        .write_file(&p.id, "page.html", b"<p>new</p>", true, None)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(file.path, "Page.html");
    assert_eq!(p.names(""), ["Page.html"]);
    assert_eq!(p.bytes("Page.html"), b"<p>new</p>");
}

/// The overwrite is of the file there: its comments stay (a new file at
/// a name drops those left by a file gone from it).
#[test]
fn an_overwrite_keeps_the_comments_of_the_file_on_disk() {
    let p = project();
    p.store
        .write_file(&p.id, "Page.html", b"<h1>old</h1>", true, None)
        .unwrap_or_else(|e| panic!("{e}"));
    p.store
        .create_comment(
            &p.id,
            &p.conversation,
            CreateCommentRequest {
                file_path: "Page.html".into(),
                selector: "h1".into(),
                label: "h1".into(),
                position: CommentRect {
                    x: 1.0,
                    y: 2.0,
                    width: 3.0,
                    height: 4.0,
                },
                note: "Make it red".into(),
                ..CreateCommentRequest::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
    p.store
        .write_file(&p.id, "page.html", b"<h1>new</h1>", true, None)
        .unwrap_or_else(|e| panic!("{e}"));
    let comments = p
        .store
        .list_comments(&p.id, &p.conversation)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(comments.len(), 1, "the comment on Page.html went");
}

#[test]
fn a_rename_onto_a_name_alike_is_refused() {
    let p = project();
    p.put("Logo.png", b"old");
    p.put("b.png", b"b");
    p.put(MAU_NFD, b"nfd");
    for to in ["logo.png", "LOGO.PNG", MAU_NFC] {
        let res = p.store.rename_file(&p.id, "b.png", to);
        assert!(matches!(res, Err(StoreError::FileExists)), "{to}: {res:?}");
    }
    assert_eq!(p.bytes("Logo.png"), b"old");
    assert_eq!(p.bytes("b.png"), b"b");
    assert_eq!(p.names("").len(), 3);
}

#[test]
fn a_file_renamed_to_its_own_name_in_other_case_takes_it() {
    let p = project();
    p.put("sub/a.html", b"<p>a</p>");
    let file = p
        .store
        .rename_file(&p.id, "sub/a.html", "SUB/A.html")
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(file.path, "sub/A.html");
    assert_eq!(p.names("sub"), ["A.html"]);
    assert_eq!(p.bytes("sub/A.html"), b"<p>a</p>");
}

#[test]
fn a_folder_moved_to_its_own_name_in_other_case_takes_it() {
    let p = project();
    p.put("assets/a.png", b"a");
    let (folder, moved) = p
        .store
        .move_folder(&p.id, "assets", "Assets")
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((folder.as_str(), moved), ("Assets", 1));
    assert_eq!(p.names(""), ["Assets"]);
    assert_eq!(p.bytes("Assets/a.png"), b"a");
}

#[test]
fn a_folder_moved_onto_a_name_alike_is_refused() {
    let p = project();
    p.put("assets/a.png", b"a");
    p.put("img/b.png", b"b");
    let res = p.store.move_folder(&p.id, "img", "Assets");
    assert!(matches!(res, Err(StoreError::FileExists)), "{res:?}");
    let res = p.store.move_folder(&p.id, "assets", "ASSETS/inner");
    assert!(
        matches!(res, Err(StoreError::BadRequest(_))),
        "into itself: {res:?}"
    );
    assert_eq!(p.names(""), ["assets", "img"]);
    assert_eq!(p.names("assets"), ["a.png"]);
}

#[test]
fn a_folder_made_as_another_in_other_case_is_that_folder() {
    let p = project();
    p.put("assets/a.png", b"a");
    let folder = p
        .store
        .create_folder(&p.id, "Assets")
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(folder, "assets");
    assert_eq!(p.names(""), ["assets"]);
}

/// Makes the history folder of page `name` a link to `elsewhere` (an
/// agent's shell can), as `versions::refuse_linked_history` finds it.
#[cfg(unix)]
fn link_history(p: &Project, name: &str, elsewhere: &std::path::Path) {
    use sha2::Digest as _;
    let root = p.dir.join(crate::versions::VERSION_ROOT);
    fs::create_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
    let digest = hex::encode(sha2::Sha256::digest(name.as_bytes()));
    std::os::unix::fs::symlink(elsewhere, root.join(&digest[..24]))
        .unwrap_or_else(|e| panic!("{e}"));
}

/// A new page sent as `pages/x.html` is written at `Pages/x.html`: the
/// history checked before writing is that page's, so a linked one is
/// refused before the page is on disk (invariant 3).
#[cfg(unix)]
#[test]
fn a_new_page_in_a_folder_of_another_case_checks_its_history_first() {
    let p = project();
    p.put("Pages/a.css", b"a{}");
    let elsewhere = p._tmp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap_or_else(|e| panic!("{e}"));
    link_history(&p, "Pages/x.html", &elsewhere);
    let res = p
        .store
        .create_file_exact(&p.id, "pages/x.html", b"<p>x</p>");
    assert!(res.is_err(), "{res:?}");
    assert_eq!(p.names("Pages"), ["a.css"], "written, then refused");
    assert!(
        fs::read_dir(&elsewhere)
            .unwrap_or_else(|e| panic!("{e}"))
            .next()
            .is_none()
    );
}

/// A rename to `pages/b.html` lands at `Pages/b.html`: that history is
/// the one checked before the file moves (invariant 3).
#[cfg(unix)]
#[test]
fn a_rename_into_a_folder_of_another_case_checks_its_history_first() {
    let p = project();
    p.put("Pages/a.css", b"a{}");
    p.put("b.html", b"<p>b</p>");
    let elsewhere = p._tmp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap_or_else(|e| panic!("{e}"));
    link_history(&p, "Pages/b.html", &elsewhere);
    // A rename sets the file's ctime, also when it is put back after.
    let changed = || {
        use std::os::unix::fs::MetadataExt as _;
        let m = fs::metadata(p.dir.join("b.html")).unwrap_or_else(|e| panic!("{e}"));
        (m.ctime(), m.ctime_nsec())
    };
    let before = changed();
    let res = p.store.rename_file(&p.id, "b.html", "pages/b.html");
    assert!(res.is_err(), "{res:?}");
    assert_eq!(changed(), before, "moved, then put back");
    assert_eq!(p.bytes("b.html"), b"<p>b</p>");
    assert_eq!(p.names("Pages"), ["a.css"]);
    assert!(
        fs::read_dir(&elsewhere)
            .unwrap_or_else(|e| panic!("{e}"))
            .next()
            .is_none()
    );
}

/// `mẩu.html` composed (NFC) and decomposed (NFD).
const MAU_HTML_NFC: &str = "m\u{1ea9}u.html";
const MAU_HTML_NFD: &str = "ma\u{302}\u{309}u.html";

/// Each pair is `(name on disk, the same name as an agent may send it)`:
/// in another case, or in another Unicode form.
const SENT_ALIKE: [(&str, &str); 2] = [("b.html", "B.html"), (MAU_HTML_NFD, MAU_HTML_NFC)];

impl Project {
    /// Page `rel` written by the app twice, so it has a history; it is put
    /// on disk first, so the name keeps its Unicode form.
    fn page_with_history(&self, rel: &str) {
        self.put(rel, b"<p>0</p>");
        for bytes in [b"<p>1</p>", b"<p>2</p>"] {
            self.store
                .write_file(&self.id, rel, bytes, true, None)
                .unwrap_or_else(|e| panic!("{rel}: {e}"));
        }
    }

    /// How many versions page `rel` lists.
    fn versions(&self, rel: &str) -> usize {
        self.store
            .list_versions(&self.id, rel)
            .unwrap_or_else(|e| panic!("{rel}: {e}"))
            .versions
            .len()
    }

    /// A comment on page `rel`.
    fn comment_on(&self, rel: &str) {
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
            .unwrap_or_else(|e| panic!("{e}"));
    }

    /// The pages the comments are on.
    fn commented(&self) -> Vec<String> {
        self.store
            .list_comments(&self.id, &self.conversation)
            .unwrap_or_else(|e| panic!("{e}"))
            .into_iter()
            .map(|c| c.file_path)
            .collect()
    }
}

/// A rename sent as `B.html` (or NFC) of the page `b.html` (or NFD) on
/// disk takes the page's history and comments along to the new name.
#[test]
fn a_file_renamed_by_a_name_alike_takes_its_history() {
    for (on_disk, sent) in SENT_ALIKE {
        let p = project();
        p.page_with_history(on_disk);
        p.comment_on(on_disk);
        let had = p.versions(on_disk);
        assert!(had >= 2, "{on_disk}: {had}");
        let file = p
            .store
            .rename_file(&p.id, sent, "c.html")
            .unwrap_or_else(|e| panic!("{sent}: {e}"));
        assert_eq!(file.path, "c.html");
        assert_eq!(p.names(""), ["c.html"], "{sent}");
        assert_eq!(
            p.versions("c.html"),
            had,
            "{sent}: the history stayed behind"
        );
        assert_eq!(p.commented(), ["c.html"], "{sent}");
    }
}

/// A move sent as `pages` (or NFC) of the folder `Pages` (or NFD) on
/// disk takes the histories of the pages in it along.
#[test]
fn a_folder_moved_by_a_name_alike_takes_its_histories() {
    for (on_disk, sent) in [("Pages", "pages"), (MAU_HTML_NFD, MAU_HTML_NFC)] {
        let p = project();
        let page = format!("{on_disk}/b.html");
        p.page_with_history(&page);
        p.comment_on(&page);
        let had = p.versions(&page);
        let (folder, moved) = p
            .store
            .move_folder(&p.id, sent, "docs")
            .unwrap_or_else(|e| panic!("{sent}: {e}"));
        assert_eq!((folder.as_str(), moved), ("docs", 1));
        assert_eq!(p.names(""), ["docs"], "{sent}");
        assert_eq!(
            p.versions("docs/b.html"),
            had,
            "{sent}: the history stayed behind"
        );
        assert_eq!(p.commented(), ["docs/b.html"], "{sent}");
    }
}

/// A delete sent as `B.html` (or NFC) closes the history of `b.html` (or
/// NFD) on disk and drops its comments: a new page there starts afresh.
#[test]
fn a_file_deleted_by_a_name_alike_closes_its_history() {
    for (on_disk, sent) in SENT_ALIKE {
        let p = project();
        p.page_with_history(on_disk);
        p.comment_on(on_disk);
        p.store
            .delete_file(&p.id, sent)
            .unwrap_or_else(|e| panic!("{sent}: {e}"));
        assert!(p.names("").is_empty(), "{sent}: {:?}", p.names(""));
        assert!(p.commented().is_empty(), "{sent}: {:?}", p.commented());
        p.put(on_disk, b"<p>new</p>");
        assert_eq!(p.versions(on_disk), 1, "{sent}: the old history is open");
    }
}

/// A folder delete sent as `pages` (or NFC) closes the histories of the
/// pages in `Pages` (or NFD) on disk.
#[test]
fn a_folder_deleted_by_a_name_alike_closes_its_histories() {
    for (on_disk, sent) in [("Pages", "pages"), (MAU_HTML_NFD, MAU_HTML_NFC)] {
        let p = project();
        let page = format!("{on_disk}/b.html");
        p.page_with_history(&page);
        p.comment_on(&page);
        let folder = p
            .store
            .delete_folder(&p.id, sent)
            .unwrap_or_else(|e| panic!("{sent}: {e}"));
        assert_eq!(folder, on_disk);
        assert!(p.names("").is_empty(), "{sent}: {:?}", p.names(""));
        assert!(p.commented().is_empty(), "{sent}: {:?}", p.commented());
        p.put(&page, b"<p>new</p>");
        assert_eq!(p.versions(&page), 1, "{sent}: the old history is open");
    }
}

/// A rename sent as `B.html` checks the history of `b.html`, the page on
/// disk, before the file moves (invariant 3).
#[cfg(unix)]
#[test]
fn a_rename_by_a_name_alike_checks_its_history_first() {
    let p = project();
    p.put("b.html", b"<p>b</p>");
    let elsewhere = p._tmp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap_or_else(|e| panic!("{e}"));
    link_history(&p, "b.html", &elsewhere);
    let changed = || {
        use std::os::unix::fs::MetadataExt as _;
        let m = fs::metadata(p.dir.join("b.html")).unwrap_or_else(|e| panic!("{e}"));
        (m.ctime(), m.ctime_nsec())
    };
    let before = changed();
    let res = p.store.rename_file(&p.id, "B.html", "c.html");
    // Refused for its history, not taken for a file that is not there.
    assert!(
        res.as_ref()
            .is_err_and(|e| !matches!(e, StoreError::FileNotFound)),
        "{res:?}"
    );
    assert_eq!(changed(), before, "moved, then put back");
    assert_eq!(p.names(""), ["b.html"]);
}

/// A move sent as `pages` whose histories cannot follow puts the folder
/// back as it was on disk, `Pages` (invariant 7).
#[cfg(unix)]
#[test]
fn a_folder_moved_by_a_name_alike_goes_back_under_its_own_name() {
    let p = project();
    p.put("Pages/b.html", b"<p>b</p>");
    let elsewhere = p._tmp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap_or_else(|e| panic!("{e}"));
    link_history(&p, "Pages/b.html", &elsewhere);
    let res = p.store.move_folder(&p.id, "pages", "docs");
    assert!(
        res.as_ref()
            .is_err_and(|e| !matches!(e, StoreError::FileNotFound)),
        "{res:?}"
    );
    assert_eq!(p.names(""), ["Pages"]);
    assert_eq!(p.bytes("Pages/b.html"), b"<p>b</p>");
}

/// A delete sent as `pages/b.html` of a page gone already from `Pages/`
/// (the agent's shell, Finder) still drops the comments on `Pages/b.html`.
#[test]
fn a_file_gone_and_deleted_by_a_name_alike_drops_its_comments() {
    let p = project();
    p.put("Pages/a.css", b"a{}");
    p.page_with_history("Pages/b.html");
    p.comment_on("Pages/b.html");
    fs::remove_file(p.dir.join("Pages/b.html")).unwrap_or_else(|e| panic!("{e}"));
    let res = p.store.delete_file(&p.id, "pages/b.html");
    assert!(matches!(res, Err(StoreError::FileNotFound)), "{res:?}");
    assert!(p.commented().is_empty(), "{:?}", p.commented());
}

impl Project {
    /// How many page histories the project keeps (`.file-versions/*`).
    fn histories(&self) -> usize {
        fs::read_dir(self.dir.join(crate::versions::VERSION_ROOT))
            .map(|dir| {
                dir.filter(|e| e.as_ref().is_ok_and(|e| e.path().is_dir()))
                    .count()
            })
            .unwrap_or(0)
    }
}

/// The history of `b.html` (or NFD) on disk is the one listed and read
/// when the page is sent as `B.html` (or NFC): no second history starts
/// under the name sent.
#[test]
fn a_history_listed_and_read_by_a_name_alike_is_the_pages() {
    for (on_disk, sent) in SENT_ALIKE {
        let p = project();
        p.page_with_history(on_disk);
        let had = p.versions(on_disk);
        let listed = p
            .store
            .list_versions(&p.id, sent)
            .unwrap_or_else(|e| panic!("{sent}: {e}"));
        assert_eq!(listed.file.path, on_disk);
        assert_eq!(listed.versions.len(), had, "{sent}: another history");
        for v in &listed.versions {
            p.store
                .read_version(&p.id, sent, &v.id)
                .unwrap_or_else(|e| panic!("{sent} {}: {e}", v.id));
        }
        assert_eq!(p.histories(), 1, "{sent}");
    }
}

/// A restore sent as `B.html` (or NFC) restores the version of `b.html`
/// (or NFD) on disk, keeps what the page held in that history first, and
/// writes the page there.
#[test]
fn a_version_restored_by_a_name_alike_is_the_pages() {
    for (on_disk, sent) in SENT_ALIKE {
        let p = project();
        p.page_with_history(on_disk);
        p.put(on_disk, b"<p>outside</p>");
        let listed = p
            .store
            .list_versions(&p.id, on_disk)
            .unwrap_or_else(|e| panic!("{e}"));
        let had = listed.versions.len();
        let old = listed
            .versions
            .iter()
            .find(|v| !v.current)
            .unwrap_or_else(|| panic!("{on_disk}: one version"));
        let (_, text) = p
            .store
            .read_version(&p.id, on_disk, &old.id)
            .unwrap_or_else(|e| panic!("{e}"));
        let (file, _) = p
            .store
            .restore_version(&p.id, sent, &old.id, None)
            .unwrap_or_else(|e| panic!("{sent}: {e}"));
        assert_eq!(file.path, on_disk);
        assert_eq!(p.names(""), [on_disk], "{sent}");
        assert_eq!(p.bytes(on_disk), text.as_bytes(), "{sent}");
        // The page as changed outside, and the restore.
        assert_eq!(p.versions(on_disk), had + 2, "{sent}");
        assert_eq!(p.histories(), 1, "{sent}");
    }
}

/// An edit or a replace sent as `B.html` (or NFC) writes `b.html` (or
/// NFD) on disk and records the version in its history, not a second.
#[test]
fn a_page_edited_by_a_name_alike_keeps_its_history() {
    type Op = fn(&Project, &str);
    let ops: [(&str, Op); 3] = [
        ("edit", |p, sent| {
            let follow = crate::SlideFollow {
                rebase: &|_, _, _, _| crate::Rebased::Kept,
                known: None,
            };
            p.store
                .edit_html_tracked::<StoreError>(&p.id, sent, "edit", &follow, |_| {
                    Ok("<p>3</p>".into())
                })
                .map(drop)
                .unwrap_or_else(|e| panic!("{sent}: {e}"));
        }),
        ("replace", |p, sent| {
            p.store
                .replace_file(&p.id, sent, b"<p>3</p>", "replace")
                .map(drop)
                .unwrap_or_else(|e| panic!("{sent}: {e}"));
        }),
        ("version", |p, sent| {
            p.put(&as_on_disk(&p.dir, sent), b"<p>3</p>");
            p.store
                .create_version(&p.id, sent, od_contracts::CreateVersionRequest::default())
                .map(drop)
                .unwrap_or_else(|e| panic!("{sent}: {e}"));
        }),
    ];
    for (op, run) in ops {
        for (on_disk, sent) in SENT_ALIKE {
            let p = project();
            p.page_with_history(on_disk);
            let had = p.versions(on_disk);
            run(&p, sent);
            assert_eq!(p.names(""), [on_disk], "{op} {sent}");
            assert_eq!(p.bytes(on_disk), b"<p>3</p>", "{op} {sent}");
            assert_eq!(p.versions(on_disk), had + 1, "{op} {sent}");
            assert_eq!(p.histories(), 1, "{op} {sent}: a second history");
        }
    }
}

/// A file that is no page replaced by a name alike is the file on disk.
#[test]
fn a_file_replaced_by_a_name_alike_is_the_file_on_disk() {
    for (on_disk, sent) in [("b.css", "B.css"), (MAU_NFD, MAU_NFC)] {
        let p = project();
        p.put(on_disk, b"a");
        let file = p
            .store
            .replace_file(&p.id, sent, b"b", "replace")
            .unwrap_or_else(|e| panic!("{sent}: {e}"));
        assert_eq!(file.path, on_disk);
        assert_eq!(p.names(""), [on_disk], "{sent}");
        assert_eq!(p.bytes(on_disk), b"b", "{sent}");
    }
}

/// A comment sent on `B.html` (or NFC), and an image sent as `A.png`, are
/// kept under the names on disk: they follow a rename of the page.
#[test]
fn a_comment_sent_by_a_name_alike_follows_its_page() {
    for (on_disk, sent) in SENT_ALIKE {
        let p = project();
        p.put(on_disk, b"<p>b</p>");
        p.put("comments/a.png", b"\x89PNG\r\n\x1a\n");
        let comment = p
            .store
            .create_comment(
                &p.id,
                &p.conversation,
                CreateCommentRequest {
                    file_path: sent.into(),
                    selector: "p".into(),
                    label: "p".into(),
                    note: "Make it red".into(),
                    attachments: vec!["comments/A.png".into()],
                    ..CreateCommentRequest::default()
                },
            )
            .unwrap_or_else(|e| panic!("{sent}: {e}"));
        assert_eq!(comment.file_path, on_disk);
        let images: Vec<&str> = comment
            .attachments
            .iter()
            .map(|a| a.path.as_str())
            .collect();
        assert_eq!(images, ["comments/a.png"], "{sent}");
        p.store
            .rename_file(&p.id, on_disk, "c.html")
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            p.commented(),
            ["c.html"],
            "{sent}: the comment stayed behind"
        );
    }
}
