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

/// What is in `projects/` besides the project folders listed.
fn strays(store: &Store, tmp: &Path) -> Vec<String> {
    let listed: Vec<String> = store
        .list_projects()
        .unwrap()
        .into_iter()
        .map(|p| p.id)
        .collect();
    let mut out: Vec<String> = fs::read_dir(tmp.join("projects"))
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().into_string().ok())
        .filter(|n| !listed.contains(n))
        .collect();
    out.sort();
    out
}

fn many_files(store: &Store, id: &str, n: usize) {
    for i in 0..n {
        store
            .write_file(id, &format!("f/{i}.txt"), b"x", true, None)
            .unwrap();
    }
}

/// A project name keeps no control character and at most 160 characters,
/// made, renamed or copied (#443); one with nothing left is refused.
#[test]
fn a_project_name_has_no_control_characters_and_160_at_most() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "a\nb\u{0}c\u{7f}\td ");
    assert_eq!(store.get_project(&id).unwrap().name, "a bc d");
    let long = "x".repeat(5000);
    let made = project(&store, &long);
    assert_eq!(store.get_project(&made).unwrap().name.chars().count(), 160);
    let renamed = store
        .update_project(
            &id,
            od_contracts::UpdateProjectRequest {
                name: Some("\u{1b}[31mred\r\n".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(renamed.name, "[31mred");
    for blank in ["\u{0}\u{1}", " \n\t "] {
        assert!(matches!(
            store.create_project(CreateProjectRequest {
                name: blank.to_owned(),
                ..CreateProjectRequest::default()
            }),
            Err(StoreError::BadRequest(_))
        ));
        assert!(matches!(
            store.update_project(
                &id,
                od_contracts::UpdateProjectRequest {
                    name: Some(blank.to_owned()),
                    ..Default::default()
                },
            ),
            Err(StoreError::BadRequest(_))
        ));
    }
    let copy = store
        .duplicate_project(&id, Some("Copy\u{0} of\nit"))
        .unwrap();
    assert_eq!(copy.project.name, "Copy of it");
    // A copy of the longest name keeps the cap, and its number.
    let first = store.duplicate_project(&made, None).unwrap().project.name;
    assert_eq!(first.chars().count(), 160);
    let second = store.duplicate_project(&made, None).unwrap().project.name;
    assert_eq!(second.chars().count(), 160);
    assert!(second.ends_with("x (2)"), "{second}");
}

/// The copy is made off the list and comes in whole (#439): while its files
/// are written no project has its name, and `projects/` holds only a hidden
/// folder for it.
#[test]
fn a_project_made_staged_is_listed_only_once_complete() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let before = store.list_projects().unwrap().len();
    let (project, _, written) = store
        .create_project_staged(
            CreateProjectRequest {
                name: "Staged".to_owned(),
                ..CreateProjectRequest::default()
            },
            |root, _| {
                od_store::files::write_file_staged(
                    root,
                    &mut Default::default(),
                    "index.html",
                    b"<p>hi</p>",
                    None,
                )?;
                assert_eq!(store.list_projects().unwrap().len(), before);
                let hidden = strays(&store, tmp.path());
                assert_eq!(hidden.len(), 1, "{hidden:?}");
                assert!(hidden[0].starts_with(".copying-"), "{hidden:?}");
                Ok(1)
            },
        )
        .unwrap();
    assert_eq!(written, 1);
    assert_eq!(store.list_projects().unwrap().len(), before + 1);
    assert_eq!(
        store.read_file(&project.id, "index.html").unwrap().1,
        b"<p>hi</p>"
    );
    assert!(strays(&store, tmp.path()).is_empty());
    // The mark goes with the commit.
    assert!(
        !dir_of(&store, &project.id)
            .join(".contour-copying")
            .exists()
    );
}

/// A copy stopped (the daemon closing) or failed at any step leaves no
/// project, no folder, and the original as it was.
#[test]
fn a_copy_stopped_or_failed_leaves_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Source");
    six_versions(&store, &id);
    many_files(&store, &id, 5);
    let count = store.list_projects().unwrap().len();
    let left = |store: &Store| {
        assert_eq!(store.list_projects().unwrap().len(), count);
        assert!(strays(store, tmp.path()).is_empty());
        assert_eq!(store.list_files(&id).unwrap().len(), 6);
        assert_eq!(
            store
                .list_versions(&id, "index.html")
                .unwrap()
                .versions
                .len(),
            6
        );
    };
    let req = || CreateProjectRequest {
        name: "Copy".to_owned(),
        ..CreateProjectRequest::default()
    };
    // Failed while writing files.
    let res = store.create_project_staged(req(), |root, _| {
        od_store::files::write_file_staged(root, &mut Default::default(), "a.html", b"x", None)?;
        Err::<(), _>(StoreError::BadRequest("disk".to_owned()))
    });
    assert!(res.is_err());
    left(&store);
    // Stopped between two files.
    let res = store.create_project_staged(req(), |root, _| {
        od_store::files::write_file_staged(root, &mut Default::default(), "a.html", b"x", None)?;
        store.stop_long_work();
        store.keep_going()?;
        od_store::files::write_file_staged(root, &mut Default::default(), "b.html", b"x", None)?;
        Ok(())
    });
    assert!(res.is_err());
    left(&store);
    assert!(!store.long_work_running());
    // Stopped: a new copy does not start.
    assert!(store.duplicate_project(&id, None).is_err());
    left(&store);
}

