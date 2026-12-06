//! Per-turn checkpoints (#525): one test per acceptance criterion of the
//! issue held in the store, and one per question of the six a write of a
//! user's file answers (what a crash leaves, an agent writing meanwhile, a
//! link planted, a file gone, a name alike, the bytes compared).

use super::*;
use crate::NewTurn;
use crate::data_dir::DataDir;
use crate::files::agent_hook;
use od_contracts::{CreateConversationRequest, CreateProjectRequest, ProjectMetadata};
use std::path::PathBuf;

fn unwrap<T, E: std::fmt::Display>(res: std::result::Result<T, E>) -> T {
    res.unwrap_or_else(|e| panic!("{e}"))
}

struct Case {
    store: Store,
    project: String,
    conversation: String,
    dir: PathBuf,
    data: PathBuf,
    turns: usize,
    _tmp: tempfile::TempDir,
}

const HERO: &[u8] = &[0x89, b'P', b'N', b'G', 0, 1, 2, 0xff, 0xfe];

impl Case {
    fn new() -> Self {
        Self::with(None)
    }

    /// A project opened from a folder (not managed) when `folder`.
    fn with(folder: Option<&Path>) -> Self {
        let tmp = unwrap(tempfile::tempdir());
        let store = unwrap(Store::open(DataDir::new(tmp.path().join("data"))));
        let metadata = folder.map(|f| ProjectMetadata {
            base_dir: Some(f.to_string_lossy().into_owned()),
            ..ProjectMetadata::default()
        });
        let (project, _) = unwrap(store.create_project(CreateProjectRequest {
            name: "p".into(),
            metadata,
            ..CreateProjectRequest::default()
        }));
        let dir = unwrap(store.project_root(&project)).dir;
        unwrap(fs::create_dir_all(&dir));
        let conversation =
            unwrap(store.create_conversation(&project.id, CreateConversationRequest::default())).id;
        Self {
            data: tmp.path().join("data"),
            store,
            project: project.id,
            conversation,
            dir,
            turns: 0,
            _tmp: tmp,
        }
    }

    fn put(&self, name: &str, bytes: &[u8]) {
        let path = self.dir.join(name);
        if let Some(parent) = path.parent() {
            unwrap(fs::create_dir_all(parent));
        }
        unwrap(fs::write(path, bytes));
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.dir.join(name)).ok()
    }

    /// Starts a turn: its message, then its checkpoint. Returns its run id.
    fn begin(&mut self) -> String {
        self.turns += 1;
        let run = format!("run-{}", self.turns);
        let (user, assistant) = (format!("u-{run}"), format!("a-{run}"));
        unwrap(self.store.begin_turn(&NewTurn {
            conversation_id: &self.conversation,
            user_message_id: &user,
            assistant_message_id: &assistant,
            content: "go",
            prepared_message: None,
            attachments: &[],
            agent_id: "claude",
            run_id: &run,
            skills: &[],
        }));
        self.store.begin_checkpoint(&self.project, &run);
        run
    }

    fn end(&self, run: &str) {
        self.store.end_checkpoint(&self.project, run);
    }

    /// A turn that does `agent` to the files.
    fn turn(&mut self, agent: impl FnOnce(&Self)) -> String {
        let run = self.begin();
        agent(self);
        self.end(&run);
        run
    }

    /// The turn of the issue: modifies `index.html` and `styles.css`, adds
    /// `img/hero.png` and deletes `old.html`.
    fn seeded_turn(&mut self) -> String {
        self.put("index.html", b"<p>before</p>");
        self.put("styles.css", b"body{}");
        self.put("old.html", b"<p>old</p>");
        self.turn(|c| {
            c.put("index.html", b"<p>after</p>");
            c.put("styles.css", b"body{color:red}");
            c.put("img/hero.png", HERO);
            unwrap(fs::remove_file(c.dir.join("old.html")));
        })
    }

    fn trashed(&self) -> Vec<Vec<u8>> {
        fn all(dir: &Path, out: &mut Vec<Vec<u8>>) {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    all(&path, out);
                } else if let Ok(bytes) = fs::read(&path) {
                    out.push(bytes);
                }
            }
        }
        let mut out = Vec::new();
        all(&self.data.join(crate::TEST_TRASH), &mut out);
        out
    }

    fn skipped(&self, cp: &TurnCheckpoint) -> Vec<(String, SkipReason)> {
        let mut out: Vec<_> = cp
            .skipped
            .iter()
            .map(|s| (s.path.clone(), s.reason))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

fn kinds(cp: &TurnCheckpoint) -> Vec<(String, ChangeKind)> {
    cp.changes
        .iter()
        .map(|c| (c.path.clone(), c.kind))
        .collect()
}

/// Criterion 1: one checkpoint lists the four changes; Undo puts all four
/// back byte for byte: `old.html` returns, `hero.png` goes to the trash.
#[test]
fn a_turn_is_undone_byte_for_byte() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(cp.state, CheckpointState::Done);
    assert_eq!(
        kinds(&cp),
        vec![
            ("img/hero.png".to_owned(), ChangeKind::Added),
            ("index.html".to_owned(), ChangeKind::Modified),
            ("old.html".to_owned(), ChangeKind::Deleted),
            ("styles.css".to_owned(), ChangeKind::Modified),
        ]
    );
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(undone.state, CheckpointState::Undone);
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
    assert_eq!(c.read("styles.css").as_deref(), Some(&b"body{}"[..]));
    assert_eq!(c.read("old.html").as_deref(), Some(&b"<p>old</p>"[..]));
    assert_eq!(c.read("img/hero.png"), None);
    assert!(
        c.trashed().iter().any(|b| b == HERO),
        "hero.png is in the trash"
    );
}

