//! Model-based property of the crash-safe writes of `od_fs::user_store`:
//! a random run of `put_copy`, `put_tree`, `remove` and `restore` over a
//! few entries (one of them the user's own link to a folder outside the
//! root), each run whole, failed at a random step, or stopped there (the
//! app quitting), then `recover` as at the next start. After each one:
//!
//! - every entry, and every copy kept in `.previous`, is the one before
//!   the operation or the one after it, whole (run whole or failed: the
//!   one its result says);
//! - the folder outside the root keeps every byte;
//! - nothing hidden is left in the root but `.previous`, and a second
//!   `recover` finds nothing.
//!
//! `PROPTEST_CASES` cases (64 by default); `OD_PROP_STATS=1` prints how
//! often each (operation, cut, result) came up.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_fs::nofollow::{ReadFile, Tree};
use od_fs::user_store::{PutStep, Step, UserRoot};
use proptest::prelude::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The payload of the panic a step hook quits with: kept quiet.
struct Quit;

/// What a path under an entry is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Dir,
    File(Vec<u8>),
    Link(PathBuf),
}

/// An entry by what it holds (`""` itself when it is a link).
type Entry = BTreeMap<PathBuf, Node>;

/// The visible entries of the root and the copies kept in `.previous`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct State {
    entries: BTreeMap<String, Entry>,
    previous: BTreeMap<String, Entry>,
}

const NAMES: [&str; 4] = ["a", "b", "c", "d"];

#[derive(Debug, Clone)]
enum Op {
    /// A tree written through `put_copy` (`SKILL.md` last).
    PutCopy {
        name: usize,
        files: Files,
        keep: bool,
    },
    /// A `put_copy` whose write fails half way (`SKILL.md` is also a
    /// folder): refused, nothing of it left, not even hidden.
    PutBroken {
        name: usize,
        files: Files,
        keep: bool,
    },
    /// A tree built by the caller through `put_tree`.
    PutTree {
        name: usize,
        files: Files,
        keep: bool,
    },
    Remove {
        name: usize,
    },
    /// From `.previous/<name>`: an entry that has one when there is one.
    Restore {
        name: usize,
    },
}

/// How an operation is cut: not, its `k`-th step failing, or the app
/// quitting before it.
#[derive(Debug, Clone, Copy)]
enum Cut {
    Whole,
    Fail(usize),
    Quit(usize),
}

type Files = Vec<(PathBuf, Vec<u8>)>;

fn files() -> impl Strategy<Value = Files> {
    let path = prop::sample::select(vec![
        "notes.txt",
        "assets/a.css",
        "assets/deep/b.js",
        "scripts/run.sh",
    ]);
    (
        prop::collection::vec(any::<u8>(), 0..48),
        prop::collection::btree_map(path, prop::collection::vec(any::<u8>(), 0..48), 0..4),
    )
        .prop_map(|(skill, more)| {
            let mut out = vec![(PathBuf::from("SKILL.md"), skill)];
            out.extend(more.into_iter().map(|(p, b)| (PathBuf::from(p), b)));
            out
        })
}

/// Mostly a put that keeps the entry it replaces, as an install does.
fn keep() -> impl Strategy<Value = bool> {
    prop::bool::weighted(0.75)
}

fn op() -> impl Strategy<Value = Op> {
    let name = 0..NAMES.len();
    prop_oneof![
        3 => (name.clone(), files(), keep())
            .prop_map(|(name, files, keep)| Op::PutCopy { name, files, keep }),
        1 => (name.clone(), files(), any::<bool>())
            .prop_map(|(name, files, keep)| Op::PutBroken { name, files, keep }),
        2 => (name.clone(), files(), keep())
            .prop_map(|(name, files, keep)| Op::PutTree { name, files, keep }),
        2 => name.clone().prop_map(|name| Op::Remove { name }),
        3 => name.prop_map(|name| Op::Restore { name }),
    ]
}

