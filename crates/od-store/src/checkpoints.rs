//! Per-turn project checkpoints (#525): "Undo this turn" and Redo for
//! every file one agent turn added, changed or deleted, binary files too.
//!
//! Layout: `<project>/.checkpoints/` (a reserved folder: never listed,
//! copied by Duplicate, shipped in a ZIP or written through the file API):
//! - `objects/<sha256>`: file bytes by content, shared by every turn.
//! - `turns/<run id>.json`: one turn's record ([`Record`]).
//! - `baseline.json`: the last manifest taken (path, stat, digest), so a
//!   turn's start reads only the files changed since ([`Baseline`]).
//!
//! When a run starts ([`Store::begin_checkpoint`]) the project's files are
//! stamped (size, mtime, ctime, inode) and each one not stamped alike in
//! the baseline (or changed too close to when the baseline was taken: a
//! file system with coarse times) is read once, its bytes kept under their
//! digest, opened from the project folder by folder with no link followed
//! ([`open_in`]). A turn's start never fails its run: past [`BUDGET`], past
//! [`MAX_CHECKPOINT_BYTES`] or [`MAX_FILES`], or on any error, the turn has
//! no checkpoint and goes on (out of time, what it read stays the baseline
//! for the next turn). When it ends ([`Store::end_checkpoint`]) the
//! tree is read again, and the difference is the turn's changes, with the
//! bytes before and after kept: an undo or redo then needs nothing that is
//! not saved yet.
//!
//! What the app itself writes in a project while a turn goes (an upload, a
//! Save, a restore, a rename, a delete) is noted by the file functions
//! ([`note_app_write`]): such a file is never undone, it is listed as
//! written by the app. What the turn's own agent asks of the daemon with
//! its tool token (`od files write`, MCP `write_file`, a media tool) is the
//! turn's ([`as_agent`]). Two runs of one project at once cannot be
//! told apart: such a turn is `overlapped`, and is never undone.
//!
//! Undo ([`Store::undo_turn`]) writes over a file only while it holds the
//! turn's bytes after (read again right before its rename,
//! [`files::write_file_exact_if`]), makes a file the turn deleted only
//! where nothing is ([`files::create_file_exact`]), and sends a file the
//! turn added to the trash only while it holds what the turn left. Any
//! other file is skipped and listed. Every saved blob is read with no link
//! followed and hashed again: one changed on disk is never restored. Each
//! step is whole on its own, and the bytes of both sides are saved before
//! the first one, so an undo cut short loses nothing: Undo again finishes
//! it (a file already as before counts as done).

use crate::comment_pages::{Around, SlideFollow, history_current};
use crate::error::{Result, StoreError};
use crate::files::{self, Over, ProjectRoot, Removal};
use crate::paths::{as_on_disk, is_html_name, is_ignored_dir_name, is_safe_id, name_key};
use crate::store::{Store, record_or_put_back, utf8};
use crate::versions::{self, NewVersion};
use od_contracts::{
    ChangeKind, CheckpointChange, CheckpointState, PromptSource, SkipReason, SkippedFile,
    TurnCheckpoint, VersionSource,
};
use od_fs::at::{Dir, Kind};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The checkpoint folder in a project.
pub const CHECKPOINT_ROOT: &str = ".checkpoints";
const OBJECTS: &str = ".checkpoints/objects";
const TURNS: &str = ".checkpoints/turns";
const BASELINE: &str = ".checkpoints/baseline.json";

/// The most a turn's start may hold its run back: past it the turn has no
/// checkpoint, and the files read so far are saved as the baseline, so the
/// next turn reads only the rest (a large project gets one in a few turns).
pub const BUDGET: Duration = Duration::from_secs(5);
/// The most a turn's end may take before its turn is left with none.
const END_BUDGET: Duration = Duration::from_secs(60);
/// A project's files past this are not checkpointed, and the saved bytes
/// of the turns kept stay under it (as `MAX_HISTORY_COPY_BYTES`).
pub const MAX_CHECKPOINT_BYTES: u64 = 512 * 1024 * 1024;
/// Turns kept per project; older ones go first.
pub const MAX_TURNS_KEPT: usize = 20;
/// A project with more files is not checkpointed (as `turn_files`).
pub const MAX_FILES: usize = 20_000;
/// Folder levels below the project walked (as `turn_files`).
pub const MAX_DEPTH: usize = 12;
/// A stamp is trusted only for a file changed this long before the
/// baseline was taken: a disk with coarse times (exFAT: 2 s) shows a file
/// written again in the same tick as unchanged.
const RACY_NS: i64 = 2_000_000_000;
/// The most read of one record or baseline.
const MAX_RECORD_BYTES: u64 = 64 * 1024 * 1024;
const CHUNK: usize = 1024 * 1024;
const ARTIFACT_SUFFIX: &str = ".artifact.json";

/// What a file's stat says, to tell it unchanged without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stamp {
    size: u64,
    mtime_ns: i64,
    #[serde(default)]
    ctime_ns: i64,
    #[serde(default)]
    ino: u64,
}

impl Stamp {
    fn of(meta: &fs::Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                size: meta.len(),
                mtime_ns: meta
                    .mtime()
                    .saturating_mul(1_000_000_000)
                    .saturating_add(meta.mtime_nsec()),
                ctime_ns: meta
                    .ctime()
                    .saturating_mul(1_000_000_000)
                    .saturating_add(meta.ctime_nsec()),
                ino: meta.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX));
            Self {
                size: meta.len(),
                mtime_ns,
                ctime_ns: 0,
                ino: 0,
            }
        }
    }
}

/// One file of a manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    path: String,
    stamp: Stamp,
    digest: String,
}

/// The project's files at one moment, and when that moment began.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Baseline {
    taken_at_ns: i64,
    files: Vec<Entry>,
}