/// Criterion 2: Redo puts the turn again, byte for byte.
#[test]
fn redo_puts_the_turn_back() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    unwrap(c.store.undo_turn(&run, None));
    let redone = unwrap(c.store.redo_turn(&run, None));
    assert_eq!(redone.state, CheckpointState::Done);
    assert!(redone.skipped.is_empty(), "{:?}", redone.skipped);
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>after</p>"[..]));
    assert_eq!(
        c.read("styles.css").as_deref(),
        Some(&b"body{color:red}"[..])
    );
    assert_eq!(c.read("img/hero.png").as_deref(), Some(HERO));
    assert_eq!(c.read("old.html"), None);
    // And undone again.
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
    // Twice the same way is refused, nothing changed.
    assert!(matches!(
        c.store.undo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("state"))
    ));
}

/// Criterion 3: a file edited after the turn is never written over (nor
/// one added then edited trashed, nor one deleted then made again
/// replaced); it is listed, and the rest is undone.
#[test]
fn a_file_changed_since_is_skipped_and_the_rest_undone() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    c.put("styles.css", b"body{color:blue}");
    c.put("img/hero.png", b"mine");
    c.put("old.html", b"<p>new old</p>");
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(
        c.skipped(&undone),
        vec![
            ("img/hero.png".to_owned(), SkipReason::ChangedSince),
            ("old.html".to_owned(), SkipReason::ChangedSince),
            ("styles.css".to_owned(), SkipReason::ChangedSince),
        ]
    );
    assert_eq!(
        c.read("styles.css").as_deref(),
        Some(&b"body{color:blue}"[..])
    );
    assert_eq!(c.read("img/hero.png").as_deref(), Some(&b"mine"[..]));
    assert_eq!(c.read("old.html").as_deref(), Some(&b"<p>new old</p>"[..]));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
    assert_eq!(undone.undone, vec!["index.html".to_owned()]);
    // Redo puts back only what the undo took.
    let redone = unwrap(c.store.redo_turn(&run, None));
    assert!(redone.skipped.is_empty());
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>after</p>"[..]));
    assert_eq!(
        c.read("styles.css").as_deref(),
        Some(&b"body{color:blue}"[..])
    );
}

/// A file the turn changed and that is gone since is not made again.
#[test]
fn a_file_gone_since_is_skipped() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    unwrap(fs::remove_file(c.dir.join("styles.css")));
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(
        c.skipped(&undone),
        vec![("styles.css".to_owned(), SkipReason::ChangedSince)]
    );
    assert_eq!(c.read("styles.css"), None);
}

/// Criterion 4: each page undone, written over or made again, gets a
/// `restore` version, and the page the turn left is kept before it.
#[test]
fn each_page_undone_gets_a_restore_version() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    unwrap(c.store.undo_turn(&run, None));
    for page in ["index.html", "old.html"] {
        let versions = unwrap(c.store.list_versions(&c.project, page)).versions;
        let last = versions.iter().max_by_key(|v| v.created_at).cloned();
        let last = last.unwrap_or_else(|| panic!("{page} has no version"));
        assert_eq!(last.source, VersionSource::Restore, "{page}");
    }
    let texts: Vec<String> = unwrap(c.store.list_versions(&c.project, "index.html"))
        .versions
        .iter()
        .map(|v| unwrap(c.store.read_version(&c.project, "index.html", &v.id)).1)
        .collect();
    assert!(texts.contains(&"<p>after</p>".to_owned()), "{texts:?}");
}