fn cut() -> impl Strategy<Value = Cut> {
    prop_oneof![
        2 => Just(Cut::Whole),
        // A step failing past `Keep` is the put done: logged, left for recover.
        2 => (1..=5_usize).prop_map(Cut::Fail),
        3 => (1..=8_usize).prop_map(Cut::Quit),
    ]
}

/// The folders of `files`, each before what it holds.
fn dirs_of(files: &Files) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = files
        .iter()
        .flat_map(|(p, _)| p.ancestors().skip(1).map(Path::to_path_buf))
        .filter(|d| !d.as_os_str().is_empty())
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

/// The entry `files` make.
fn entry_of(files: &Files) -> Entry {
    let mut e: Entry = dirs_of(files).into_iter().map(|d| (d, Node::Dir)).collect();
    e.extend(
        files
            .iter()
            .map(|(p, b)| (p.clone(), Node::File(b.clone()))),
    );
    e
}

/// What is at `at`: a link as a link, a folder by what it holds.
fn read_entry(at: &Path) -> Entry {
    let mut out = Entry::new();
    if std::fs::symlink_metadata(at).unwrap().is_symlink() {
        out.insert(PathBuf::new(), Node::Link(std::fs::read_link(at).unwrap()));
        return out;
    }
    let mut todo = vec![at.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            let m = std::fs::symlink_metadata(&p).unwrap();
            let rel = p.strip_prefix(at).unwrap().to_path_buf();
            let node = if m.is_symlink() {
                Node::Link(std::fs::read_link(&p).unwrap())
            } else if m.is_dir() {
                todo.push(p);
                Node::Dir
            } else {
                Node::File(std::fs::read(&p).unwrap())
            };
            out.insert(rel, node);
        }
    }
    out
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The root as it is, and what hidden names it holds but `.previous`.
fn on_disk(root: &Path) -> (State, Vec<String>) {
    let mut state = State::default();
    let mut hidden = Vec::new();
    for name in names_in(root) {
        if name == ".previous" {
            continue;
        }
        if name.starts_with('.') {
            hidden.push(name);
        } else {
            state
                .entries
                .insert(name.clone(), read_entry(&root.join(&name)));
        }
    }
    for name in names_in(&root.join(".previous")) {
        state.previous.insert(
            name.clone(),
            read_entry(&root.join(".previous").join(&name)),
        );
    }
    (state, hidden)
}

/// A hook over the `k`-th call of a step hook: fails it, or quits.
fn at_step<S: std::fmt::Debug>(
    cut: Cut,
    calls: &mut usize,
) -> impl FnMut(S) -> std::io::Result<()> + '_ {
    move |step| {
        *calls += 1;
        match cut {
            Cut::Quit(k) if k == *calls => std::panic::panic_any(Quit),
            Cut::Fail(k) if k == *calls => Err(std::io::Error::other(format!("{step:?} failed"))),
            _ => Ok(()),
        }
    }
}