/// One file a turn changed, with the digest of its bytes on each side
/// (`None`: no file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Change {
    path: String,
    #[serde(default)]
    before: Option<String>,
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    app_written: bool,
}

impl Change {
    fn kind(&self) -> ChangeKind {
        match (&self.before, &self.after) {
            (None, _) => ChangeKind::Added,
            (Some(_), None) => ChangeKind::Deleted,
            (Some(_), Some(_)) => ChangeKind::Modified,
        }
    }
}

/// `turns/<run id>.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    run_id: String,
    project_id: String,
    started_at: i64,
    #[serde(default)]
    ended_at: Option<i64>,
    state: CheckpointState,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    overlapped: bool,
    /// The manifest at the start, while the turn goes.
    #[serde(default)]
    start: Option<Baseline>,
    #[serde(default)]
    changes: Vec<Change>,
    #[serde(default)]
    undone: Vec<String>,
    #[serde(default)]
    skipped: Vec<SkippedFile>,
}

impl Record {
    fn shown(&self) -> TurnCheckpoint {
        TurnCheckpoint {
            run_id: self.run_id.clone(),
            project_id: self.project_id.clone(),
            state: self.state,
            reason: self.reason.clone(),
            overlapped: self.overlapped,
            changes: self
                .changes
                .iter()
                .map(|c| CheckpointChange {
                    path: c.path.clone(),
                    kind: c.kind(),
                    app_written: c.app_written,
                })
                .collect(),
            undone: self.undone.clone(),
            skipped: self.skipped.clone(),
        }
    }
}

/// Why a turn has no checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoCheckpoint {
    Slow,
    TooLarge,
    TooMany,
    Error,
}

impl NoCheckpoint {
    fn as_str(self) -> &'static str {
        match self {
            Self::Slow => "slow",
            Self::TooLarge => "too_large",
            Self::TooMany => "too_many",
            Self::Error => "error",
        }
    }
}

// ---------------------------------------------------------------------------
// Turns open now, and what the app wrote during them.

/// A turn whose checkpoint is open: what the app wrote meanwhile.
#[derive(Debug)]
struct OpenTurn {
    run_id: String,
    /// `(name_key of the path, a folder)`.
    app: Vec<(String, bool)>,
    overlapped: bool,
}

type Open = HashMap<PathBuf, Vec<OpenTurn>>;

fn open_turns() -> std::sync::MutexGuard<'static, Open> {
    static OPEN: OnceLock<Mutex<Open>> = OnceLock::new();
    OPEN.get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One lock per project folder: a turn's start, end, undo and redo of one
/// project go one at a time; other projects are not held.
pub(crate) fn project_lock(dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    LOCKS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(dir.to_path_buf())
        .or_default()
        .clone()
}

/// The key a path is noted and compared by: its name key, `/` between
/// folders, no slash around.
fn path_key(rel: &str) -> String {
    name_key(rel.replace('\\', "/").trim_matches('/'))
}

/// Notes that the app writes `rel` (a folder when `folder`: all under it)
/// in the project at `base`: a turn of that project open now never undoes
/// it (#525). Every file function of [`files`] that changes a user's file
/// calls it before it acts; an app folder (a hidden one) is not noted.
pub(crate) fn note_app_write(base: &Path, rel: &str, folder: bool) {
    let key = path_key(rel);
    if key.is_empty() || key.split('/').any(|s| s.starts_with('.')) {
        return;
    }
    let agent = AGENT_RUN.with(|a| a.borrow().clone());
    let mut open = open_turns();
    if let Some(turns) = open.get_mut(base) {
        for turn in turns {
            if agent.as_deref() != Some(turn.run_id.as_str()) {
                turn.app.push((key.clone(), folder));
            }
        }
    }
}

thread_local! {
    /// The run whose agent asked for the writes this thread does now.
    static AGENT_RUN: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f`, the store work of a request run `run`'s agent sent through
/// the daemon with its own tool token (an MCP `write_file`, `od files
/// write`, a media tool's file): what it writes is that turn's, not the
/// app's, so its Undo takes it back (#525). Other turns open in the
/// project still note it as the app's. `None` runs `f` as the app's.
pub fn as_agent<R>(run: Option<&str>, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<String>);
    impl Drop for Reset {
        fn drop(&mut self) {
            let was = self.0.take();
            AGENT_RUN.with(|a| *a.borrow_mut() = was);
        }
    }
    let Some(run) = run else {
        return f();
    };
    let _reset = Reset(AGENT_RUN.with(|a| a.replace(Some(run.to_owned()))));
    f()
}

fn written_by_app(app: &[(String, bool)], path: &str) -> bool {
    let key = path_key(path);
    app.iter().any(|(noted, folder)| {
        *noted == key
            || (*folder
                && key
                    .strip_prefix(noted.as_str())
                    .is_some_and(|rest| rest.starts_with('/')))
    })
}

// ---------------------------------------------------------------------------
// The walk.

/// The files a checkpoint covers: those the file list shows (no hidden
/// entry, no ignored folder such as `node_modules`, no artifact sidecar),
/// no link followed, at most [`MAX_DEPTH`] folders down.
fn walk(root: &Path) -> std::result::Result<Vec<(String, Stamp)>, NoCheckpoint> {
    let mut out = Vec::new();
    walk_in(root, "", 0, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn walk_in(
    dir: &Path,
    rel_dir: &str,
    depth: usize,
    out: &mut Vec<(String, Stamp)>,
) -> std::result::Result<(), NoCheckpoint> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && depth > 0 => return Ok(()),
        Err(_) => return Err(NoCheckpoint::Error),
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return Err(NoCheckpoint::Error);
        };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let rel = if rel_dir.is_empty() {
            name.clone()
        } else {
            format!("{rel_dir}/{name}")
        };
        // Not followed: a link is neither a file nor a folder here.
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if depth < MAX_DEPTH && !is_ignored_dir_name(&name) {
                walk_in(&entry.path(), &rel, depth + 1, out)?;
            }
            continue;
        }
        if !file_type.is_file() || name.ends_with(ARTIFACT_SUFFIX) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        out.push((rel, Stamp::of(&meta)));
        if out.len() > MAX_FILES {
            return Err(NoCheckpoint::TooMany);
        }
    }
    Ok(())
}

