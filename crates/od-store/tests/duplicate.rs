//! Duplicating a project: the copy's name tells it apart, every page keeps
//! its version history (and can restore it), the chat stays behind, and
//! the original is left as it was.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use od_contracts::{CreateProjectRequest, MessageRole};
use od_store::{DataDir, Store, StoreError, versions};
use std::fs;
use std::path::Path;

fn open(dir: &Path) -> Store {
    Store::open(DataDir::new(dir)).unwrap()
}

fn project(store: &Store, name: &str) -> String {
    store
        .create_project(CreateProjectRequest {
            name: name.to_owned(),
            ..CreateProjectRequest::default()
        })
        .unwrap()
        .0
        .id
}

fn dir_of(store: &Store, id: &str) -> std::path::PathBuf {
    store
        .project_root(&store.get_project(id).unwrap())
        .unwrap()
        .dir
}

/// Six saves of `index.html`: six versions.
fn six_versions(store: &Store, id: &str) {
    for i in 1..=6 {
        store
            .write_file(
                id,
                "index.html",
                format!("<p>v{i}</p>").as_bytes(),
                true,
                None,
            )
            .unwrap();
    }
    assert_eq!(
        store
            .list_versions(id, "index.html")
            .unwrap()
            .versions
            .len(),
        6
    );
}

#[test]
fn a_copy_keeps_every_version_and_restores_them_and_the_original_is_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Landing page for the spring campaign");
    six_versions(&store, &id);
    let before = store.list_versions(&id, "index.html").unwrap().versions;

    let copy = store.duplicate_project(&id, None).unwrap().project;
    let copied = store
        .list_versions(&copy.id, "index.html")
        .unwrap()
        .versions;
    assert_eq!(copied.len(), 6, "the copy lost versions");
    assert_eq!(
        copied
            .iter()
            .map(|v| (&v.id, v.version, v.current))
            .collect::<Vec<_>>(),
        before
            .iter()
            .map(|v| (&v.id, v.version, v.current))
            .collect::<Vec<_>>(),
    );
    // Every one reads, and the first restores in the copy.
    for v in &copied {
        let (_, text) = store.read_version(&copy.id, "index.html", &v.id).unwrap();
        assert_eq!(text, format!("<p>v{}</p>", v.version));
    }
    store
        .restore_version_if(&copy.id, "index.html", &copied[0].id, None, None)
        .unwrap();
    assert_eq!(
        store.read_file(&copy.id, "index.html").unwrap().1,
        b"<p>v1</p>"
    );
    assert_eq!(
        store
            .list_versions(&copy.id, "index.html")
            .unwrap()
            .versions
            .len(),
        7
    );

    // The original: same page, same six versions.
    assert_eq!(store.read_file(&id, "index.html").unwrap().1, b"<p>v6</p>");
    let after = store.list_versions(&id, "index.html").unwrap().versions;
    assert_eq!(
        after.iter().map(|v| &v.id).collect::<Vec<_>>(),
        before.iter().map(|v| &v.id).collect::<Vec<_>>()
    );
}

#[test]
fn a_copy_is_named_copy_of_and_numbered_when_that_name_is_taken() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "  Landing  ");
    let name = |n: Option<&str>| store.duplicate_project(&id, n).unwrap().project.name;
    assert_eq!(name(None), "Copy of Landing");
    assert_eq!(name(None), "Copy of Landing (2)");
    assert_eq!(name(None), "Copy of Landing (3)");
    // A name sent (the app sends it in the user's language) is numbered too.
    assert_eq!(name(Some("Bản sao – Landing")), "Bản sao – Landing");
    assert_eq!(name(Some("Bản sao – Landing")), "Bản sao – Landing (2)");
    // Case ignored: two cards never read alike.
    assert_eq!(name(Some("copy of landing")), "copy of landing (4)");
    // Unicode form ignored too: "ả" composed (NFC) or decomposed (NFD).
    assert_eq!(name(Some("Bản sao – Landing")), "Bản sao – Landing (3)");
    assert_eq!(
        name(Some("Ba\u{309}n sao – Landing")),
        "Ba\u{309}n sao – Landing (4)"
    );
}

