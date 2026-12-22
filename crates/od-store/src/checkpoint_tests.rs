//! Per-turn checkpoints (#525): one test per acceptance criterion of the
//! issue held in the store, and one per question of the six a write of a
//! user's file answers (what a crash leaves, an agent writing meanwhile, a
//! link planted, a file gone, a name alike, the bytes compared).

use super::*;
use crate::NewTurn;
use crate::data_dir::DataDir;
use crate::files::agent_hook;
use od_contracts::{CreateConversationRequest, CreateProjectRequest, ProjectMetadata};
use std::collections::BTreeSet;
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

    /// The project's store, `<data>/checkpoints/<id>`.
    fn ck(&self) -> Ck {
        self.store
            .store_of(&self.project)
            .unwrap_or_else(|| panic!("no store"))
    }

    /// Puts the store back where an app before #565 kept it:
    /// `<folder>/.checkpoints`.
    /// What it held then: no `manifests`, no record naming one (#602).
    fn make_legacy(&self) {
        before_602(&self.ck().dir());
        unwrap(fs::rename(self.ck().dir(), self.dir.join(CHECKPOINT_ROOT)));
    }

    /// As a project whose old store did not move yet (a move stopped
    /// before its end): its own store not marked [`MOVED`].
    fn unmark(&self) {
        unwrap(fs::remove_file(self.ck().dir().join(MOVED)));
    }

    /// Undoes `run`, which may put no file back (#569: refused, the turn
    /// still done): what it left, and why, either way.
    fn undo_listed(&self, run: &str) -> TurnCheckpoint {
        match self.store.undo_turn(run, None) {
            Ok(cp) => cp,
            Err(StoreError::TurnNotUndoable(_)) => {
                let cp = unwrap(self.store.turn_checkpoint(run));
                assert_eq!(cp.state, CheckpointState::Done);
                cp
            }
            Err(e) => panic!("{e}"),
        }
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.dir.join(name)).ok()
    }

    /// Starts a turn: its message, then its checkpoint. Returns its run id.
    fn begin(&mut self) -> String {
        let run = self.message();
        self.store.begin_checkpoint(&self.project, &run);
        run
    }

    /// The message of the next turn, with no checkpoint. Returns its run id.
    fn message(&mut self) -> String {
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

/// Makes the store at `dir` as an app before #602 left it: no
/// `manifests`, no record naming one.
fn before_602(dir: &Path) {
    let _ = fs::remove_dir_all(dir.join(MANIFESTS));
    // Nor did any store from before #565 hold a mark of its move.
    let _ = fs::remove_file(dir.join(MOVED));
    for entry in fs::read_dir(dir.join(TURNS))
        .into_iter()
        .flatten()
        .flatten()
    {
        let mut record: serde_json::Value =
            unwrap(serde_json::from_slice(&unwrap(fs::read(entry.path()))));
        if let Some(fields) = record.as_object_mut() {
            fields.remove("startManifest");
            fields.remove("endManifest");
        }
        unwrap(fs::write(entry.path(), unwrap(serde_json::to_vec(&record))));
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
    // Redo puts back only what the undo took, and lists what it left.
    let redone = unwrap(c.store.redo_turn(&run, None));
    assert_eq!(
        c.skipped(&redone),
        vec![
            ("img/hero.png".to_owned(), SkipReason::ChangedSince),
            ("old.html".to_owned(), SkipReason::ChangedSince),
            ("styles.css".to_owned(), SkipReason::ChangedSince),
        ]
    );
    assert_eq!(c.read("img/hero.png").as_deref(), Some(&b"mine"[..]));
    assert_eq!(c.read("old.html").as_deref(), Some(&b"<p>new old</p>"[..]));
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

/// A removal refused as not found while the file's folder is away (moved
/// aside, as a folder swapped for a link is first) is not done: the file
/// may come back with its folder (#602, met by the keep's race test).
#[test]
fn a_removal_refused_while_its_folder_is_away_is_not_done() {
    let c = Case::new();
    c.put("f/x.css", b"x");
    assert_eq!(
        removal_refused(&StoreError::FileNotFound, || left_there(&c.dir, "f/x.css")),
        Err(SkipReason::Failed)
    );
    unwrap(fs::rename(c.dir.join("f"), c.dir.join("f.aside")));
    assert_eq!(
        removal_refused(&StoreError::FileNotFound, || left_there(&c.dir, "f/x.css")),
        Err(SkipReason::Failed)
    );
    unwrap(fs::create_dir(c.dir.join("f")));
    assert_eq!(
        removal_refused(&StoreError::FileNotFound, || left_there(&c.dir, "f/x.css")),
        Ok(())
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
    let path = c.ck().base.join(record_rel(&c.ck(), &run));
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
    let undone = c.undo_listed(&run);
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
    let cp = unwrap(read_record(&c.ck(), &run));
    let before = cp
        .changes
        .iter()
        .find(|ch| ch.path == "styles.css")
        .and_then(|ch| ch.before.clone())
        .unwrap_or_default();
    unwrap(fs::write(c.ck().dir().join(OBJECTS).join(&before), b"evil"));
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
    let cp = unwrap(read_record(&c.ck(), &run));
    let before = cp
        .changes
        .iter()
        .find(|ch| ch.path == "styles.css")
        .and_then(|ch| ch.before.clone())
        .unwrap_or_default();
    let blob = c.ck().dir().join(OBJECTS).join(&before);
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
    let real = c.ck().dir();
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
    let rec = c.ck().base.join(record_rel(&c.ck(), &run));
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
    let mut record = unwrap(read_record(&c.ck(), &run));
    // What the first steps of an undo did before the stop.
    record.state = CheckpointState::Undoing;
    unwrap(write_record(&c.ck(), &record));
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
    let undone = c.undo_listed(&run);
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
    let blobs = unwrap(fs::read_dir(c.ck().dir().join(OBJECTS))).count();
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

/// Sets `name`'s modified time an hour back: a stamp the next start
/// trusts (older than its baseline by more than [`RACY_NS`]).
fn age(c: &Case, name: &str) {
    let file = unwrap(fs::File::options().write(true).open(c.dir.join(name)));
    let past = std::time::SystemTime::now() - Duration::from_secs(3600);
    unwrap(file.set_modified(past));
}

fn blobs(c: &Case) -> Vec<Vec<u8>> {
    unwrap(fs::read_dir(c.ck().dir().join(OBJECTS)))
        .flatten()
        .filter_map(|e| fs::read(e.path()).ok())
        .collect()
}

/// A project deleted while a turn's checkpoint is taken (its start, or its
/// end once the run stopped) waits for it under the project's lock: the
/// delete answers once, and no `projects/<id>` is left or made again; to
/// the trash, for good or a folder opened (whose folder stays).
#[test]
fn a_project_deleted_while_its_checkpoint_is_taken_waits_for_it() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for how in ["for good", "trash", "opened"] {
        for during_end in [false, true] {
            let folder = unwrap(tempfile::tempdir());
            let mut c = if how == "opened" {
                Case::with(Some(folder.path()))
            } else {
                Case::new()
            };
            c.put("a.css", b"a{}");
            let run = during_end.then(|| {
                let run = c.begin();
                c.put("b.css", b"b{}");
                run
            });
            let read = c.dir.join(if during_end { "b.css" } else { "a.css" });
            let (tx, rx) = std::sync::mpsc::channel();
            let done = std::sync::Arc::new(AtomicBool::new(false));
            let held = std::sync::Arc::clone(&done);
            read_hook::arm(&read, move || {
                let _ = tx.send(());
                std::thread::sleep(Duration::from_millis(300));
                held.store(true, Ordering::SeqCst);
            });
            std::thread::scope(|s| {
                let taking = s.spawn(|| match &run {
                    Some(run) => c.store.end_checkpoint(&c.project, run),
                    None => c.store.begin_checkpoint(&c.project, "run-x"),
                });
                unwrap(rx.recv_timeout(Duration::from_secs(20)));
                let deleted = match how {
                    "for good" => c.store.delete_project_permanently(&c.project),
                    _ => c.store.delete_project(&c.project),
                };
                assert!(
                    done.load(Ordering::SeqCst),
                    "{how}, end {during_end}: the delete went while the checkpoint read"
                );
                unwrap(deleted);
                unwrap(taking.join().map_err(|_| "the checkpoint panicked"));
            });
            read_hook::disarm(&read);
            // A start or an end that comes after finds no project.
            c.store.begin_checkpoint(&c.project, "run-late");
            c.store.end_checkpoint(&c.project, "run-late");
            if how == "opened" {
                assert!(c.dir.join("a.css").is_file(), "the user's folder stays");
            } else {
                assert!(!c.dir.exists(), "{how}, end {during_end}: {:?}", c.dir);
            }
            if how == "trash" {
                assert!(c.trashed().contains(&b"a{}".to_vec()), "{how}");
            }
        }
    }
}

/// Holds this thread's [`clock`] until dropped: only [`pass`] moves it.
struct HeldClock;

impl HeldClock {
    fn new() -> Self {
        CLOCK.with(|c| c.set(Some(Instant::now())));
        Self
    }
}

impl Drop for HeldClock {
    fn drop(&mut self) {
        CLOCK.with(|c| c.set(None));
    }
}

/// The names the project's baseline holds.
fn in_baseline(c: &Case) -> Vec<String> {
    let mut names: Vec<String> = read_baseline(&c.ck())
        .files
        .into_iter()
        .map(|e| e.path)
        .collect();
    names.sort();
    names
}

/// A project whose id is no plain name has no store in the data folder:
/// it is refused before the old store in its folder is looked at, so
/// `located` never reads that one unasked for the mark (#655). No such row
/// is made by the app; one written by hand, its folder opened by another
/// project whose agent planted a record there.
#[test]
fn a_project_with_no_plain_id_reads_no_old_store() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    c.put("a.css", b"a{}");
    let run = c.begin();
    c.put("a.css", b"b{}");
    c.end(&run);
    // One still running, as a daemon that died leaves it.
    let cut = c.begin();
    forget_open(&c.dir, &cut);
    c.make_legacy();
    let planted = c.dir.join(CHECKPOINT_ROOT).join(TURNS);
    let planted = planted.join(format!("{cut}.json"));
    let was = unwrap(fs::read(&planted));
    unwrap(c.store.with_conn(|conn| {
        conn.execute_batch("PRAGMA foreign_keys = OFF")?;
        conn.execute("UPDATE projects SET id = 'a/b' WHERE id = ?1", [&c.project])?;
        conn.execute(
            "UPDATE conversations SET project_id = 'a/b' WHERE project_id = ?1",
            [&c.project],
        )?;
        Ok(())
    }));
    assert_eq!(unwrap(c.store.project_of_run(&run)), "a/b");
    assert!(c.store.store_of("a/b").is_none());
    let point = Point {
        run_id: run.clone(),
        side: PointSide::Before,
    };
    let refused = |what: &str, err: Option<StoreError>| {
        assert!(
            matches!(err, Some(StoreError::ProjectNotFound)),
            "{what}: {err:?}"
        );
    };
    let s = &c.store;
    refused("turn_checkpoint", s.turn_checkpoint(&run).err());
    refused("changed", s.turn_checkpoint_changed(&run).err());
    refused("side", s.turn_side_file(&run, "a.css", false).err());
    refused("points", s.turn_points(&run).err());
    refused("point", s.points_diff(&run, &point, &point).err());
    refused("plan", s.keep_point_plan(&run, &point).err());
    refused("keep", s.keep_point(&run, &point, None).err());
    refused("undo", s.undo_turn(&run, None).err());
    s.settle_interrupted_checkpoint(&cut);
    assert_eq!(unwrap(fs::read(&planted)), was, "the start-up wrote there");
    assert_eq!(c.read("a.css").as_deref(), Some(&b"b{}"[..]));
}

/// A project whose start does not fit in the budget gets a checkpoint in
/// a few turns: what each start read stays the baseline, the next reads
/// the rest; no start reads past the budget (#525 🔴 2). Timed: the read
/// and each blob's sync; not the one sync of the `objects` folder and the
/// record writes after it. On a held clock: on a loaded Windows runner a
/// start once spent its 400 real ms before its first new file.
#[test]
fn a_project_too_large_for_one_start_gets_its_checkpoint_in_a_few_turns() {
    let _clock = HeldClock::new();
    let budget = Duration::from_millis(400);
    let read_takes = Duration::from_millis(50);
    let mut c = Case::new();
    c.store = c.store.with_checkpoint_budget(budget);
    let names: Vec<String> = (0..30).map(|i| format!("f{i:02}.css")).collect();
    for name in &names {
        c.put(name, name.as_bytes());
        age(&c, name);
        read_hook::arm(&c.dir.join(name), move || pass(read_takes));
    }
    // 8 files of 50 ms fill 400 ms: 8, 16, 24, then all 30.
    for turn in 0..4 {
        BUDGETED.with(|t| t.set(Duration::ZERO));
        let run = c.begin();
        let spent = BUDGETED.with(std::cell::Cell::get);
        assert!(
            spent <= budget + read_takes,
            "turn {turn}: the start read for {spent:?}, past its budget by more than one file"
        );
        c.put("new.txt", format!("{turn}").as_bytes());
        c.end(&run);
        let cp = unwrap(c.store.turn_checkpoint(&run));
        if turn < 3 {
            assert_eq!(cp.state, CheckpointState::None, "turn {turn}");
            assert_eq!(cp.reason.as_deref(), Some(NoCheckpoint::Slow.as_str()));
            assert_eq!(in_baseline(&c), names[..8 * (turn + 1)], "turn {turn}");
        } else {
            assert_eq!(cp.state, CheckpointState::Done, "turn {turn}");
        }
    }
    for name in &names {
        read_hook::disarm(&c.dir.join(name));
    }
}

/// A start cut short keeps every file the baseline holds that did not
/// change, those after the file it stopped at too: else a turn that
/// changes a slow file early in name order makes a large project start
/// over, and it never gets a checkpoint.
#[test]
fn a_start_cut_short_keeps_what_earlier_starts_read() {
    let _clock = HeldClock::new();
    let mut c = Case::new();
    c.store = c.store.with_checkpoint_budget(Duration::from_millis(400));
    let names: Vec<String> = (0..10).map(|i| format!("f{i:02}.css")).collect();
    for name in &names {
        c.put(name, name.as_bytes());
        age(&c, name);
    }
    let run = c.begin();
    c.end(&run);
    assert_eq!(in_baseline(&c), names);
    // Two files change, each 300 ms to read: one start reads the first.
    for name in &names[..2] {
        c.put(name, b"changed since");
        age(&c, name);
        read_hook::arm(&c.dir.join(name), || pass(Duration::from_millis(300)));
    }
    let run = c.begin();
    c.end(&run);
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(cp.state, CheckpointState::None, "both fit: nothing is cut");
    let mut kept = names.clone();
    kept.remove(1);
    assert_eq!(in_baseline(&c), kept, "only the file not read is missing");
    // The next start reads that one alone.
    let run = c.begin();
    c.put("f05.css", b"by the turn");
    c.end(&run);
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(cp.state, CheckpointState::Done, "{:?}", cp.reason);
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("f05.css").as_deref(), Some(&b"f05.css"[..]));
    for name in &names[..2] {
        read_hook::disarm(&c.dir.join(name));
    }
}

/// A start cut short keeps no file whose stamp cannot be trusted (changed
/// within 2 s of the baseline, a disk with coarse times): saved again under
/// the new baseline's later time its old digest would pass for the file's,
/// and an Undo would put back other bytes.
#[test]
fn a_start_cut_short_keeps_no_file_with_a_stamp_not_to_be_trusted() {
    let _clock = HeldClock::new();
    let mut c = Case::new();
    c.store = c.store.with_checkpoint_budget(Duration::from_millis(400));
    c.put("aged.css", b"a{}");
    age(&c, "aged.css");
    c.put("fresh.css", b"b{}");
    let run = c.begin();
    c.end(&run);
    assert_eq!(in_baseline(&c), ["aged.css", "fresh.css"]);
    WALK_TAKES.with(|t| t.set(Duration::from_secs(1)));
    let run = c.begin();
    WALK_TAKES.with(|t| t.set(Duration::ZERO));
    c.end(&run);
    assert_eq!(in_baseline(&c), ["aged.css"]);
}

/// Out of time before the first file (a slow walk, a machine that stood
/// still), a start loses nothing the baseline holds, but a file changed
/// since: its old bytes are not what the project holds.
#[test]
fn a_start_out_of_time_at_once_loses_no_unchanged_file() {
    let _clock = HeldClock::new();
    let mut c = Case::new();
    for name in ["a.css", "b.css", "c.css"] {
        c.put(name, name.as_bytes());
        age(&c, name);
    }
    let run = c.begin();
    c.end(&run);
    c.store = c.store.with_checkpoint_budget(Duration::from_millis(400));
    // The walk is over the budget: no saved blob is looked at (one is gone
    // here), so a start with no file to read has no checkpoint either.
    let blob = unwrap(
        read_baseline(&c.ck())
            .files
            .into_iter()
            .find(|e| e.path == "b.css")
            .ok_or("no b.css"),
    )
    .digest;
    unwrap(fs::remove_file(c.ck().dir().join(OBJECTS).join(blob)));
    WALK_TAKES.with(|t| t.set(Duration::from_secs(1)));
    let run = c.begin();
    c.end(&run);
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(cp.reason.as_deref(), Some(NoCheckpoint::Slow.as_str()));
    assert_eq!(in_baseline(&c), ["a.css", "b.css", "c.css"]);
    c.put("a.css", b"changed since");
    let run = c.begin();
    WALK_TAKES.with(|t| t.set(Duration::ZERO));
    c.end(&run);
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(cp.reason.as_deref(), Some(NoCheckpoint::Slow.as_str()));
    assert_eq!(in_baseline(&c), ["b.css", "c.css"]);
    // The next start in time reads again what has no blob.
    let run = c.begin();
    c.put("b.css", b"by the turn");
    c.end(&run);
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("b.css").as_deref(), Some(&b"b.css"[..]));
}

/// A start that reads new files flushes `objects` once, before its record
/// names them; the files themselves are synced with no `F_FULLFSYNC` each
/// (about 4 ms a file on a Mac: 1,200 files filled the budget).
#[test]
fn a_start_flushes_its_new_bytes_once() {
    let mut c = Case::new();
    for i in 0..20 {
        c.put(&format!("f{i}.css"), format!("{i}").as_bytes());
        age(&c, &format!("f{i}.css"));
    }
    let before = FLUSHES.with(std::cell::Cell::get);
    let run = c.begin();
    assert_eq!(FLUSHES.with(std::cell::Cell::get) - before, 1);
    let before = FLUSHES.with(std::cell::Cell::get);
    c.end(&run);
    assert_eq!(
        FLUSHES.with(std::cell::Cell::get) - before,
        0,
        "the end read nothing new: nothing to flush"
    );
}

/// What a checkpoint synced on this thread since `from`.
fn synced_since(from: usize) -> Vec<PathBuf> {
    SYNCED.with(|s| s.borrow()[from..].to_vec())
}

fn synced_now() -> usize {
    SYNCED.with(|s| s.borrow().len())
}

/// The blobs in the store's `objects`, by path.
fn blob_paths(c: &Case) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = unwrap(fs::read_dir(c.ck().dir().join(OBJECTS)))
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            !p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .collect();
    out.sort();
    out
}

