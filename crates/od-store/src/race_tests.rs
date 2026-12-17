//! od-store invariant 1 ("never write, delete or move through a link") for
//! every order of events: an agent's shell swaps a folder above the target
//! for a link to a folder outside the project, and back, while the store
//! works. A check by path (`through_link`) then an act by path left a
//! window between the two; every write, delete and move now goes through
//! descriptors opened from the project root (`od_fs::at`), so the folder
//! it acts in is the one it opened, whatever the path names meanwhile.
//!
//! Each test runs its call until a budget is spent or the folder outside
//! changed, and asserts: nothing outside changed, the call succeeds with
//! nothing moving (a fix that always fails would hold the first part), and
//! each success did its work in the project.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::files::{self, ProjectRoot, Removal};
use crate::versions;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long one test tries (the old code fails within about 2 s).
const BUDGET: Duration = Duration::from_secs(10);

/// A thread that swaps `<proj>/<rel>` for a link to `out` and back, holding
/// each for 20 ms. The real folder waits at `<rel>.aside` meanwhile. A
/// test holds [`Swapper::hold`] to look at the project while nothing moves.
///
/// The swapper goes first at the gate: a test takes it again right after
/// it let go, and a `Mutex` is not fair, so the swapper could wait seconds
/// to put the folder back; every call then met the link and none succeeded
/// (97% of calls on an idle Mac, all of them under `make check`).
struct Swapper {
    stop: Arc<AtomicBool>,
    gate: Arc<Mutex<()>>,
    /// The swapper waits for the gate: a test lets it in first.
    waiting: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    at: PathBuf,
    aside: PathBuf,
}

impl Swapper {
    fn start(proj: &Path, rel: &str, out: &Path) -> Self {
        let at = proj.join(rel);
        let aside = proj.join(format!("{rel}.aside"));
        let stop = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(Mutex::new(()));
        let waiting = Arc::new(AtomicBool::new(false));
        let thread = {
            let (stop, gate, waiting, at, aside, out) = (
                stop.clone(),
                gate.clone(),
                waiting.clone(),
                at.clone(),
                aside.clone(),
                out.to_path_buf(),
            );
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let swapped = {
                        let _g = Self::first(&gate, &waiting);
                        std::fs::rename(&at, &aside).is_ok()
                            && std::os::unix::fs::symlink(&out, &at).is_ok()
                    };
                    std::thread::sleep(Duration::from_millis(20));
                    if swapped {
                        let _g = Self::first(&gate, &waiting);
                        Self::put_back(&at, &aside);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
        };
        Self {
            stop,
            gate,
            waiting,
            thread: Some(thread),
            at,
            aside,
        }
    }

    /// The swapper's way through the gate: before any test's next hold.
    fn first<'a>(gate: &'a Mutex<()>, waiting: &AtomicBool) -> MutexGuard<'a, ()> {
        waiting.store(true, Ordering::SeqCst);
        let g = gate.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.store(false, Ordering::SeqCst);
        g
    }

    fn put_back(at: &Path, aside: &Path) {
        if std::fs::symlink_metadata(at).is_ok_and(|m| m.is_symlink()) {
            let _ = std::fs::remove_file(at);
        }
        if aside.exists() {
            let _ = std::fs::rename(aside, at);
        }
    }

    /// Nothing moves while the guard is held. A swapper waiting for the
    /// gate takes it first.
    fn hold(&self) -> MutexGuard<'_, ()> {
        while self.waiting.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The real folder (at its name, or aside), with nothing moving.
    fn real(&self) -> PathBuf {
        if std::fs::symlink_metadata(&self.at).is_ok_and(|m| m.is_dir()) {
            self.at.clone()
        } else {
            self.aside.clone()
        }
    }
}

impl Drop for Swapper {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        Self::put_back(&self.at, &self.aside);
    }
}