/// A copy stopped from another thread, the way the daemon closes, ends at
/// its next file and removes what it wrote.
#[test]
fn a_copy_stopped_meanwhile_ends_at_its_next_file() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Source");
    many_files(&store, &id, 3);
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let store = &store;
    std::thread::scope(|scope| {
        let copy = scope.spawn(move || {
            store.create_project_staged(
                CreateProjectRequest {
                    name: "Copy".to_owned(),
                    ..CreateProjectRequest::default()
                },
                |root, _| {
                    for name in ["a.html", "b.html", "c.html"] {
                        store.keep_going()?;
                        od_store::files::write_file_staged(
                            root,
                            &mut Default::default(),
                            name,
                            b"x",
                            None,
                        )?;
                        gate_tx.send(()).unwrap();
                        go_rx.recv().unwrap();
                    }
                    Ok(())
                },
            )
        });
        gate_rx.recv().unwrap();
        assert!(store.long_work_running());
        store.stop_long_work();
        go_tx.send(()).unwrap();
        assert!(copy.join().unwrap().is_err());
    });
    assert!(!store.long_work_running());
    assert!(strays(store, tmp.path()).is_empty());
    assert_eq!(store.list_projects().unwrap().len(), 1);
}

/// Two copies of one project at once get two names: the name is chosen
/// with the row, after the copy, not before it.
#[test]
fn two_copies_at_once_get_two_names() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Landing");
    many_files(&store, &id, 200);
    let names: Vec<String> = std::thread::scope(|scope| {
        let a = scope.spawn(|| store.duplicate_project(&id, None).unwrap().project.name);
        let b = scope.spawn(|| store.duplicate_project(&id, None).unwrap().project.name);
        vec![a.join().unwrap(), b.join().unwrap()]
    });
    let mut names = names;
    names.sort();
    assert_eq!(names, ["Copy of Landing", "Copy of Landing (2)"]);
}