/// A page whose version cannot be recorded (its history a link) is not
/// written over: it is listed, and the rest is undone.
#[cfg(unix)]
#[test]
fn a_page_whose_version_cannot_be_recorded_is_left_and_listed() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let outside = unwrap(tempfile::tempdir());
    let versions = c.dir.join(versions::VERSION_ROOT);
    let _ = fs::remove_dir_all(&versions);
    unwrap(std::os::unix::fs::symlink(outside.path(), &versions));
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert!(
        c.skipped(&undone)
            .contains(&("index.html".to_owned(), SkipReason::History)),
        "{:?}",
        undone.skipped
    );
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>after</p>"[..]));
    assert_eq!(c.read("styles.css").as_deref(), Some(&b"body{}"[..]));
    assert_eq!(unwrap(fs::read_dir(outside.path())).count(), 0);
}

/// Criterion 7: a project opened from a folder is undone as a managed one.
#[test]
fn an_imported_folder_is_undone_too() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    assert_eq!(c.dir, folder.path());
    let run = c.seeded_turn();
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(c.read("old.html").as_deref(), Some(&b"<p>old</p>"[..]));
    assert_eq!(c.read("img/hero.png"), None);
}

/// What the app writes in the project while a turn goes (a Save, an
/// upload, a rename, a delete, a restore, a folder moved) is the user's:
/// the turn lists it as written by the app and never undoes it.
#[test]
fn what_the_app_writes_during_the_turn_is_not_undone() {
    let mut c = Case::new();
    c.put("notes.md", b"# mine");
    c.put("gone.css", b"a{}");
    c.put("from.css", b"b{}");
    c.put("box/in.css", b"c{}");
    c.put("agent.css", b"x{}");
    let run = c.turn(|c| {
        let s = &c.store;
        let p = c.project.as_str();
        unwrap(s.replace_file(p, "notes.md", b"# saved", "Save"));
        unwrap(s.upload_files(p, None, &[("draft.png", b"img")], None));
        unwrap(s.delete_file(p, "gone.css"));
        unwrap(s.rename_file(p, "from.css", "to.css"));
        unwrap(s.move_folder(p, "box", "crate"));
        unwrap(s.write_file(p, "written.html", b"<p>w</p>", true, None));
        c.put("agent.css", b"y{}");
    });
    let cp = unwrap(c.store.turn_checkpoint(&run));
    let app: Vec<&str> = cp
        .changes
        .iter()
        .filter(|ch| ch.app_written)
        .map(|ch| ch.path.as_str())
        .collect();
    assert_eq!(
        app,
        vec![
            "box/in.css",
            "crate/in.css",
            "draft.png",
            "from.css",
            "gone.css",
            "notes.md",
            "to.css",
            "written.html"
        ]
    );
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(undone.undone, vec!["agent.css".to_owned()]);
    assert!(
        undone
            .skipped
            .iter()
            .all(|s| s.reason == SkipReason::WrittenByApp)
    );
    assert_eq!(c.read("notes.md").as_deref(), Some(&b"# saved"[..]));
    assert_eq!(c.read("draft.png").as_deref(), Some(&b"img"[..]));
    assert_eq!(c.read("gone.css"), None);
    assert_eq!(c.read("to.css").as_deref(), Some(&b"b{}"[..]));
    assert_eq!(c.read("agent.css").as_deref(), Some(&b"x{}"[..]));
}

/// A run of the project going: an undo now would land in its turn as the
/// agent's, so it is refused with nothing changed.
#[test]
fn an_undo_during_another_run_is_refused() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    c.store.set_live_runs(|_| Some(1));
    assert!(matches!(
        c.store.undo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("running"))
    ));
    c.store.set_live_runs(|_| None);
    let open = c.begin();
    assert!(matches!(
        c.store.undo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("running"))
    ));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>after</p>"[..]));
    c.end(&open);
    unwrap(c.store.undo_turn(&run, None));
}