/// Runs `op` on `root` cut by `cut`: its name, the state it leads to when
/// it can run (`None`: it is refused), and its result (`None`: quit).
fn run(
    root: &UserRoot,
    before: &State,
    op: &Op,
    cut: Cut,
) -> (String, Option<State>, Option<Result<(), String>>) {
    let mut after = before.clone();
    let (name, valid) = match op {
        Op::PutCopy { name, files, keep } | Op::PutTree { name, files, keep } => {
            let n = NAMES[*name].to_owned();
            let old = after.entries.insert(n.clone(), entry_of(files));
            if let (true, Some(old)) = (*keep, old) {
                after.previous.insert(n.clone(), old);
            }
            (n, true)
        }
        Op::Remove { name } => {
            let n = NAMES[*name].to_owned();
            let valid = after.entries.remove(&n).is_some();
            (n, valid)
        }
        Op::PutBroken { name, .. } => (NAMES[*name].to_owned(), false),
        Op::Restore { name } => {
            // Mostly one that has a copy kept, so the swap runs.
            let n = if before.previous.contains_key(NAMES[*name]) {
                NAMES[*name].to_owned()
            } else {
                before
                    .previous
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| NAMES[*name].to_owned())
            };
            let valid = match after.previous.remove(&n) {
                Some(kept) => {
                    if let Some(old) = after.entries.insert(n.clone(), kept) {
                        after.previous.insert(n.clone(), old);
                    }
                    true
                }
                None => false,
            };
            (n, valid)
        }
    };
    let mut calls = 0;
    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // The lock is taken in here: held past the quit, recover would wait on it.
        let g = root.lock();
        let rel = Path::new(&name);
        let keep = Path::new(".previous").join(&name);
        match op {
            Op::PutCopy { files, keep: k, .. } | Op::PutBroken { files, keep: k, .. } => {
                let mut files = files.clone();
                if matches!(op, Op::PutBroken { .. }) {
                    files.push((PathBuf::from("SKILL.md/x"), b"x".to_vec()));
                }
                let files = &files;
                let tree = Tree {
                    dirs: dirs_of(files),
                    files: files
                        .iter()
                        .map(|(p, b)| {
                            let f = ReadFile {
                                bytes: b.clone(),
                                mode: 0o644,
                            };
                            (p.clone(), f)
                        })
                        .collect(),
                };
                let last = Path::new("SKILL.md");
                g.put_copy_steps(
                    rel,
                    k.then_some(keep.as_path()),
                    &tree,
                    Some(last),
                    at_step::<PutStep>(cut, &mut calls),
                )
            }
            Op::PutTree { files, keep: k, .. } => {
                let build = |at: &Path| -> std::io::Result<()> {
                    std::fs::create_dir(at)?;
                    for d in dirs_of(files) {
                        std::fs::create_dir(at.join(d))?;
                    }
                    for (p, b) in files {
                        std::fs::write(at.join(p), b)?;
                    }
                    Ok(())
                };
                g.put_tree_steps(
                    rel,
                    k.then_some(keep.as_path()),
                    build,
                    at_step::<PutStep>(cut, &mut calls),
                )
            }
            // A remove's hook is called after each step: an error stops it
            // there, as quitting would (there is no undo to fail into).
            Op::Remove { .. } => g.remove_steps(rel, at_step::<Step>(cut, &mut calls)),
            Op::Restore { .. } => g.restore_steps(rel, &keep, at_step::<PutStep>(cut, &mut calls)),
        }
        .map_err(|e| e.to_string())
    }));
    (name, valid.then_some(after), done.ok())
}

fn kind(op: &Op) -> &'static str {
    match op {
        Op::PutCopy { .. } => "put_copy",
        Op::PutBroken { .. } => "put_copy broken",
        Op::PutTree { .. } => "put_tree",
        Op::Remove { .. } => "remove",
        Op::Restore { .. } => "restore",
    }
}

/// How often each (operation, cut, outcome) came up, over every case.
static SEEN: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

/// A root of `a` and `b` (folders, each with a link out), `c` (the user's
/// link to the folder outside), `.previous` holding a copy of `a` and of `b`, and the
/// folder `outside` beside the root.
fn setup(tmp: &Path) -> (UserRoot, PathBuf) {
    use std::os::unix::fs::symlink;
    let outside = tmp.join("outside");
    std::fs::create_dir_all(outside.join("deep")).unwrap();
    std::fs::write(outside.join("SKILL.md"), "outside").unwrap();
    std::fs::write(outside.join("deep/keep.txt"), "keep").unwrap();
    let path = tmp.join("root");
    for e in ["a", "b", ".previous/a", ".previous/b"] {
        std::fs::create_dir_all(path.join(e).join("assets")).unwrap();
        std::fs::write(path.join(e).join("SKILL.md"), e).unwrap();
        std::fs::write(path.join(e).join("assets/x.css"), format!("{e} css")).unwrap();
        symlink(&outside, path.join(e).join("out")).unwrap();
    }
    symlink(&outside, path.join("c")).unwrap();
    (UserRoot::open(&path, 1 << 20), outside)
}