#[test]
fn the_chat_is_not_copied() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let (made, conversation) = store
        .create_project(CreateProjectRequest {
            name: "Chat".to_owned(),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    store
        .upsert_message(&conversation, "m1", MessageRole::User, "hello", None)
        .unwrap();
    let copy = store.duplicate_project(&made.id, None).unwrap();
    for c in store.list_conversations(&copy.project.id).unwrap() {
        assert!(
            store.list_messages(&c.id).unwrap().is_empty(),
            "the chat came along"
        );
    }
}

/// A page deleted keeps a closed history: the copy keeps it closed, so a
/// page made at that name in the copy starts at v1, as in the original.
#[test]
fn a_closed_history_stays_closed_in_the_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Closed");
    for text in ["<p>a</p>", "<p>b</p>"] {
        store
            .write_file(&id, "gone.html", text.as_bytes(), true, None)
            .unwrap();
    }
    store.delete_file(&id, "gone.html").unwrap();
    let copy = store.duplicate_project(&id, None).unwrap().project;
    store
        .write_file(&copy.id, "gone.html", b"<p>new</p>", true, None)
        .unwrap();
    let list = store.list_versions(&copy.id, "gone.html").unwrap().versions;
    assert_eq!(
        list.len(),
        1,
        "a deleted page's versions came back in the copy"
    );
}

/// No link in the original's history is followed: a history folder or a
/// snapshot that is a link is left out, never its target's bytes copied.
#[cfg(unix)]
#[test]
fn no_link_in_a_history_is_followed() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let store = open(&tmp.path().join("data"));
    let outside = tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.html"), "SECRET").unwrap();
    let id = project(&store, "Links");
    six_versions(&store, &id);
    store
        .write_file(&id, "other.html", b"<p>o</p>", true, None)
        .unwrap();
    let root = dir_of(&store, &id).join(versions::VERSION_ROOT);
    let mut histories: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    histories.sort();
    // One history: a snapshot made a link. Another: the folder made a link.
    let index_dir = histories
        .iter()
        .find(|h| {
            fs::read_to_string(h.join("manifest.json"))
                .unwrap()
                .contains("index.html")
        })
        .unwrap()
        .clone();
    let other_dir = histories.iter().find(|h| **h != index_dir).unwrap().clone();
    let snap = fs::read_dir(&index_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("0001-")
        })
        .unwrap();
    fs::remove_file(&snap).unwrap();
    symlink(outside.join("secret.html"), &snap).unwrap();
    let held = tmp.path().join("held");
    fs::rename(&other_dir, &held).unwrap();
    symlink(&held, &other_dir).unwrap();

    let copy = store.duplicate_project(&id, None).unwrap().project;
    let copy_root = dir_of(&store, &copy.id).join(versions::VERSION_ROOT);
    let name = |p: &Path| p.file_name().unwrap().to_owned();
    assert!(
        !copy_root.join(name(&other_dir)).exists(),
        "a linked history folder was copied"
    );
    let copied_snap = copy_root.join(name(&index_dir)).join(name(&snap));
    assert!(
        fs::symlink_metadata(&copied_snap).is_err(),
        "a linked snapshot was copied"
    );
    for entry in walk(&copy_root) {
        assert!(!fs::symlink_metadata(&entry).unwrap().is_symlink());
        if entry.is_file() {
            assert_ne!(fs::read(&entry).unwrap(), b"SECRET");
        }
    }
    // The five snapshots there still read; the one left out is not found.
    let list = store
        .list_versions(&copy.id, "index.html")
        .unwrap()
        .versions;
    assert_eq!(list.len(), 6);
    assert!(matches!(
        store.read_version(&copy.id, "index.html", &list[0].id),
        Err(StoreError::VersionNotFound)
    ));
    store
        .read_version(&copy.id, "index.html", &list[1].id)
        .unwrap();
}