/// A start syncs its own files, never the whole disk (a busy disk made
/// that take seconds, 14/12): each new blob once, before it takes its
/// name; then `objects` once, after the last blob (its names); and each
/// folder a new folder was made in (`<data>`, `checkpoints`, the store),
/// and the store once more for its mark of the move ([`MOVED`]).
/// An end syncs only the blob it read new, and `objects`.
#[test]
fn a_start_syncs_each_new_blob_once_and_its_folders() {
    let mut c = Case::new();
    for i in 0..5 {
        c.put(&format!("f{i}.css"), format!("{i}").as_bytes());
        age(&c, &format!("f{i}.css"));
    }
    let from = synced_now();
    let run = c.begin();
    let synced = synced_since(from);
    let blobs = blob_paths(&c);
    assert_eq!(blobs.len(), 5);
    for blob in &blobs {
        let times = synced.iter().filter(|p| *p == blob).count();
        assert_eq!(times, 1, "{blob:?} synced {times} times: {synced:?}");
    }
    let objects = c.ck().dir().join(OBJECTS);
    let at = |p: &Path| synced.iter().position(|s| s == p);
    let folder_at = at(&objects).unwrap_or_else(|| panic!("objects not synced: {synced:?}"));
    assert!(
        blobs.iter().all(|b| at(b) < Some(folder_at)),
        "objects synced before a blob: {synced:?}"
    );
    let checkpoints = c.data.join(STORE_ROOT);
    for made_in in [c.data.clone(), checkpoints.clone(), c.ck().dir()] {
        let made_at = at(&made_in).unwrap_or_else(|| panic!("{made_in:?} not synced: {synced:?}"));
        assert!(
            blobs.iter().all(|b| at(b) > Some(made_at)),
            "a blob synced before {made_in:?}: {synced:?}"
        );
    }
    assert_eq!(synced.len(), 5 + 1 + 3 + 1, "{synced:?}");

    c.put("f9.css", b"new");
    let from = synced_now();
    c.end(&run);
    let synced = synced_since(from);
    let new = c
        .ck()
        .dir()
        .join(OBJECTS)
        .join(hex::encode(Sha256::digest(b"new")));
    // Then the turn's two manifests (#602), each before it takes its name,
    // and `manifests` once after them (made new: its store synced first),
    // all before the record names them.
    let record = unwrap(read_record(&c.ck(), &run));
    let manifests = c.ck().dir().join(MANIFESTS);
    let named = |d: &Option<String>| {
        manifests.join(manifest_name(
            d.as_deref().unwrap_or_else(|| panic!("no manifest")),
        ))
    };
    assert_eq!(
        synced,
        [
            new,
            objects,
            c.ck().dir(),
            named(&record.start_manifest),
            named(&record.end_manifest),
            manifests.clone(),
        ],
        "the end synced only what it wrote"
    );
}

/// `<data>/checkpoints`: made where not there, taken as it is where it is;
/// one that cannot be made is an error, not a store taken as there.
#[cfg(unix)]
#[test]
fn a_store_root_that_cannot_be_made_is_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = unwrap(tempfile::tempdir());
    let data = tmp.path().join("data");
    unwrap(fs::create_dir(&data));
    let base = data.join(STORE_ROOT);
    let mode = |m| unwrap(fs::set_permissions(&data, fs::Permissions::from_mode(m)));
    mode(0o555);
    let res = make_store_root(&base);
    mode(0o755);
    assert_eq!(
        res.map_err(|e| e.kind()),
        Err(std::io::ErrorKind::PermissionDenied)
    );
    unwrap(make_store_root(&base));
    assert!(base.is_dir());
    unwrap(make_store_root(&base));
}

/// A move of an old store (#565) syncs each blob it copies, then
/// `objects`, before the record that names them is written and the old
/// store goes.
#[test]
fn a_move_syncs_each_blob_it_copies_before_the_old_store_goes() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    c.seeded_turn();
    c.make_legacy();
    let old: Vec<String> = unwrap(fs::read_dir(
        folder.path().join(CHECKPOINT_ROOT).join(OBJECTS),
    ))
    .flatten()
    .map(|e| e.file_name().to_string_lossy().into_owned())
    .collect();
    assert!(!old.is_empty());
    let from = synced_now();
    c.turn(|c| c.put("other.css", b"o{}"));
    assert!(!folder.path().join(CHECKPOINT_ROOT).exists(), "not moved");
    let synced = synced_since(from);
    let objects = c.ck().dir().join(OBJECTS);
    let first_folder = synced
        .iter()
        .position(|p| *p == objects)
        .unwrap_or_else(|| panic!("objects not synced: {synced:?}"));
    for digest in &old {
        let blob = objects.join(digest);
        let at = synced.iter().position(|p| *p == blob);
        assert!(
            at.is_some_and(|at| at < first_folder),
            "{digest} not synced before objects: {synced:?}"
        );
    }
}

/// A sync that fails (a blob's, a folder's) is logged and the checkpoint
/// kept, as a flush that failed was: the turn still undoes.
#[test]
fn a_sync_that_fails_keeps_the_checkpoint() {
    for folder in [false, true] {
        let mut c = Case::new();
        c.put("a.css", b"a{}");
        age(&c, "a.css");
        let fails = if folder {
            &FOLDER_SYNC_FAILS
        } else {
            &BLOB_SYNC_FAILS
        };
        fails.with(|f| f.set(true));
        let from = synced_now();
        let run = c.turn(|c| c.put("a.css", b"b{}"));
        let synced = synced_since(from);
        fails.with(|f| f.set(false));
        let cp = unwrap(c.store.turn_checkpoint(&run));
        assert_eq!(cp.state, CheckpointState::Done, "folder {folder}");
        let record = unwrap(read_record(&c.ck(), &run));
        assert!(
            record.start_manifest.is_some() && record.end_manifest.is_some(),
            "folder {folder}: the manifests were not kept"
        );
        if folder {
            let (objects, manifests) = (c.ck().dir().join(OBJECTS), c.ck().dir().join(MANIFESTS));
            assert!(
                synced
                    .iter()
                    .all(|p| p.parent() == Some(&*objects) || p.parent() == Some(&*manifests)),
                "a folder synced: {synced:?}"
            );
        } else {
            assert!(
                synced.iter().all(|p| p.is_dir()),
                "a blob synced: {synced:?}"
            );
        }
        let undone = unwrap(c.store.undo_turn(&run, None));
        assert!(
            undone.skipped.is_empty(),
            "folder {folder}: {:?}",
            undone.skipped
        );
        assert_eq!(
            c.read("a.css").as_deref(),
            Some(&b"a{}"[..]),
            "folder {folder}"
        );
    }
}

/// Each blob's sync is spent from the budget: a start whose syncs are slow
/// reads fewer files, and the next turns read the rest, as with a slow read.
#[test]
fn a_blobs_sync_is_spent_from_the_budget() {
    let _clock = HeldClock::new();
    let budget = Duration::from_millis(400);
    let mut c = Case::new();
    c.store = c.store.with_checkpoint_budget(budget);
    for i in 0..20 {
        c.put(&format!("f{i:02}.css"), format!("{i}").as_bytes());
        age(&c, &format!("f{i:02}.css"));
    }
    SYNC_TAKES.with(|t| t.set(Duration::from_millis(100)));
    BUDGETED.with(|t| t.set(Duration::ZERO));
    let run = c.begin();
    let spent = BUDGETED.with(std::cell::Cell::get);
    SYNC_TAKES.with(|t| t.set(Duration::ZERO));
    c.end(&run);
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(
        cp.state,
        CheckpointState::None,
        "20 syncs of 100 ms fit in 400 ms"
    );
    assert_eq!(cp.reason.as_deref(), Some(NoCheckpoint::Slow.as_str()));
    // 0, 100 … 400 ms: the fifth is the last to start in the budget.
    let read = read_baseline(&c.ck()).files.len();
    assert_eq!(read, 5, "files read");
    assert_eq!(spent, Duration::from_millis(500), "the syncs' time");
}

/// A blob a crash left short (not synced one by one) under its digest's
/// name is never trusted for the file: the next start reads the file again
/// and writes the blob over, so the turn is undone whole.
#[test]
fn a_blob_left_short_is_read_again() {
    let mut c = Case::new();
    c.put("a.css", b"a{color:red}");
    age(&c, "a.css");
    c.turn(|c| c.put("b.css", b"b{}"));
    let digest = hex::encode(Sha256::digest(b"a{color:red}"));
    unwrap(fs::write(c.ck().dir().join(OBJECTS).join(&digest), b""));
    let run = c.turn(|c| unwrap(fs::remove_file(c.dir.join("a.css"))));
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(c.read("a.css").as_deref(), Some(&b"a{color:red}"[..]));
}

/// A turn with no checkpoint still sweeps the bytes no turn and no
/// baseline names.
#[test]
fn a_turn_with_no_checkpoint_still_sweeps() {
    let mut c = Case::new();
    c.put("a.css", b"a{}");
    c.turn(|c| c.put("a.css", b"b{}"));
    let stray = c.ck().dir().join(OBJECTS).join("0".repeat(64));
    unwrap(fs::write(&stray, b"stray"));
    c.store = c.store.with_checkpoint_budget(Duration::ZERO);
    let run = c.turn(|c| c.put("a.css", b"c{}"));
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&run)).state,
        CheckpointState::None
    );
    assert!(!stray.exists(), "a blob nothing names stays");
}

/// A folder on the way made a link right before its file is read: the
/// read is refused (the folder is opened from the project, no link
/// followed), nothing outside is saved (redteam #525 🟠 1).
#[cfg(unix)]
#[test]
fn a_folder_made_a_link_before_its_file_is_read_saves_nothing_outside() {
    let outside = unwrap(tempfile::tempdir());
    unwrap(fs::write(
        outside.path().join("secret.txt"),
        b"OUTSIDE BYTES",
    ));
    let mut c = Case::new();
    c.put("z/secret.txt", b"inside");
    let run = c.begin();
    c.put("z/secret.txt", b"inside, changed");
    let (dir, out) = (c.dir.clone(), outside.path().to_owned());
    let read = c.dir.join("z/secret.txt");
    read_hook::arm(&read, move || {
        if dir.join("z").is_dir() && !dir.join("z").is_symlink() {
            unwrap(fs::rename(dir.join("z"), dir.join("z-was")));
            unwrap(std::os::unix::fs::symlink(&out, dir.join("z")));
        }
    });
    c.end(&run);
    read_hook::disarm(&read);
    assert!(
        blobs(&c).iter().all(|b| b != b"OUTSIDE BYTES"),
        "bytes outside the project were saved"
    );
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(cp.state, CheckpointState::None);
}

/// A FIFO or a link put at a file's name right before it is read: never
/// waited on, never read through (the two flags of `Dir::open_read`).
#[cfg(unix)]
#[test]
fn a_fifo_or_link_at_the_name_when_read_is_not_followed() {
    let outside = unwrap(tempfile::tempdir());
    let secret = outside.path().join("secret.txt");
    unwrap(fs::write(&secret, b"OUTSIDE BYTES"));
    for fifo in [true, false] {
        let mut c = Case::new();
        c.put("a.css", b"a{}");
        let run = c.begin();
        c.put("a.css", b"b{}");
        let (path, secret) = (c.dir.join("a.css"), secret.clone());
        let at = path.clone();
        read_hook::arm(&path, move || {
            if at.is_file() && !at.is_symlink() {
                unwrap(fs::remove_file(&at));
                if fifo {
                    unwrap(nix::unistd::mkfifo(
                        &at,
                        nix::sys::stat::Mode::from_bits_truncate(0o644),
                    ));
                } else {
                    unwrap(std::os::unix::fs::symlink(&secret, &at));
                }
            }
        });
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                c.store.end_checkpoint(&c.project, &run);
                let _ = tx.send(());
            });
            // A FIFO waited on never returns: open it for writing to let
            // the test end, then fail.
            if rx.recv_timeout(Duration::from_secs(20)).is_err() {
                let _ = fs::OpenOptions::new().write(true).open(&path);
                panic!("fifo {fifo}: the end waited on the file");
            }
        });
        read_hook::disarm(&path);
        assert!(
            blobs(&c).iter().all(|b| b != b"OUTSIDE BYTES"),
            "fifo {fifo}: read through the link"
        );
        assert_eq!(
            unwrap(c.store.turn_checkpoint(&run)).state,
            CheckpointState::None,
            "fifo {fifo}"
        );
    }
}

/// A page renamed in case only (`A.html` → `a.html`) is undone to one
/// page, `A.html`, and redone to `a.html`: removals go before writes,
/// writes before makes. On a disk blind to case (APFS) the other order
/// trashes the page and leaves none (redteam #525 🟠 2).
#[test]
fn a_case_only_rename_is_undone_to_one_page() {
    let mut c = Case::new();
    c.put("A.html", b"<p>page</p>");
    let run = c.turn(|c| unwrap(fs::rename(c.dir.join("A.html"), c.dir.join("a.html"))));
    let pages = |c: &Case| -> Vec<String> {
        let mut names: Vec<String> = unwrap(fs::read_dir(&c.dir))
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.eq_ignore_ascii_case("a.html"))
            .collect();
        names.sort();
        names
    };
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(pages(&c), vec!["A.html".to_owned()]);
    assert_eq!(c.read("A.html").as_deref(), Some(&b"<p>page</p>"[..]));
    let redone = unwrap(c.store.redo_turn(&run, None));
    assert!(redone.skipped.is_empty(), "{:?}", redone.skipped);
    assert_eq!(pages(&c), vec!["a.html".to_owned()]);
    assert_eq!(c.read("a.html").as_deref(), Some(&b"<p>page</p>"[..]));
}

/// What a run's own agent writes through the daemon (its tool token,
/// [`as_agent`]) is the turn's and is undone; the same write as the app's,
/// or as another run's, is listed as the app's (#525 🟠 5).
#[test]
fn what_the_agent_writes_through_the_daemon_is_undone() {
    let mut c = Case::new();
    let run = c.begin();
    as_agent(Some(&run), || {
        unwrap(
            c.store
                .write_file(&c.project, "img/gen.png", HERO, true, None),
        );
    });
    as_agent(Some("another-run"), || {
        unwrap(
            c.store
                .write_file(&c.project, "other.css", b"o{}", true, None),
        );
    });
    unwrap(
        c.store
            .write_file(&c.project, "app.css", b"a{}", true, None),
    );
    c.end(&run);
    let cp = unwrap(c.store.turn_checkpoint(&run));
    let app: Vec<(String, bool)> = cp
        .changes
        .iter()
        .map(|ch| (ch.path.clone(), ch.app_written))
        .collect();
    assert_eq!(
        app,
        vec![
            ("app.css".to_owned(), true),
            ("img/gen.png".to_owned(), false),
            ("other.css".to_owned(), true),
        ]
    );
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("img/gen.png"), None);
    assert!(c.trashed().contains(&HERO.to_vec()));
    assert_eq!(c.read("app.css").as_deref(), Some(&b"a{}"[..]));
    assert_eq!(undone.undone, vec!["img/gen.png".to_owned()]);
}

/// A record left `running` by a daemon that died is `none` once the next
/// one starts, and the bytes only its start held go; a turn open now is
/// left.
#[test]
fn a_turn_the_daemon_died_in_is_settled_at_start_up() {
    let mut c = Case::new();
    c.put("a.css", b"a{}");
    let run = c.begin();
    // Open in this process: left as it is.
    c.store.settle_interrupted_checkpoint(&run);
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&run)).state,
        CheckpointState::Running
    );
    // The process that held it is gone; a later start-up settles it.
    forget_open(&c.dir, &run);
    unwrap(fs::remove_file(c.ck().dir().join(BASELINE)));
    c.store.settle_interrupted_checkpoint(&run);
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(cp.state, CheckpointState::None);
    assert_eq!(cp.reason.as_deref(), Some("interrupted"));
    assert!(blobs(&c).is_empty(), "the start's bytes stay");
}

// ---------------------------------------------------------------------------
// #565: the store in the data folder, large files, the old store moved.

/// A file of `size` bytes (sparse: nothing read, nothing written).
fn sized(c: &Case, name: &str, size: u64) {
    let path = c.dir.join(name);
    if let Some(parent) = path.parent() {
        unwrap(fs::create_dir_all(parent));
    }
    let file = unwrap(fs::File::create(path));
    unwrap(file.set_len(size));
}