/// Two turns of one project at once cannot be told apart: neither is
/// undone.
#[test]
fn turns_that_overlap_are_not_undone() {
    let mut c = Case::new();
    let a = c.begin();
    let b = c.begin();
    c.put("a.css", b"a{}");
    c.end(&a);
    c.put("b.css", b"b{}");
    c.end(&b);
    for run in [&a, &b] {
        let cp = unwrap(c.store.turn_checkpoint(run));
        assert!(cp.overlapped, "{run}");
        assert!(matches!(
            c.store.undo_turn(run, None),
            Err(StoreError::TurnNotUndoable("overlapped"))
        ));
    }
    assert!(c.read("a.css").is_some() && c.read("b.css").is_some());
}

/// A turn that changed nothing keeps no record; a run that never
/// launched leaves none.
#[test]
fn a_turn_with_no_change_keeps_no_record() {
    let mut c = Case::new();
    c.put("a.css", b"a{}");
    let run = c.turn(|_| {});
    assert!(matches!(
        c.store.turn_checkpoint(&run),
        Err(StoreError::CheckpointNotFound)
    ));
    let never = c.begin();
    c.store.drop_checkpoint(&c.project, &never);
    assert!(matches!(
        c.store.turn_checkpoint(&never),
        Err(StoreError::CheckpointNotFound)
    ));
    // Not left open either: an undo of another turn is not refused.
    let run = c.turn(|c| c.put("a.css", b"b{}"));
    unwrap(c.store.undo_turn(&run, None));
}

/// No time for the start: the turn goes on with no checkpoint, said so.
#[test]
fn a_start_out_of_time_leaves_the_turn_without_one() {
    let tmp = unwrap(tempfile::tempdir());
    let mut c = Case::new();
    c.store = unwrap(Store::open(DataDir::new(tmp.path()))).with_checkpoint_budget(Duration::ZERO);
    let (project, _) = unwrap(c.store.create_project(CreateProjectRequest {
        name: "p".into(),
        ..CreateProjectRequest::default()
    }));
    c.dir = unwrap(c.store.project_root(&project)).dir;
    unwrap(fs::create_dir_all(&c.dir));
    c.project = project.id;
    c.conversation = unwrap(
        c.store
            .create_conversation(&c.project, CreateConversationRequest::default()),
    )
    .id;
    c.put("a.css", b"a{}");
    let run = c.turn(|c| c.put("a.css", b"b{}"));
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(cp.state, CheckpointState::None);
    assert_eq!(cp.reason.as_deref(), Some("slow"));
    assert!(matches!(
        c.store.undo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("none"))
    ));
}

/// A file written again with the same size and the same time as the
/// baseline holds (a coarse clock) is read again, never taken for its old
/// bytes.
#[test]
fn a_file_stamped_alike_right_after_the_baseline_is_read_again() {
    // A disk with coarse times (FAT, HFS+, ext3) can write a file again
    // within one tick and keep every field of its stat; APFS and ext4
    // move `ctime`, so the rule is held on the stamps themselves.
    let at = 10_000_000_000;
    let stamp = |mtime_ns| Stamp {
        size: 4,
        mtime_ns,
        ctime_ns: mtime_ns,
        ino: 7,
    };
    let old = stamp(at - RACY_NS - 1);
    assert!(stamp_trusted(&old, &old, at), "older than the cache by 2 s");
    let fresh = stamp(at - RACY_NS + 1);
    assert!(!stamp_trusted(&fresh, &fresh, at), "within 2 s: read again");
    assert!(
        !stamp_trusted(&stamp(at), &stamp(at), at),
        "taken at the cache's time"
    );
    assert!(
        !stamp_trusted(&old, &Stamp { size: 5, ..old }, at),
        "another size"
    );
    // And the walk takes the file again when its stamp changed.
    let mut c = Case::new();
    c.put("a.css", b"aaaa");
    c.turn(|c| c.put("b.css", b"b{}"));
    c.put("a.css", b"zzzz");
    let run = c.turn(|c| c.put("a.css", b"agent"));
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("a.css").as_deref(), Some(&b"zzzz"[..]));
}

/// A removal the store refused as not found is done only when nothing is
/// there now: a folder on the way made a link answers not found too.
#[test]
fn a_removal_refused_as_not_found_is_done_only_when_nothing_is_there() {
    assert_eq!(
        removal_refused(&StoreError::FileNotFound, || Ok(None)),
        Ok(())
    );
    assert_eq!(
        removal_refused(&StoreError::FileNotFound, || Ok(Some(b"x".to_vec()))),
        Err(SkipReason::Failed)
    );
    assert_eq!(
        removal_refused(&StoreError::FileNotFound, || Err(SkipReason::Unreadable)),
        Err(SkipReason::Failed)
    );
    assert_eq!(
        removal_refused(&StoreError::TrashUnavailable, || Ok(None)),
        Err(SkipReason::Trash)
    );
}

