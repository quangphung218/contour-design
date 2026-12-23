//! A duplicate made off the list (#439): one flush for the whole copy, and
//! a failure at each step after the folder is in place leaves nothing.

use crate::data_dir::DataDir;
use crate::files::SYNCS;
use crate::store::{Store, test_hooks};
use od_contracts::CreateProjectRequest;
use std::fs;
use std::path::Path;

fn store(dir: &Path) -> Store {
    Store::open(DataDir::new(dir)).unwrap_or_else(|e| panic!("{e}"))
}

fn source(store: &Store, files: usize) -> String {
    let (project, _) = store
        .create_project(CreateProjectRequest {
            name: "Source".into(),
            ..CreateProjectRequest::default()
        })
        .unwrap_or_else(|e| panic!("{e}"));
    for i in 0..files {
        store
            .write_file(&project.id, &format!("p{i}.html"), b"<p>x</p>", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
    }
    project.id
}

fn folders(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir.join("projects"))
        .unwrap_or_else(|e| panic!("{e}"))
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    out.sort();
    out
}

/// A copy of 40 files syncs no file of its own: the folder is flushed
/// once (before: one `sync_data` a file, ~6 ms each on a Mac).
#[test]
fn a_copy_is_flushed_once_not_file_by_file() {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let s = store(tmp.path());
    let id = source(&s, 40);
    let before = SYNCS.with(std::cell::Cell::get);
    let copy = s
        .duplicate_project(&id, None)
        .unwrap_or_else(|e| panic!("{e}"));
    let synced = SYNCS.with(std::cell::Cell::get) - before;
    assert_eq!(copy.copied_files.len(), 40);
    // The project's manifest, written as every app file.
    assert!(synced <= 2, "{synced} files synced one by one");
}

/// The folder in place, the row not committed: the folder goes too.
#[test]
fn a_failure_between_the_rename_and_the_commit_leaves_nothing() {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let s = store(tmp.path());
    let id = source(&s, 3);
    let before = folders(tmp.path());
    test_hooks::fail_before_commit();
    assert!(s.duplicate_project(&id, None).is_err());
    assert_eq!(folders(tmp.path()), before);
    assert_eq!(s.list_projects().unwrap_or_else(|e| panic!("{e}")).len(), 1);
    // The next one is made.
    s.duplicate_project(&id, None)
        .unwrap_or_else(|e| panic!("{e}"));
}

/// A history that cannot be read fails the copy (a page left without its
/// versions looks like one that never had any): nothing is left, the
/// original keeps all it had. A file that cannot is named instead
/// (`tests/duplicate.rs`).
#[cfg(unix)]
#[test]
fn a_copy_that_cannot_read_a_history_leaves_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let s = store(tmp.path());
    let id = source(&s, 3);
    let dir = s
        .project_root(&s.get_project(&id).unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{e}"))
        .dir;
    let before = folders(tmp.path());
    let mode = |p: &Path, m| fs::set_permissions(p, fs::Permissions::from_mode(m));
    let locked = dir.join(crate::versions::VERSION_ROOT);
    let was = fs::metadata(&locked)
        .unwrap_or_else(|e| panic!("{e}"))
        .permissions()
        .mode();
    mode(&locked, 0o000).unwrap_or_else(|e| panic!("{e}"));
    let res = s.duplicate_project(&id, None);
    mode(&locked, was).unwrap_or_else(|e| panic!("{e}"));
    assert!(res.is_err());
    assert_eq!(folders(tmp.path()), before);
    assert_eq!(s.list_projects().unwrap_or_else(|e| panic!("{e}")).len(), 1);
    assert_eq!(s.list_files(&id).unwrap_or_else(|e| panic!("{e}")).len(), 3);
}

/// The daemon closing mid-copy: the copy stops at its next file, not after
/// all of them (a SIGTERM waited ~50 s for 10 000 files).
#[test]
fn a_copy_stops_at_the_file_after_the_stop() {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let s = store(tmp.path());
    let id = source(&s, 10);
    let before = folders(tmp.path());
    test_hooks::stop_after(2);
    assert!(s.duplicate_project(&id, None).is_err());
    assert_eq!(
        test_hooks::copied_after_stop(),
        0,
        "copied on after the stop"
    );
    assert_eq!(folders(tmp.path()), before);
}

/// A file not there between the list and its read (a build tool writes
/// `dist` again) fails no copy and is named: the user may delete the
/// original, trusting the copy.
#[test]
fn a_file_deleted_once_listed_fails_no_copy() {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let s = store(tmp.path());
    let id = source(&s, 3);
    test_hooks::once_listed(|dir| std::fs::remove_file(dir.join("p1.html")).unwrap_or_default());
    let copy = s
        .duplicate_project(&id, None)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(copy.copied_files.len(), 2);
    let left = copy.left_out.map(|l| l.paths);
    assert_eq!(left, Some(vec!["p1.html".to_owned()]));
}

/// A folder given a new name between the list and its read: its files are in
/// the project still and not in the copy, so each is named.
#[test]
fn the_files_of_a_folder_renamed_once_listed_are_named() {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let s = store(tmp.path());
    let id = source(&s, 3);
    for name in ["css/a.css", "css/z.css"] {
        s.write_file(&id, name, b"plain", false, None)
            .unwrap_or_else(|e| panic!("{e}"));
    }
    test_hooks::once_listed(|dir| {
        std::fs::rename(dir.join("css"), dir.join("styles")).unwrap_or_else(|e| panic!("{e}"));
    });
    let copy = s
        .duplicate_project(&id, None)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(copy.copied_files.len(), 3);
    let left = copy.left_out.map(|l| l.paths);
    assert_eq!(
        left,
        Some(vec!["css/a.css".to_owned(), "css/z.css".to_owned()])
    );
}

/// A file, or the folder it is in, made a link out of the project after the
/// list: named, and nothing behind the link is copied.
#[cfg(unix)]
#[test]
fn a_file_made_a_link_once_listed_is_named_not_copied() {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let s = store(tmp.path());
    let id = source(&s, 3);
    s.write_file(&id, "css/z.css", b"plain", false, None)
        .unwrap_or_else(|e| panic!("{e}"));
    test_hooks::once_listed(|dir| {
        let swap = || -> std::io::Result<()> {
            let outside = dir.join("../../outside");
            std::fs::create_dir(&outside)?;
            std::fs::write(outside.join("z.css"), "SECRET")?;
            std::fs::remove_file(dir.join("p1.html"))?;
            std::os::unix::fs::symlink(outside.join("z.css"), dir.join("p1.html"))?;
            std::fs::remove_dir_all(dir.join("css"))?;
            std::os::unix::fs::symlink(&outside, dir.join("css"))
        };
        swap().unwrap_or_else(|e| panic!("{e}"));
    });
    let copy = s
        .duplicate_project(&id, None)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(copy.copied_files.len(), 2);
    let left = copy.left_out.map(|l| l.paths);
    assert_eq!(
        left,
        Some(vec!["css/z.css".to_owned(), "p1.html".to_owned()])
    );
}