fn check(ops: &[(Op, Cut)]) -> Result<(), TestCaseError> {
    let tmp = tempfile::tempdir().unwrap();
    let (root, outside) = setup(tmp.path());
    let outside_before = read_entry(&outside);
    let (mut model, hidden) = on_disk(root.path());
    prop_assert!(hidden.is_empty());
    for (i, (op, cut)) in ops.iter().enumerate() {
        let (name, after, done) = run(&root, &model, op, *cut);
        // Run whole and refused (a write that failed too): nothing of it
        // left for recover, not even hidden.
        if matches!(cut, Cut::Whole) && after.is_none() {
            let (now, hidden) = on_disk(root.path());
            prop_assert_eq!(&now, &model, "{:?} refused, yet changed", op);
            prop_assert_eq!(
                hidden,
                Vec::<String>::new(),
                "{:?} refused, left hidden",
                op
            );
        }
        root.recover().unwrap();
        let (now, hidden) = on_disk(root.path());
        let at = format!("step {i}: {op:?} on {name}, {cut:?} -> {done:?}");
        let outcome = match (&after, &done) {
            // Refused: nothing changed, whatever the cut.
            (None, Some(Err(_))) | (None, None) => {
                prop_assert_eq!(&now, &model, "{}: refused, yet changed", at);
                "refused"
            }
            (None, Some(Ok(()))) => {
                return Err(TestCaseError::fail(format!("{at}: should be refused")));
            }
            (Some(after), Some(Ok(()))) => {
                prop_assert_eq!(&now, after, "{}: done, not the state after", at);
                "done"
            }
            (Some(_), Some(Err(_))) if matches!(cut, Cut::Whole) => {
                return Err(TestCaseError::fail(format!("{at}: a whole run failed")));
            }
            (Some(after), Some(Err(_))) => {
                // A remove stopped by its hook is the app stopped there.
                if matches!(op, Op::Remove { .. }) && (now == *after) {
                    "stopped after"
                } else {
                    prop_assert_eq!(&now, &model, "{}: failed, not put back", at);
                    "failed, put back"
                }
            }
            (Some(after), None) => {
                prop_assert!(
                    now == model || now == *after,
                    "{}: quit, then recovered to neither\n  now {:?}\n  before {:?}\n  after {:?}",
                    at,
                    now,
                    model,
                    after
                );
                if now == model {
                    "quit, before"
                } else {
                    "quit, after"
                }
            }
        };
        prop_assert_eq!(hidden, Vec::<String>::new(), "{}: left hidden", at);
        prop_assert_eq!(root.recover().unwrap(), 0, "{}: a second recover", at);
        prop_assert_eq!(
            &read_entry(&outside),
            &outside_before,
            "{}: outside changed",
            at
        );
        *SEEN
            .lock()
            .unwrap()
            .entry(format!("{} {} {}", kind(op), cut_kind(*cut), outcome))
            .or_default() += 1;
        model = now;
    }
    Ok(())
}

fn cut_kind(cut: Cut) -> &'static str {
    match cut {
        Cut::Whole => "whole",
        Cut::Fail(_) => "fail",
        Cut::Quit(_) => "quit",
    }
}

/// Keeps the quits of a step hook quiet; any other panic (a failed
/// assertion) goes to the hook there before.
fn quiet_quits() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if info.payload().downcast_ref::<Quit>().is_none() {
            before(info);
        }
    }));
}

#[test]
fn any_run_of_puts_removes_and_restores_cut_anywhere_leaves_each_entry_whole() {
    quiet_quits();
    let config = od_testkit::config_cases(64);
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let result = runner.run(&prop::collection::vec((op(), cut()), 1..16), |ops| {
        check(&ops)
    });
    if std::env::var_os("OD_PROP_STATS").is_some() {
        for (k, n) in SEEN.lock().unwrap().iter() {
            println!("{n:>5}  {k}");
        }
    }
    if let Err(e) = result {
        panic!("{e}");
    }
}