fn blob_bytes(c: &Case) -> u64 {
    unwrap(fs::read_dir(c.ck().dir().join(OBJECTS)))
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// The issue's case: a folder opened as a project, with `index.html`,
/// `.env` and four 50 MB videos; one turn changes `index.html`. Nothing is
/// written in the user's folder, the store holds the two sides of
/// `index.html` and no video, and undo and redo work.
#[test]
fn a_turn_in_an_opened_folder_writes_nothing_there_and_keeps_no_video() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    c.put("index.html", b"<p>before</p>");
    c.put(".env", b"KEY=x");
    let read = Arc::new(Mutex::new(Vec::new()));
    for i in 1..=4 {
        let name = format!("media/clip-{i}.mp4");
        sized(&c, &name, 50_000_000);
        let (read, at) = (Arc::clone(&read), name.clone());
        read_hook::arm(&c.dir.join(&name), move || {
            read.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(at.clone());
        });
    }
    let run = c.turn(|c| c.put("index.html", b"<p>after</p>"));
    for i in 1..=4 {
        read_hook::disarm(&c.dir.join(format!("media/clip-{i}.mp4")));
    }
    assert!(
        read.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "a video was read"
    );
    let names: Vec<String> = unwrap(fs::read_dir(folder.path()))
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|n| n == CHECKPOINT_ROOT), "{names:?}");
    let blobs = unwrap(fs::read_dir(c.ck().dir().join(OBJECTS))).count();
    assert_eq!(blobs, 2, "the two sides of index.html, no video");
    assert!(blob_bytes(&c) < 1024, "{} bytes kept", blob_bytes(&c));
    let cp = unwrap(c.store.turn_checkpoint(&run));
    let changed: Vec<&str> = cp.changes.iter().map(|ch| ch.path.as_str()).collect();
    assert_eq!(changed, vec!["index.html"]);
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
    unwrap(c.store.redo_turn(&run, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>after</p>"[..]));
    assert!(!folder.path().join(CHECKPOINT_ROOT).exists());
}

/// A file over 25 MB that a turn changes is listed as one it cannot
/// undo; undo leaves it and takes the rest back. A turn that changed only
/// such a file lists it and leaves nothing to redo.
#[test]
fn a_large_file_a_turn_changes_is_listed_and_left() {
    let mut c = Case::new();
    c.put("a.css", b"a{}");
    sized(&c, "big.mov", MAX_FILE_BYTES + 1);
    let run = c.turn(|c| {
        c.put("a.css", b"a{color:red}");
        sized(c, "big.mov", MAX_FILE_BYTES + 2);
        sized(c, "new.mov", MAX_FILE_BYTES * 2);
    });
    let cp = unwrap(c.store.turn_checkpoint(&run));
    let large: Vec<(&str, bool)> = cp
        .changes
        .iter()
        .map(|ch| (ch.path.as_str(), ch.too_large))
        .collect();
    assert_eq!(
        large,
        vec![("a.css", false), ("big.mov", true), ("new.mov", true)]
    );
    assert!(blob_bytes(&c) < 1024);
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(
        c.skipped(&undone),
        vec![
            ("big.mov".to_owned(), SkipReason::TooLarge),
            ("new.mov".to_owned(), SkipReason::TooLarge),
        ]
    );
    assert_eq!(c.read("a.css").as_deref(), Some(&b"a{}"[..]));
    assert!(c.dir.join("new.mov").is_file(), "never trashed");
    let only = c.turn(|c| sized(c, "big.mov", MAX_FILE_BYTES + 3));
    // Nothing to put back: refused, the turn still done (#565).
    assert!(matches!(
        c.store.undo_turn(&only, None),
        Err(StoreError::TurnNotUndoable("skipped"))
    ));
    let left = unwrap(c.store.turn_checkpoint(&only));
    assert_eq!(left.state, CheckpointState::Done);
    assert_eq!(
        c.skipped(&left),
        vec![("big.mov".to_owned(), SkipReason::TooLarge)]
    );
    assert!(matches!(
        c.store.redo_turn(&only, None),
        Err(StoreError::TurnNotUndoable("state"))
    ));
}

/// A file that grows past the limit between the walk and its read (a
/// media tool still downloading) is not kept: it is read up to the limit,
/// then left as a large file.
#[test]
fn a_file_grown_past_the_limit_while_read_is_not_kept() {
    let mut c = Case::new();
    c.put("clip.mp4", b"small");
    let path = c.dir.join("clip.mp4");
    let grow = path.clone();
    read_hook::arm(&path, move || {
        let file = unwrap(fs::File::options().write(true).open(&grow));
        unwrap(file.set_len(MAX_FILE_BYTES + 10));
    });
    let run = c.begin();
    read_hook::disarm(&path);
    let start = unwrap(read_record(&c.ck(), &run)).start.unwrap_or_default();
    let entry = start.files.iter().find(|e| e.path == "clip.mp4");
    assert!(entry.is_some_and(|e| e.large), "{entry:?}");
    assert!(blob_bytes(&c) < 1024, "{} bytes kept", blob_bytes(&c));
    c.end(&run);
}

/// The baseline is a clone where the disk makes one (APFS: every macOS
/// temp folder), so a file kept takes no room; its bytes are the file's.
#[test]
fn the_baseline_clones_where_the_disk_can() {
    let mut c = Case::new();
    c.put("a.css", b"a{}");
    c.put("b.css", b"b{}");
    CLONES.with(|n| n.set(0));
    let run = c.begin();
    let cloned = CLONES.with(std::cell::Cell::get);
    #[cfg(target_os = "macos")]
    assert_eq!(cloned, 2);
    let _ = cloned;
    let mut kept = blobs(&c);
    kept.sort();
    assert_eq!(kept, vec![b"a{}".to_vec(), b"b{}".to_vec()]);
    c.end(&run);
}

/// An old store (`<folder>/.checkpoints`, before #565) is read where it is
/// by a GET, which moves and writes nothing; the next turn moves it, and
/// its turn still undoes and redoes.
#[test]
fn an_old_store_moves_on_the_next_turn_and_still_undoes() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    c.make_legacy();
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(cp.state, CheckpointState::Done);
    assert_eq!(cp.changes.len(), 4);
    assert!(legacy.join("turns").join(format!("{run}.json")).is_file());
    assert!(!c.ck().dir().exists(), "a GET writes nothing");
    c.turn(|c| c.put("other.css", b"o{}"));
    assert!(!legacy.exists(), "the old store goes once moved");
    assert!(
        c.ck()
            .dir()
            .join("turns")
            .join(format!("{run}.json"))
            .is_file()
    );
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
    assert_eq!(c.read("old.html").as_deref(), Some(&b"<p>old</p>"[..]));
    unwrap(c.store.redo_turn(&run, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>after</p>"[..]));
}

/// A move cut short (the app stopped after one blob landed) writes no
/// record of the turn that began it and leaves the old store whole; the
/// next call finishes the move and the old turn undoes. The same for a
/// move out of time (budget spent).
#[test]
fn a_move_cut_short_loses_no_undo() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    c.make_legacy();
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    let before = snapshot(&legacy);
    adopt_hook::arm(|_| false);
    let cut = c.turn(|c| c.put("other.css", b"o{}"));
    adopt_hook::disarm();
    assert_eq!(snapshot(&legacy), before, "the old store stays whole");
    assert!(!holds_record(&c.ck(), &cut), "no record of the turn");
    assert!(!holds_record(&c.ck(), &run), "no record moved yet");
    assert!(!unwrap(is_moved(&c.ck())), "a move cut short is not done");
    c.store = std::mem::replace(
        &mut c.store,
        unwrap(Store::open(DataDir::new(c.data.join("unused")))),
    )
    .with_checkpoint_budget(Duration::ZERO);
    let slow = c.turn(|c| c.put("third.css", b"t{}"));
    assert_eq!(snapshot(&legacy), before, "out of time: left as it is");
    assert!(!holds_record(&c.ck(), &slow));
    assert!(!unwrap(is_moved(&c.ck())), "out of time: not done");
    // An undo has its own time: it moves the store, then undoes.
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
    assert!(!legacy.exists());
    assert!(unwrap(is_moved(&c.ck())));
}

/// A blob whose copy does not read back as the bytes read stops the move:
/// the old store stays whole and no copy is named for it.
#[test]
fn a_copy_that_does_not_match_stops_the_move() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    c.make_legacy();
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    let before = snapshot(&legacy);
    // A clone is the old blob's own blocks: only a copy can land wrong.
    NO_CLONE.with(|n| n.set(true));
    adopt_hook::arm_landed(|_, _| "0".repeat(64));
    let cut = c.turn(|c| c.put("other.css", b"o{}"));
    adopt_hook::disarm();
    NO_CLONE.with(|n| n.set(false));
    assert_eq!(snapshot(&legacy), before);
    assert!(!holds_record(&c.ck(), &cut));
    let objects = c.ck().dir().join(OBJECTS);
    let named = fs::read_dir(&objects)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| is_digest(&e.file_name().to_string_lossy()))
        .count();
    assert_eq!(named, 0, "no copy kept under a name");
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("styles.css").as_deref(), Some(&b"body{}"[..]));
}

/// An old store an app left again (one stopped between the copy and the
/// delete, or an older app run since) is merged: records the store has
/// stay, the old folder goes. Other files in it are the user's: they stay
/// with their folder.
#[test]
fn an_old_store_left_again_is_merged_and_other_files_stay() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    // As a stop after the copy leaves it, or an older app run since:
    // both hold the turn, the old store as it was before its undo.
    let older = unwrap(tempfile::tempdir());
    copy_tree(&c.ck().dir(), older.path());
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    copy_tree(older.path(), &legacy);
    before_602(&legacy);
    c.unmark();
    unwrap(fs::write(legacy.join("notes.txt"), b"mine"));
    c.turn(|c| c.put("other.css", b"o{}"));
    // The store's own record stays: the turn is undone, Redo offered.
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&run)).state,
        CheckpointState::Undone
    );
    assert_eq!(
        unwrap(fs::read_dir(&legacy))
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        vec!["notes.txt".to_owned()]
    );
    assert_eq!(unwrap(fs::read(legacy.join("notes.txt"))), b"mine");
}

/// A blob an app before #565 kept may be over 25 MB (it had no such
/// limit): the move copies it whole, under the old store's limit, and the
/// old turn still puts that file back. Never left behind, never deleted.
#[test]
fn an_old_blob_over_25_mb_moves_whole_and_still_undoes() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    c.put("v.bin", b"before");
    let run = c.turn(|c| c.put("v.bin", b"after"));
    // As an older app kept it: the file before the turn, past 25 MB.
    let big = vec![7u8; usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX) + 1024 * 1024];
    let digest = hex::encode(Sha256::digest(&big));
    unwrap(fs::write(c.ck().dir().join(OBJECTS).join(&digest), &big));
    let mut record = unwrap(read_record(&c.ck(), &run));
    record.changes[0].before = Some(digest.clone());
    unwrap(write_record(&c.ck(), &record));
    c.make_legacy();
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    c.turn(|c| c.put("other.css", b"o{}"));
    assert!(!legacy.exists(), "moved");
    assert_eq!(
        fs::metadata(c.ck().dir().join(OBJECTS).join(&digest))
            .map(|m| m.len())
            .ok(),
        Some(big.len() as u64),
        "the large blob is in the new store, whole"
    );
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert!(
        c.read("v.bin") == Some(big),
        "v.bin is back as before the turn"
    );
}

/// An old blob past the old store's limit is not read whole, so it is
/// never told spoilt: its record waits, the old store stays whole, and
/// the new turn keeps its checkpoint.
#[test]
fn an_old_blob_past_the_old_limit_waits_and_new_turns_go_on() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    c.make_legacy();
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    let before = snapshot(&legacy);
    // Every blob of the seeded turn is past a 1-byte limit.
    OLD_BLOB_LIMIT.with(|l| l.set(Some(1)));
    let cut = c.turn(|c| c.put("other.css", b"o{}"));
    OLD_BLOB_LIMIT.with(|l| l.set(None));
    assert_eq!(snapshot(&legacy), before, "the old store stays whole");
    assert!(!holds_record(&c.ck(), &run));
    assert!(holds_record(&c.ck(), &cut), "the new turn goes on");
    unwrap(c.store.undo_turn(&run, None));
    assert!(!legacy.exists());
    assert_eq!(c.read("styles.css").as_deref(), Some(&b"body{}"[..]));
}

/// An old blob, or its folder, that cannot be read (no permission, an I/O
/// error) is not a spoilt one: its record waits, the old store stays
/// whole, no record goes over without its bytes, and its Undo is refused
/// (`error`, not "not found"). New turns keep their checkpoint and undo;
/// a record that waits is never hashed again turn after turn. Once it can
/// be read, the move finishes and the old turn undoes.
#[cfg(unix)]
#[test]
fn an_old_blob_that_cannot_be_read_waits_and_new_turns_go_on() {
    use std::os::unix::fs::PermissionsExt;
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    let before = unwrap(read_record(&c.ck(), &run))
        .changes
        .iter()
        .find(|ch| ch.path == "styles.css")
        .and_then(|ch| ch.before.clone())
        .unwrap_or_default();
    c.make_legacy();
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    let objects = legacy.join(OBJECTS);
    let blob = objects.join(&before);
    let mode = |p: &Path, m: u32| unwrap(fs::set_permissions(p, fs::Permissions::from_mode(m)));
    mode(&blob, 0);
    let root = fs::File::open(&blob).is_ok();
    mode(&blob, 0o644);
    if root {
        return; // root reads a 000 file: nothing to show
    }
    let whole = snapshot(&legacy);
    for (locked, open) in [(blob.clone(), 0o644), (objects.clone(), 0o755)] {
        mode(&locked, 0);
        let cut = c.turn(|c| c.put("other.css", b"o{}"));
        HOLDS.with(|n| n.set(0));
        let next = c.turn(|c| c.put("next.css", b"n{}"));
        let hashed = HOLDS.with(std::cell::Cell::get);
        let refused = c.store.undo_turn(&run, None);
        // Undone while the old record waits (an undo moves it once read).
        let undone_next = c.store.undo_turn(&next, None).map(|cp| cp.state);
        let undone_cut = c.store.undo_turn(&cut, None).map(|cp| cp.state);
        mode(&locked, open);
        let at = locked.display();
        assert_eq!(snapshot(&legacy), whole, "{at}: the old store stays whole");
        assert!(
            !holds_record(&c.ck(), &run),
            "{at}: no record without its bytes"
        );
        assert!(holds_record(&c.ck(), &cut), "{at}: the new turn goes on");
        assert_eq!(hashed, 0, "{at}: a record that waits is not hashed again");
        assert!(
            matches!(refused, Err(StoreError::TurnNotUndoable("error"))),
            "{at}: {refused:?}"
        );
        assert_eq!(unwrap(undone_next), CheckpointState::Undone, "{at}");
        assert_eq!(unwrap(undone_cut), CheckpointState::Undone, "{at}");
        assert_eq!(c.read("other.css"), None);
    }
    c.turn(|c| c.put("third.css", b"t{}"));
    assert!(!legacy.exists());
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(c.read("styles.css").as_deref(), Some(&b"body{}"[..]));
}

/// An old record that cannot be read now (no permission) is not one to
/// leave: it waits, the old store stays whole and is not marked moved, and
/// new turns go on. Once readable, the next turn moves it and it undoes
/// (it used to be skipped, then the old store removed with it).
#[cfg(unix)]
#[test]
fn an_old_record_that_cannot_be_read_waits_and_the_old_store_stays() {
    use std::os::unix::fs::PermissionsExt;
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    c.make_legacy();
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    let record = legacy.join(TURNS).join(format!("{run}.json"));
    let mode = |p: &Path, m: u32| unwrap(fs::set_permissions(p, fs::Permissions::from_mode(m)));
    mode(&record, 0);
    let root = fs::File::open(&record).is_ok();
    if root {
        mode(&record, 0o644);
        return; // root reads a 000 file: nothing to show
    }
    mode(&record, 0o644);
    let whole = snapshot(&legacy);
    mode(&record, 0);
    let next = c.turn(|c| c.put("next.css", b"n{}"));
    let undone_next = c.store.undo_turn(&next, None).map(|cp| cp.state);
    // Not there any more when the move took it for one to leave.
    if record.exists() {
        mode(&record, 0o644);
    }
    assert_eq!(snapshot(&legacy), whole, "the old store stays whole");
    assert!(!holds_record(&c.ck(), &run), "no record moved unread");
    assert!(
        !matches!(is_moved(&c.ck()), Ok(true)),
        "not marked moved while a record waits"
    );
    assert!(holds_record(&c.ck(), &next), "the new turn goes on");
    assert_eq!(unwrap(undone_next), CheckpointState::Undone);
    c.turn(|c| c.put("third.css", b"t{}"));
    assert!(!legacy.exists(), "moved once readable");
    assert!(holds_record(&c.ck(), &run));
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("styles.css").as_deref(), Some(&b"body{}"[..]));
}

/// An old store that is a link is never read through or removed: the
/// turn's store is the new one.
#[cfg(unix)]
#[test]
fn an_old_store_that_is_a_link_is_left_as_it_is() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let outside = unwrap(tempfile::tempdir());
    unwrap(fs::create_dir_all(outside.path().join("turns")));
    unwrap(fs::write(outside.path().join("turns/x.json"), b"{}"));
    let link = folder.path().join(CHECKPOINT_ROOT);
    unwrap(std::os::unix::fs::symlink(outside.path(), &link));
    let before = snapshot(outside.path());
    let run = c.seeded_turn();
    assert!(unwrap(fs::symlink_metadata(&link)).is_symlink());
    assert_eq!(snapshot(outside.path()), before);
    assert!(holds_record(&c.ck(), &run));
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(snapshot(outside.path()), before);
}

/// Two projects opened from one folder shared its old store: each turn's
/// record goes to the store of the project it names, and both undo.
#[test]
fn two_projects_of_one_folder_each_keep_their_old_turns() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let (b, _) = unwrap(c.store.create_project(CreateProjectRequest {
        name: "b".into(),
        metadata: Some(ProjectMetadata {
            base_dir: Some(folder.path().to_string_lossy().into_owned()),
            ..ProjectMetadata::default()
        }),
        ..CreateProjectRequest::default()
    }));
    let b_conv = unwrap(
        c.store
            .create_conversation(&b.id, CreateConversationRequest::default()),
    )
    .id;
    let a = std::mem::replace(&mut c.project, b.id.clone());
    let a_conv = std::mem::replace(&mut c.conversation, b_conv);
    c.put("b.css", b"b{}");
    let run_b = c.turn(|c| c.put("b.css", b"b{color:red}"));
    let b_store = c.ck();
    c.project = a;
    c.conversation = a_conv;
    let run_a = c.seeded_turn();
    // The old app kept both in the folder.
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    copy_tree(&c.ck().dir(), &legacy);
    copy_tree(&b_store.dir(), &legacy);
    before_602(&legacy);
    unwrap(fs::remove_dir_all(c.ck().dir()));
    unwrap(fs::remove_dir_all(b_store.dir()));
    // Project A moves it.
    c.turn(|c| c.put("other.css", b"o{}"));
    assert!(!legacy.exists());
    assert!(holds_record(&b_store, &run_b), "B's turn went to B");
    assert!(!holds_record(&c.ck(), &run_b));
    unwrap(c.store.undo_turn(&run_b, None));
    assert_eq!(c.read("b.css").as_deref(), Some(&b"b{}"[..]));
    unwrap(c.store.undo_turn(&run_a, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
}

/// Deleting a project removes its store, for a folder opened and a
/// project made in Contour.
#[test]
fn a_deleted_projects_store_goes_with_it() {
    let folder = unwrap(tempfile::tempdir());
    for opened in [true, false] {
        let mut c = Case::with(opened.then(|| folder.path()));
        c.seeded_turn();
        let dir = c.ck().dir();
        assert!(dir.is_dir());
        unwrap(c.store.delete_project_permanently(&c.project));
        assert!(!dir.exists(), "opened: {opened}");
    }
}

// ---------------------------------------------------------------------------
// #569: an undo or redo that puts nothing back says so.

/// Undo turn 2, run turn 3 over the same file, Redo turn 2: nothing is
/// redone, so the answer is 409 `changed_since` and turn 2 stays undone
/// (Redo still offered, never "Undo this turn").
#[test]
fn a_redo_that_redoes_nothing_says_so_and_stays_undone() {
    let mut c = Case::new();
    c.put("index.html", b"<p>1</p>");
    let two = c.turn(|c| c.put("index.html", b"<p>2</p>"));
    unwrap(c.store.undo_turn(&two, None));
    c.turn(|c| c.put("index.html", b"<p>3</p>"));
    assert!(matches!(
        c.store.redo_turn(&two, None),
        Err(StoreError::TurnNotUndoable("changed_since"))
    ));
    let cp = unwrap(c.store.turn_checkpoint(&two));
    assert_eq!(cp.state, CheckpointState::Undone);
    assert_eq!(cp.undone, vec!["index.html".to_owned()]);
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>3</p>"[..]));
}

/// The same for an undo: every file changed since, nothing undone, the
/// turn stays done.
#[test]
fn an_undo_that_undoes_nothing_says_so_and_stays_done() {
    let mut c = Case::new();
    c.put("a.css", b"a{}");
    let run = c.turn(|c| c.put("a.css", b"b{}"));
    c.put("a.css", b"c{}");
    assert!(matches!(
        c.store.undo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("changed_since"))
    ));
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&run)).state,
        CheckpointState::Done
    );
    assert_eq!(c.read("a.css").as_deref(), Some(&b"c{}"[..]));
}

/// A record an older app left undone with nothing undone has nothing to
/// redo: refused, left undone.
#[test]
fn an_undone_record_with_nothing_undone_redoes_nothing() {
    let mut c = Case::new();
    c.put("a.css", b"a{}");
    let run = c.turn(|c| c.put("a.css", b"b{}"));
    let mut record = unwrap(read_record(&c.ck(), &run));
    record.state = CheckpointState::Undone;
    record.undone = Vec::new();
    unwrap(write_record(&c.ck(), &record));
    assert!(matches!(
        c.store.redo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("skipped"))
    ));
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&run)).state,
        CheckpointState::Undone
    );
}

/// Every file and folder under `dir` with its bytes, no link followed.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        for e in fs::read_dir(&at).into_iter().flatten().flatten() {
            let p = e.path();
            let rel = p
                .strip_prefix(dir)
                .map(Path::to_path_buf)
                .unwrap_or_default();
            match fs::symlink_metadata(&p) {
                Ok(m) if m.is_dir() => {
                    out.push((rel, Vec::new()));
                    todo.push(p);
                }
                _ => out.push((rel, fs::read(&p).unwrap_or_default())),
            }
        }
    }
    out.sort();
    out
}

/// Copies the files of `from` into `to`, folders made.
fn copy_tree(from: &Path, to: &Path) {
    for (rel, bytes) in snapshot(from) {
        let path = to.join(&rel);
        if from.join(&rel).is_dir() {
            unwrap(fs::create_dir_all(&path));
        } else {
            if let Some(parent) = path.parent() {
                unwrap(fs::create_dir_all(parent));
            }
            unwrap(fs::write(&path, bytes));
        }
    }
}

/// The digest `path` held before `run`'s turn.
fn before_of(c: &Case, run: &str, path: &str) -> String {
    unwrap(read_record(&c.ck(), run))
        .changes
        .iter()
        .find(|ch| ch.path == path)
        .and_then(|ch| ch.before.clone())
        .unwrap_or_else(|| panic!("no {path} in {run}"))
}