fn now_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

fn is_digest(d: &str) -> bool {
    d.len() == 64 && d.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

// ---------------------------------------------------------------------------
// The saved bytes.

/// `.checkpoints/objects`, opened from the project with no link followed
/// (a `.checkpoints` or `objects` that is a link is refused).
struct Objects {
    dir: Dir,
    /// A blob was written since the last [`Objects::flush`].
    wrote: std::cell::Cell<bool>,
}

impl Objects {
    fn open(project: &Path) -> std::io::Result<Self> {
        Ok(Self {
            dir: Dir::open_made(project, Path::new(OBJECTS))?,
            wrote: std::cell::Cell::new(false),
        })
    }

    /// The size of the blob saved under `digest`, when it is a file.
    fn size_of(&self, digest: &str) -> Option<u64> {
        fs::symlink_metadata(self.dir.path().join(digest))
            .ok()
            .filter(fs::Metadata::is_file)
            .map(|m| m.len())
    }

    /// Reads the project's file `rel` once, opened from the project folder
    /// by folder with no link followed on the way or at its name and no
    /// FIFO waited on, and keeps its bytes under their digest. Past
    /// `deadline` it gives up (checked every [`CHUNK`]). Not synced one by
    /// one: [`Self::flush`] once, before a record names them.
    fn keep(
        &self,
        project: &Path,
        rel: &str,
        deadline: Instant,
    ) -> std::result::Result<String, NoCheckpoint> {
        let mut file = open_in(project, rel).map_err(|_| NoCheckpoint::Error)?;
        let tmp = format!(".tmp-{}", uuid::Uuid::new_v4().simple());
        let tmp = OsStr::new(&tmp);
        let mut out = self.dir.new_file(tmp).map_err(|_| NoCheckpoint::Error)?;
        let copied = (|| {
            let mut hasher = Sha256::new();
            let mut buf = vec![0u8; CHUNK];
            loop {
                if Instant::now() > deadline {
                    return Err(NoCheckpoint::Slow);
                }
                let n = file.read(&mut buf).map_err(|_| NoCheckpoint::Error)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                out.write_all(&buf[..n]).map_err(|_| NoCheckpoint::Error)?;
            }
            Ok(hex::encode(hasher.finalize()))
        })();
        drop(out);
        let digest = match copied {
            Ok(d) => d,
            Err(e) => {
                let _ = self.dir.remove_file(tmp);
                return Err(e);
            }
        };
        // Always renamed over the name: a blob a crash left short (not
        // synced) is replaced by whole bytes, never kept for them; a link
        // planted at the name is replaced, never written through.
        self.dir
            .rename(tmp, &self.dir, OsStr::new(&digest))
            .map_err(|_| {
                let _ = self.dir.remove_file(tmp);
                NoCheckpoint::Error
            })?;
        self.wrote.set(true);
        Ok(digest)
    }

    /// Puts the blobs written since it was opened on the disk, once (as a
    /// staged project, `files::flush_staged`): before a record or the
    /// baseline names them. A blob a crash left short anyway is hashed
    /// again when read ([`load`]) and never restored.
    fn flush(&self) {
        if !self.wrote.replace(false) {
            return;
        }
        #[cfg(test)]
        FLUSHES.with(|n| n.set(n.get() + 1));
        if let Err(e) = files::flush_staged(self.dir.path()) {
            tracing::warn!(error = %e, "the checkpoint's saved bytes cannot be flushed");
        }
    }
}

#[cfg(test)]
thread_local! {
    /// [`Objects::flush`] calls that flushed, on this thread.
    static FLUSHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Opens the project's file `rel` for reading from `project` folder by
/// folder ([`Dir::parent_of`]): a folder on the way made a link is refused,
/// whatever it was when the walk saw it; at the name, no link is followed
/// and no FIFO waited on ([`Dir::open_read`]).
fn open_in(project: &Path, rel: &str) -> std::io::Result<fs::File> {
    #[cfg(test)]
    read_hook::fire(&project.join(rel));
    let (dir, name) = Dir::parent_of(project, Path::new(rel))?;
    dir.open_read(name)
}

/// Whether nothing is at the project's `rel` now, seen as [`open_in`]
/// sees it: a folder on the way made a link is not "nothing".
fn gone(project: &Path, rel: &str) -> bool {
    match Dir::parent_of(project, Path::new(rel)) {
        Ok((dir, name)) => matches!(dir.kind_of(name), Ok(None)),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// What a test does right before a checkpoint reads one file (keyed by
/// the whole path: tests running at once never meet).
#[cfg(test)]
pub(crate) mod read_hook {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    type Act = Arc<Mutex<Box<dyn FnMut() + Send>>>;

    static HOOKS: Mutex<Vec<(PathBuf, Act)>> = Mutex::new(Vec::new());

    fn hooks() -> std::sync::MutexGuard<'static, Vec<(PathBuf, Act)>> {
        HOOKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Runs `act` each time a checkpoint reads `path`, until disarmed.
    pub(crate) fn arm(path: &Path, act: impl FnMut() + Send + 'static) {
        let mut hooks = hooks();
        hooks.retain(|(at, _)| at != path);
        hooks.push((path.to_owned(), Arc::new(Mutex::new(Box::new(act)))));
    }

    pub(crate) fn disarm(path: &Path) {
        hooks().retain(|(at, _)| at != path);
    }

    pub(super) fn fire(path: &Path) {
        let act = hooks()
            .iter()
            .find(|(at, _)| at == path)
            .map(|(_, act)| Arc::clone(act));
        // Run with the list unlocked: the act may arm or disarm.
        if let Some(act) = act {
            (act.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner))();
        }
    }
}

/// The bytes saved under `digest`, read with no link followed below the
/// project and hashed again: `None` when gone, unreadable, or no longer
/// what was saved (never restored).
fn load(project: &Path, digest: &str) -> Option<Vec<u8>> {
    if !is_digest(digest) {
        return None;
    }
    let rel = format!("{OBJECTS}/{digest}");
    let read =
        od_fs::nofollow::read_file_under(project, Path::new(&rel), MAX_CHECKPOINT_BYTES).ok()??;
    (hex::encode(Sha256::digest(&read.bytes)) == digest).then_some(read.bytes)
}

/// The project's files now, each one's bytes saved. A file stamped as in
/// `cache` (and changed well before `cache_at_ns`) whose bytes are saved
/// whole (the blob's size is the file's) is not read again.
fn take(
    project: &Path,
    objects: &Objects,
    cache: &[Entry],
    cache_at_ns: i64,
    deadline: Instant,
) -> Taken {
    let seen = match walk(project) {
        Ok(seen) => seen,
        Err(why) => return Taken::cut(Vec::new(), why),
    };
    let total: u64 = seen.iter().map(|(_, s)| s.size).sum();
    if total > MAX_CHECKPOINT_BYTES {
        return Taken::cut(Vec::new(), NoCheckpoint::TooLarge);
    }
    let cache: HashMap<&str, &Entry> = cache.iter().map(|e| (e.path.as_str(), e)).collect();
    let mut out = Vec::with_capacity(seen.len());
    for (path, stamp) in seen {
        if Instant::now() > deadline {
            return Taken::cut(out, NoCheckpoint::Slow);
        }
        let known = cache.get(path.as_str()).filter(|e| {
            stamp_trusted(&e.stamp, &stamp, cache_at_ns)
                && objects.size_of(&e.digest) == Some(stamp.size)
        });
        let digest = match known {
            Some(e) => e.digest.clone(),
            None => match objects.keep(project, &path, deadline) {
                Ok(d) => d,
                // Gone since the walk (an agent's shell): not a file now.
                Err(NoCheckpoint::Error) if gone(project, &path) => continue,
                Err(why) => return Taken::cut(out, why),
            },
        };
        out.push(Entry {
            path,
            stamp,
            digest,
        });
    }
    Taken {
        files: out,
        cut: None,
    }
}

/// What [`take`] read: every file, or (`cut`) those read before it had to
/// stop, each one's bytes saved all the same.
struct Taken {
    files: Vec<Entry>,
    cut: Option<NoCheckpoint>,
}

impl Taken {
    fn cut(files: Vec<Entry>, why: NoCheckpoint) -> Self {
        Self {
            files,
            cut: Some(why),
        }
    }
}

// ---------------------------------------------------------------------------
// Records.

fn record_rel(run_id: &str) -> String {
    format!("{TURNS}/{run_id}.json")
}

/// How a project's checkpoint folder reads.
enum Folder {
    /// No checkpoint was ever taken.
    Absent,
    /// `.checkpoints` or `turns` is a link, or no folder.
    Linked,
    Turns(Dir),
}

fn turns_folder(project: &Path) -> Folder {
    match Dir::open(project, Path::new(TURNS)) {
        Ok(dir) => Folder::Turns(dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Folder::Absent,
        Err(_) => Folder::Linked,
    }
}

/// The record of `run_id`: [`StoreError::CheckpointNotFound`] when there is
/// none, `TurnNotUndoable("linked")` when its folder or file is a link (or
/// cannot be read as one): never taken for none.
fn read_record(project: &Path, run_id: &str) -> Result<Record> {
    let dir = match turns_folder(project) {
        Folder::Absent => return Err(StoreError::CheckpointNotFound),
        Folder::Linked => return Err(StoreError::TurnNotUndoable("linked")),
        Folder::Turns(dir) => dir,
    };
    let name = format!("{run_id}.json");
    match dir.kind_of(OsStr::new(&name)) {
        Ok(None) => return Err(StoreError::CheckpointNotFound),
        Ok(Some(Kind::File)) => {}
        _ => return Err(StoreError::TurnNotUndoable("linked")),
    }
    let read =
        od_fs::nofollow::read_file_under(project, Path::new(&record_rel(run_id)), MAX_RECORD_BYTES)
            .ok()
            .flatten()
            .ok_or(StoreError::TurnNotUndoable("linked"))?;
    serde_json::from_slice(&read.bytes).map_err(|_| StoreError::TurnNotUndoable("linked"))
}

fn write_record(project: &Path, record: &Record) -> Result<()> {
    let bytes = serde_json::to_vec(record)?;
    files::replace_atomic(project, &record_rel(&record.run_id), &bytes)
}

fn read_baseline(project: &Path) -> Baseline {
    od_fs::nofollow::read_file_under(project, Path::new(BASELINE), MAX_RECORD_BYTES)
        .ok()
        .flatten()
        .and_then(|r| serde_json::from_slice(&r.bytes).ok())
        .unwrap_or_default()
}

/// `.checkpoints/.gitignore` holding `*`: a project opened from the user's
/// own folder (often a git repository) never commits the saved bytes.
fn ignored_by_git(project: &Path) {
    let rel = format!("{CHECKPOINT_ROOT}/.gitignore");
    if Dir::open(project, Path::new(CHECKPOINT_ROOT))
        .is_ok_and(|d| matches!(d.kind_of(OsStr::new(".gitignore")), Ok(None)))
        && let Err(e) = files::replace_atomic(project, &rel, b"*\n")
    {
        tracing::warn!(error = %e, "the checkpoint folder's .gitignore cannot be written");
    }
}

fn write_baseline(project: &Path, baseline: &Baseline) {
    let written = serde_json::to_vec(baseline)
        .map_err(StoreError::from)
        .and_then(|bytes| files::replace_atomic(project, BASELINE, &bytes));
    if let Err(e) = written {
        tracing::warn!(error = %e, "the checkpoint baseline cannot be saved");
    }
}

/// Drops the oldest turns past [`MAX_TURNS_KEPT`], then while the bytes
/// they hold pass [`MAX_CHECKPOINT_BYTES`]; then every saved blob no turn
/// kept and not the baseline names. A turn still going is kept.
fn sweep(project: &Path) {
    let Folder::Turns(turns) = turns_folder(project) else {
        return;
    };
    let Ok(objects) = Objects::open(project) else {
        return;
    };
    let Ok(entries) = fs::read_dir(turns.path()) else {
        return;
    };
    let mut records: Vec<(String, Record)> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|name| {
            let run = name.strip_suffix(".json")?.to_owned();
            if !is_safe_id(&run) {
                return None;
            }
            let record = read_record(project, &run).ok()?;
            Some((name, record))
        })
        .collect();
    records.sort_by_key(|(_, r)| std::cmp::Reverse(r.ended_at.unwrap_or(r.started_at)));
    let size_of = |d: &str| fs::symlink_metadata(objects.dir.path().join(d)).map_or(0, |m| m.len());
    let mut kept: Vec<(String, Record)> = Vec::new();
    let mut held: HashSet<String> = HashSet::new();
    let mut bytes = 0u64;
    for (name, record) in records {
        let digests = digests_of(&record);
        let more: u64 = digests
            .iter()
            .filter(|d| !held.contains(*d))
            .map(|d| size_of(d))
            .sum();
        let running = record.state == CheckpointState::Running;
        if running || (kept.len() < MAX_TURNS_KEPT && bytes + more <= MAX_CHECKPOINT_BYTES) {
            bytes += more;
            held.extend(digests);
            kept.push((name, record));
        } else {
            let _ = turns.remove_file(OsStr::new(&name));
        }
    }
    held.extend(read_baseline(project).files.into_iter().map(|e| e.digest));
    let Ok(blobs) = fs::read_dir(objects.dir.path()) else {
        return;
    };
    for blob in blobs.flatten() {
        let Ok(name) = blob.file_name().into_string() else {
            continue;
        };
        if is_digest(&name) && !held.contains(&name) {
            let _ = objects.dir.remove_file(OsStr::new(&name));
        }
    }
}

fn digests_of(record: &Record) -> HashSet<String> {
    let mut out: HashSet<String> = record
        .changes
        .iter()
        .flat_map(|c| [c.before.clone(), c.after.clone()])
        .flatten()
        .collect();
    if let Some(start) = &record.start {
        out.extend(start.files.iter().map(|e| e.digest.clone()));
    }
    out
}

// ---------------------------------------------------------------------------
// Undo and redo, one file.

/// What one file holds now: `Ok(None)` when nothing is there; a link, a
/// FIFO, a folder or a file too large to compare is `Unreadable`.
/// Whether a file stamped `now` still holds what it held when the cache
/// took it stamped `cached`: the same stamp, and its time older than the
/// cache by [`RACY_NS`] (a disk with coarse times can write it again
/// within one tick and keep every field).
fn stamp_trusted(cached: &Stamp, now: &Stamp, cache_at_ns: i64) -> bool {
    cached == now && now.mtime_ns < cache_at_ns.saturating_sub(RACY_NS)
}

/// What a removal the store refused means for the file: not found is also
/// a folder on the way made a link since the read, so it is done only when
/// nothing is there now (`there_now` reads again).
fn removal_refused(
    e: &StoreError,
    there_now: impl FnOnce() -> std::result::Result<Option<Vec<u8>>, SkipReason>,
) -> std::result::Result<(), SkipReason> {
    match e {
        StoreError::FileNotFound => match there_now() {
            Ok(None) => Ok(()),
            _ => Err(SkipReason::Failed),
        },
        StoreError::TrashUnavailable => Err(SkipReason::Trash),
        _ => Err(SkipReason::Failed),
    }
}

fn now_of(project: &Path, name: &str) -> std::result::Result<Option<Vec<u8>>, SkipReason> {
    now_in(project, name).map(|(now, _)| now)
}

/// [`now_of`], and whether the file's folder is there.
fn now_in(project: &Path, name: &str) -> std::result::Result<(Option<Vec<u8>>, bool), SkipReason> {
    let (dir, file) = match Dir::parent_of(project, Path::new(name)) {
        Ok(found) => found,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((None, false)),
        Err(_) => return Err(SkipReason::Unreadable),
    };
    match od_fs::nofollow::read_file(&dir.path().join(file), MAX_CHECKPOINT_BYTES) {
        Ok(Some(read)) => Ok((Some(read.bytes), true)),
        Ok(None) if matches!(dir.kind_of(file), Ok(None)) => Ok((None, true)),
        _ => Err(SkipReason::Unreadable),
    }
}

fn digest_of(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(|b| hex::encode(Sha256::digest(b)))
}

/// The name a record's path is acted on by: a plain path of the project,
/// no hidden or reserved folder (an agent's shell can edit the record),
/// spelled as on disk.
fn acted_name(project: &Path, path: &str) -> Option<String> {
    let valid = crate::paths::validate_project_path(path).ok()?;
    if valid.split('/').any(|s| s.starts_with('.')) {
        return None;
    }
    Some(as_on_disk(project, &valid))
}

/// Which way a turn is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Undo,
    Redo,
}

impl Store {
    /// Takes the start of `run_id`'s turn in `project_id` (#525): call it
    /// right before the agent starts. Never fails the run: a turn whose
    /// start cannot be taken in time, or at all, has no checkpoint.
    pub fn begin_checkpoint(&self, project_id: &str, run_id: &str) {
        if !is_safe_id(run_id) {
            return;
        }
        let Ok(root) = self.root_for(project_id) else {
            return;
        };
        let project = root.dir.clone();
        {
            let mut open = open_turns();
            let turns = open.entry(project.clone()).or_default();
            let overlapped = !turns.is_empty();
            for other in turns.iter_mut() {
                other.overlapped = true;
            }
            turns.push(OpenTurn {
                run_id: run_id.to_owned(),
                app: Vec::new(),
                overlapped,
            });
        }
        let lock = project_lock(&project);
        let _held = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let deadline = Instant::now() + self.checkpoint_budget;
        let taken_at_ns = now_ns();
        let start = match Objects::open(&project) {
            Ok(objects) => {
                ignored_by_git(&project);
                let cache = read_baseline(&project);
                let taken = take(
                    &project,
                    &objects,
                    &cache.files,
                    cache.taken_at_ns,
                    deadline,
                );
                objects.flush();
                match taken.cut {
                    None => Ok(taken.files),
                    Some(why) => {
                        // What was read stays the baseline: the next turn
                        // reads only the rest (a large project).
                        if !taken.files.is_empty() {
                            write_baseline(
                                &project,
                                &Baseline {
                                    taken_at_ns,
                                    files: taken.files,
                                },
                            );
                        }
                        Err(why)
                    }
                }
            }
            Err(_) => Err(NoCheckpoint::Error),
        };
        let mut record = Record {
            run_id: run_id.to_owned(),
            project_id: project_id.to_owned(),
            started_at: crate::now_ms(),
            ended_at: None,
            state: CheckpointState::Running,
            reason: None,
            overlapped: false,
            start: None,
            changes: Vec::new(),
            undone: Vec::new(),
            skipped: Vec::new(),
        };
        match start {
            Ok(files) => {
                let base = Baseline { taken_at_ns, files };
                write_baseline(&project, &base);
                record.start = Some(base);
            }
            Err(why) => {
                tracing::info!(
                    run = run_id,
                    reason = why.as_str(),
                    "no checkpoint for this turn"
                );
                record.state = CheckpointState::None;
                record.reason = Some(why.as_str().to_owned());
            }
        }
        if let Err(e) = write_record(&project, &record) {
            tracing::warn!(run = run_id, error = %e, "the turn's checkpoint cannot be saved");
        }
    }

    /// Ends the checkpoint of `run_id`, a run the daemon stopped running
    /// when it died (call it at start-up, before any run): a record still
    /// `running` is `none` (`interrupted`), and the bytes only it held go.
    /// A turn open now (a run of this daemon) is left.
    pub fn settle_interrupted_checkpoint(&self, run_id: &str) {
        if !is_safe_id(run_id) {
            return;
        }
        let Ok(project_id) = self.project_of_run(run_id) else {
            return;
        };
        let Ok(root) = self.root_for(&project_id) else {
            return;
        };
        let project = root.dir;
        let lock = project_lock(&project);
        let _held = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let open = open_turns()
            .get(&project)
            .is_some_and(|t| t.iter().any(|t| t.run_id == run_id));
        let Ok(mut record) = read_record(&project, run_id) else {
            return;
        };
        if open || record.state != CheckpointState::Running {
            return;
        }
        record.state = CheckpointState::None;
        record.reason = Some("interrupted".to_owned());
        record.start = None;
        record.ended_at = Some(crate::now_ms());
        if let Err(e) = write_record(&project, &record) {
            tracing::warn!(run = run_id, error = %e, "the turn's checkpoint cannot be ended");
            return;
        }
        sweep(&project);
    }

    /// Forgets the turn `run_id` began, never launched: no record stays.
    pub fn drop_checkpoint(&self, project_id: &str, run_id: &str) {
        let Ok(root) = self.root_for(project_id) else {
            return;
        };
        forget_open(&root.dir, run_id);
        if let Folder::Turns(dir) = turns_folder(&root.dir) {
            let _ = dir.remove_file(OsStr::new(&format!("{run_id}.json")));
        }
    }

    /// Takes the end of `run_id`'s turn, whatever it ended as (#525): its
    /// changes, with the bytes after them saved. A turn with none keeps no
    /// record.
    pub fn end_checkpoint(&self, project_id: &str, run_id: &str) {
        if !is_safe_id(run_id) {
            return;
        }
        let Ok(root) = self.root_for(project_id) else {
            return;
        };
        let project = root.dir.clone();
        let (app, overlapped) = forget_open(&project, run_id).unwrap_or_default();
        let lock = project_lock(&project);
        let _held = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Ok(mut record) = read_record(&project, run_id) else {
            return;
        };
        if record.state != CheckpointState::Running {
            // A start with none still saved bytes: those no baseline names
            // go.
            if record.state == CheckpointState::None {
                sweep(&project);
            }
            return;
        }
        let start = record.start.take().unwrap_or_default();
        let taken_at_ns = now_ns();
        let end = match Objects::open(&project) {
            Ok(objects) => {
                let taken = take(
                    &project,
                    &objects,
                    &start.files,
                    start.taken_at_ns,
                    Instant::now() + END_BUDGET,
                );
                objects.flush();
                taken.cut.map_or(Ok(taken.files), Err)
            }
            Err(_) => Err(NoCheckpoint::Error),
        };
        record.ended_at = Some(crate::now_ms());
        record.overlapped = overlapped;
        match end {
            Ok(files) => {
                record.changes = diff(&start.files, &files, &app);
                record.state = CheckpointState::Done;
                write_baseline(&project, &Baseline { taken_at_ns, files });
            }
            Err(why) => {
                record.state = CheckpointState::None;
                record.reason = Some(why.as_str().to_owned());
            }
        }
        if record.state == CheckpointState::Done && record.changes.is_empty() {
            if let Folder::Turns(dir) = turns_folder(&project) {
                let _ = dir.remove_file(OsStr::new(&format!("{run_id}.json")));
            }
        } else if let Err(e) = write_record(&project, &record) {
            tracing::warn!(run = run_id, error = %e, "the turn's checkpoint cannot be saved");
        }
        sweep(&project);
    }

    /// The project a run belongs to (its message's conversation).
    fn project_of_run(&self, run_id: &str) -> Result<String> {
        self.with_conn(|conn| {
            let found = conn.query_row(
                "SELECT c.project_id FROM messages m JOIN conversations c ON c.id = m.conversation_id \
                 WHERE m.run_id = ?1 LIMIT 1",
                [run_id],
                |row| row.get::<_, String>(0),
            );
            match found {
                Ok(id) => Ok(id),
                Err(rusqlite::Error::QueryReturnedNoRows) => Err(StoreError::CheckpointNotFound),
                Err(e) => Err(e.into()),
            }
        })
    }

    /// The checkpoint of `run_id`'s turn, as it stands. Only reads.
    ///
    /// # Errors
    /// [`StoreError::CheckpointNotFound`]; `TurnNotUndoable("linked")` for a
    /// checkpoint folder that is a link.
    pub fn turn_checkpoint(&self, run_id: &str) -> Result<TurnCheckpoint> {
        if !is_safe_id(run_id) {
            return Err(StoreError::CheckpointNotFound);
        }
        let project_id = self.project_of_run(run_id)?;
        let root = self.root_for(&project_id)?;
        Ok(read_record(&root.dir, run_id)?.shown())
    }

    /// Takes back every file `run_id`'s turn changed that still holds what
    /// the turn left; the others are listed as skipped (#525).
    ///
    /// # Errors
    /// [`StoreError::CheckpointNotFound`], `TurnNotUndoable` (a run going,
    /// overlapped, already undone, none taken, a linked folder), project
    /// and I/O errors before any file changed.
    pub fn undo_turn(
        &self,
        run_id: &str,
        follow: Option<&SlideFollow<'_>>,
    ) -> Result<TurnCheckpoint> {
        self.apply_turn(run_id, Way::Undo, follow)
    }

    /// Puts again what the last undo of `run_id`'s turn took back, for each
    /// file still as the undo left it.
    ///
    /// # Errors
    /// As [`Self::undo_turn`].
    pub fn redo_turn(
        &self,
        run_id: &str,
        follow: Option<&SlideFollow<'_>>,
    ) -> Result<TurnCheckpoint> {
        self.apply_turn(run_id, Way::Redo, follow)
    }

    fn apply_turn(
        &self,
        run_id: &str,
        way: Way,
        follow: Option<&SlideFollow<'_>>,
    ) -> Result<TurnCheckpoint> {
        if !is_safe_id(run_id) {
            return Err(StoreError::CheckpointNotFound);
        }
        let project_id = self.project_of_run(run_id)?;
        let root = self.root_for(&project_id)?;
        let project = root.dir.clone();
        // A turn going would take this write for its own.
        if self.run_going(&project_id) || open_turns().get(&project).is_some_and(|t| !t.is_empty())
        {
            return Err(StoreError::TurnNotUndoable("running"));
        }
        let _guard = self.versions_guard();
        let lock = project_lock(&project);
        let _held = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut record = read_record(&project, run_id)?;
        match (record.state, way) {
            (CheckpointState::Running, _) => return Err(StoreError::TurnNotUndoable("running")),
            (CheckpointState::None, _) => return Err(StoreError::TurnNotUndoable("none")),
            _ if record.overlapped => return Err(StoreError::TurnNotUndoable("overlapped")),
            (CheckpointState::Done | CheckpointState::Undoing, Way::Undo)
            | (CheckpointState::Undone | CheckpointState::Redoing, Way::Redo) => {}
            _ => return Err(StoreError::TurnNotUndoable("state")),
        }
        if !matches!(turns_folder(&project), Folder::Turns(_)) {
            return Err(StoreError::TurnNotUndoable("linked"));
        }
        let undone: HashSet<String> = record.undone.iter().map(|p| path_key(p)).collect();
        let mut todo: Vec<Change> = match way {
            Way::Undo => record.changes.clone(),
            Way::Redo => record
                .changes
                .iter()
                .filter(|c| undone.contains(&path_key(&c.path)))
                .cloned()
                .collect(),
        };
        // Files go first, then are written over, then made: a page the turn
        // renamed in case only (`A.html` → `a.html`) is taken away before
        // it is made again.
        todo.sort_by_key(|c| {
            let (from, to) = sides(c, way);
            match (from.is_some(), to.is_some()) {
                (true, false) => 0,
                (true, true) => 1,
                _ => 2,
            }
        });
        record.state = match way {
            Way::Undo => CheckpointState::Undoing,
            Way::Redo => CheckpointState::Redoing,
        };
        // Saved before any file changes: one cut short is finished again.
        write_record(&project, &record)?;
        let mut applied = Vec::new();
        let mut skipped = Vec::new();
        for change in &todo {
            match self.apply_one(&root, &project_id, change, way, follow) {
                Ok(()) => applied.push(change.path.clone()),
                Err(reason) => skipped.push(SkippedFile {
                    path: change.path.clone(),
                    reason,
                }),
            }
        }
        match way {
            Way::Undo => {
                record.state = CheckpointState::Undone;
                record.undone = applied;
            }
            Way::Redo => {
                record.state = CheckpointState::Done;
                record.undone = Vec::new();
            }
        }
        record.skipped = skipped;
        // The files are as they are now: a record that cannot follow is
        // logged; the next Undo or Redo reads them as done already.
        if let Err(e) = write_record(&project, &record) {
            tracing::warn!(run = run_id, error = %e, "the turn's checkpoint cannot record its undo");
        }
        Ok(record.shown())
    }

    /// Applies one file's change `way`. `Ok` when the file now holds the
    /// side it goes to (already did, too).
    fn apply_one(
        &self,
        root: &ProjectRoot,
        project_id: &str,
        change: &Change,
        way: Way,
        follow: Option<&SlideFollow<'_>>,
    ) -> std::result::Result<(), SkipReason> {
        if change.app_written {
            return Err(SkipReason::WrittenByApp);
        }
        let project = &root.dir;
        let name = acted_name(project, &change.path).ok_or(SkipReason::BadPath)?;
        let (from, to) = sides(change, way);
        let to_bytes = match to {
            Some(d) => Some(load(project, d).ok_or(SkipReason::MissingBlob)?),
            None => None,
        };
        let (now, folder_there) = now_in(project, &name)?;
        let now_digest = digest_of(now.as_deref());
        if now_digest.as_deref() == to {
            // Its folder gone too (moved away, maybe to come back): not
            // where the turn left it, so not taken for done.
            return if to.is_none() && !folder_there && from.is_some() {
                Err(SkipReason::ChangedSince)
            } else {
                Ok(())
            };
        }
        if now_digest.as_deref() != from {
            return Err(SkipReason::ChangedSince);
        }
        let page = is_html_name(&name);
        match (now, to_bytes) {
            // The turn's file goes to the trash, as a delete the user asks.
            (Some(_), None) => {
                match self.delete_file_held(root, project_id, &name, Removal::Trash(self.bin())) {
                    Ok(()) => Ok(()),
                    Err(e) => removal_refused(&e, || now_of(project, &name)),
                }
            }
            // Written over only while it still holds `now` (read again
            // right before the rename: an agent's shell has no lock).
            (Some(now), Some(bytes)) => {
                let current = follow.and_then(|_| history_current(root, &name));
                if page {
                    let text = utf8(&now).map_err(|_| SkipReason::History)?;
                    versions::ensure_current_version(
                        project,
                        &name,
                        text,
                        NewVersion {
                            source: Some(VersionSource::Ai),
                            ..NewVersion::default()
                        },
                    )
                    .map_err(|_| SkipReason::History)?;
                }
                match files::write_file_exact_if(root, &name, &bytes, Some(&now)) {
                    Ok(Over::Written(_)) => {}
                    Ok(Over::Moved(_)) => return Err(SkipReason::ChangedSince),
                    Err(StoreError::BadRequest(_)) => return Err(SkipReason::Unreadable),
                    Err(_) => return Err(SkipReason::Failed),
                }
                if page {
                    self.restored_page(
                        root,
                        project_id,
                        &name,
                        Some(now),
                        &bytes,
                        current,
                        follow,
                    )?;
                }
                Ok(())
            }
            // Made only where nothing is, never over a file made since.
            (None, Some(bytes)) => {
                match files::create_file_exact(root, &name, &bytes) {
                    Ok(_) => {}
                    Err(StoreError::FileExists) => return Err(SkipReason::NameTaken),
                    Err(_) => return Err(SkipReason::Failed),
                }
                if page {
                    self.restored_page(root, project_id, &name, None, &bytes, None, follow)?;
                }
                Ok(())
            }
            (None, None) => Ok(()),
        }
    }

    /// Records the page written back as a `restore` version (od-store
    /// invariant 6: one that cannot be recorded is put back, `History`),
    /// and the comments on its slides follow it.
    #[allow(clippy::too_many_arguments)]
    fn restored_page(
        &self,
        root: &ProjectRoot,
        project_id: &str,
        name: &str,
        before: Option<Vec<u8>>,
        bytes: &[u8],
        current: Option<String>,
        follow: Option<&SlideFollow<'_>>,
    ) -> std::result::Result<(), SkipReason> {
        let Ok(text) = std::str::from_utf8(bytes) else {
            return Ok(());
        };
        record_or_put_back(root, name, before.as_deref(), || {
            versions::create_version(
                &root.dir,
                name,
                text,
                NewVersion {
                    prompt: None,
                    prompt_source: Some(PromptSource::Restore),
                    source: Some(VersionSource::Restore),
                    label: None,
                    restore_from_version_id: None,
                },
            )
        })
        .map_err(|_| SkipReason::History)?;
        if let Some(follow) = follow {
            let around = Around {
                before: before.and_then(|b| String::from_utf8(b).ok()),
                current,
            };
            self.follow_comments(root, project_id, name, &around, text, follow);
        }
        Ok(())
    }
}

/// The digests a change goes from and to, `way`.
fn sides(change: &Change, way: Way) -> (Option<&str>, Option<&str>) {
    let (before, after) = (change.before.as_deref(), change.after.as_deref());
    match way {
        Way::Undo => (after, before),
        Way::Redo => (before, after),
    }
}

/// Removes `run_id` from the turns open in `project`: what the app wrote
/// during it, and whether another run went meanwhile.
fn forget_open(project: &Path, run_id: &str) -> Option<(Vec<(String, bool)>, bool)> {
    let mut open = open_turns();
    let turns = open.get_mut(project)?;
    let at = turns.iter().position(|t| t.run_id == run_id)?;
    let turn = turns.remove(at);
    if turns.is_empty() {
        open.remove(project);
    }
    Some((turn.app, turn.overlapped))
}

/// The turn's changes from `start` to `end`, by path.
fn diff(start: &[Entry], end: &[Entry], app: &[(String, bool)]) -> Vec<Change> {
    let mut sides: BTreeMap<&str, (Option<&str>, Option<&str>)> = BTreeMap::new();
    for e in start {
        sides.entry(&e.path).or_default().0 = Some(&e.digest);
    }
    for e in end {
        sides.entry(&e.path).or_default().1 = Some(&e.digest);
    }
    sides
        .into_iter()
        .filter(|(_, (b, a))| b != a)
        .map(|(path, (before, after))| Change {
            path: path.to_owned(),
            before: before.map(str::to_owned),
            after: after.map(str::to_owned),
            app_written: written_by_app(app, path),
        })
        .collect()
}

#[cfg(test)]
#[path = "checkpoint_tests.rs"]
mod tests;