/// Every file, folder and link under `dir` with its bytes, no link followed.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        for e in std::fs::read_dir(&at).unwrap().flatten() {
            let p = e.path();
            let m = std::fs::symlink_metadata(&p).unwrap();
            let rel = p.strip_prefix(dir).unwrap().to_path_buf();
            if m.is_dir() {
                out.push((rel, Vec::new()));
                todo.push(p);
            } else if m.is_symlink() {
                out.push((
                    rel,
                    std::fs::read_link(&p)
                        .unwrap()
                        .into_os_string()
                        .into_encoded_bytes(),
                ));
            } else {
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// A project `proj` and a folder `outside` beside it.
struct Case {
    _tmp: tempfile::TempDir,
    proj: PathBuf,
    outside: PathBuf,
}

impl Case {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("proj");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        Self {
            _tmp: tmp,
            proj,
            outside,
        }
    }

    /// A trash beside the project and the folder outside.
    fn bin(&self) -> od_fs::trash::FolderBin {
        od_fs::trash::FolderBin::new(self._tmp.path().join("trash"))
    }

    fn root(&self) -> ProjectRoot {
        ProjectRoot {
            dir: self.proj.clone(),
            imported: false,
        }
    }

    /// Runs `set_up` (nothing moving: it is given the real swapped folder)
    /// then `call` until [`BUDGET`] is spent or the outside changed; after
    /// each success `done` (nothing moving, given the real folder) says
    /// whether the call did its work in the project. Asserts the outside
    /// is as it was, that the call succeeds and does its work with nothing
    /// moving (once, first: how many calls meet no swap depends on the
    /// machine's load), and that each success in the race did its work.
    fn race(
        &self,
        swap: &str,
        mut set_up: impl FnMut(&Path),
        mut call: impl FnMut() -> bool,
        mut done: impl FnMut(&Path) -> bool,
    ) {
        let before = snapshot(&self.outside);
        let real = self.proj.join(swap);
        set_up(&real);
        assert!(call(), "the call failed with nothing moving");
        assert!(
            done(&real),
            "the call did not do its work with nothing moving"
        );
        let swapper = Swapper::start(&self.proj, swap, &self.outside);
        let start = Instant::now();
        let (mut tries, mut oks, mut undone) = (0u32, 0u32, 0u32);
        let mut changed = false;
        while start.elapsed() < BUDGET && !changed {
            {
                let _g = swapper.hold();
                set_up(&swapper.real());
            }
            let ok = call();
            tries += 1;
            let _g = swapper.hold();
            if ok {
                oks += 1;
                if !done(&swapper.real()) {
                    undone += 1;
                }
            }
            changed = snapshot(&self.outside) != before;
        }
        drop(swapper);
        let after = snapshot(&self.outside);
        let names = |s: &[(PathBuf, Vec<u8>)]| {
            s.iter()
                .map(|(p, b)| format!("{} ({} bytes)", p.display(), b.len()))
                .collect::<Vec<_>>()
        };
        assert!(
            after == before,
            "changed the folder outside the project after {tries} tries, {:?}: {:?} -> {:?}",
            start.elapsed(),
            names(&before),
            names(&after)
        );
        assert_eq!(
            undone, 0,
            "{undone} of {oks} successes in {tries} tries did not do their work"
        );
    }
}

fn fill(dir: &Path, files: usize) {
    std::fs::create_dir_all(dir).unwrap();
    for i in 0..files {
        std::fs::write(dir.join(format!("f{i}.txt")), b"y").unwrap();
    }
}

#[test]
fn a_folder_swapped_for_a_link_mid_delete_spares_what_it_points_to() {
    let case = Case::new();
    std::fs::create_dir_all(case.proj.join("home")).unwrap();
    fill(&case.outside.join("Documents"), 1);
    let root = case.root();
    case.race(
        "home",
        |home| fill(&home.join("Documents"), 500),
        || files::delete_folder(&root, "home/Documents", Removal::Permanent).is_ok(),
        |home| !home.join("Documents").exists(),
    );
}

#[test]
fn a_deeper_folder_swapped_for_a_link_mid_delete_spares_what_it_points_to() {
    let case = Case::new();
    std::fs::create_dir_all(case.proj.join("a/home")).unwrap();
    fill(&case.outside.join("Documents"), 1);
    let root = case.root();
    case.race(
        "a/home",
        |home| fill(&home.join("Documents"), 500),
        || files::delete_folder(&root, "a/home/Documents", Removal::Permanent).is_ok(),
        |home| !home.join("Documents").exists(),
    );
}

