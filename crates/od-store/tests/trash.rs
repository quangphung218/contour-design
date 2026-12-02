//! A delete the user asks for goes to the system's trash (#449), here a
//! fake one: the `test-trash` folder of the data dir, or none at all.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use od_contracts::{CreateProjectRequest, ProjectMetadata};
use od_fs::trash::{FolderBin, NoBin};
use od_store::{DataDir, Store, StoreError, TEST_TRASH};
use std::path::Path;
use std::sync::Arc;

fn open(dir: &Path) -> Store {
    Store::open(DataDir::new(dir)).unwrap()
}

/// A store whose trash is not there (Linux with none, a network volume).
fn open_with_no_trash(dir: &Path) -> Store {
    open(dir).with_bin(Arc::new(NoBin))
}

fn bin(dir: &Path) -> FolderBin {
    FolderBin::new(dir.join(TEST_TRASH))
}

fn project(store: &Store) -> (String, std::path::PathBuf) {
    let (p, _) = store
        .create_project(CreateProjectRequest {
            name: "P".to_owned(),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    store
        .write_file(&p.id, "pages/a.html", b"<p>a</p>", true, None)
        .unwrap();
    store
        .write_file(&p.id, "index.html", b"<p>i</p>", true, None)
        .unwrap();
    let dir = store.data_dir().projects_dir().join(&p.id);
    (p.id, dir)
}

fn imported(store: &Store, folder: &Path) -> String {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join("README.md"), "mine").unwrap();
    let (p, _) = store
        .create_project(CreateProjectRequest {
            name: "Mine".to_owned(),
            metadata: Some(ProjectMetadata {
                base_dir: Some(folder.display().to_string()),
                ..ProjectMetadata::default()
            }),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    p.id
}

#[test]
fn a_deleted_file_goes_to_the_trash() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let (id, dir) = project(&store);
    store.delete_file(&id, "index.html").unwrap();
    assert!(!dir.join("index.html").exists());
    let kept = bin(tmp.path()).find("index.html").unwrap();
    assert_eq!(std::fs::read(kept).unwrap(), b"<p>i</p>");
}

#[test]
fn a_file_in_the_users_own_folder_goes_to_the_trash() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let store = open(&data);
    let folder = tmp.path().join("Documents/site");
    let id = imported(&store, &folder);
    store.delete_file(&id, "README.md").unwrap();
    assert!(!folder.join("README.md").exists());
    assert_eq!(
        std::fs::read_to_string(bin(&data).find("README.md").unwrap()).unwrap(),
        "mine"
    );
}

#[test]
fn a_deleted_folder_goes_to_the_trash_whole() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let (id, dir) = project(&store);
    store.delete_folder(&id, "pages").unwrap();
    assert!(!dir.join("pages").exists());
    let kept = bin(tmp.path()).find("pages").unwrap();
    assert_eq!(std::fs::read(kept.join("a.html")).unwrap(), b"<p>a</p>");
}

#[test]
fn a_managed_project_goes_to_the_trash_and_its_row_goes() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let (id, dir) = project(&store);
    store.delete_project(&id).unwrap();
    assert!(!dir.exists());
    assert!(matches!(
        store.get_project(&id),
        Err(StoreError::ProjectNotFound)
    ));
    let kept = bin(tmp.path()).find(&id).unwrap();
    assert_eq!(std::fs::read(kept.join("index.html")).unwrap(), b"<p>i</p>");
}

#[test]
fn an_imported_project_leaves_its_folder_where_it_is() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let store = open(&data);
    let folder = tmp.path().join("Documents/site");
    let id = imported(&store, &folder);
    store.delete_project(&id).unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.join("README.md")).unwrap(),
        "mine"
    );
    assert!(bin(&data).names().is_empty());
    assert!(store.get_project(&id).is_err());
}

/// Deleted for good (no trash here), the folder is still the user's own.
#[test]
fn an_imported_project_deleted_for_good_keeps_its_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let store = open_with_no_trash(&data);
    let folder = tmp.path().join("Documents/site");
    let id = imported(&store, &folder);
    store.delete_project_permanently(&id).unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.join("README.md")).unwrap(),
        "mine"
    );
    assert!(store.get_project(&id).is_err());
}

#[test]
fn a_delete_the_trash_cannot_take_changes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open_with_no_trash(tmp.path());
    let (id, dir) = project(&store);
    let before = store
        .list_versions(&id, "index.html")
        .unwrap()
        .versions
        .len();
    assert!(matches!(
        store.delete_file(&id, "index.html"),
        Err(StoreError::TrashUnavailable)
    ));
    assert!(matches!(
        store.delete_folder(&id, "pages"),
        Err(StoreError::TrashUnavailable)
    ));
    assert!(matches!(
        store.delete_project(&id),
        Err(StoreError::TrashUnavailable)
    ));
    assert!(dir.join("index.html").is_file());
    assert!(dir.join("pages/a.html").is_file());
    assert!(store.get_project(&id).is_ok());
    // Its history is not closed: the page lists the versions it had.
    assert_eq!(
        store
            .list_versions(&id, "index.html")
            .unwrap()
            .versions
            .len(),
        before
    );
}

#[test]
fn deleted_for_good_when_the_user_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open_with_no_trash(tmp.path());
    let (id, dir) = project(&store);
    store.delete_file_permanently(&id, "index.html").unwrap();
    store.delete_folder_permanently(&id, "pages").unwrap();
    assert!(!dir.join("index.html").exists());
    assert!(!dir.join("pages").exists());
    store.delete_project_permanently(&id).unwrap();
    assert!(!dir.exists());
    assert!(store.get_project(&id).is_err());
}

#[test]
fn a_project_whose_folder_is_gone_already_loses_its_row() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let (id, dir) = project(&store);
    std::fs::remove_dir_all(&dir).unwrap();
    store.delete_project(&id).unwrap();
    assert!(store.get_project(&id).is_err());
}

#[cfg(unix)]
#[test]
fn a_project_folder_made_a_link_goes_as_the_link() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let store = open(&data);
    let (id, dir) = project(&store);
    let outside = tmp.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("keep.txt"), "mine").unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&outside, &dir).unwrap();
    store.delete_project(&id).unwrap();
    assert!(std::fs::symlink_metadata(&dir).is_err());
    assert_eq!(
        std::fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "mine"
    );
    assert!(bin(&data).names().is_empty());
}

/// The app's own clean-up (a project half made) never asks the trash: with
/// none it still leaves no row and no folder.
#[test]
fn a_project_half_made_goes_for_good_with_no_trash() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open_with_no_trash(tmp.path());
    let res = store.create_project_with(
        CreateProjectRequest {
            name: "Half".to_owned(),
            ..CreateProjectRequest::default()
        },
        |_, _| -> od_store::Result<()> { Err(StoreError::BadRequest("fill".to_owned())) },
    );
    assert!(res.is_err());
    assert!(store.list_projects().unwrap().is_empty());
    let projects = store.data_dir().projects_dir();
    let left: Vec<_> = std::fs::read_dir(&projects)
        .map(|d| d.filter_map(Result::ok).map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
}