/// A file the turn added, whose folder went since (renamed, maybe to come
/// back), is not where the turn left it: listed, never taken for undone.
#[test]
fn a_file_whose_folder_went_since_is_listed_not_taken_for_undone() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    unwrap(fs::rename(c.dir.join("img"), c.dir.join("pics")));
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert!(
        undone
            .skipped
            .iter()
            .any(|s| s.path == "img/hero.png" && s.reason == SkipReason::ChangedSince),
        "{:?}",
        undone.skipped
    );
    assert!(!undone.undone.iter().any(|p| p == "img/hero.png"));
    assert_eq!(c.read("pics/hero.png"), Some(HERO.to_vec()));
}

/// The record is the agent's to edit too: a path out of the project or
/// into an app folder is never acted on.
#[test]
fn a_record_naming_no_project_path_acts_on_nothing() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let outside = c.dir.parent().map(|p| p.join("outside.css"));
    let rel = record_rel(&run);
    let path = c.dir.join(&rel);
    let mut record: Record = unwrap(serde_json::from_slice(&unwrap(fs::read(&path))));
    let blob = record.changes[0].before.clone();
    for (i, bad) in [
        "../outside.css",
        ".file-versions/x.html",
        "/etc/x",
        ".hidden/x.css",
    ]
    .iter()
    .enumerate()
    {
        record.changes[i].path = (*bad).to_owned();
        record.changes[i].before = blob.clone();
    }
    unwrap(fs::write(&path, unwrap(serde_json::to_vec(&record))));
    let undone = unwrap(c.store.undo_turn(&run, None));
    let bad = undone
        .skipped
        .iter()
        .filter(|s| s.reason == SkipReason::BadPath)
        .count();
    assert_eq!(bad, 4, "{:?}", undone.skipped);
    if let Some(outside) = outside {
        assert!(!outside.exists());
    }
    assert!(!c.dir.join(".file-versions/x.html").exists());
    assert!(!c.dir.join(".hidden/x.css").exists());
}

/// Saved bytes changed on disk are never restored: the file is listed.
#[test]
fn a_blob_changed_on_disk_is_never_restored() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let cp = unwrap(read_record(&c.dir, &run));
    let before = cp
        .changes
        .iter()
        .find(|ch| ch.path == "styles.css")
        .and_then(|ch| ch.before.clone())
        .unwrap_or_default();
    unwrap(fs::write(c.dir.join(OBJECTS).join(&before), b"evil"));
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(
        c.skipped(&undone),
        vec![("styles.css".to_owned(), SkipReason::MissingBlob)]
    );
    assert_eq!(
        c.read("styles.css").as_deref(),
        Some(&b"body{color:red}"[..])
    );
}

/// Unreadable is not missing: a blob that is a FIFO is a missing blob,
/// never waited on; a file now a FIFO is unreadable, never written over.
#[cfg(unix)]
#[test]
fn an_unreadable_blob_or_file_is_not_a_missing_file() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let cp = unwrap(read_record(&c.dir, &run));
    let before = cp
        .changes
        .iter()
        .find(|ch| ch.path == "styles.css")
        .and_then(|ch| ch.before.clone())
        .unwrap_or_default();
    let blob = c.dir.join(OBJECTS).join(&before);
    unwrap(fs::remove_file(&blob));
    unwrap(nix::unistd::mkfifo(&blob, nix::sys::stat::Mode::S_IRWXU));
    unwrap(fs::remove_file(c.dir.join("index.html")));
    unwrap(nix::unistd::mkfifo(
        &c.dir.join("index.html"),
        nix::sys::stat::Mode::S_IRWXU,
    ));
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(
        c.skipped(&undone),
        vec![
            ("index.html".to_owned(), SkipReason::Unreadable),
            ("styles.css".to_owned(), SkipReason::MissingBlob),
        ]
    );
}