/// At start-up the copies a crash cut short go: a hidden staging folder,
/// and a project folder still marked with no row. A marked folder with its
/// row, an unmarked one, and what a link points at stay.
#[test]
fn copies_cut_short_by_a_crash_are_swept() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let projects = tmp.path().join("projects");
    let kept = project(&store, "Kept");
    fs::write(dir_of(&store, &kept).join(".contour-copying"), b"").unwrap();
    fs::create_dir_all(projects.join(".copying-abc/f")).unwrap();
    fs::write(projects.join(".copying-abc/f/a.html"), b"x").unwrap();
    fs::create_dir(projects.join("p-crashed")).unwrap();
    fs::write(projects.join("p-crashed/.contour-copying"), b"").unwrap();
    fs::write(projects.join("p-crashed/index.html"), b"x").unwrap();
    fs::create_dir(projects.join("p-unmarked")).unwrap();
    fs::write(projects.join("p-unmarked/index.html"), b"x").unwrap();
    let outside = tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join(".contour-copying"), b"").unwrap();
    fs::write(outside.join("keep.html"), b"x").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, projects.join(".copying-link")).unwrap();
        std::os::unix::fs::symlink(&outside, projects.join("p-link")).unwrap();
    }
    let removed = store.sweep_unfinished_copies().unwrap();
    assert!(!projects.join(".copying-abc").exists());
    assert!(!projects.join("p-crashed").exists());
    assert!(projects.join("p-unmarked/index.html").exists());
    assert!(
        dir_of(&store, &kept).is_dir(),
        "a marked folder with its row stays"
    );
    assert!(
        outside.join("keep.html").exists(),
        "a link is never followed"
    );
    #[cfg(unix)]
    {
        assert_eq!(removed, 3, "the two folders and the staging link");
        assert!(fs::symlink_metadata(projects.join("p-link")).is_ok());
    }
    #[cfg(not(unix))]
    assert_eq!(removed, 2);
}

/// A turn's checkpoint (#525) stays with its project: Duplicate copies no
/// checkpoint (its turns belong to the chat, which stays behind). The
/// store is in the data folder (#565), never in the project's.
#[test]
fn a_duplicate_copies_no_checkpoint() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Site");
    let dir = dir_of(&store, &id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("styles.css"), b"a{}").unwrap();
    let conversation = store
        .create_conversation(&id, od_contracts::CreateConversationRequest::default())
        .unwrap()
        .id;
    store
        .begin_turn(&od_store::NewTurn {
            conversation_id: &conversation,
            user_message_id: "u",
            assistant_message_id: "a",
            content: "go",
            prepared_message: None,
            attachments: &[],
            agent_id: "claude",
            run_id: "run",
            skills: &[],
        })
        .unwrap();
    store.begin_checkpoint(&id, "run");
    fs::write(dir.join("styles.css"), b"b{}").unwrap();
    store.end_checkpoint(&id, "run");
    let checkpoints = tmp.path().join("checkpoints");
    assert!(checkpoints.join(&id).join("turns/run.json").is_file());
    assert!(!dir.join(".checkpoints").exists());
    let copy = store.duplicate_project(&id, None).unwrap().project;
    let copied = dir_of(&store, &copy.id);
    assert_eq!(fs::read(copied.join("styles.css")).unwrap(), b"b{}");
    assert!(!copied.join(".checkpoints").exists());
    assert!(!checkpoints.join(&copy.id).exists());
}

fn put(dir: &Path, name: &str) {
    let at = dir.join(name);
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    fs::write(at, name).unwrap();
}