#[test]
fn a_folder_swapped_for_a_link_mid_file_delete_spares_what_it_points_to() {
    let case = Case::new();
    std::fs::create_dir_all(case.proj.join("home")).unwrap();
    std::fs::write(case.outside.join("f.txt"), b"theirs").unwrap();
    std::fs::write(case.outside.join("f.txt.artifact.json"), b"{}").unwrap();
    let root = case.root();
    case.race(
        "home",
        |home| {
            std::fs::write(home.join("f.txt"), b"ours").unwrap();
            std::fs::write(home.join("f.txt.artifact.json"), b"{}").unwrap();
        },
        || files::delete_file(&root, "home/f.txt", Removal::Permanent).is_ok(),
        |home| !home.join("f.txt").exists(),
    );
}

#[test]
fn a_folder_swapped_for_a_link_mid_trash_sends_nothing_outside_to_it() {
    let case = Case::new();
    std::fs::create_dir_all(case.proj.join("home")).unwrap();
    fill(&case.outside.join("Documents"), 1);
    let root = case.root();
    let bin = case.bin();
    case.race(
        "home",
        |home| fill(&home.join("Documents"), 5),
        || files::delete_folder(&root, "home/Documents", Removal::Trash(&bin)).is_ok(),
        |home| !home.join("Documents").exists(),
    );
}

#[test]
fn a_folder_swapped_for_a_link_mid_file_trash_sends_nothing_outside_to_it() {
    let case = Case::new();
    std::fs::create_dir_all(case.proj.join("home")).unwrap();
    std::fs::write(case.outside.join("f.txt"), b"theirs").unwrap();
    std::fs::write(case.outside.join("f.txt.artifact.json"), b"{}").unwrap();
    let root = case.root();
    let bin = case.bin();
    case.race(
        "home",
        |home| {
            std::fs::write(home.join("f.txt"), b"ours").unwrap();
            std::fs::write(home.join("f.txt.artifact.json"), b"{}").unwrap();
        },
        || files::delete_file(&root, "home/f.txt", Removal::Trash(&bin)).is_ok(),
        |home| !home.join("f.txt").exists(),
    );
}

#[test]
fn a_folder_swapped_for_a_link_mid_rename_moves_nothing_from_it() {
    let case = Case::new();
    std::fs::create_dir_all(case.proj.join("home")).unwrap();
    std::fs::write(case.outside.join("f.txt"), b"theirs").unwrap();
    std::fs::write(case.outside.join("f.txt.artifact.json"), b"{}").unwrap();
    let root = case.root();
    let proj = case.proj.clone();
    case.race(
        "home",
        |home| {
            let _ = std::fs::remove_file(proj.join("g.txt"));
            let _ = std::fs::remove_file(proj.join("g.txt.artifact.json"));
            std::fs::write(home.join("f.txt"), b"ours").unwrap();
            std::fs::write(home.join("f.txt.artifact.json"), b"{}").unwrap();
        },
        || files::rename_file(&root, "home/f.txt", "g.txt").is_ok(),
        |home| {
            !home.join("f.txt").exists() && std::fs::read(proj.join("g.txt")).unwrap() == b"ours"
        },
    );
}

#[test]
fn a_folder_swapped_for_a_link_mid_move_moves_nothing_from_it() {
    let case = Case::new();
    std::fs::create_dir_all(case.proj.join("home")).unwrap();
    fill(&case.outside.join("Documents"), 1);
    let root = case.root();
    let proj = case.proj.clone();
    case.race(
        "home",
        |home| {
            let _ = std::fs::remove_dir_all(proj.join("moved"));
            fill(&home.join("Documents"), 200);
        },
        || files::move_folder(&root, "home/Documents", "moved").is_ok(),
        |home| !home.join("Documents").exists() && proj.join("moved/f199.txt").is_file(),
    );
}

#[test]
fn a_folder_swapped_for_a_link_mid_write_writes_nothing_in_it() {
    let case = Case::new();
    std::fs::create_dir_all(case.proj.join("home")).unwrap();
    let root = case.root();
    case.race(
        "home",
        |home| {
            let _ = std::fs::remove_dir_all(home.join("sub"));
        },
        || files::write_file(&root, "home/sub/new.html", b"<p>", true, None).is_ok(),
        |home| std::fs::read(home.join("sub/new.html")).is_ok_and(|b| b == b"<p>"),
    );
}

#[test]
fn a_folder_swapped_for_a_link_mid_upload_writes_nothing_in_it() {
    let case = Case::new();
    std::fs::create_dir_all(case.proj.join("home")).unwrap();
    let root = case.root();
    case.race(
        "home",
        |home| {
            let _ = std::fs::remove_dir_all(home.join("up"));
        },
        || files::upload_file(&root, Some("home/up"), "a.png", b"png").is_ok(),
        |home| std::fs::read(home.join("up/a.png")).is_ok_and(|b| b == b"png"),
    );
}