/// An old blob that is a link, or no file (a FIFO), was never read by an
/// undo (`load` opens a file only, no link followed): it is left, the
/// move finishes, and new turns undo. What a link points to stays.
#[cfg(unix)]
#[test]
fn an_old_blob_that_is_a_link_or_a_fifo_is_left_and_the_move_finishes() {
    for fifo in [false, true] {
        let folder = unwrap(tempfile::tempdir());
        let outside = unwrap(tempfile::tempdir());
        let mut c = Case::with(Some(folder.path()));
        let run = c.seeded_turn();
        let digest = before_of(&c, &run, "styles.css");
        c.make_legacy();
        let legacy = folder.path().join(CHECKPOINT_ROOT);
        let blob = legacy.join(OBJECTS).join(&digest);
        unwrap(fs::remove_file(&blob));
        let target = outside.path().join("blob");
        unwrap(fs::write(&target, b"body{}"));
        if fifo {
            unwrap(nix::unistd::mkfifo(&blob, nix::sys::stat::Mode::S_IRWXU));
        } else {
            unwrap(std::os::unix::fs::symlink(&target, &blob));
        }
        let cut = c.turn(|c| c.put("other.css", b"o{}"));
        assert!(!legacy.exists(), "fifo {fifo}: the move finishes");
        assert!(holds_record(&c.ck(), &run));
        assert!(holds_record(&c.ck(), &cut));
        assert_eq!(unwrap(fs::read(&target)), b"body{}");
        unwrap(c.store.undo_turn(&cut, None));
        assert_eq!(c.read("other.css"), None);
        unwrap(c.store.undo_turn(&run, None));
        assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
    }
}

/// An old blob that is a folder (on every OS) is left as one that is no
/// file: the move finishes and new turns undo.
#[test]
fn an_old_blob_that_is_a_folder_is_left_and_the_move_finishes() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    let digest = before_of(&c, &run, "styles.css");
    c.make_legacy();
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    let blob = legacy.join(OBJECTS).join(&digest);
    unwrap(fs::remove_file(&blob));
    unwrap(fs::create_dir(&blob));
    unwrap(fs::write(blob.join("x"), b"x"));
    let cut = c.turn(|c| c.put("other.css", b"o{}"));
    assert!(!legacy.exists(), "the move finishes");
    assert!(holds_record(&c.ck(), &run));
    assert!(holds_record(&c.ck(), &cut));
    unwrap(c.store.undo_turn(&cut, None));
    assert_eq!(c.read("other.css"), None);
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
}

/// An old `objects` that is a link held no blob an undo read: its records
/// move without them and the link goes as a link. An old `turns` that is
/// a link is never read: the old store stays. Either way new turns keep
/// their checkpoint, and what the link points to stays.
#[cfg(unix)]
#[test]
fn an_old_objects_or_turns_that_is_a_link_stops_no_turn() {
    for linked in [OBJECTS, TURNS] {
        let folder = unwrap(tempfile::tempdir());
        let outside = unwrap(tempfile::tempdir());
        let mut c = Case::with(Some(folder.path()));
        let run = c.seeded_turn();
        c.make_legacy();
        let legacy = folder.path().join(CHECKPOINT_ROOT);
        let real = outside.path().join(linked);
        unwrap(fs::rename(legacy.join(linked), &real));
        unwrap(std::os::unix::fs::symlink(&real, legacy.join(linked)));
        let mate = store_of_mate(&c, folder.path());
        let before = snapshot(outside.path());
        let cut = c.turn(|c| c.put("other.css", b"o{}"));
        assert!(unwrap(is_moved(&mate)), "{linked}: B of the folder too");
        assert_eq!(snapshot(outside.path()), before, "{linked}: left as it is");
        assert!(
            holds_record(&c.ck(), &cut),
            "{linked}: the turn has its checkpoint"
        );
        unwrap(c.store.undo_turn(&cut, None));
        assert_eq!(c.read("other.css"), None);
        assert!(unwrap(is_moved(&c.ck())), "{linked}: never read again");
        if linked == OBJECTS {
            assert!(!legacy.exists(), "moved, the link gone as a link");
            assert!(holds_record(&c.ck(), &run));
        } else {
            assert!(legacy.join(OBJECTS).is_dir(), "nothing of it goes");
            assert!(!holds_record(&c.ck(), &run));
        }
    }
}

/// A turn with a file over 25 MB, whose other files all changed since,
/// puts nothing back: Undo is refused (`changed_since`), the turn stays
/// done, and it undoes once they are back. The same for Redo.
#[test]
fn an_undo_that_puts_nothing_back_beside_a_large_file_keeps_the_turn() {
    let mut c = Case::new();
    c.put("a.css", b"a{}");
    sized(&c, "big.mov", MAX_FILE_BYTES + 1);
    let run = c.turn(|c| {
        c.put("a.css", b"a{color:red}");
        sized(c, "big.mov", MAX_FILE_BYTES + 2);
    });
    c.put("a.css", b"mine");
    assert!(matches!(
        c.store.undo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("changed_since"))
    ));
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(cp.state, CheckpointState::Done);
    assert_eq!(c.read("a.css").as_deref(), Some(&b"mine"[..]));
    c.put("a.css", b"a{color:red}");
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(undone.undone, vec!["a.css".to_owned()]);
    assert_eq!(
        c.skipped(&undone),
        vec![("big.mov".to_owned(), SkipReason::TooLarge)]
    );
    assert_eq!(c.read("a.css").as_deref(), Some(&b"a{}"[..]));
    c.put("a.css", b"again");
    assert!(matches!(
        c.store.redo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("changed_since"))
    ));
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&run)).state,
        CheckpointState::Undone
    );
    c.put("a.css", b"a{}");
    let redone = unwrap(c.store.redo_turn(&run, None));
    assert_eq!(c.read("a.css").as_deref(), Some(&b"a{color:red}"[..]));
    // A file never put back is not one the redo leaves: not listed.
    assert!(redone.skipped.is_empty(), "{:?}", redone.skipped);
}

/// The same beside a file the app wrote during the turn: Undo is refused
/// while the agent's file changed since. A turn with only files never
/// put back (the app's, one over 25 MB) puts nothing back: refused
/// (`skipped`), the turn stays done.
#[test]
fn an_undo_beside_a_file_the_app_wrote_puts_back_or_keeps_the_turn() {
    let mut c = Case::new();
    c.put("a.css", b"a{}");
    c.put("notes.md", b"# mine");
    let run = c.turn(|c| {
        unwrap(
            c.store
                .replace_file(&c.project, "notes.md", b"# saved", "Save"),
        );
        c.put("a.css", b"a{color:red}");
    });
    c.put("a.css", b"mine");
    assert!(matches!(
        c.store.undo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("changed_since"))
    ));
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&run)).state,
        CheckpointState::Done
    );
    // Back as the turn left it: undone, the app's file listed by the undo
    // alone, never by the redo (it writes no file the app wrote).
    c.put("a.css", b"a{color:red}");
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(
        c.skipped(&undone),
        vec![("notes.md".to_owned(), SkipReason::WrittenByApp)]
    );
    let redone = unwrap(c.store.redo_turn(&run, None));
    assert!(redone.skipped.is_empty(), "{:?}", redone.skipped);
    let only = c.turn(|c| {
        unwrap(
            c.store
                .replace_file(&c.project, "notes.md", b"# again", "Save"),
        );
        sized(c, "big.mov", MAX_FILE_BYTES + 1);
    });
    assert!(matches!(
        c.store.undo_turn(&only, None),
        Err(StoreError::TurnNotUndoable("skipped"))
    ));
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&only)).state,
        CheckpointState::Done
    );
    assert_eq!(c.read("notes.md").as_deref(), Some(&b"# again"[..]));
}

/// Files over 25 MB are never kept, so they count for nothing toward the
/// store's limit: a folder with 550 MB of video still gets a checkpoint
/// for each turn, and it undoes.
#[test]
fn large_files_count_for_nothing_toward_the_store_limit() {
    let mut c = Case::new();
    c.put("index.html", b"<p>before</p>");
    for i in 0..11 {
        sized(&c, &format!("media/clip-{i}.mp4"), 50_000_000);
    }
    let run = c.turn(|c| c.put("index.html", b"<p>after</p>"));
    let cp = unwrap(c.store.turn_checkpoint(&run));
    assert_eq!(cp.state, CheckpointState::Done, "{:?}", cp.reason);
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
}

/// Every file below `root` with its size and mtime, links not followed.
fn tree(root: &Path) -> Vec<(PathBuf, u64, Option<std::time::SystemTime>)> {
    let mut out = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                todo.push(path.clone());
            }
            out.push((path, meta.len(), meta.modified().ok()));
        }
    }
    out.sort();
    out
}

/// Compare (#599) reads each side of a file the turn changed from the
/// saved bytes: before and after, no file on the side where there was
/// none.
#[test]
fn each_side_of_a_changed_file_is_read_from_its_saved_bytes() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let side = |path: &str, after: bool| unwrap(c.store.turn_side_file(&run, path, after));
    assert_eq!(
        side("index.html", false),
        SideBytes::Present(b"<p>before</p>".to_vec())
    );
    assert_eq!(
        side("index.html", true),
        SideBytes::Present(b"<p>after</p>".to_vec())
    );
    assert_eq!(side("img/hero.png", false), SideBytes::Absent);
    assert_eq!(
        side("img/hero.png", true),
        SideBytes::Present(HERO.to_vec())
    );
    assert_eq!(
        side("old.html", false),
        SideBytes::Present(b"<p>old</p>".to_vec())
    );
    assert_eq!(side("old.html", true), SideBytes::Absent);
    // Asked by another case of its name, as the record spells it.
    assert_eq!(
        side("INDEX.html", true),
        SideBytes::Present(b"<p>after</p>".to_vec())
    );
    // A file the turn did not change is not served.
    assert!(matches!(
        c.store.turn_side_file(&run, "other.html", true),
        Err(StoreError::FileNotFound)
    ));
    assert!(matches!(
        c.store.turn_side_file("run-none", "index.html", true),
        Err(StoreError::CheckpointNotFound)
    ));
}

/// A blob changed on disk, gone, or a FIFO or link is unavailable, never
/// served and never waited on; the other side still reads.
#[cfg(unix)]
#[test]
fn a_side_whose_blob_cannot_be_trusted_is_unavailable() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let record = unwrap(read_record(&c.ck(), &run));
    let blob = |path: &str, after: bool| {
        let ch = record
            .changes
            .iter()
            .find(|ch| ch.path == path)
            .unwrap_or_else(|| panic!("no {path}"));
        let d = if after { &ch.after } else { &ch.before };
        c.ck()
            .dir()
            .join(OBJECTS)
            .join(d.clone().unwrap_or_default())
    };
    // Changed on disk: hashed again, not what was saved.
    unwrap(fs::write(blob("styles.css", false), b"evil"));
    // A FIFO: not waited on.
    let fifo = blob("index.html", false);
    unwrap(fs::remove_file(&fifo));
    unwrap(nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU));
    // A link to the right bytes: not followed.
    let hero = blob("img/hero.png", true);
    let elsewhere = c.data.join("hero-elsewhere");
    unwrap(fs::rename(&hero, &elsewhere));
    unwrap(std::os::unix::fs::symlink(&elsewhere, &hero));
    // Gone.
    unwrap(fs::remove_file(blob("old.html", false)));
    let side = |path: &str, after: bool| unwrap(c.store.turn_side_file(&run, path, after));
    assert_eq!(side("styles.css", false), SideBytes::Unavailable);
    assert_eq!(side("index.html", false), SideBytes::Unavailable);
    assert_eq!(side("img/hero.png", true), SideBytes::Unavailable);
    assert_eq!(side("old.html", false), SideBytes::Unavailable);
    // The other sides still read.
    assert_eq!(
        side("styles.css", true),
        SideBytes::Present(b"body{color:red}".to_vec())
    );
    assert_eq!(
        side("index.html", true),
        SideBytes::Present(b"<p>after</p>".to_vec())
    );
}

/// A file over 25 MB has no bytes kept: its side is unavailable, the side
/// with no file absent.
#[test]
fn a_side_over_25_mb_is_unavailable() {
    let mut c = Case::new();
    c.put("index.html", b"<p>before</p>");
    let run = c.turn(|c| {
        c.put("index.html", b"<p>after</p>");
        sized(c, "big.mov", MAX_FILE_BYTES + 1);
    });
    assert_eq!(
        unwrap(c.store.turn_side_file(&run, "big.mov", true)),
        SideBytes::Unavailable
    );
    assert_eq!(
        unwrap(c.store.turn_side_file(&run, "big.mov", false)),
        SideBytes::Absent
    );
    let cp = unwrap(c.store.turn_checkpoint_changed(&run));
    assert!(cp.changes.iter().all(|ch| !ch.changed_since), "{cp:?}");
}

/// `changed_since` marks each file that no longer holds what the turn
/// left (#599): edited, gone, made again, or no file that can be read;
/// once undone, what the undo left.
#[cfg(unix)]
#[test]
fn changed_since_marks_each_file_that_no_longer_holds_the_turns_side() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let marked = |c: &Case| -> Vec<String> {
        unwrap(c.store.turn_checkpoint_changed(&run))
            .changes
            .into_iter()
            .filter(|ch| ch.changed_since)
            .map(|ch| ch.path)
            .collect()
    };
    assert!(marked(&c).is_empty());
    // The plain read sets no mark, and reads no file.
    assert!(
        unwrap(c.store.turn_checkpoint(&run))
            .changes
            .iter()
            .all(|ch| !ch.changed_since)
    );
    c.put("styles.css", b"body{color:blue}");
    c.put("old.html", b"<p>made again</p>");
    unwrap(fs::remove_file(c.dir.join("index.html")));
    unwrap(nix::unistd::mkfifo(
        &c.dir.join("index.html"),
        nix::sys::stat::Mode::S_IRWXU,
    ));
    assert_eq!(marked(&c), vec!["index.html", "old.html", "styles.css"]);
    // Once undone, the side is before: hero gone and old.html as it was
    // make no mark.
    unwrap(fs::remove_file(c.dir.join("index.html")));
    c.put("index.html", b"<p>after</p>");
    c.put("styles.css", b"body{color:red}");
    unwrap(fs::remove_file(c.dir.join("old.html")));
    unwrap(c.store.undo_turn(&run, None));
    assert!(marked(&c).is_empty());
    c.put("img/hero.png", b"mine");
    assert_eq!(marked(&c), vec!["img/hero.png"]);
}

/// Opening Compare writes nothing (#599): reading each side and the
/// `changed_since` marks leaves the project and the store as they were,
/// an old store included (a read moves nothing).
#[test]
fn compare_reads_write_nothing() {
    for legacy in [false, true] {
        let mut c = Case::new();
        let run = c.seeded_turn();
        c.put("styles.css", b"body{color:blue}");
        if legacy {
            c.make_legacy();
        }
        let project = tree(&c.dir);
        let store = tree(&c.data.join(STORE_ROOT));
        for path in ["index.html", "styles.css", "img/hero.png", "old.html"] {
            for after in [false, true] {
                unwrap(c.store.turn_side_file(&run, path, after));
            }
        }
        let cp = unwrap(c.store.turn_checkpoint_changed(&run));
        assert!(cp.changes.iter().any(|ch| ch.changed_since));
        assert_eq!(tree(&c.dir), project, "legacy: {legacy}");
        assert_eq!(tree(&c.data.join(STORE_ROOT)), store, "legacy: {legacy}");
    }
}

/// A record path that names no plain project path (an agent can edit the
/// record) is never read for `changed_since`, and is marked: the undo leaves
/// it (`BadPath`), so Compare names it before Keep writes (#599).
#[test]
fn a_record_path_never_acted_on_is_marked_changed_since() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let path = c.ck().base.join(record_rel(&c.ck(), &run));
    let mut record: Record = unwrap(serde_json::from_slice(&unwrap(fs::read(&path))));
    // The file is there with the very bytes the record says the turn left:
    // read through the hidden path, it would look unchanged.
    let index = record
        .changes
        .iter()
        .position(|ch| ch.path == "index.html")
        .unwrap_or_else(|| panic!("no index.html"));
    record.changes[index].path = ".x/a.html".to_owned();
    unwrap(fs::write(&path, unwrap(serde_json::to_vec(&record))));
    c.put(".x/a.html", b"<p>after</p>");
    let cp = unwrap(c.store.turn_checkpoint_changed(&run));
    let marked: Vec<&str> = cp
        .changes
        .iter()
        .filter(|ch| ch.changed_since)
        .map(|ch| ch.path.as_str())
        .collect();
    assert_eq!(marked, vec![".x/a.html"], "{cp:?}");
    let undone = c.undo_listed(&run);
    assert!(
        undone
            .skipped
            .iter()
            .any(|s| s.path == ".x/a.html" && s.reason == SkipReason::BadPath),
        "{:?}",
        undone.skipped
    );
}

/// The paths `changed_since` marks, sorted.
fn marked_since(c: &Case, run: &str) -> Vec<String> {
    let mut out: Vec<String> = unwrap(c.store.turn_checkpoint_changed(run))
        .changes
        .into_iter()
        .filter(|ch| ch.changed_since)
        .map(|ch| ch.path)
        .collect();
    out.sort();
    out
}

/// `changed_since` is the undo's own rule (#599, one read for both): for a
/// turn done (undo), one undone (redo) and one undone in part (redo after
/// an undo that left `styles.css`, changed since), with `styles.css`
/// holding the side it comes from, the side it goes to, other bytes or no
/// file that can be read, the files marked are exactly the files the keep
/// then leaves.
#[cfg(unix)]
#[test]
fn changed_since_marks_exactly_what_the_keep_then_leaves() {
    // (state, what styles.css holds, marked)
    let cases: [(&str, Option<&[u8]>, bool); 12] = [
        ("done", Some(b"body{color:red}"), false),
        ("done", Some(b"body{}"), false),
        ("done", Some(b"body{color:blue}"), true),
        ("done", None, true),
        ("undone", Some(b"body{}"), false),
        ("undone", Some(b"body{color:red}"), false),
        ("undone", Some(b"body{color:blue}"), true),
        ("undone", None, true),
        // The redo never writes styles.css: it is left unless it holds
        // what the turn left.
        ("partial", Some(b"body{color:blue}"), true),
        ("partial", Some(b"body{}"), true),
        ("partial", Some(b"body{color:red}"), false),
        ("partial", None, true),
    ];
    for (state, holds, expect) in cases {
        let mut c = Case::new();
        let run = c.seeded_turn();
        if state == "undone" {
            unwrap(c.store.undo_turn(&run, None));
        }
        if state == "partial" {
            c.put("styles.css", b"body{color:green}");
            let undone = unwrap(c.store.undo_turn(&run, None));
            assert_eq!(
                c.skipped(&undone),
                vec![("styles.css".to_owned(), SkipReason::ChangedSince)]
            );
        }
        let styles = c.dir.join("styles.css");
        unwrap(fs::remove_file(&styles));
        match holds {
            Some(bytes) => c.put("styles.css", bytes),
            // A FIFO: no file that can be read.
            None => unwrap(nix::unistd::mkfifo(&styles, nix::sys::stat::Mode::S_IRWXU)),
        }
        let marked = marked_since(&c, &run);
        assert_eq!(
            marked.contains(&"styles.css".to_owned()),
            expect,
            "{state} {holds:?}: {marked:?}"
        );
        let kept = if state == "done" {
            c.store.undo_turn(&run, None)
        } else {
            c.store.redo_turn(&run, None)
        };
        let mut left: Vec<String> = unwrap(kept).skipped.into_iter().map(|s| s.path).collect();
        left.sort();
        assert_eq!(marked, left, "{state} {holds:?}");
    }
}

/// A file the redo only reads (the undo left it, changed since) is read by
/// its digest alone (#599): its after side's bytes gone mark it changed
/// since, not `missing_blob`, so Compare keeps Keep B on, and the redo
/// lists it as changed since.
#[test]
fn a_file_only_read_needs_no_saved_bytes() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    c.put("styles.css", b"body{color:green}");
    unwrap(c.store.undo_turn(&run, None));
    let record = unwrap(read_record(&c.ck(), &run));
    let after = record
        .changes
        .iter()
        .find(|ch| ch.path == "styles.css")
        .and_then(|ch| ch.after.clone())
        .unwrap_or_else(|| panic!("no after"));
    unwrap(fs::write(c.ck().dir().join(OBJECTS).join(after), b"evil"));
    let cp = unwrap(c.store.turn_checkpoint_changed(&run));
    let styles = cp
        .changes
        .iter()
        .find(|ch| ch.path == "styles.css")
        .unwrap_or_else(|| panic!("no styles.css"));
    assert!(!styles.missing_blob, "{cp:?}");
    assert!(styles.changed_since, "{cp:?}");
    let redone = unwrap(c.store.redo_turn(&run, None));
    assert_eq!(
        c.skipped(&redone),
        vec![("styles.css".to_owned(), SkipReason::ChangedSince)]
    );
}