/// #662: a page loads files from folders the files panel does not list.
/// The copy holds them, under their own names; what it does not hold is
/// named, except the app's own data.
#[test]
fn a_copy_holds_what_the_files_panel_does_not_list_and_names_what_it_leaves_out() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Site");
    let dir = dir_of(&store, &id);
    let kept = [
        "index.html",
        "vendor/theme.css",
        "vendor/@scope/a b (1).css",
        "Vendor2/dist/app.js",
        "dist/app.js",
        "build/app.js",
        "out/app.js",
        "target/doc/index.html",
        "debug/log.txt",
        "coverage/index.html",
        "DerivedData/x.txt",
        "site/vendor/app.js",
    ];
    let told = [
        "node_modules/pkg/i.js",
        "site/node_modules/pkg/i.js",
        "__pycache__/a.pyc",
        "site/VENV/bin/python",
        ".git/config",
        ".cache/a",
    ];
    let the_apps = [
        ".od/a",
        "site/.OD/a",
        ".od-skills/deck/SKILL.md",
        ".file-versions/x",
        ".live-artifacts/a/b",
        ".open-design/mine",
        ".checkpoints/baseline.json",
        "site/.checkpoints/baseline.json",
    ];
    for name in kept.iter().chain(&told).chain(&the_apps).chain(&[".env"]) {
        put(&dir, name);
    }
    let listed: Vec<String> = store
        .list_files(&id)
        .unwrap()
        .into_iter()
        .map(|f| f.name)
        .collect();
    assert_eq!(listed, ["index.html"], "the files panel lists as before");

    let copy = store.duplicate_project(&id, None).unwrap();
    let to = dir_of(&store, &copy.project.id);
    for name in kept {
        assert_eq!(
            fs::read_to_string(to.join(name)).ok().as_deref(),
            Some(name),
            "{name} is not in the copy as it was"
        );
    }
    assert_eq!(copy.copied_files.len(), kept.len());
    for name in told.iter().chain(&the_apps).chain(&[".env"]) {
        assert!(!to.join(name).exists(), "{name} was copied");
    }
    let left = copy.left_out.unwrap();
    assert_eq!(
        left.paths,
        [
            "__pycache__",
            "node_modules",
            "site/VENV",
            "site/node_modules",
            ".cache",
            ".git"
        ],
        "the hidden ones last: a message names only the first few"
    );
    // The original has all it had, and a whole copy says nothing.
    assert!(dir.join("vendor/theme.css").is_file());
    let plain = project(&store, "Plain");
    put(&dir_of(&store, &plain), "vendor/a.css");
    put(&dir_of(&store, &plain), ".od-skills/a");
    let copy = store.duplicate_project(&plain, None).unwrap();
    assert_eq!(copy.left_out, None);
}

/// No link is followed into the copy, in the folders it now takes too: it
/// is left out and named.
#[cfg(unix)]
#[test]
fn a_link_is_left_out_of_the_copy_and_named() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let store = open(&tmp.path().join("data"));
    let outside = tmp.path().join("outside");
    put(&outside, "secret.css");
    let id = project(&store, "Links");
    let dir = dir_of(&store, &id);
    put(&dir, "index.html");
    put(&dir, "vendor/a.css");
    symlink(&outside, dir.join("dist")).unwrap();
    symlink(outside.join("secret.css"), dir.join("vendor/b.css")).unwrap();
    symlink(&outside, dir.join(".hidden")).unwrap();
    let copy = store.duplicate_project(&id, None).unwrap();
    let to = dir_of(&store, &copy.project.id);
    assert!(to.join("vendor/a.css").is_file());
    for name in ["dist", "vendor/b.css", ".hidden"] {
        assert!(fs::symlink_metadata(to.join(name)).is_err(), "{name}");
    }
    assert_eq!(copy.left_out.unwrap().paths, ["dist", "vendor/b.css"]);
}

/// Two names the app takes for one file, on a disk that keeps both
/// (Linux): the second is named, never written over the first.
#[test]
fn a_second_file_of_one_name_is_never_written_over_the_first() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Case");
    let dir = dir_of(&store, &id);
    put(&dir, "vendor/Logo.svg");
    put(&dir, "vendor/logo.svg");
    if fs::read_dir(dir.join("vendor")).unwrap().count() < 2 {
        return; // a disk that ignores case holds one file
    }
    let copy = store.duplicate_project(&id, None).unwrap();
    let to = dir_of(&store, &copy.project.id);
    assert_eq!(copy.copied_files.len(), 1);
    let first = &copy.copied_files[0];
    assert_eq!(&fs::read_to_string(to.join(first)).unwrap(), first);
    let left = copy.left_out.unwrap().paths;
    assert_eq!(left.len(), 1);
    assert_ne!(&left[0], first);
}