/// The history folder of `name`, under `.file-versions`.
fn history_name(name: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(name.as_bytes()))[..24].to_owned()
}

#[test]
fn a_history_root_swapped_for_a_link_mid_close_spares_what_it_points_to() {
    let case = Case::new();
    let hash = history_name("notes.md");
    std::fs::create_dir_all(case.proj.join(versions::VERSION_ROOT)).unwrap();
    fill(&case.outside.join(&hash), 1);
    let proj = case.proj.clone();
    // A history root that is a link at the check is left alone, `Ok`: so
    // a success says nothing; count the histories that went instead.
    let removed = std::cell::Cell::new(0u32);
    case.race(
        versions::VERSION_ROOT,
        |root| {
            if !root.join(&hash).exists() {
                removed.set(removed.get() + 1);
            }
            fill(&root.join(&hash), 200);
        },
        || versions::mark_deleted(&proj, "notes.md").is_ok(),
        |_| true,
    );
    assert!(removed.get() > 1, "no history went");
}

#[test]
fn a_history_root_swapped_for_a_link_mid_save_writes_nothing_in_it() {
    let case = Case::new();
    let hash = history_name("page.html");
    std::fs::create_dir_all(case.proj.join(versions::VERSION_ROOT)).unwrap();
    let proj = case.proj.clone();
    let saved = std::cell::Cell::new(0usize);
    case.race(
        versions::VERSION_ROOT,
        |_| {},
        || {
            let ok =
                versions::create_version(&proj, "page.html", "<p>", Default::default()).is_ok();
            saved.set(saved.get() + usize::from(ok));
            ok
        },
        // A save whose manifest is refused (the swap landed between the
        // snapshot and the manifest) leaves its snapshot, as a crash there
        // does: at least one snapshot per success.
        // A save while the root was away makes a new one (as it would
        // have before): count in both, never through the link.
        |_| {
            let snapshots = |root: &str| {
                let dir = proj.join(root).join(&hash);
                if !std::fs::symlink_metadata(proj.join(root)).is_ok_and(|m| m.is_dir()) {
                    return 0;
                }
                std::fs::read_dir(dir).map_or(0, |d| {
                    d.filter(|e| e.as_ref().is_ok_and(|e| e.file_name() != "manifest.json"))
                        .count()
                })
            };
            let root = versions::VERSION_ROOT;
            snapshots(root) + snapshots(&format!("{root}.aside")) >= saved.get()
        },
    );
}