/// A redo whose every file to put back changed since puts nothing back
/// (#569) whatever the files it only reads hold: one that cannot be read
/// (`Unreadable`) beside them still gets 409 `changed_since`, and the turn
/// stays undone.
#[cfg(unix)]
#[test]
fn a_file_only_read_counts_for_no_rule_of_a_redo() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    c.put("styles.css", b"body{color:green}");
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(undone.undone.len(), 3, "{:?}", undone.undone);
    for name in ["index.html", "img/hero.png", "old.html"] {
        c.put(name, b"later");
    }
    let styles = c.dir.join("styles.css");
    unwrap(fs::remove_file(&styles));
    unwrap(nix::unistd::mkfifo(&styles, nix::sys::stat::Mode::S_IRWXU));
    assert!(matches!(
        c.store.redo_turn(&run, None),
        Err(StoreError::TurnNotUndoable("changed_since"))
    ));
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&run)).state,
        CheckpointState::Undone
    );
}

/// A turn that renamed a page in case only (`A.html` → `a.html`) changed
/// two names (#599): each side of each name is its own, and nothing is
/// marked changed since, as the undo leaves nothing: it takes `a.html`
/// away before it makes `A.html`, with the page renamed alone or edited too.
#[test]
fn a_case_only_rename_compares_each_name_as_the_turn_left_it() {
    for edited in [&b"<p>page</p>"[..], b"<p>edited</p>"] {
        let mut c = Case::new();
        c.put("A.html", b"<p>page</p>");
        let run = c.turn(|c| {
            unwrap(fs::rename(c.dir.join("A.html"), c.dir.join("a.html")));
            c.put("a.html", edited);
        });
        let side = |path: &str, after: bool| unwrap(c.store.turn_side_file(&run, path, after));
        assert_eq!(
            side("A.html", false),
            SideBytes::Present(b"<p>page</p>".to_vec())
        );
        assert_eq!(side("A.html", true), SideBytes::Absent);
        assert_eq!(side("a.html", false), SideBytes::Absent);
        assert_eq!(side("a.html", true), SideBytes::Present(edited.to_vec()));
        assert!(marked_since(&c, &run).is_empty());
        let undone = unwrap(c.store.undo_turn(&run, None));
        assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
        assert!(marked_since(&c, &run).is_empty());
    }
}

/// A file whose bytes on the side the other keep goes to are not there is
/// marked `missing_blob`, not changed since (#599): Compare turns that
/// keep off, and the undo leaves just that file (`MissingBlob`).
#[test]
fn a_side_with_no_bytes_to_put_back_is_marked_missing_blob() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let record = unwrap(read_record(&c.ck(), &run));
    let before = record
        .changes
        .iter()
        .find(|ch| ch.path == "styles.css")
        .and_then(|ch| ch.before.clone())
        .unwrap_or_else(|| panic!("no before"));
    unwrap(fs::write(c.ck().dir().join(OBJECTS).join(before), b"evil"));
    let cp = unwrap(c.store.turn_checkpoint_changed(&run));
    let missing: Vec<&str> = cp
        .changes
        .iter()
        .filter(|ch| ch.missing_blob)
        .map(|ch| ch.path.as_str())
        .collect();
    assert_eq!(missing, vec!["styles.css"]);
    assert!(cp.changes.iter().all(|ch| !ch.changed_since), "{cp:?}");
    // The plain read sets no mark.
    assert!(
        unwrap(c.store.turn_checkpoint(&run))
            .changes
            .iter()
            .all(|ch| !ch.missing_blob)
    );
    let undone = unwrap(c.store.undo_turn(&run, None));
    assert_eq!(
        c.skipped(&undone),
        vec![("styles.css".to_owned(), SkipReason::MissingBlob)]
    );
}

// ---------------------------------------------------------------------------
// The manifests of a turn's start and end (#602).

/// The project's files now, by path (`/` between folders), hidden ones left
/// out, as the walk sees them.
fn disk(c: &Case) -> BTreeMap<String, Vec<u8>> {
    snapshot(&c.dir)
        .into_iter()
        .filter(|(rel, _)| c.dir.join(rel).is_file())
        .map(|(rel, bytes)| (rel.to_string_lossy().replace('\\', "/"), bytes))
        .filter(|(rel, _)| !rel.split('/').any(|s| s.starts_with('.')))
        .collect()
}

/// The project as the manifest `digest` keeps it, each file's bytes read
/// from its blob and hashed again.
fn point(c: &Case, digest: Option<&str>) -> BTreeMap<String, Vec<u8>> {
    let digest = digest.unwrap_or_else(|| panic!("no manifest"));
    let files = read_manifest(&c.ck(), digest).unwrap_or_else(|| panic!("{digest}: unreadable"));
    files
        .into_iter()
        .map(|f| {
            let bytes = load(&c.ck(), &f.digest)
                .unwrap_or_else(|| panic!("{}: no blob {}", f.path, f.digest));
            (f.path, bytes)
        })
        .collect()
}

/// The manifests in the store's `manifests`, by digest.
fn manifests_listed(c: &Case) -> BTreeSet<String> {
    fs::read_dir(c.ck().dir().join(MANIFESTS))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_suffix(".json")
                .map(str::to_owned)
        })
        .collect()
}

/// I1: every blob a kept turn's manifest names is there, a file deleted by
/// hand between turns too (no change names it, the baseline has it no
/// more); a manifest no kept turn names goes, and the blobs only it held.
/// Guards the manifest read in [`sweep`] and the removal of the others.
#[test]
fn a_sweep_keeps_every_blob_a_kept_manifest_names() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    c.put("hand.txt", b"by hand");
    let first = c.turn(|c| c.put("a.css", b"v1"));
    unwrap(fs::remove_file(c.dir.join("hand.txt")));
    let mut runs = vec![first.clone()];
    for i in 2..5 {
        runs.push(c.turn(move |c| c.put("a.css", format!("v{i}").as_bytes())));
    }
    for run in &runs {
        let record = unwrap(read_record(&c.ck(), run));
        // Each file's blob loads, hashed again (`point` panics otherwise).
        point(&c, record.start_manifest.as_deref());
        point(&c, record.end_manifest.as_deref());
    }
    let start = unwrap(read_record(&c.ck(), &first)).start_manifest;
    assert_eq!(
        point(&c, start.as_deref())
            .get("hand.txt")
            .map(Vec::as_slice),
        Some(&b"by hand"[..])
    );
    let hand_blob = c
        .ck()
        .dir()
        .join(OBJECTS)
        .join(hex::encode(Sha256::digest(b"by hand")));
    for i in 5..MAX_TURNS_KEPT + 6 {
        c.turn(move |c| c.put("a.css", format!("v{i}").as_bytes()));
    }
    assert!(!holds_record(&c.ck(), &first), "the first turn went");
    let named: BTreeSet<String> = fs::read_dir(c.ck().dir().join(TURNS))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| {
            unwrap(serde_json::from_slice::<Record>(&unwrap(fs::read(
                e.path(),
            ))))
        })
        .flat_map(|r| [r.start_manifest, r.end_manifest])
        .flatten()
        .collect();
    assert_eq!(
        named.len(),
        MAX_TURNS_KEPT + 1,
        "start of each = end of the one before"
    );
    assert_eq!(
        manifests_listed(&c),
        named,
        "a manifest no turn names stayed"
    );
    assert!(
        !hand_blob.exists(),
        "a blob only a manifest gone held stayed"
    );
}

/// I8: a manifest's own bytes, and the blobs only manifests hold, count in
/// [`MAX_CHECKPOINT_BYTES`] as a change's blobs do: the turns kept fit in
/// it with them, and the oldest turn's manifests go once they pass it (the
/// turn still undoes). The project's own
/// blobs (the baseline) count, as before #602, for none.
#[test]
fn manifest_bytes_count_toward_the_limit() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    c.put("big.bin", &[7; 1000]);
    // In every manifest and in the baseline: counted for none.
    c.put("keep.bin", &[9; 500]);
    let first = c.turn(|c| c.put("a.css", b"v1"));
    // By hand: only the first turn's two manifests hold `big.bin` now.
    unwrap(fs::remove_file(c.dir.join("big.bin")));
    let second = c.turn(|c| c.put("a.css", b"v2"));
    let ck = c.ck();
    let manifest_bytes = |run: &str| -> u64 {
        let r = unwrap(read_record(&ck, run));
        [r.start_manifest, r.end_manifest]
            .into_iter()
            .map(|d| {
                let d = d.unwrap_or_else(|| panic!("no manifest"));
                unwrap(fs::metadata(
                    ck.dir().join(MANIFESTS).join(manifest_name(&d)),
                ))
                .len()
            })
            .sum()
    };
    // Four manifests, none alike; blobs v0, v1, v2 and big.bin, not
    // keep.bin.
    let total = manifest_bytes(&first) + manifest_bytes(&second) + 3 * 2 + 1000;
    KEPT_LIMIT.with(|l| l.set(Some(total)));
    sweep(&ck);
    assert!(holds_record(&ck, &first), "both fit in {total} bytes");
    assert_eq!(manifests_listed(&c).len(), 4, "both fit in {total} bytes");
    let named = |run: &str| -> BTreeSet<String> {
        let r = unwrap(read_record(&ck, run));
        [r.start_manifest, r.end_manifest]
            .into_iter()
            .flatten()
            .collect()
    };
    KEPT_LIMIT.with(|l| l.set(Some(total - 1)));
    sweep(&ck);
    KEPT_LIMIT.with(|l| l.set(None));
    // Past it, the oldest turn's manifests go; the turn still undoes.
    assert!(holds_record(&ck, &first) && holds_record(&ck, &second));
    assert_eq!(manifests_listed(&c), named(&second), "past {}", total - 1);
    let big = ck
        .dir()
        .join(OBJECTS)
        .join(hex::encode(Sha256::digest([7; 1000])));
    assert!(
        !big.exists(),
        "big.bin went with the manifests that held it"
    );
    unwrap(c.store.undo_turn(&second, None));
    assert_eq!(c.read("a.css").as_deref(), Some(&b"v1"[..]));
}

/// I8: a store an app before #602 made (`tests/fixtures`, written by
/// 2328bdb1: two turns, no `manifests`) reads, compares, undoes and redoes
/// as it did; its records name no manifest, and the next turn's sweep
/// keeps them and their blobs. A record written again keeps that form.
#[test]
fn a_record_from_before_602_has_no_points() {
    let mut c = Case::new();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/checkpoints-before-602");
    copy_tree(&fixture, &c.ck().dir());
    let (one, two) = (c.message(), c.message());
    assert_eq!((one.as_str(), two.as_str()), ("run-1", "run-2"));
    c.put("index.html", b"<p>after</p>");
    c.put("styles.css", b"body{color:blue}");
    c.put("img/hero.png", HERO);
    for run in [&one, &two] {
        let record = unwrap(read_record(&c.ck(), run));
        assert_eq!((record.start_manifest, record.end_manifest), (None, None));
        let cp = unwrap(c.store.turn_checkpoint_changed(run));
        assert_eq!(cp.state, CheckpointState::Done);
    }
    // Listed with why, never an error: no point of theirs can be shown.
    assert_eq!(
        points(&c, &one),
        [&two, &two, &one, &one]
            .into_iter()
            .zip([PointSide::After, PointSide::Before].into_iter().cycle())
            .map(|(run, side)| (run.clone(), side, Some(NoPoint::NoManifest), false))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        unwrap(c.store.points_diff(&one, &before(&one), &after(&one))),
        Err(NoPoint::NoManifest)
    );
    assert_eq!(
        unwrap(c.store.turn_side_file(&one, "index.html", false)),
        SideBytes::Present(b"<p>before</p>".to_vec())
    );
    let undone = unwrap(c.store.undo_turn(&two, None));
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    let undone = unwrap(c.store.undo_turn(&one, None));
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(
        disk(&c),
        BTreeMap::from([
            ("index.html".to_owned(), b"<p>before</p>".to_vec()),
            ("old.html".to_owned(), b"<p>old</p>".to_vec()),
            ("styles.css".to_owned(), b"body{}".to_vec()),
        ])
    );
    unwrap(c.store.redo_turn(&one, None));
    assert_eq!(c.read("img/hero.png").as_deref(), Some(HERO));
    let three = c.turn(|c| c.put("new.css", b"n{}"));
    let record = unwrap(read_record(&c.ck(), &three));
    assert_eq!(point(&c, record.end_manifest.as_deref()), disk(&c));
    for run in [&one, &two] {
        let record = unwrap(read_record(&c.ck(), run));
        for digest in digests_of(&record) {
            assert!(
                load(&c.ck(), &digest).is_some(),
                "{run}: blob {digest} went"
            );
        }
        let json = unwrap(fs::read_to_string(
            c.ck().dir().join(TURNS).join(format!("{run}.json")),
        ));
        assert!(!json.contains("Manifest"), "{run}: {json}");
    }
}

mod points_prop {
    //! I2: the manifest of a turn's start and end is the project as it
    //! was then, byte for byte, whatever was done by hand between turns
    //! (a write, a delete, a name changed in case only); and two points
    //! name one manifest exactly when the project was alike.
    use super::*;
    use proptest::prelude::*;

    const NAMES: [&str; 4] = ["a.html", "b/c.css", "d.txt", "b/e.png"];

    #[derive(Debug, Clone)]
    enum Op {
        Write(usize, u8),
        Delete(usize),
        /// Its first letter's case turned.
        Case(usize),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            3 => (0..NAMES.len(), any::<u8>()).prop_map(|(i, v)| Op::Write(i, v)),
            1 => (0..NAMES.len()).prop_map(Op::Delete),
            1 => (0..NAMES.len()).prop_map(Op::Case),
        ]
    }

    /// `NAMES[i]` as the disk spells it now, if there (a name compared in
    /// any case, so a case-sensitive disk acts as macOS does).
    fn on_disk(c: &Case, i: usize) -> Option<String> {
        let (folder, name) = NAMES[i]
            .rsplit_once('/')
            .map_or(("", NAMES[i]), |(f, n)| (f, n));
        fs::read_dir(c.dir.join(folder))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .find(|n| n.eq_ignore_ascii_case(name))
            .map(|n| {
                if folder.is_empty() {
                    n
                } else {
                    format!("{folder}/{n}")
                }
            })
    }

    fn apply(c: &Case, op: &Op) {
        match *op {
            Op::Write(i, v) => {
                let name = on_disk(c, i).unwrap_or_else(|| NAMES[i].to_owned());
                c.put(&name, &vec![v; usize::from(v % 5) + 1]);
            }
            Op::Delete(i) => {
                if let Some(name) = on_disk(c, i) {
                    unwrap(fs::remove_file(c.dir.join(name)));
                }
            }
            Op::Case(i) => {
                if let Some(name) = on_disk(c, i) {
                    let (folder, file) = name
                        .rsplit_once('/')
                        .map_or(("", name.as_str()), |(f, n)| (f, n));
                    let mut chars = file.chars();
                    let first = chars.next().unwrap_or('x');
                    let turned = if first.is_ascii_lowercase() {
                        first.to_ascii_uppercase()
                    } else {
                        first.to_ascii_lowercase()
                    };
                    let to = format!("{turned}{}", chars.as_str());
                    let to = if folder.is_empty() {
                        to
                    } else {
                        format!("{folder}/{to}")
                    };
                    unwrap(fs::rename(c.dir.join(&name), c.dir.join(to)));
                }
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(32))]

        #[test]
        fn each_point_is_the_project_as_it_was(
            steps in prop::collection::vec(
                (any::<bool>(), prop::collection::vec(op(), 0..4)),
                1..7,
            )
        ) {
            let mut c = Case::new();
            c.put("a.html", b"<p>0</p>");
            // The last point kept, and the project then.
            let mut last: Option<(String, BTreeMap<String, Vec<u8>>)> = None;
            for (by_hand, ops) in steps {
                if by_hand {
                    for op in &ops {
                        apply(&c, op);
                    }
                    continue;
                }
                let run = c.begin();
                let start = disk(&c);
                for op in &ops {
                    apply(&c, op);
                }
                let end = disk(&c);
                c.end(&run);
                let record = match read_record(&c.ck(), &run) {
                    Ok(record) => record,
                    Err(StoreError::CheckpointNotFound) => {
                        prop_assert_eq!(&start, &end, "a turn that changed files kept no record");
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                prop_assert_eq!(point(&c, record.start_manifest.as_deref()), start.clone());
                prop_assert_eq!(point(&c, record.end_manifest.as_deref()), end.clone());
                let start_digest = record.start_manifest.clone().unwrap_or_default();
                if let Some((digest, files)) = &last {
                    prop_assert_eq!(digest == &start_digest, files == &start);
                }
                last = record.end_manifest.clone().map(|d| (d, end));
            }
        }
    }
}

/// A manifest there already (a turn's start as the turn before left the
/// project) is not written or synced again.
#[test]
fn a_manifest_kept_already_is_not_written_again() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    let first = c.turn(|c| c.put("a.css", b"v1"));
    let end = unwrap(read_record(&c.ck(), &first)).end_manifest;
    let end = c
        .ck()
        .dir()
        .join(MANIFESTS)
        .join(manifest_name(end.as_deref().unwrap_or_default()));
    let from = synced_now();
    let second = c.turn(|c| c.put("a.css", b"v2"));
    let synced = synced_since(from);
    let record = unwrap(read_record(&c.ck(), &second));
    assert_eq!(
        record.start_manifest,
        unwrap(read_record(&c.ck(), &first)).end_manifest
    );
    assert!(!synced.contains(&end), "written again: {synced:?}");
}

/// A manifest whose bytes changed on disk (an agent's shell can write the
/// store) is not read: no point is taken from what it says now.
#[test]
fn a_manifest_changed_on_disk_is_not_read() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    let run = c.turn(|c| c.put("a.css", b"v1"));
    let digest = unwrap(read_record(&c.ck(), &run))
        .end_manifest
        .unwrap_or_else(|| panic!("no manifest"));
    assert!(read_manifest(&c.ck(), &digest).is_some());
    let path = c.ck().dir().join(MANIFESTS).join(manifest_name(&digest));
    unwrap(fs::write(
        &path,
        br#"[{"path":"a.css","digest":"","large":true}]"#,
    ));
    assert_eq!(read_manifest(&c.ck(), &digest), None);
}

/// A turn whose manifests do not fit in the limit while its changes do
/// (here the baseline cannot be read, so the whole project counts) is kept
/// and still undoes, as before #602; its manifests go.
#[test]
fn a_turn_whose_manifests_do_not_fit_still_undoes() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    c.put("big.bin", &[7; 1000]);
    let run = c.turn(|c| c.put("a.css", b"v1"));
    unwrap(fs::write(c.ck().dir().join(BASELINE), b"not json"));
    KEPT_LIMIT.with(|l| l.set(Some(100)));
    sweep(&c.ck());
    KEPT_LIMIT.with(|l| l.set(None));
    assert!(
        holds_record(&c.ck(), &run),
        "the turn went with its manifests"
    );
    assert!(
        manifests_listed(&c).is_empty(),
        "{:?}",
        manifests_listed(&c)
    );
    // The record still names them: its points are gone, said so.
    assert_eq!(
        points(&c, &run),
        vec![
            (run.clone(), PointSide::After, Some(NoPoint::Gone), false),
            (run.clone(), PointSide::Before, Some(NoPoint::Gone), false),
        ]
    );
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("a.css").as_deref(), Some(&b"v0"[..]));
}