/// A file `Vendor` beside the folder `vendor` (Linux): the app cannot hold
/// both, so one is named and the copy is made.
#[test]
fn a_file_named_as_a_folder_beside_it_fails_no_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Case");
    let dir = dir_of(&store, &id);
    put(&dir, "index.html");
    put(&dir, "vendor/a.css");
    if dir.join("Vendor").exists() {
        return; // a disk that ignores case has one of them
    }
    put(&dir, "Vendor");
    let copy = store.duplicate_project(&id, None).unwrap();
    assert_eq!(copy.copied_files.len(), 2);
    assert_eq!(copy.left_out.unwrap().total, 1);
}

/// Names no project path can be, in a folder the copy now takes: told,
/// and the copy is made.
#[cfg(unix)]
#[test]
fn a_file_whose_name_the_copy_cannot_take_is_named() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Names");
    let dir = dir_of(&store, &id);
    put(&dir, "vendor/ok.css");
    put(&dir, "vendor/a\\b.css");
    let mut expected = vec!["vendor/a\\b.css"];
    // Linux keeps a name that is no UTF-8; macOS refuses it.
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::OsStr::from_bytes(b"c\xff.css");
        fs::write(dir.join("vendor").join(name), "x").unwrap();
        expected.push("vendor/c\u{fffd}.css");
        // A folder so named: its files would have no path that opens them.
        let folder = dir
            .join("vendor")
            .join(std::ffi::OsStr::from_bytes(b"d\xff"));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a.css"), "x").unwrap();
        expected.push("vendor/d\u{fffd}");
    }
    expected.sort_unstable();
    let copy = store.duplicate_project(&id, None).unwrap();
    assert_eq!(copy.copied_files, ["vendor/ok.css"]);
    assert_eq!(copy.left_out.unwrap().paths, expected);
}

/// A copy the disk has no room for is refused before the first byte, and
/// leaves nothing (#662: `target` or `build` can hold gigabytes).
#[cfg(unix)]
#[test]
fn a_copy_larger_than_the_disk_is_refused_before_it_starts() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Large");
    let dir = dir_of(&store, &id);
    put(&dir, "target/big.bin");
    // Sparse: it takes no room itself. A disk that holds no such file has
    // no way to be asked.
    let big = fs::OpenOptions::new()
        .write(true)
        .open(dir.join("target/big.bin"))
        .unwrap();
    if big.set_len(15 << 40).is_err() {
        return;
    }
    let err = store.duplicate_project(&id, None).unwrap_err();
    assert!(matches!(err, StoreError::StorageFull), "{err:?}");
    assert_eq!(store.list_projects().unwrap().len(), 1);
    assert!(strays(&store, tmp.path()).is_empty());
}

/// The exact name keeps what goes with it: the page's history and the
/// file's artifact manifest.
#[test]
fn a_copy_of_a_page_with_spaces_keeps_its_history_and_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Spaces");
    let page = "My Page (1).html";
    store.create_file_exact(&id, page, b"<p>1</p>").unwrap();
    store
        .replace_file(&id, page, b"<p>2</p>", "Edited")
        .unwrap();
    let dir = dir_of(&store, &id);
    fs::write(
        dir.join(format!("{page}.artifact.json")),
        br#"{"kind":"html"}"#,
    )
    .unwrap();
    let versions = store.list_versions(&id, page).unwrap().versions.len();
    assert!(versions > 0);
    let copy = store.duplicate_project(&id, None).unwrap();
    assert_eq!(copy.copied_files, [page]);
    let made = store.list_versions(&copy.project.id, page).unwrap();
    assert_eq!(made.versions.len(), versions);
    let (file, _) = store.read_file(&copy.project.id, page).unwrap();
    assert_eq!(file.artifact_kind.as_deref(), Some("html"));
}