/// A store over `case.proj` (a project opened from that folder) with one
/// turn that changed `home/a.css` from `before` to `after`, `home/b.css`
/// added. Returns the store and the run id.
fn turn_over(case: &Case) -> (crate::store::Store, String) {
    use od_contracts::{CreateConversationRequest, CreateProjectRequest, ProjectMetadata};
    let store =
        crate::store::Store::open(crate::data_dir::DataDir::new(case._tmp.path().join("data")))
            .unwrap();
    let (project, _) = store
        .create_project(CreateProjectRequest {
            name: "p".into(),
            metadata: Some(ProjectMetadata {
                base_dir: Some(case.proj.to_string_lossy().into_owned()),
                ..ProjectMetadata::default()
            }),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    let conversation = store
        .create_conversation(&project.id, CreateConversationRequest::default())
        .unwrap()
        .id;
    store
        .begin_turn(&crate::NewTurn {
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
    std::fs::create_dir_all(case.proj.join("home")).unwrap();
    std::fs::write(case.proj.join("home/a.css"), b"before").unwrap();
    store.begin_checkpoint(&project.id, "run");
    std::fs::write(case.proj.join("home/a.css"), b"after").unwrap();
    std::fs::write(case.proj.join("home/b.css"), b"added").unwrap();
    store.end_checkpoint(&project.id, "run");
    (store, "run".to_owned())
}

/// The project's checkpoint store, `<data>/checkpoints/<id>` (#565), as
/// a path from the project folder (the swap names it so).
fn store_rel(case: &Case, store: &crate::store::Store) -> String {
    let id = store.list_projects().unwrap().remove(0).id;
    let rel = format!("../data/checkpoints/{id}");
    assert!(case.proj.join(&rel).is_dir());
    rel
}

/// The turn as it ended, again: its files, and its record back to `done`.
fn redo_by_hand(store_dir: &Path, home: &Path) {
    std::fs::write(home.join("a.css"), b"after").unwrap();
    std::fs::write(home.join("b.css"), b"added").unwrap();
    let rec = store_dir.join("turns/run.json");
    if let Ok(text) = std::fs::read_to_string(&rec) {
        let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
        v["state"] = "done".into();
        std::fs::write(&rec, v.to_string()).unwrap();
    }
}

/// #525: the folder a turn's files sit in is swapped for a link while
/// the turn is undone: nothing outside is written or trashed.
#[test]
fn a_folder_swapped_for_a_link_mid_undo_writes_nothing_in_it() {
    let case = Case::new();
    std::fs::write(case.outside.join("a.css"), b"after").unwrap();
    std::fs::write(case.outside.join("b.css"), b"added").unwrap();
    let (store, run) = turn_over(&case);
    let store_dir = case.proj.join(store_rel(&case, &store));
    case.race(
        "home",
        |home| redo_by_hand(&store_dir, home),
        || {
            store
                .undo_turn(&run, None)
                .is_ok_and(|cp| cp.skipped.is_empty())
        },
        |home| {
            std::fs::read(home.join("a.css")).is_ok_and(|b| b == b"before")
                && !home.join("b.css").exists()
        },
    );
}

/// #525: the project's checkpoint store (`<data>/checkpoints/<id>` since
/// #565) is swapped for a link while the turn is undone: nothing is
/// written in it, and no saved bytes are read through it.
#[test]
fn the_checkpoint_folder_swapped_for_a_link_mid_undo_writes_nothing_in_it() {
    let case = Case::new();
    let (store, run) = turn_over(&case);
    let proj = case.proj.clone();
    let rel = store_rel(&case, &store);
    // What a link would show: a record of the same turn, bytes to restore.
    let real = proj.join(&rel);
    let copy = |from: &Path, to: &Path| {
        for dir in ["turns", "objects"] {
            std::fs::create_dir_all(to.join(dir)).unwrap();
            for e in std::fs::read_dir(from.join(dir)).unwrap().flatten() {
                std::fs::copy(e.path(), to.join(dir).join(e.file_name())).unwrap();
            }
        }
    };
    copy(&real, &case.outside);
    case.race(
        &rel,
        |real| {
            redo_by_hand(real, &proj.join("home"));
            let rec = real.join("turns/run.json");
            let mut v: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&rec).unwrap()).unwrap();
            v["state"] = "done".into();
            std::fs::write(&rec, v.to_string()).unwrap();
        },
        || {
            store
                .undo_turn(&run, None)
                .is_ok_and(|cp| cp.skipped.is_empty())
        },
        |_| {
            std::fs::read(proj.join("home/a.css")).is_ok_and(|b| b == b"before")
                && !proj.join("home/b.css").exists()
        },
    );
}

/// #602 (I4): the folder a keep writes in is swapped for a link while the
/// project is put at a point: nothing outside is written or trashed. Each
/// try starts from the turn's end again, the baseline with it.
#[test]
fn a_folder_swapped_for_a_link_mid_keep_writes_nothing_in_it() {
    let case = Case::new();
    std::fs::write(case.outside.join("a.css"), b"after").unwrap();
    std::fs::write(case.outside.join("b.css"), b"added").unwrap();
    let (store, run) = turn_over(&case);
    let baseline = case
        .proj
        .join(store_rel(&case, &store))
        .join("baseline.json");
    let last = std::fs::read(&baseline).unwrap();
    let point = crate::Point {
        run_id: run.clone(),
        side: crate::PointSide::Before,
    };
    case.race(
        "home",
        |home| {
            std::fs::write(home.join("a.css"), b"after").unwrap();
            std::fs::write(home.join("b.css"), b"added").unwrap();
            std::fs::write(&baseline, &last).unwrap();
        },
        || {
            store
                .keep_point(&run, &point, None)
                .is_ok_and(|cp| cp.skipped.is_empty())
        },
        |home| {
            std::fs::read(home.join("a.css")).is_ok_and(|b| b == b"before")
                && !home.join("b.css").exists()
        },
    );
}