/// A file over 25 MB has no bytes kept; its manifest entry keeps its stamp,
/// so a point where it changed by hand is not the same manifest.
#[test]
fn a_large_file_changed_by_hand_makes_another_manifest() {
    let mut c = Case::new();
    let size = usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX) + 1;
    c.put("big.bin", &vec![1; size]);
    let first = c.turn(|c| c.put("a.css", b"v1"));
    std::thread::sleep(Duration::from_millis(20));
    c.put("big.bin", &vec![2; size]);
    let second = c.turn(|c| c.put("a.css", b"v2"));
    let end = unwrap(read_record(&c.ck(), &first)).end_manifest;
    let start = unwrap(read_record(&c.ck(), &second)).start_manifest;
    assert_ne!(end, start, "big.bin changed between them");
    let files = read_manifest(&c.ck(), end.as_deref().unwrap_or_default()).unwrap_or_default();
    let big = files.iter().find(|f| f.path == "big.bin");
    assert!(
        big.is_some_and(|f| f.large && f.digest.is_empty()),
        "{big:?}"
    );
}

// ---------------------------------------------------------------------------
// The points Compare can show (#602).

fn after(run: &str) -> Point {
    Point {
        run_id: run.to_owned(),
        side: PointSide::After,
    }
}

fn before(run: &str) -> Point {
    Point {
        run_id: run.to_owned(),
        side: PointSide::Before,
    }
}

/// Each point listed: `(run, side, why it cannot be shown, same as older)`.
fn points(c: &Case, run: &str) -> Vec<(String, PointSide, Option<NoPoint>, bool)> {
    unwrap(c.store.turn_points(run))
        .into_iter()
        .map(|p| (p.point.run_id, p.point.side, p.unavailable, p.same_as_older))
        .collect()
}

/// I3: the bytes of a file at a point are its blob hashed again; a blob
/// changed on disk or gone shows "not available", never other bytes. A
/// file over 25 MB there is not available either; a path the point has
/// not is absent. Guards the hash check in [`load`] as the point reads it.
#[test]
fn a_point_whose_blob_changed_shows_not_available() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    c.put("b.css", b"b0");
    let size = usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX) + 1;
    c.put("big.bin", &vec![1; size]);
    let run = c.turn(|c| {
        c.put("a.css", b"v1");
        c.put("b.css", b"b1");
    });
    let side = |path: &str, point: &Point| unwrap(c.store.point_side_file(&run, point, path));
    assert_eq!(
        side("a.css", &after(&run)),
        SideBytes::Present(b"v1".to_vec())
    );
    assert_eq!(
        side("a.css", &before(&run)),
        SideBytes::Present(b"v0".to_vec())
    );
    assert_eq!(side("big.bin", &after(&run)), SideBytes::Unavailable);
    assert_eq!(side("none.css", &after(&run)), SideBytes::Absent);
    let blob = |bytes: &[u8]| {
        c.ck()
            .dir()
            .join(OBJECTS)
            .join(hex::encode(Sha256::digest(bytes)))
    };
    // Same size, other bytes: only the hash tells them apart.
    unwrap(fs::write(blob(b"v1"), b"XX"));
    unwrap(fs::remove_file(blob(b"b0")));
    assert_eq!(side("a.css", &after(&run)), SideBytes::Unavailable);
    assert_eq!(side("b.css", &before(&run)), SideBytes::Unavailable);
    // The other sides still read.
    assert_eq!(
        side("a.css", &before(&run)),
        SideBytes::Present(b"v0".to_vec())
    );
    assert_eq!(
        side("b.css", &after(&run)),
        SideBytes::Present(b"b1".to_vec())
    );
}

/// #602 PR 3: the page in a point's Compare frame finds a file as the
/// project's disk does (invariant 12): `img/Logo.png` for the
/// `img/logo.png` the point holds, an NFD spelling for an NFC name. The
/// compare list's read keeps the exact name. On a disk that holds two
/// names alike in case, the one spelled so is read, and a third spelling
/// reads neither.
#[test]
fn a_points_frame_finds_a_name_as_the_disk_does() {
    let mut c = Case::new();
    c.put("img/logo.png", b"L");
    c.put("caf\u{e9}.css", b"C");
    c.put("A.css", b"upper");
    // A case-sensitive disk (Linux; `TMPDIR` on such a volume) holds both.
    c.put("a.css", b"lower");
    let both = unwrap(fs::read(c.dir.join("A.css"))) == b"upper";
    let run = c.turn(|c| c.put("index.html", b"<p>1</p>"));
    let frame = |path: &str| unwrap(c.store.point_frame_file(&run, &after(&run), path));
    let exact = |path: &str| unwrap(c.store.point_side_file(&run, &after(&run), path));
    assert_eq!(frame("img/Logo.png"), SideBytes::Present(b"L".to_vec()));
    assert_eq!(frame("IMG/LOGO.PNG"), SideBytes::Present(b"L".to_vec()));
    assert_eq!(frame("cafe\u{301}.css"), SideBytes::Present(b"C".to_vec()));
    assert_eq!(exact("img/Logo.png"), SideBytes::Absent);
    assert_eq!(exact("cafe\u{301}.css"), SideBytes::Absent);
    assert_eq!(frame("img/logo.png"), SideBytes::Present(b"L".to_vec()));
    assert_eq!(frame("img/nope.png"), SideBytes::Absent);
    assert_eq!(frame("../img/logo.png"), SideBytes::Absent);
    if both {
        assert_eq!(frame("A.css"), SideBytes::Present(b"upper".to_vec()));
        assert_eq!(frame("a.css"), SideBytes::Present(b"lower".to_vec()));
        assert_eq!(frame("A.CSS"), SideBytes::Absent);
    } else {
        assert_eq!(frame("A.CSS"), SideBytes::Present(b"lower".to_vec()));
    }
}

/// I7: a turn with no checkpoint (its start out of time) has no "after"
/// point and no "before", each with why; the next turn's "before" is the
/// project as that turn left it, and compares with any point kept.
#[test]
fn a_turn_without_checkpoint_offers_the_next_turns_start() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    let one = c.turn(|c| c.put("a.css", b"v1"));
    c.store = c.store.with_checkpoint_budget(Duration::ZERO);
    let two = c.turn(|c| {
        c.put("a.css", b"v2");
        c.put("new.css", b"n");
    });
    c.store = c.store.with_checkpoint_budget(BUDGET);
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&two)).state,
        CheckpointState::None
    );
    let three = c.turn(|c| c.put("a.css", b"v3"));
    assert_eq!(
        points(&c, &one),
        vec![
            (three.clone(), PointSide::After, None, false),
            (three.clone(), PointSide::Before, None, false),
            (two.clone(), PointSide::After, Some(NoPoint::Slow), false),
            (two.clone(), PointSide::Before, Some(NoPoint::Slow), false),
            (one.clone(), PointSide::After, None, false),
            (one.clone(), PointSide::Before, None, false),
        ]
    );
    assert_eq!(
        unwrap(c.store.point_side_file(&one, &before(&three), "a.css")),
        SideBytes::Present(b"v2".to_vec())
    );
    let changes = unwrap(c.store.points_diff(&one, &after(&one), &before(&three)));
    assert_eq!(
        changes,
        Ok(vec![
            PointChange {
                path: "a.css".into(),
                kind: ChangeKind::Modified,
                too_large: false,
            },
            PointChange {
                path: "new.css".into(),
                kind: ChangeKind::Added,
                too_large: false,
            },
        ])
    );
    assert_eq!(
        unwrap(c.store.points_diff(&one, &after(&two), &before(&three))),
        Err(NoPoint::Slow)
    );
    assert_eq!(
        unwrap(c.store.point_side_file(&one, &after(&two), "a.css")),
        SideBytes::Unavailable
    );
}

/// A turn whose end was not taken keeps its "before": only its "after"
/// is not saved, with why.
#[test]
fn a_turn_whose_end_was_not_taken_keeps_its_start() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    let run = c.begin();
    c.put("a.css", b"v1");
    // As an end past its budget leaves the record.
    let mut record = unwrap(read_record(&c.ck(), &run));
    let start = record.start.take().unwrap_or_default();
    let manifests = unwrap(Manifests::open(&c.ck()));
    record.start_manifest = manifests.keep(&c.ck(), &start.files);
    record.state = CheckpointState::None;
    record.reason = Some("slow".into());
    unwrap(write_record(&c.ck(), &record));
    forget_open(&c.dir, &run);
    assert_eq!(
        points(&c, &run),
        vec![
            (run.clone(), PointSide::After, Some(NoPoint::Slow), false),
            (run.clone(), PointSide::Before, None, false),
        ]
    );
    assert_eq!(
        unwrap(c.store.point_side_file(&run, &before(&run), "a.css")),
        SideBytes::Present(b"v0".to_vec())
    );
}

/// A turn still going has no point yet: its manifests are kept when it
/// ends.
#[test]
fn a_turn_still_going_has_no_point_yet() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    let run = c.begin();
    assert_eq!(
        points(&c, &run),
        vec![
            (run.clone(), PointSide::After, Some(NoPoint::Running), false),
            (
                run.clone(),
                PointSide::Before,
                Some(NoPoint::Running),
                false
            ),
        ]
    );
    c.put("a.css", b"v1");
    c.end(&run);
    assert_eq!(
        points(&c, &run),
        vec![
            (run.clone(), PointSide::After, None, false),
            (run.clone(), PointSide::Before, None, false),
        ]
    );
}

/// The start of a turn is the end of the one before when nothing changed
/// between them (`same_as_older`, the UI hides it); a file changed by hand
/// between them makes them two points, and their diff is that file.
#[test]
fn a_start_alike_the_end_before_is_marked() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    let one = c.turn(|c| c.put("a.css", b"v1"));
    let two = c.turn(|c| c.put("a.css", b"v2"));
    c.put("hand.txt", b"by hand");
    let three = c.turn(|c| c.put("a.css", b"v3"));
    let marked: Vec<(String, PointSide, bool)> = points(&c, &one)
        .into_iter()
        .map(|(run, side, why, same)| {
            assert_eq!(why, None, "{run} {side:?}");
            (run, side, same)
        })
        .collect();
    assert_eq!(
        marked,
        vec![
            (three.clone(), PointSide::After, false),
            (three.clone(), PointSide::Before, false),
            (two.clone(), PointSide::After, false),
            (two.clone(), PointSide::Before, true),
            (one.clone(), PointSide::After, false),
            (one.clone(), PointSide::Before, false),
        ]
    );
    assert_eq!(
        unwrap(c.store.points_diff(&one, &after(&two), &before(&three))),
        Ok(vec![PointChange {
            path: "hand.txt".into(),
            kind: ChangeKind::Added,
            too_large: false,
        }])
    );
    assert_eq!(
        unwrap(c.store.points_diff(&one, &before(&three), &after(&two))),
        Ok(vec![PointChange {
            path: "hand.txt".into(),
            kind: ChangeKind::Deleted,
            too_large: false,
        }])
    );
}

/// A point whose manifest went (it did not fit in the limit) or changed on
/// disk is listed as gone, and shows nothing.
#[test]
fn a_point_whose_manifest_went_is_gone() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    let run = c.turn(|c| c.put("a.css", b"v1"));
    let record = unwrap(read_record(&c.ck(), &run));
    let path = |d: Option<String>| {
        c.ck()
            .dir()
            .join(MANIFESTS)
            .join(manifest_name(&d.unwrap_or_default()))
    };
    unwrap(fs::remove_file(path(record.end_manifest)));
    unwrap(fs::write(path(record.start_manifest), b"[]"));
    assert_eq!(
        points(&c, &run),
        vec![
            (run.clone(), PointSide::After, Some(NoPoint::Gone), false),
            (run.clone(), PointSide::Before, Some(NoPoint::Gone), false),
        ]
    );
    assert_eq!(
        unwrap(c.store.point_side_file(&run, &before(&run), "a.css")),
        SideBytes::Unavailable
    );
    assert_eq!(
        unwrap(c.store.points_diff(&run, &before(&run), &after(&run))),
        Err(NoPoint::Gone)
    );
}

/// Two turns started in the same millisecond are listed as they were
/// asked, the newest first.
#[test]
fn turns_started_alike_are_listed_as_asked() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    let runs: Vec<String> = (1..=3)
        .map(|i| c.turn(move |c| c.put("a.css", format!("v{i}").as_bytes())))
        .collect();
    for run in &runs {
        let mut record = unwrap(read_record(&c.ck(), run));
        record.started_at = 7;
        unwrap(write_record(&c.ck(), &record));
    }
    let listed: Vec<String> = points(&c, &runs[0])
        .into_iter()
        .filter(|p| p.1 == PointSide::After)
        .map(|p| p.0)
        .collect();
    assert_eq!(listed, runs.iter().rev().cloned().collect::<Vec<_>>());
}

/// An old store not moved yet (before #565, so before #602) is read where
/// it is and moves nothing: its turns are listed, each point with no
/// manifest; a record of another project that shared the folder is not.
#[test]
fn an_old_store_not_moved_lists_its_turns_with_no_manifest() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    c.make_legacy();
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    let mut other = unwrap(read_record(&Ck::legacy(&c.dir), &run));
    other.run_id = "run-other".into();
    other.project_id = "another".into();
    unwrap(write_record(&Ck::legacy(&c.dir), &other));
    let held = snapshot(&legacy);
    assert_eq!(
        points(&c, &run),
        vec![
            (
                run.clone(),
                PointSide::After,
                Some(NoPoint::NoManifest),
                false
            ),
            (
                run.clone(),
                PointSide::Before,
                Some(NoPoint::NoManifest),
                false
            ),
        ]
    );
    assert!(matches!(
        c.store
            .points_diff(&run, &after("run-other"), &before(&run)),
        Err(StoreError::CheckpointNotFound)
    ));
    assert_eq!(
        unwrap(c.store.point_side_file(&run, &after(&run), "index.html")),
        SideBytes::Unavailable
    );
    assert_eq!(snapshot(&legacy), held, "a read moved the old store");
    assert!(!c.ck().dir().join(TURNS).exists());
}

/// A run both stores hold (a move stopped between its copy and its delete)
/// is listed once, as the project's own store holds it.
#[test]
fn a_turn_in_both_stores_is_listed_once_from_its_own() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    copy_tree(&c.ck().dir(), &legacy);
    before_602(&legacy);
    assert_eq!(
        points(&c, &run),
        vec![
            (run.clone(), PointSide::After, None, false),
            (run.clone(), PointSide::Before, None, false),
        ]
    );
}

/// A turn undone, and done again, keeps both its points: they are the
/// project as the turn found it and left it, whatever was done since.
#[test]
fn an_undone_turn_keeps_its_points() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&run)).state,
        CheckpointState::Undone
    );
    let shown = vec![
        (run.clone(), PointSide::After, None, false),
        (run.clone(), PointSide::Before, None, false),
    ];
    assert_eq!(points(&c, &run), shown);
    assert_eq!(
        unwrap(c.store.point_side_file(&run, &after(&run), "index.html")),
        SideBytes::Present(b"<p>after</p>".to_vec())
    );
    unwrap(c.store.redo_turn(&run, None));
    assert_eq!(points(&c, &run), shown);
}

/// A name changed in case only between two points is deleted at one and
/// added at the other; each point reads only the name it holds, never the
/// other's bytes.
#[test]
fn a_name_changed_in_case_between_points_reads_only_as_each_holds_it() {
    let mut c = Case::new();
    c.put("A.html", b"<p>a</p>");
    let run = c.turn(|c| {
        unwrap(fs::rename(c.dir.join("A.html"), c.dir.join("a.html")));
        c.put("a.html", b"<p>b</p>");
    });
    let changes = unwrap(c.store.points_diff(&run, &before(&run), &after(&run)));
    assert_eq!(
        changes,
        Ok(vec![
            PointChange {
                path: "A.html".into(),
                kind: ChangeKind::Deleted,
                too_large: false,
            },
            PointChange {
                path: "a.html".into(),
                kind: ChangeKind::Added,
                too_large: false,
            },
        ])
    );
    let side = |point: &Point, path: &str| unwrap(c.store.point_side_file(&run, point, path));
    assert_eq!(side(&after(&run), "A.html"), SideBytes::Absent);
    assert_eq!(side(&before(&run), "a.html"), SideBytes::Absent);
    assert_eq!(
        side(&after(&run), "a.html"),
        SideBytes::Present(b"<p>b</p>".to_vec())
    );
    assert_eq!(
        side(&before(&run), "A.html"),
        SideBytes::Present(b"<p>a</p>".to_vec())
    );
}

/// The project's `turns` made a link: the points are refused as linked,
/// never listed as none; nothing it points to is read.
#[cfg(unix)]
#[test]
fn a_turns_folder_that_is_a_link_lists_no_points_and_says_so() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    let run = c.turn(|c| c.put("a.css", b"v1"));
    let turns = c.ck().dir().join(TURNS);
    let moved = c.ck().dir().join("turns-elsewhere");
    unwrap(fs::rename(&turns, &moved));
    unwrap(std::os::unix::fs::symlink(&moved, &turns));
    assert!(matches!(
        c.store.turn_points(&run),
        Err(StoreError::TurnNotUndoable("linked"))
    ));
}

/// A turn that begins while an undo waits for the project's lock (past
/// its first check) refuses the undo once it holds the lock, nothing
/// changed: the turn would take the undo's writes for its own.
#[test]
fn a_turn_begun_while_an_undo_waits_for_the_lock_refuses_it() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let was = disk(&c);
    let next = c.message();
    let (project, begun) = (c.project.clone(), next.clone());
    BEFORE_LOCK.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |store: &Store| {
            store.begin_checkpoint(&project, &begun);
        }));
    });
    let undone = c.store.undo_turn(&run, None);
    assert!(
        BEFORE_LOCK.with(|h| h.borrow().is_none()),
        "the undo never got to its lock"
    );
    assert!(
        matches!(undone, Err(StoreError::TurnNotUndoable("running"))),
        "{undone:?}"
    );
    assert_eq!(disk(&c), was);
    c.end(&next);
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&run)).state,
        CheckpointState::Done
    );
}

/// A file over 25 MB changed by hand between two points is listed as
/// changed, by its stamp: guards the stamp [`PointFile::entry`] gives a
/// large file.
#[test]
fn a_large_file_changed_by_hand_between_points_is_listed() {
    let mut c = Case::new();
    let size = usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX) + 1;
    c.put("big.bin", &vec![1; size]);
    let first = c.turn(|c| c.put("a.css", b"v1"));
    std::thread::sleep(Duration::from_millis(20));
    c.put("big.bin", &vec![2; size]);
    let second = c.turn(|c| c.put("a.css", b"v2"));
    assert_eq!(
        unwrap(
            c.store
                .points_diff(&first, &after(&first), &before(&second))
        ),
        Ok(vec![PointChange {
            path: "big.bin".into(),
            kind: ChangeKind::Modified,
            too_large: true,
        }])
    );
}

/// A turn whose end was cut short (a folder made a link as it was read)
/// still keeps the manifest of its start, and the blobs it names stay
/// through the next turn's sweep: its "before" is the project as the turn
/// found it.
#[cfg(unix)]
#[test]
fn a_turn_whose_end_is_cut_short_keeps_its_start_manifest() {
    let outside = unwrap(tempfile::tempdir());
    unwrap(fs::write(outside.path().join("secret.txt"), b"OUTSIDE"));
    let mut c = Case::new();
    c.put("a.css", b"v0");
    c.put("z/secret.txt", b"inside");
    let was = disk(&c);
    let run = c.begin();
    c.put("a.css", b"v1");
    c.put("z/secret.txt", b"inside, changed");
    let (dir, out) = (c.dir.clone(), outside.path().to_owned());
    let read = c.dir.join("z/secret.txt");
    read_hook::arm(&read, move || {
        if dir.join("z").is_dir() && !dir.join("z").is_symlink() {
            unwrap(fs::rename(dir.join("z"), dir.join("z-was")));
            unwrap(std::os::unix::fs::symlink(&out, dir.join("z")));
        }
    });
    c.end(&run);
    read_hook::disarm(&read);
    let record = unwrap(read_record(&c.ck(), &run));
    assert_eq!(record.state, CheckpointState::None);
    assert!(record.end_manifest.is_none());
    assert_eq!(point(&c, record.start_manifest.as_deref()), was);
    unwrap(fs::remove_file(c.dir.join("z")));
    unwrap(fs::rename(c.dir.join("z-was"), c.dir.join("z")));
    c.turn(|c| c.put("b.css", b"new"));
    assert_eq!(point(&c, record.start_manifest.as_deref()), was);
}