#[cfg(unix)]
fn mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// A folder or file this user cannot read (a database's data a container
/// left in `build`) is named, and the rest is copied.
#[cfg(unix)]
#[test]
fn a_copy_names_what_it_cannot_read_and_holds_the_rest() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Locked");
    let dir = dir_of(&store, &id);
    for name in [
        "index.html",
        "build/app.js",
        "build/x.js",
        "build/pgdata/base",
        "build/names/y.js",
    ] {
        put(&dir, name);
    }
    let locked = [
        ("build/x.js", 0o000),
        ("build/pgdata", 0o000),
        // Its names can be listed, none of its files opened.
        ("build/names", 0o444),
    ];
    for (name, to) in locked {
        mode(&dir.join(name), to);
    }
    let copy = store.duplicate_project(&id, None);
    for (name, _) in locked {
        mode(&dir.join(name), 0o755);
    }
    let copy = copy.unwrap();
    let mut copied = copy.copied_files;
    copied.sort();
    assert_eq!(copied, ["build/app.js", "index.html"]);
    assert_eq!(
        copy.left_out.unwrap().paths,
        ["build/names/y.js", "build/pgdata", "build/x.js"]
    );

    // Nothing of the project itself can be read, or listed in the panel:
    // an error, of reading and not of writing.
    put(&dir, "docs/a.md");
    for (name, list) in [("", false), ("docs", true)] {
        mode(&dir.join(name), 0o000);
        let err = if list {
            store.list_files(&id).map(drop)
        } else {
            store.duplicate_project(&id, None).map(drop)
        };
        mode(&dir.join(name), 0o755);
        let err = err.unwrap_err();
        assert!(matches!(err, StoreError::NoReadPermission), "{err:?}");
    }
}

/// What goes beside a page as its manifest is the project's own bytes: a
/// link is never read for it, in the copy or in the files panel, and a FIFO
/// holds nobody up. A sidecar the copy does not hold is named, one with no
/// file beside it too.
#[cfg(unix)]
#[test]
fn a_sidecar_that_is_no_file_of_the_project_is_never_read() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let id = project(&store, "Sidecars");
    let dir = dir_of(&store, &id);
    let pages = [
        "big.html",
        "bad.html",
        "build/fifo.html",
        "build/linked.html",
        "index.html",
        "linked.html",
    ];
    for page in pages {
        put(&dir, page);
    }
    let outside = tmp.path().join("outside.json");
    fs::write(&outside, br#"{"kind":"FAKE-SECRET"}"#).unwrap();
    let side = |page: &str| dir.join(format!("{page}.artifact.json"));
    for page in ["linked.html", "build/linked.html"] {
        std::os::unix::fs::symlink(&outside, side(page)).unwrap();
    }
    nix::unistd::mkfifo(&side("build/fifo.html"), nix::sys::stat::Mode::S_IRWXU).unwrap();
    fs::write(side("bad.html"), "[1]").unwrap();
    fs::write(side("notes"), br#"{"kind":"html"}"#).unwrap();
    let big = format!(r#"{{"kind":"html","title":"{}"}}"#, "x".repeat(1 << 20));
    fs::write(side("big.html"), big).unwrap();
    fs::write(side("index.html"), br#"{"kind":"html"}"#).unwrap();

    // In a thread: a FIFO waited on would hold the test for good.
    let (tx, rx) = std::sync::mpsc::channel();
    let from = id.clone();
    std::thread::spawn(move || {
        let listed = store.list_files(&from).unwrap();
        let copy = store.duplicate_project(&from, None).unwrap();
        let _ = tx.send((store, listed, copy));
    });
    let (store, listed, copy) = rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("it waits on the FIFO");

    for file in listed {
        let kind = (file.name == "index.html").then_some("html");
        assert_eq!(file.artifact_kind.as_deref(), kind, "{}", file.name);
    }
    let mut copied = copy.copied_files;
    copied.sort();
    let mut all = pages.to_vec();
    all.sort_unstable();
    assert_eq!(copied, all);
    let to = dir_of(&store, &copy.project.id);
    let held: Vec<_> = pages
        .iter()
        .filter(|p| to.join(format!("{p}.artifact.json")).exists())
        .collect();
    assert_eq!(held, [&"index.html"]);
    assert_eq!(
        copy.left_out.unwrap().paths,
        [
            "bad.html.artifact.json",
            "big.html.artifact.json",
            "build/linked.html.artifact.json",
            "linked.html.artifact.json",
            "notes.artifact.json",
        ]
    );
}