/// A `.checkpoints` (or its `turns`) that is a link refuses the undo with
/// nothing changed, and is never read through or written in.
#[cfg(unix)]
#[test]
fn a_linked_checkpoint_folder_refuses_the_undo() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let outside = unwrap(tempfile::tempdir());
    let real = c.dir.join(CHECKPOINT_ROOT);
    let moved = outside.path().join("cp");
    unwrap(fs::rename(&real, &moved));
    unwrap(std::os::unix::fs::symlink(&moved, &real));
    assert!(matches!(
        c.store.undo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("linked"))
    ));
    assert!(matches!(
        c.store.turn_checkpoint(&run),
        Err(StoreError::TurnNotUndoable("linked"))
    ));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>after</p>"[..]));
    // A turn's start never writes through it either.
    let count = || unwrap(fs::read_dir(moved.join("objects"))).count();
    let before = count();
    c.turn(|c| c.put("new.css", b"n{}"));
    assert_eq!(count(), before);
    // The record itself a link: refused too.
    unwrap(fs::remove_file(&real));
    unwrap(fs::rename(&moved, &real));
    let rec = c.dir.join(record_rel(&run));
    let kept = outside.path().join("rec.json");
    unwrap(fs::rename(&rec, &kept));
    unwrap(std::os::unix::fs::symlink(&kept, &rec));
    assert!(matches!(
        c.store.undo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("linked"))
    ));
}

/// An undo cut short (the app stopped after its first file): the record
/// says `undoing`, and Undo again finishes it, the file done already
/// counted as done, no file lost on the way.
#[test]
fn an_undo_cut_short_finishes_on_the_next_try() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let mut record = unwrap(read_record(&c.dir, &run));
    // What the first steps of an undo did before the stop.
    record.state = CheckpointState::Undoing;
    unwrap(write_record(&c.dir, &record));
    c.put("styles.css", b"body{}");
    let shown = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(shown.state, CheckpointState::Undoing);
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(undone.undone.len(), 4);
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
    assert_eq!(c.read("old.html").as_deref(), Some(&b"<p>old</p>"[..]));
}

/// An agent's shell writing a file right before the undo moves its bytes
/// in: its write is kept, the file listed.
#[test]
fn an_agent_write_during_undo_is_kept() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let path = c.dir.join("styles.css");
    let target = path.clone();
    agent_hook::arm(&path, 1, move || {
        let _ = fs::write(&target, b"agent wins");
    });
    let undone = unwrap(c.store.undo_turn(&run, None));
    agent_hook::disarm(&path);
    assert_eq!(c.read("styles.css").as_deref(), Some(&b"agent wins"[..]));
    assert_eq!(
        c.skipped(&undone),
        vec![("styles.css".to_owned(), SkipReason::ChangedSince)]
    );
}

/// A file the turn deleted whose name another file took since, in another
/// case: never written over.
#[test]
fn a_name_taken_in_another_case_is_never_written_over() {
    let mut c = Case::new();
    c.put("logo.svg", b"<svg/>");
    let run = c.turn(|c| unwrap(fs::remove_file(c.dir.join("logo.svg"))));
    c.put("LOGO.svg", b"<svg>mine</svg>");
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(undone.skipped.len(), 1, "{:?}", undone.skipped);
    let names: Vec<String> = unwrap(fs::read_dir(&c.dir))
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.eq_ignore_ascii_case("logo.svg"))
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert_eq!(c.read(&names[0]).as_deref(), Some(&b"<svg>mine</svg>"[..]));
}

/// The turns kept stay at [`MAX_TURNS_KEPT`]; bytes no turn names go.
#[test]
fn old_turns_and_their_bytes_go() {
    let mut c = Case::new();
    let mut runs = Vec::new();
    for i in 0..MAX_TURNS_KEPT + 2 {
        let text = format!("v{i}");
        runs.push(c.turn(move |c| c.put("a.css", text.as_bytes())));
    }
    assert!(matches!(
        c.store.turn_checkpoint(&runs[0]),
        Err(StoreError::CheckpointNotFound)
    ));
    assert!(c.store.turn_checkpoint(&runs[2]).is_ok());
    let blobs = unwrap(fs::read_dir(c.dir.join(OBJECTS))).count();
    // v1 … v21: the two sides of the 20 turns kept.
    assert_eq!(blobs, MAX_TURNS_KEPT + 1);
}

/// `.checkpoints` is the app's: the file API refuses it and lists nothing
/// in it, and the walk of a turn leaves it out.
#[test]
fn the_checkpoint_folder_is_never_listed_or_written_through_the_file_api() {
    let mut c = Case::new();
    c.seeded_turn();
    let listed = unwrap(c.store.list_files(&c.project));
    assert!(listed.iter().all(|f| !f.path.contains(CHECKPOINT_ROOT)));
    assert!(
        c.store
            .write_file(&c.project, ".checkpoints/turns/x.json", b"{}", true, None)
            .is_err()
    );
}