/// Two turns with no change by hand between them share a manifest (the
/// first's end is the next's start): it counts once toward the limit.
#[test]
fn a_manifest_two_turns_share_counts_once() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    c.put("keep.bin", &[9; 500]);
    let first = c.turn(|c| c.put("a.css", b"v1"));
    let second = c.turn(|c| c.put("a.css", b"v2"));
    let ck = c.ck();
    let (one, two) = (
        unwrap(read_record(&ck, &first)),
        unwrap(read_record(&ck, &second)),
    );
    assert_eq!(one.end_manifest, two.start_manifest, "shared");
    let named: BTreeSet<String> = [one.start_manifest, one.end_manifest, two.end_manifest]
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(named.len(), 3);
    let manifest_bytes: u64 = named
        .iter()
        .map(|d| {
            unwrap(fs::metadata(
                ck.dir().join(MANIFESTS).join(manifest_name(d)),
            ))
            .len()
        })
        .sum();
    // Three manifests; blobs v0, v1 and v2, not keep.bin (the baseline's).
    let total = manifest_bytes + 3 * 2;
    KEPT_LIMIT.with(|l| l.set(Some(total)));
    sweep(&ck);
    KEPT_LIMIT.with(|l| l.set(None));
    assert!(holds_record(&ck, &first) && holds_record(&ck, &second));
    assert_eq!(manifests_listed(&c), named, "both fit in {total} bytes");
}

/// What an agent can put in an old store (`<project>/.checkpoints`, in
/// the project's folder): a manifest with its right hash and a blob.
/// Returns the manifest's digest.
fn plant_in_old_store(c: &Case, files: &[(&str, &[u8])]) -> String {
    let legacy = c.dir.join(CHECKPOINT_ROOT);
    unwrap(fs::create_dir_all(legacy.join(MANIFESTS)));
    unwrap(fs::create_dir_all(legacy.join(OBJECTS)));
    let point: Vec<PointFile> = files
        .iter()
        .map(|(path, bytes)| {
            let digest = hex::encode(Sha256::digest(bytes));
            unwrap(fs::write(legacy.join(OBJECTS).join(&digest), bytes));
            PointFile {
                path: (*path).to_owned(),
                digest,
                large: false,
                stamp: None,
            }
        })
        .collect();
    let bytes = unwrap(serde_json::to_vec(&point));
    let digest = hex::encode(Sha256::digest(&bytes));
    unwrap(fs::write(
        legacy.join(MANIFESTS).join(manifest_name(&digest)),
        bytes,
    ));
    digest
}

/// An old store is from before #565, so it never held a manifest; it is
/// in the project's folder. A record planted there for a run the project
/// never asked is not listed, its points not read, and it is not moved;
/// a manifest named by a real turn's record there is never read: the
/// point has no manifest. Neither becomes a point a keep puts.
#[test]
fn a_record_planted_in_an_old_store_is_no_point() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    c.make_legacy();
    let old = Ck::legacy(&c.dir);
    let planted = plant_in_old_store(&c, &[("index.html", b"<p>FORGED</p>")]);
    let mut real = unwrap(read_record(&old, &run));
    real.start_manifest = Some(planted.clone());
    real.end_manifest = Some(planted.clone());
    unwrap(write_record(&old, &real));
    let mut fake = real.clone();
    fake.run_id = "planted".into();
    fake.started_at += 1000;
    unwrap(write_record(&old, &fake));
    assert_eq!(
        points(&c, &run),
        vec![
            (
                run.clone(),
                PointSide::After,
                Some(NoPoint::NoManifest),
                false
            ),
            (
                run.clone(),
                PointSide::Before,
                Some(NoPoint::NoManifest),
                false
            ),
        ]
    );
    assert!(matches!(
        c.store
            .point_side_file(&run, &after("planted"), "index.html"),
        Err(StoreError::CheckpointNotFound)
    ));
    assert!(matches!(
        c.store.points_diff(&run, &after("planted"), &before(&run)),
        Err(StoreError::CheckpointNotFound)
    ));
    assert_eq!(
        unwrap(c.store.point_side_file(&run, &after(&run), "index.html")),
        SideBytes::Unavailable
    );
    // A keep moves the old store first: the planted record stays out, the
    // real one moves without the manifests it was given.
    let was = disk(&c);
    for point in [after("planted"), after(&run)] {
        let kept = c.store.keep_point(&run, &point, None);
        assert!(kept.is_err(), "{kept:?}");
        assert_eq!(disk(&c), was);
    }
    assert!(holds_record(&c.ck(), &run), "the real turn moved");
    assert!(!holds_record(&c.ck(), "planted"));
    // The planted record never waits: the move finished.
    assert!(!c.dir.join(CHECKPOINT_ROOT).join(TURNS).exists());
    let moved = unwrap(read_record(&c.ck(), &run));
    assert_eq!((moved.start_manifest, moved.end_manifest), (None, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>after</p>"[..]));
}

/// A keep turn planted in an old store (a keep never wrote there) for a
/// run the project asked, as a keep cut short: never moved, so never
/// finished by the next keep, and its bytes never written.
#[test]
fn a_keep_planted_in_an_old_store_is_never_finished() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let other = c.turn(|c| c.put("styles.css", b"body{color:blue}"));
    c.make_legacy();
    let old = Ck::legacy(&c.dir);
    plant_in_old_store(&c, &[("index.html", b"<p>FORGED</p>")]);
    let mut fake = unwrap(read_record(&old, &other));
    fake.kept_from = Some(before(&run));
    fake.state = CheckpointState::Redoing;
    fake.ended_at = None;
    fake.changes = vec![Change {
        path: "index.html".into(),
        before: Some(hex::encode(Sha256::digest(b"<p>after</p>"))),
        after: Some(hex::encode(Sha256::digest(b"<p>FORGED</p>"))),
        app_written: false,
        too_large: false,
    }];
    fake.undone = vec!["index.html".into()];
    unwrap(write_record(&old, &fake));
    let was = disk(&c);
    let kept = c.store.keep_point(&run, &before(&run), None);
    assert_eq!(disk(&c), was, "the planted bytes were written");
    assert!(kept.is_err(), "{kept:?}");
    assert!(holds_record(&c.ck(), &run), "the real turn moved");
    assert!(!holds_record(&c.ck(), &other));
}

/// Writes `record` in the old store as the file of `run`, whatever run
/// the record names: what an agent can do in the project's folder.
fn plant_record_as(c: &Case, run: &str, record: &Record) {
    let turns = c.dir.join(CHECKPOINT_ROOT).join(TURNS);
    unwrap(fs::create_dir_all(&turns));
    unwrap(fs::write(
        turns.join(format!("{run}.json")),
        unwrap(serde_json::to_vec(record)),
    ));
}

/// The runs `turn_points` lists, each once.
fn runs_listed(c: &Case, run: &str) -> BTreeSet<String> {
    points(c, run).into_iter().map(|p| p.0).collect()
}

/// Scenario A of the review of #636: an old store's file named for a run
/// the project asked (with no record) holds a record of a run it never
/// asked. It is not read: never listed, before or after the move, and
/// never moved.
#[test]
fn probe_old_record_body_names_unasked_run() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let asked = c.message();
    c.make_legacy();
    let old = Ck::legacy(&c.dir);
    let mut fake = unwrap(read_record(&old, &run));
    fake.run_id = "planted".into();
    fake.started_at += 1000;
    plant_record_as(&c, &asked, &fake);
    assert!(matches!(
        read_record(&old, &asked),
        Err(StoreError::TurnNotUndoable("linked"))
    ));
    assert_eq!(runs_listed(&c, &run), BTreeSet::from([run.clone()]));
    assert!(c.store.turn_checkpoint(&asked).is_err());
    // The next turn moves the old store.
    let next = c.turn(|c| c.put("other.css", b"o{}"));
    assert!(!holds_record(&c.ck(), "planted"));
    assert!(!holds_record(&c.ck(), &asked));
    assert!(holds_record(&c.ck(), &run), "the real turn moved");
    assert!(!c.dir.join(CHECKPOINT_ROOT).exists(), "nothing waits");
    assert_eq!(
        runs_listed(&c, &next),
        BTreeSet::from([run.clone(), next.clone()])
    );
}

/// Scenario B of the review of #636: an old store's file named for a run
/// the project asked holds a record of another run, one the app's store
/// keeps. The move writes nothing over that run's record (its manifests
/// stay), and its undo puts back what the turn found, never the planted
/// bytes.
#[test]
fn probe_old_record_named_for_one_run_holding_another() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    let asked = c.message();
    c.unmark();
    let real = unwrap(read_record(&c.ck(), &run));
    assert!(real.start_manifest.is_some() && real.end_manifest.is_some());
    let forged: &[u8] = b"<p>FORGED</p>";
    let objects = c.dir.join(CHECKPOINT_ROOT).join(OBJECTS);
    unwrap(fs::create_dir_all(&objects));
    let digest = hex::encode(Sha256::digest(forged));
    unwrap(fs::write(objects.join(&digest), forged));
    let mut fake = real.clone();
    fake.start_manifest = None;
    fake.end_manifest = None;
    fake.changes = vec![Change {
        path: "index.html".into(),
        before: Some(digest),
        after: Some(hex::encode(Sha256::digest(b"<p>after</p>"))),
        app_written: false,
        too_large: false,
    }];
    plant_record_as(&c, &asked, &fake);
    // The undo moves the old store first.
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
    let kept = unwrap(read_record(&c.ck(), &run));
    assert_eq!(
        (kept.start_manifest, kept.end_manifest),
        (real.start_manifest, real.end_manifest)
    );
    assert!(!holds_record(&c.ck(), &asked));
    assert!(
        !c.dir.join(CHECKPOINT_ROOT).join(TURNS).exists(),
        "the move finished"
    );
}

/// Runs `sql` on the store's database.
fn run_sql(c: &Case, sql: &str) {
    unwrap(c.store.with_conn(|conn| Ok(conn.execute_batch(sql)?)));
}

/// A move that cannot ask the database whose run an old record is (an
/// error, not "no such run") leaves the record and the old store whole;
/// the next move takes it, and it still undoes.
#[test]
fn an_old_record_whose_run_cannot_be_read_waits() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    c.make_legacy();
    let next = c.message();
    run_sql(&c, "ALTER TABLE messages RENAME TO messages_away");
    c.store.begin_checkpoint(&c.project, &next);
    run_sql(&c, "ALTER TABLE messages_away RENAME TO messages");
    c.end(&next);
    assert!(!holds_record(&c.ck(), &run));
    assert!(holds_record(&Ck::legacy(&c.dir), &run), "the record waits");
    assert!(!unwrap(is_moved(&c.ck())), "a move that waits is not done");
    c.turn(|c| c.put("other.css", b"o{}"));
    assert!(holds_record(&c.ck(), &run), "the next move took it");
    assert!(unwrap(is_moved(&c.ck())));
    assert!(!c.dir.join(CHECKPOINT_ROOT).exists());
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
}

/// An old record that names a project not opened from this folder (one
/// that does not exist, or another one) goes to the project moving it, and
/// the old store goes: it never waits for that project.
#[test]
fn an_old_record_naming_a_project_of_no_folder_here_moves() {
    for named in ["no-such-project", "elsewhere"] {
        let mut c = Case::new();
        let run = c.seeded_turn();
        c.make_legacy();
        let named = if named == "elsewhere" {
            unwrap(c.store.create_project(CreateProjectRequest {
                name: "elsewhere".into(),
                ..CreateProjectRequest::default()
            }))
            .0
            .id
        } else {
            named.to_owned()
        };
        let old = Ck::legacy(&c.dir);
        let mut record = unwrap(read_record(&old, &run));
        record.project_id = named.clone();
        unwrap(write_record(&old, &record));
        c.turn(|c| c.put("other.css", b"o{}"));
        assert!(holds_record(&c.ck(), &run), "{named}");
        assert_eq!(unwrap(read_record(&c.ck(), &run)).project_id, c.project);
        assert!(!c.dir.join(CHECKPOINT_ROOT).exists(), "{named}");
    }
}

/// Two projects opened from one folder shared its old store. A move that
/// cannot read the project an old record names (a database error, not
/// "no such project") leaves the record and the old store; the next move
/// takes it to that project.
#[test]
fn an_old_record_whose_project_cannot_be_read_waits() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let (b, _) = unwrap(c.store.create_project(CreateProjectRequest {
        name: "b".into(),
        metadata: Some(ProjectMetadata {
            base_dir: Some(folder.path().to_string_lossy().into_owned()),
            ..ProjectMetadata::default()
        }),
        ..CreateProjectRequest::default()
    }));
    let b_conv = unwrap(
        c.store
            .create_conversation(&b.id, CreateConversationRequest::default()),
    )
    .id;
    let a = std::mem::replace(&mut c.project, b.id.clone());
    let a_conv = std::mem::replace(&mut c.conversation, b_conv);
    c.put("b.css", b"b{}");
    let run_b = c.turn(|c| c.put("b.css", b"b{color:red}"));
    let b_store = c.ck();
    c.project = a;
    c.conversation = a_conv;
    let legacy = folder.path().join(CHECKPOINT_ROOT);
    copy_tree(&b_store.dir(), &legacy);
    before_602(&legacy);
    unwrap(fs::remove_dir_all(b_store.dir()));
    // B's first look (no old store then) marked every project of the
    // folder: as from before #565, A's store holds no mark.
    c.unmark();
    // B's row cannot be read: its time is no number.
    run_sql(
        &c,
        &format!("UPDATE projects SET created_at = 'x' WHERE id = '{}'", b.id),
    );
    assert!(c.store.get_project(&b.id).is_err());
    c.turn(|c| c.put("other.css", b"o{}"));
    assert!(holds_record(&Ck::legacy(folder.path()), &run_b), "it waits");
    assert!(!holds_record(&b_store, &run_b));
    assert!(!holds_record(&c.ck(), &run_b));
    run_sql(
        &c,
        &format!("UPDATE projects SET created_at = 1 WHERE id = '{}'", b.id),
    );
    c.turn(|c| c.put("other.css", b"o{color:red}"));
    assert!(!legacy.exists());
    assert!(holds_record(&b_store, &run_b), "B's turn went to B");
    unwrap(c.store.undo_turn(&run_b, None));
    assert_eq!(c.read("b.css").as_deref(), Some(&b"b{}"[..]));
}

#[path = "keep_point_tests.rs"]
mod keep_point;

/// Plants in the old store of `c`'s folder a record of `asked` (a run the
/// project asked, with no checkpoint of its own), as an agent could: a copy
/// of `real`'s, in `state`, its one change of `index.html` from the bytes
/// it holds now to `<p>FORGED</p>`, whose blob it plants too. Undone, the
/// forged bytes are what the redo writes; done, what the undo writes.
fn plant_forged(c: &Case, real: &str, asked: &str, state: CheckpointState) {
    let forged: &[u8] = b"<p>FORGED</p>";
    let objects = c.dir.join(CHECKPOINT_ROOT).join(OBJECTS);
    unwrap(fs::create_dir_all(&objects));
    let digest = hex::encode(Sha256::digest(forged));
    unwrap(fs::write(objects.join(&digest), forged));
    let now = hex::encode(Sha256::digest(unwrap(fs::read(c.dir.join("index.html")))));
    let mut fake = unwrap(read_record(&c.ck(), real));
    fake.run_id = asked.to_owned();
    fake.state = state;
    fake.start_manifest = None;
    fake.end_manifest = None;
    let (before, after, undone) = match state {
        CheckpointState::Undone => (now, digest, vec!["index.html".to_owned()]),
        _ => (digest, now, Vec::new()),
    };
    fake.changes = vec![Change {
        path: "index.html".into(),
        before: Some(before),
        after: Some(after),
        app_written: false,
        too_large: false,
    }];
    fake.undone = undone;
    plant_record_as(c, asked, &fake);
}

/// What `c`'s old store holds, each file by its path in it.
fn old_store(c: &Case) -> BTreeSet<(String, Vec<u8>)> {
    fn all(dir: &Path, at: &Path, out: &mut BTreeSet<(String, Vec<u8>)>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                all(&path, at, out);
            } else {
                let name = path
                    .strip_prefix(at)
                    .map_or_else(|_| path.display().to_string(), |p| p.display().to_string());
                out.insert((name, unwrap(fs::read(&path))));
            }
        }
    }
    let mut out = BTreeSet::new();
    let at = c.dir.join(CHECKPOINT_ROOT);
    all(&at, &at, &mut out);
    out
}

/// Asserts that an old store planted in `c`'s folder (`plant_forged`) for
/// the runs `undo` and `redo` is never read, listed or moved: Undo, Redo,
/// the checkpoint, its side file and the points are as with none, the
/// project's files and the planted store as they were.
fn assert_planted_never_read(c: &Case, shown: &str, undo: &str, redo: &str) {
    let planted = old_store(c);
    let page = c.read("index.html");
    let listed = runs_listed(c, shown);
    for run in [undo, redo] {
        assert!(
            matches!(
                c.store.turn_checkpoint(run),
                Err(StoreError::CheckpointNotFound)
            ),
            "{run}: no checkpoint read"
        );
        assert!(
            matches!(
                c.store.turn_side_file(run, "index.html", run == redo),
                Err(StoreError::CheckpointNotFound)
            ),
            "{run}: no side file read"
        );
    }
    assert!(matches!(
        c.store.undo_turn(undo, None),
        Err(StoreError::CheckpointNotFound)
    ));
    assert!(matches!(
        c.store.redo_turn(redo, None),
        Err(StoreError::CheckpointNotFound)
    ));
    assert_eq!(c.read("index.html"), page, "no forged byte written");
    assert!(
        !listed.contains(undo) && !listed.contains(redo),
        "{listed:?}"
    );
    assert!(!holds_record(&c.ck(), undo) && !holds_record(&c.ck(), redo));
    assert_eq!(old_store(c), planted, "the old store is left as it is");
}

/// After a project's first look at its old store (none there), its own
/// store is marked moved: a `.checkpoints` an agent then makes in the
/// project's folder, with a record of a run the project asked, is never
/// read (Undo, Redo, the checkpoint, its side files, the points) nor
/// moved. Guards the mark (`mark_moved` where no old store is), the stop
/// in `adopt` and `legacy_of`.
#[test]
fn an_old_store_planted_after_the_move_is_never_read() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    assert!(unwrap(is_moved(&c.ck())), "no old store: marked");
    let (undo, redo) = (c.message(), c.message());
    plant_forged(&c, &run, &undo, CheckpointState::Done);
    plant_forged(&c, &run, &redo, CheckpointState::Undone);
    assert_planted_never_read(&c, &run, &undo, &redo);
    // The turn of the project's own store still undoes.
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
    assert_eq!(runs_listed(&c, &run), BTreeSet::from([run.clone()]));
}

/// A project from before #565: its old store is read where it is until
/// its first move, which takes every record and marks the store moved.
/// An old store planted after that is never read. Guards the mark after
/// a move.
#[test]
fn an_old_store_moves_once_then_is_never_read() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    c.make_legacy();
    assert!(!unwrap(is_moved(&c.ck())));
    // A `GET` reads it where it is, moving nothing.
    assert_eq!(
        unwrap(c.store.turn_checkpoint(&run)).state,
        CheckpointState::Done
    );
    assert!(c.dir.join(CHECKPOINT_ROOT).exists());
    let next = c.turn(|c| c.put("other.css", b"o{}"));
    assert!(unwrap(is_moved(&c.ck())), "the first move marks it");
    assert!(!c.dir.join(CHECKPOINT_ROOT).exists());
    assert!(holds_record(&c.ck(), &run));
    let (undo, redo) = (c.message(), c.message());
    plant_forged(&c, &run, &undo, CheckpointState::Done);
    plant_forged(&c, &run, &redo, CheckpointState::Undone);
    assert_planted_never_read(&c, &run, &undo, &redo);
    unwrap(c.store.undo_turn(&next, None));
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
}