/// The original's whole history folder a link: nothing read through it,
/// the duplicate still made.
#[cfg(unix)]
#[test]
fn a_linked_history_root_is_not_read() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let store = open(&tmp.path().join("data"));
    let id = project(&store, "Root link");
    six_versions(&store, &id);
    let root = dir_of(&store, &id).join(versions::VERSION_ROOT);
    let held = tmp.path().join("held");
    fs::rename(&root, &held).unwrap();
    symlink(&held, &root).unwrap();
    let copy = store.duplicate_project(&id, None).unwrap().project;
    let copy_root = dir_of(&store, &copy.id).join(versions::VERSION_ROOT);
    assert!(
        !copy_root.exists(),
        "a history read through a link was copied"
    );
}

#[test]
fn a_history_too_large_fails_the_copy_and_nothing_is_written_over() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Big");
    six_versions(&store, &id);
    let from = dir_of(&store, &id);
    let to = tmp.path().join("to");
    fs::create_dir(&to).unwrap();
    assert!(matches!(
        versions::copy_histories(&from, &to, 10),
        Err(StoreError::BadRequest(_))
    ));
    // A history folder there already (or a link at its name) is never
    // written into.
    let again = tmp.path().join("again");
    fs::create_dir_all(again.join(versions::VERSION_ROOT)).unwrap();
    assert!(versions::copy_histories(&from, &again, u64::MAX).is_err());
    assert_eq!(
        fs::read_dir(again.join(versions::VERSION_ROOT))
            .unwrap()
            .count(),
        0
    );
}

/// A copy cut short (the mark in, no manifest yet) reads as no history,
/// and the page's next save starts one.
#[test]
fn a_history_copy_cut_short_reads_as_none() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Cut");
    six_versions(&store, &id);
    let to = tmp.path().join("to");
    fs::create_dir(&to).unwrap();
    versions::copy_histories(&dir_of(&store, &id), &to, u64::MAX).unwrap();
    let hist = fs::read_dir(to.join(versions::VERSION_ROOT))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(
        !hist.join(".copying").exists(),
        "the mark stayed after a whole copy"
    );
    fs::remove_file(hist.join("manifest.json")).unwrap();
    fs::write(hist.join(".copying"), b"").unwrap();
    assert!(
        versions::list_versions(&to, "index.html")
            .unwrap()
            .is_empty()
    );
    let v = versions::create_version(
        &to,
        "index.html",
        "<p>x</p>",
        versions::NewVersion::default(),
    )
    .unwrap();
    assert_eq!(v.version, 1);
}

/// A copy cut short leaves `.copying` and no manifest; a save then writes a
/// manifest there. That copy can still be duplicated: the mark is neither
/// kept by the save nor copied along.
#[test]
fn a_copy_cut_short_then_saved_can_be_duplicated_again() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Cut again");
    six_versions(&store, &id);
    let copy = store.duplicate_project(&id, None).unwrap().project;
    let hist = fs::read_dir(dir_of(&store, &copy.id).join(versions::VERSION_ROOT))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::remove_file(hist.join("manifest.json")).unwrap();
    fs::write(hist.join(".copying"), b"").unwrap();
    store
        .write_file(&copy.id, "index.html", b"<p>after</p>", true, None)
        .unwrap();
    assert!(
        !hist.join(".copying").exists(),
        "a save left the mark of a copy cut short"
    );
    let again = store.duplicate_project(&copy.id, None).unwrap().project;
    // The page as it was (no history to hold it) and the save over it.
    assert_eq!(
        store
            .list_versions(&again.id, "index.html")
            .unwrap()
            .versions
            .len(),
        2
    );
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if fs::symlink_metadata(&p).unwrap().is_dir() {
            out.extend(walk(&p));
        }
        out.push(p);
    }
    out
}

/// A copy cut short after its manifest, before its mark went: the history
/// is whole and the project duplicates, the mark left behind.
#[test]
fn a_history_with_a_mark_left_behind_duplicates() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Marked");
    six_versions(&store, &id);
    let hist = fs::read_dir(dir_of(&store, &id).join(versions::VERSION_ROOT))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(hist.join(".copying"), b"").unwrap();
    let copy = store.duplicate_project(&id, None).unwrap().project;
    let copied = fs::read_dir(dir_of(&store, &copy.id).join(versions::VERSION_ROOT))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(!copied.join(".copying").exists(), "the mark was copied");
    assert_eq!(
        store
            .list_versions(&copy.id, "index.html")
            .unwrap()
            .versions
            .len(),
        6
    );
}