/// An old `turns` that cannot be opened now (no permission), not a link,
/// may still hold records: the store is not marked, and once it opens its
/// records move.
#[cfg(unix)]
#[test]
fn an_old_turns_that_cannot_be_opened_is_not_marked_moved() {
    use std::os::unix::fs::PermissionsExt;
    let mut c = Case::new();
    let run = c.seeded_turn();
    c.make_legacy();
    let turns = c.dir.join(CHECKPOINT_ROOT).join(TURNS);
    unwrap(fs::set_permissions(
        &turns,
        fs::Permissions::from_mode(0o000),
    ));
    if fs::read_dir(&turns).is_ok() {
        // Run as root: a folder with no permission still opens.
        unwrap(fs::set_permissions(
            &turns,
            fs::Permissions::from_mode(0o755),
        ));
        return;
    }
    c.turn(|c| c.put("other.css", b"o{}"));
    unwrap(fs::set_permissions(
        &turns,
        fs::Permissions::from_mode(0o755),
    ));
    assert!(!unwrap(is_moved(&c.ck())), "it may hold records");
    c.turn(|c| c.put("more.css", b"m{}"));
    assert!(unwrap(is_moved(&c.ck())));
    assert!(holds_record(&c.ck(), &run));
}

/// Two projects opened from one folder: A moved its old store and is
/// marked. A record an agent puts there later for a run of A that A's
/// store does not hold is never moved into A's store by B's first move,
/// so A's Undo never writes its bytes. Guards the owner's mark in `adopt`.
#[test]
fn a_record_planted_for_a_marked_project_is_never_moved_by_another() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    let asked = c.message();
    let (b, _) = unwrap(c.store.create_project(CreateProjectRequest {
        name: "b".into(),
        metadata: Some(ProjectMetadata {
            base_dir: Some(folder.path().to_string_lossy().into_owned()),
            ..ProjectMetadata::default()
        }),
        ..CreateProjectRequest::default()
    }));
    let b_conv = unwrap(
        c.store
            .create_conversation(&b.id, CreateConversationRequest::default()),
    )
    .id;
    plant_forged(&c, &run, &asked, CheckpointState::Done);
    let a = std::mem::replace(&mut c.project, b.id.clone());
    let a_conv = std::mem::replace(&mut c.conversation, b_conv);
    c.turn(|c| c.put("b.css", b"b{}"));
    assert!(unwrap(is_moved(&c.ck())), "B's move is done");
    c.project = a;
    c.conversation = a_conv;
    assert!(!holds_record(&c.ck(), &asked), "not moved into A's store");
    let page = c.read("index.html");
    assert!(matches!(
        c.store.undo_turn(&asked, None),
        Err(StoreError::CheckpointNotFound)
    ));
    assert_eq!(c.read("index.html"), page);
}

/// Opens a second project from `folder`, `c`'s folder: its id and
/// conversation.
fn second_project(c: &Case, folder: &Path) -> (String, String) {
    let (b, _) = unwrap(c.store.create_project(CreateProjectRequest {
        name: "b".into(),
        metadata: Some(ProjectMetadata {
            base_dir: Some(folder.to_string_lossy().into_owned()),
            ..ProjectMetadata::default()
        }),
        ..CreateProjectRequest::default()
    }));
    let conv = unwrap(
        c.store
            .create_conversation(&b.id, CreateConversationRequest::default()),
    )
    .id;
    (b.id, conv)
}

/// The store of a second project opened from `folder`, `c`'s folder, with
/// no turn yet: not there.
fn store_of_mate(c: &Case, folder: &Path) -> Ck {
    let mate = c
        .store
        .store_of(&second_project(c, folder).0)
        .unwrap_or_else(|| panic!("no store"));
    assert!(!mate.dir().exists());
    mate
}

/// A project's first look finds no old store in its folder: the store of
/// every other project of that folder is made and marked too, so an old
/// store an agent makes there later is never read for any of them.
/// Guards the mark of the folder where no old store is.
#[test]
fn a_first_look_with_no_old_store_marks_every_project_of_the_folder() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let mate = store_of_mate(&c, folder.path());
    c.turn(|c| c.put("a.css", b"a{}"));
    assert!(unwrap(is_moved(&c.ck())));
    assert!(unwrap(is_moved(&mate)), "B of the folder too");
}

/// Makes `to` (a project and its conversation) the one `c` acts as:
/// returns the one it acted as.
fn act_as(c: &mut Case, to: (String, String)) -> (String, String) {
    (
        std::mem::replace(&mut c.project, to.0),
        std::mem::replace(&mut c.conversation, to.1),
    )
}

/// Two projects opened from one folder, both from before #565: A's turn
/// moves the old store, which holds a record of B. B's store, which took
/// it, is marked with A's: a record an agent of A then puts there for a
/// run of B that has none is never read or moved, so B's Undo never
/// writes its bytes. So too while the database cannot list the projects
/// (a row of a third project, of another folder, cannot be read): B took
/// a record, and is marked. Guards the owners' mark in `adopt`
/// (`mark_folder_moved`).
#[test]
fn a_move_by_another_project_marks_the_store_that_took_a_record() {
    for listed in [true, false] {
        let folder = unwrap(tempfile::tempdir());
        let mut c = Case::with(Some(folder.path()));
        let b = second_project(&c, folder.path());
        if !listed {
            let elsewhere = unwrap(tempfile::tempdir());
            let (other, _) = second_project(&c, elsewhere.path());
            run_sql(
                &c,
                &format!("UPDATE projects SET created_at = 'x' WHERE id = '{other}'"),
            );
            assert!(c.store.list_projects().is_err());
        }
        let a = act_as(&mut c, b);
        let run = c.seeded_turn();
        c.make_legacy();
        let b = act_as(&mut c, a);
        // B's first look (no old store then) may have marked A too: as
        // from before #565, A's store holds no mark.
        let _ = fs::remove_file(c.ck().dir().join(MOVED));
        c.turn(|c| c.put("a.css", b"a{}"));
        assert!(
            unwrap(is_moved(&c.ck())),
            "listed {listed}: A's move is done"
        );
        let a = act_as(&mut c, b);
        assert!(
            holds_record(&c.ck(), &run),
            "listed {listed}: B's record moved to B"
        );
        assert!(
            unwrap(is_moved(&c.ck())),
            "listed {listed}: B's store took it: marked"
        );
        let (undo, redo) = (c.message(), c.message());
        plant_forged(&c, &run, &undo, CheckpointState::Done);
        plant_forged(&c, &run, &redo, CheckpointState::Undone);
        assert_planted_never_read(&c, &run, &undo, &redo);
        // B's own turn still undoes.
        unwrap(c.store.undo_turn(&run, None));
        assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
        act_as(&mut c, a);
        assert!(!holds_record(&c.ck(), &run), "never in A's store");
    }
}

/// Two projects opened from one folder: A's turn moves the old store,
/// which holds no record of B (B's turns changed no file). B's store, not
/// there yet, is made and marked with A's: a record an agent of A then
/// puts there for a run of B is never read or moved, and B's Undo writes
/// nothing. Guards the mark of every project of the folder
/// (`mark_folder_moved`) and the store `mark_moved` makes.
#[test]
fn a_move_marks_every_project_of_the_folder() {
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let real = c.seeded_turn();
    c.make_legacy();
    let b = second_project(&c, folder.path());
    let a = act_as(&mut c, b);
    let (undo, redo) = (c.message(), c.message());
    assert!(!c.ck().dir().exists(), "B has no store yet");
    let b = act_as(&mut c, a);
    c.turn(|c| c.put("a.css", b"a{}"));
    assert!(unwrap(is_moved(&c.ck())), "A's move is done");
    for (run, state) in [
        (&undo, CheckpointState::Done),
        (&redo, CheckpointState::Undone),
    ] {
        plant_forged(&c, &real, run, state);
        let legacy = Ck::legacy(&c.dir);
        let mut record = unwrap(read_record(&legacy, run));
        record.project_id = b.0.clone();
        plant_record_as(&c, run, &record);
    }
    let planted = old_store(&c);
    act_as(&mut c, b);
    assert!(unwrap(is_moved(&c.ck())), "B is marked with A");
    let page = c.read("index.html");
    for run in [&undo, &redo] {
        assert!(matches!(
            c.store.turn_checkpoint(run),
            Err(StoreError::CheckpointNotFound)
        ));
    }
    assert!(matches!(
        c.store.undo_turn(&undo, None),
        Err(StoreError::CheckpointNotFound)
    ));
    assert!(matches!(
        c.store.redo_turn(&redo, None),
        Err(StoreError::CheckpointNotFound)
    ));
    assert_eq!(c.read("index.html"), page, "no forged byte written");
    assert!(!holds_record(&c.ck(), &undo) && !holds_record(&c.ck(), &redo));
    assert_eq!(old_store(&c), planted, "the old store is left as it is");
}

/// Two projects opened from one folder: while a record of B waits in the
/// old store (a blob that cannot be read now), A's move marks neither A
/// nor B; once it can be read, the next move takes it and marks both.
#[cfg(unix)]
#[test]
fn a_record_that_waits_marks_no_project_of_the_folder() {
    use std::os::unix::fs::PermissionsExt;
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let b = second_project(&c, folder.path());
    let a = act_as(&mut c, b);
    let run = c.seeded_turn();
    let blob = unwrap(read_record(&c.ck(), &run))
        .changes
        .iter()
        .find(|ch| ch.path == "styles.css")
        .and_then(|ch| ch.before.clone())
        .unwrap_or_default();
    c.make_legacy();
    let blob = folder.path().join(CHECKPOINT_ROOT).join(OBJECTS).join(blob);
    let mode = |m: u32| unwrap(fs::set_permissions(&blob, fs::Permissions::from_mode(m)));
    mode(0);
    if fs::File::open(&blob).is_ok() {
        mode(0o644);
        return; // root reads a 000 file: nothing to show
    }
    let b = act_as(&mut c, a);
    c.unmark(); // as from before #565 (B's first look marked A)
    c.turn(|c| c.put("a.css", b"a{}"));
    mode(0o644);
    assert!(!unwrap(is_moved(&c.ck())), "A: a record waits");
    let a = act_as(&mut c, b);
    assert!(!holds_record(&c.ck(), &run));
    assert!(!unwrap(is_moved(&c.ck())), "B: its record waits");
    let b = act_as(&mut c, a);
    c.turn(|c| c.put("a2.css", b"a{}"));
    assert!(unwrap(is_moved(&c.ck())));
    act_as(&mut c, b);
    assert!(holds_record(&c.ck(), &run));
    assert!(unwrap(is_moved(&c.ck())), "B's record moved: marked");
}

/// A project's own store whose mark cannot be read (a file in its folder's
/// place) never lets the old store be read or moved: the turn reads as no
/// checkpoint, Undo writes nothing, the old store stays whole. (Its own
/// store then reads as `linked` on every path, before any old one would.)
#[test]
fn a_mark_that_cannot_be_read_reads_no_old_store() {
    let mut c = Case::new();
    let run = c.seeded_turn();
    c.make_legacy();
    unwrap(fs::write(c.ck().dir(), b"not a folder"));
    let planted = old_store(&c);
    assert!(c.store.turn_checkpoint(&run).is_err());
    assert!(c.store.turn_side_file(&run, "index.html", false).is_err());
    assert!(c.store.turn_points(&run).is_err(), "its own store says why");
    assert!(c.store.undo_turn(&run, None).is_err());
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>after</p>"[..]));
    assert_eq!(old_store(&c), planted);
}

/// An old folder whose entries cannot all be removed after every record
/// moved is marked all the same: what is left there is never read.
/// Guards the mark where `remove_tree` fails.
#[cfg(unix)]
#[test]
fn an_old_folder_that_cannot_be_removed_is_still_marked_moved() {
    use std::os::unix::fs::PermissionsExt;
    let folder = unwrap(tempfile::tempdir());
    let mut c = Case::with(Some(folder.path()));
    let run = c.seeded_turn();
    c.make_legacy();
    let mate = store_of_mate(&c, folder.path());
    let stuck = c.dir.join(CHECKPOINT_ROOT).join(OBJECTS).join("stuck");
    unwrap(fs::create_dir(&stuck));
    unwrap(fs::write(stuck.join("x"), b"x"));
    unwrap(fs::set_permissions(
        &stuck,
        fs::Permissions::from_mode(0o555),
    ));
    if fs::remove_file(stuck.join("x")).is_ok() {
        // Run as root: the folder does not stop the removal.
        unwrap(fs::set_permissions(
            &stuck,
            fs::Permissions::from_mode(0o755),
        ));
        return;
    }
    c.turn(|c| c.put("other.css", b"o{}"));
    unwrap(fs::set_permissions(
        &stuck,
        fs::Permissions::from_mode(0o755),
    ));
    assert!(holds_record(&c.ck(), &run), "every record moved");
    assert!(c.dir.join(CHECKPOINT_ROOT).exists(), "the folder is left");
    assert!(unwrap(is_moved(&c.ck())));
    assert!(unwrap(is_moved(&mate)), "B of the folder too");
}

/// A project folder not there (a disk away) is not marked: its old store
/// may still be in it, and moves once the folder is back.
#[test]
fn a_project_folder_away_is_not_marked_moved() {
    let parent = unwrap(tempfile::tempdir());
    let folder = parent.path().join("p");
    unwrap(fs::create_dir(&folder));
    let mut c = Case::with(Some(&folder));
    let run = c.seeded_turn();
    c.make_legacy();
    let away = parent.path().join("away");
    unwrap(fs::rename(&folder, &away));
    let gone = c.message();
    c.store.begin_checkpoint(&c.project, &gone);
    c.end(&gone);
    assert!(!unwrap(is_moved(&c.ck())), "the old store may be there");
    unwrap(fs::rename(&away, &folder));
    c.turn(|c| c.put("other.css", b"o{}"));
    assert!(unwrap(is_moved(&c.ck())));
    assert!(holds_record(&c.ck(), &run));
    assert!(!folder.join(CHECKPOINT_ROOT).exists());
}

/// Two projects opened from two folders: C's old store (from before
/// #565) has not moved yet when A takes its first turn. A's first look
/// marks the projects of A's folder alone: C is not marked, so C still
/// reads its old store and its turn still undoes. Guards the same-folder
/// filter of `mark_folder_moved` (#642: marking every project made C lose
/// the Undo of its old turns).
#[test]
fn a_move_marks_no_project_of_another_folder() {
    let (here, elsewhere) = (unwrap(tempfile::tempdir()), unwrap(tempfile::tempdir()));
    let mut c = Case::with(Some(elsewhere.path()));
    let run = c.seeded_turn();
    c.make_legacy();
    let a = second_project(&c, here.path());
    let other = act_as(&mut c, a);
    let other_dir = std::mem::replace(&mut c.dir, here.path().to_path_buf());
    c.turn(|c| c.put("a.css", b"a{}"));
    assert!(unwrap(is_moved(&c.ck())), "A's first look marks A");
    act_as(&mut c, other);
    c.dir = other_dir;
    assert!(
        !unwrap(is_moved(&c.ck())),
        "C, of another folder: not marked"
    );
    unwrap(c.store.undo_turn(&run, None));
    assert_eq!(c.read("index.html").as_deref(), Some(&b"<p>before</p>"[..]));
}

/// The manifests' folder of `c`'s store, as [`BlobCache`] names it.
fn manifests_dir(c: &Case) -> PathBuf {
    let ck = c.ck();
    ck.base.join(ck.rel(MANIFESTS))
}

/// A manifest [`sweep`] read before, then changed (it no longer hashes to
/// its name), is read again: the blob only it named goes, as with no
/// cache. Guards the length and time check of [`BlobCache::get`] (#641).
/// (Another test may empty the cache meanwhile: then it reads again too.)
#[test]
fn a_sweep_reads_a_manifest_again_once_it_changed() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    c.put("hand.txt", b"by hand");
    let first = c.turn(|c| c.put("a.css", b"v1"));
    unwrap(fs::remove_file(c.dir.join("hand.txt")));
    let hand_blob = c
        .ck()
        .dir()
        .join(OBJECTS)
        .join(hex::encode(Sha256::digest(b"by hand")));
    c.turn(|c| c.put("a.css", b"v2"));
    assert!(hand_blob.exists(), "the first turn's manifests name it");
    let record = unwrap(read_record(&c.ck(), &first));
    let named = [record.start_manifest, record.end_manifest];
    for digest in named.iter().flatten() {
        let path = manifests_dir(&c).join(manifest_name(digest));
        let mut bytes = unwrap(fs::read(&path));
        bytes.push(b' ');
        unwrap(fs::write(&path, bytes));
    }
    c.turn(|c| c.put("a.css", b"v3"));
    assert!(!hand_blob.exists(), "no manifest names it whole: it goes");
}

/// The cache holds no manifest sweep removed, nor one gone from its
/// folder, nor any of a project deleted: only manifests on disk that a
/// kept turn names. Guards `forget_unheld` in [`sweep`] and
/// `remove_checkpoints`, and the `forget` of a file not there (#641).
#[test]
fn the_cache_holds_no_manifest_gone() {
    let mut c = Case::new();
    c.put("a.css", b"v0");
    let mut last = String::new();
    for i in 1..MAX_TURNS_KEPT + 4 {
        last = c.turn(move |c| c.put("a.css", format!("v{i}").as_bytes()));
    }
    let dir = manifests_dir(&c);
    let on_disk = || {
        let mut out: Vec<PathBuf> = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        out.sort();
        out
    };
    // Another test's sweep, on another thread of `cargo test`, may empty
    // the whole cache at any time: only what it holds is checked.
    let only_on_disk = || cached_in(&dir).iter().all(|p| on_disk().contains(p));
    assert!(on_disk().len() > 2);
    assert!(only_on_disk(), "only manifests still there");
    let gone = unwrap(read_record(&c.ck(), &last)).start_manifest;
    let gone = dir.join(manifest_name(gone.as_deref().unwrap_or_default()));
    unwrap(fs::remove_file(&gone));
    c.turn(|c| c.put("a.css", b"last"));
    assert!(
        !cached_in(&dir).contains(&gone),
        "a file not there is dropped"
    );
    unwrap(c.store.delete_project_permanently(&c.project));
    assert!(cached_in(&dir).is_empty(), "a deleted project's go");
}

/// The cache holds at most [`MAX_CACHED_MANIFESTS`] manifests and
/// [`MAX_CACHED_BLOBS`] digests: past either it starts again empty, and a
/// manifest past the digests alone is never held (#641).
#[test]
fn the_cache_is_bounded_by_manifests_and_digests() {
    let at = std::time::SystemTime::UNIX_EPOCH;
    let blobs = |n: usize| Arc::new(vec![[0u8; 32]; n]);
    let mut cache = BlobCache::default();
    for i in 0..=MAX_CACHED_MANIFESTS {
        cache.put(PathBuf::from(format!("/m/{i}.json")), (1, at), blobs(1));
        assert!(cache.by_path.len() <= MAX_CACHED_MANIFESTS);
    }
    assert_eq!(cache.by_path.len(), 1, "past the manifests: started again");
    assert_eq!(cache.blobs, 1);
    let mut cache = BlobCache::default();
    cache.put(
        PathBuf::from("/m/a.json"),
        (1, at),
        blobs(MAX_CACHED_BLOBS / 2 + 1),
    );
    cache.put(
        PathBuf::from("/m/b.json"),
        (1, at),
        blobs(MAX_CACHED_BLOBS / 2 + 1),
    );
    assert_eq!(cache.by_path.len(), 1, "past the digests: started again");
    assert_eq!(cache.blobs, MAX_CACHED_BLOBS / 2 + 1);
    cache.put(
        PathBuf::from("/m/c.json"),
        (1, at),
        blobs(MAX_CACHED_BLOBS + 1),
    );
    assert!(
        cache.get(Path::new("/m/c.json"), (1, at)).is_none(),
        "too big: not held"
    );
    assert!(cache.blobs <= MAX_CACHED_BLOBS);
}
