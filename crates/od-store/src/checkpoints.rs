//! Per-turn project checkpoints (#525): "Undo this turn" and Redo for
//! every file one agent turn added, changed or deleted, binary files too.
//!
//! Layout: `<data>/checkpoints/<project id>/`, in the app's data folder,
//! never in the project's own (#565: a project opened from the user's
//! folder gets nothing written in it):
//! - `objects/<sha256>`: file bytes by content, shared by every turn. A
//!   clone of the file where the disk can make one (APFS, Btrfs, XFS):
//!   it takes no room until one side changes.
//! - `turns/<run id>.json`: one turn's record ([`Record`]).
//! - `manifests/<sha256>.json`: the project as a kept turn found it and
//!   left it (#602: path, digest, over 25 MB), named by the digest of its
//!   own bytes, so a turn's end and the next turn's start, alike when no
//!   file changed between them, are one file ([`Manifests`]).
//!   Compare reads them as points ([`Store::turn_points`],
//!   [`Store::points_diff`], [`Store::point_side_file`]): only reads.
//! - `baseline.json`: the last manifest taken (path, stat, digest), so a
//!   turn's start reads only the files changed since ([`Baseline`]).
//!
//! A file over [`MAX_FILE_BYTES`] is stamped, never kept: a turn that
//! changes it lists it as one it cannot undo.
//!
//! Before #565 the store was `<project>/.checkpoints/` (still a reserved
//! name: never listed, copied or written through the file API). The first
//! start, end, undo or redo of a project moves it ([`Store::checkpoint_store`]): each
//! blob and record is copied, checked, and only then the old folder goes.
//! A read (`GET …/checkpoint`) moves nothing: it reads the old record. Once
//! moved, or found absent, the store of every project opened from that
//! folder is marked [`MOVED`] and the old folder is never read again (it is
//! where an agent writes).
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
//!
//! Keep ([`Store::keep_point`], #602) puts the project at any point as a
//! new turn, `keep-<uuid>`, of no run: its changes go from the project now
//! to the point, written as a redo writes them, and its Undo puts the
//! project back. A file changed by hand since Contour last took the project
//! (the baseline) is left. An undo, redo or keep puts in the baseline the
//! files it wrote ([`patch_baseline`]).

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
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The checkpoint folder a project held before #565, in its own folder:
/// moved to the data folder ([`Store::checkpoint_store`]).
pub const CHECKPOINT_ROOT: &str = ".checkpoints";
/// The stores in the data folder: `<data>/checkpoints/<project id>/`.
pub const STORE_ROOT: &str = "checkpoints";
const OBJECTS: &str = "objects";
const TURNS: &str = "turns";
const BASELINE: &str = "baseline.json";
const MANIFESTS: &str = "manifests";
/// In a project's own store: its old store was moved, or it had none, so
/// `<project>/.checkpoints` is never read again ([`Store::legacy_of`]).
const MOVED: &str = "moved";
/// A file past this is not kept (#565): a turn that changes it cannot
/// undo it.
pub const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;

/// The most a turn's start may spend reading the project before its run
/// starts: past it the turn has no checkpoint, and the files read so far
/// are saved as the baseline with those it did not reach that earlier
/// starts read and nothing changed, so the next turn reads only the rest
/// (a large project gets one in a few turns). In it: each saved blob's sync, its own
/// bytes only (never the whole disk: another program writing much made that
/// take seconds, 4.97 s on a CI runner, 14/12); checked between files, so a
/// start may pass it by one file's read and sync. Not in it: the wait for
/// the project's lock, the one sync of the `objects` folder
/// ([`Objects::flush`]) and the writes of the baseline and the record.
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

/// Where a project's checkpoints are: `prefix` under `base`, every folder
/// below `base` opened with no link followed. Its own store is
/// `<data>/checkpoints` + `<id>`; the one from before #565 is `<project>` +
/// `.checkpoints`.
#[derive(Debug, Clone)]
pub(crate) struct Ck {
    base: PathBuf,
    prefix: String,
}

impl Ck {
    fn legacy(project: &Path) -> Self {
        Self {
            base: project.to_path_buf(),
            prefix: CHECKPOINT_ROOT.to_owned(),
        }
    }

    /// The store from before #565, in the project's folder: two projects
    /// opened from one folder shared it.
    fn is_legacy(&self) -> bool {
        self.prefix == CHECKPOINT_ROOT
    }

    /// `name` in the store, as a path under [`Self::base`].
    fn rel(&self, name: &str) -> String {
        format!("{}/{name}", self.prefix)
    }

    /// The store's folder (tests read it by hand).
    #[cfg(test)]
    pub(crate) fn dir(&self) -> PathBuf {
        self.base.join(&self.prefix)
    }
}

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

impl Entry {
    /// A file past [`MAX_FILE_BYTES`], known by its stamp alone.
    fn large(path: String, stamp: Stamp) -> Self {
        Self {
            path,
            stamp,
            digest: String::new(),
            large: true,
        }
    }
}

/// One file of a manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    path: String,
    stamp: Stamp,
    /// Empty for a file kept by its stamp alone (`large`).
    digest: String,
    /// Over [`MAX_FILE_BYTES`]: never read, told changed by its stamp.
    #[serde(default)]
    large: bool,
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
    /// A side over [`MAX_FILE_BYTES`]: no bytes kept, never undone.
    #[serde(default)]
    too_large: bool,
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
    /// The digest of the manifest of the project at the turn's start
    /// (#602, [`Manifests`]); `None` in a record from before it, or with no
    /// start taken. Left out of the JSON when `None`: such a record reads
    /// as one an app before #602 wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start_manifest: Option<String>,
    /// The manifest at the turn's end; `None` when its end was not taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end_manifest: Option<String>,
    /// A keep turn (#602, [`Store::keep_point`]): the point it put the
    /// project at. Its run id is `keep-<uuid>`, of no run; its project is
    /// [`Self::project_id`] ([`Store::project_of_run`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kept_from: Option<Point>,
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
                    too_large: c.too_large,
                    changed_since: false,
                    missing_blob: false,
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

/// The run ids of keep turns ([`Store::keep_point`]) start so.
const KEEP_PREFIX: &str = "keep-";

pub(crate) fn is_keep_id(run_id: &str) -> bool {
    run_id.starts_with(KEEP_PREFIX)
}

fn is_digest(d: &str) -> bool {
    d.len() == 64 && d.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

// ---------------------------------------------------------------------------
// The saved bytes.

/// The store's `objects`, opened from its base with no link followed (a
/// store or `objects` that is a link is refused).
struct Objects {
    dir: Dir,
    /// A blob was written since the last [`Objects::flush`].
    wrote: std::cell::Cell<bool>,
}

/// What [`Objects::adopt_blob`] did with one blob of the old store.
#[derive(Debug, PartialEq, Eq)]
enum Adopted {
    /// It is in the new store, whole.
    Kept,
    /// The old blob is no longer what its name says (never restored
    /// anyway): left behind.
    Spoilt,
}

impl Objects {
    /// Opens `objects`, made where not there: each folder a new one was
    /// made in is synced (its new name on the disk) before a blob in it is.
    fn open(ck: &Ck) -> std::io::Result<Self> {
        let dir = Dir::open_made_each(&ck.base, Path::new(&ck.rel(OBJECTS)), |parent| {
            sync_folder(parent, false);
            Ok(())
        })?;
        Ok(Self {
            dir,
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
    /// FIFO waited on, and keeps its bytes under their digest: a clone
    /// where the disk makes one, else a copy. `None`: past
    /// [`MAX_FILE_BYTES`] (grown since the walk), nothing kept. Past
    /// `deadline` it gives up (checked every [`CHUNK`]). Synced before it
    /// takes its name ([`Self::place`]); [`Self::flush`] syncs the names.
    fn keep(
        &self,
        project: &Path,
        rel: &str,
        deadline: Instant,
    ) -> std::result::Result<Option<String>, NoCheckpoint> {
        let file = open_in(project, rel).map_err(|_| NoCheckpoint::Error)?;
        let (tmp, copied) = self.copy_in(file, MAX_FILE_BYTES, deadline);
        let digest = match copied {
            Ok(Copy {
                digest: Some(d), ..
            }) => d,
            Ok(Copy { digest: None, .. }) => {
                let _ = self.dir.remove_file(OsStr::new(&tmp));
                return Ok(None);
            }
            Err(e) => {
                let _ = self.dir.remove_file(OsStr::new(&tmp));
                return Err(e);
            }
        };
        self.place(&tmp, &digest)?;
        Ok(Some(digest))
    }

    /// Copies `src` into a new temp blob: a clone when the disk makes one,
    /// else its bytes. The digest is the clone's, read back from it (an
    /// agent writing the file meanwhile cannot make the two differ), or of
    /// the bytes written. `digest: None` once past `limit` bytes.
    /// Returns the temp name, to place or remove.
    fn copy_in(
        &self,
        src: fs::File,
        limit: u64,
        deadline: Instant,
    ) -> (String, std::result::Result<Copy, NoCheckpoint>) {
        let tmp = format!(".tmp-{}", uuid::Uuid::new_v4().simple());
        let name = OsStr::new(&tmp);
        #[cfg(test)]
        let cloned = !NO_CLONE.with(std::cell::Cell::get) && self.dir.clone_new(&src, name).is_ok();
        #[cfg(not(test))]
        let cloned = self.dir.clone_new(&src, name).is_ok();
        if cloned {
            #[cfg(test)]
            CLONES.with(|n| n.set(n.get() + 1));
            let copied = match self.dir.open_read(name) {
                Ok(clone) => hash_copy(clone, None, limit, deadline).map(|digest| Copy {
                    digest,
                    source: None,
                }),
                Err(_) => Err(NoCheckpoint::Error),
            };
            return (tmp, copied);
        }
        let copied = match self.dir.new_file(name) {
            Ok(out) => hash_copy(src, Some(out), limit, deadline).map(|digest| Copy {
                source: digest.clone(),
                digest,
            }),
            Err(_) => Err(NoCheckpoint::Error),
        };
        // The bytes as they landed, read back: what the store holds.
        let copied = copied.and_then(|c| match (&c.digest, self.dir.open_read(name)) {
            (None, _) => Ok(c),
            (Some(_), Ok(back)) => hash_copy(back, None, limit, deadline).map(|digest| Copy {
                digest,
                source: c.source,
            }),
            (Some(_), Err(_)) => Err(NoCheckpoint::Error),
        });
        (tmp, copied)
    }

    /// Syncs the temp blob `tmp` (its bytes alone, [`sync_blob`]), then
    /// renames it to `digest`. Always over the name: a blob a crash left
    /// short is replaced by whole bytes, never kept for them; a link
    /// planted at the name is replaced, never written through. A sync that
    /// fails is logged and the blob kept, as a flush that failed was: a
    /// blob a crash leaves short is hashed again when read ([`load`]).
    fn place(&self, tmp: &str, digest: &str) -> std::result::Result<(), NoCheckpoint> {
        let tmp = OsStr::new(tmp);
        match sync_blob(&self.dir, tmp) {
            Ok(()) => {
                #[cfg(test)]
                SYNCED.with(|s| s.borrow_mut().push(self.dir.path().join(digest)));
            }
            Err(e) => tracing::warn!(error = %e, "a checkpoint's saved bytes cannot be synced"),
        }
        self.dir
            .rename(tmp, &self.dir, OsStr::new(digest))
            .map_err(|_| {
                let _ = self.dir.remove_file(tmp);
                NoCheckpoint::Error
            })?;
        self.wrote.set(true);
        Ok(())
    }

    /// Copies the old store's blob `digest` into this one (#565), unless
    /// it is here whole already. The copy is read back and must hold the
    /// bytes read from the old blob: else the move stops (`Error`), the
    /// old store left as it is.
    ///
    /// [`old_blob`] said first that it can be read: one the move may not
    /// read whole waits with its record ([`Store::adopt`]), never comes
    /// here. A blob that went meanwhile is left (`Spoilt`); any other
    /// failure stops the move.
    fn adopt_blob(
        &self,
        old: &Dir,
        digest: &str,
        deadline: Instant,
    ) -> std::result::Result<Adopted, NoCheckpoint> {
        if !is_digest(digest) {
            return Ok(Adopted::Spoilt);
        }
        if self.size_of(digest).is_some() && self.holds(digest) {
            return Ok(Adopted::Kept);
        }
        let from = match old.open_read(OsStr::new(digest)) {
            Ok(from) => from,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Adopted::Spoilt),
            Err(_) => return Err(NoCheckpoint::Error),
        };
        let (tmp, copied) = self.copy_in(from, old_blob_limit(), deadline);
        #[cfg(test)]
        if !adopt_hook::fire(&self.dir.path().join(&tmp)) {
            // A crash here: what a stop leaves, nothing tidied.
            return Err(NoCheckpoint::Error);
        }
        let landed = copied.map(|c| {
            let digest_now = c.digest?;
            #[cfg(test)]
            let digest_now = adopt_hook::landed(&self.dir.path().join(&tmp), digest_now);
            Some((c.source, digest_now))
        });
        let outcome = match landed {
            Ok(Some((_, now))) if now == digest => {
                return self.place(&tmp, digest).map(|()| Adopted::Kept);
            }
            // Copied bytes that are not what was read: the copy is bad.
            Ok(Some((Some(source), now))) if source != now => Err(NoCheckpoint::Error),
            // Read whole, and the old blob itself does not hash to its name.
            Ok(Some(_)) => Ok(Adopted::Spoilt),
            // Past the old limit (grown since `old_blob` looked): not read
            // whole, so never told spoilt.
            Ok(None) => Err(NoCheckpoint::Error),
            Err(e) => Err(e),
        };
        let _ = self.dir.remove_file(OsStr::new(&tmp));
        outcome
    }

    /// Whether the blob saved under `digest` still hashes to it.
    fn holds(&self, digest: &str) -> bool {
        #[cfg(test)]
        HOLDS.with(|n| n.set(n.get() + 1));
        self.dir
            .open_read(OsStr::new(digest))
            .ok()
            .and_then(|f| {
                hash_copy(f, None, MAX_CHECKPOINT_BYTES, far_off())
                    .ok()
                    .flatten()
            })
            .is_some_and(|d| d == digest)
    }

    /// Puts the names of the blobs placed since it was opened on the disk,
    /// once: a sync of `objects` (on macOS with the drive's cache, which
    /// holds the blobs synced one by one), before a record or the baseline
    /// names them. Never a sync of the whole disk (`files::flush_staged`):
    /// on a disk another program keeps busy that took seconds. A blob a
    /// crash left short anyway is hashed again when read ([`load`]) and
    /// never restored.
    fn flush(&self) {
        if !self.wrote.replace(false) {
            return;
        }
        #[cfg(test)]
        FLUSHES.with(|n| n.set(n.get() + 1));
        sync_folder(&self.dir, true);
    }
}

/// Puts the bytes of the blob `name` in `dir` on the drive: `fdatasync` on
/// Linux, `fsync` elsewhere on unix (macOS: not the drive's cache, which
/// [`Objects::flush`] empties once; `F_FULLFSYNC` per blob cost about 4 ms
/// each). Windows syncs no file opened only to read: nothing is done there,
/// as `files::flush_staged` does nothing there.
fn sync_blob(dir: &Dir, name: &OsStr) -> std::io::Result<()> {
    #[cfg(test)]
    test_sync(false)?;
    #[cfg(unix)]
    {
        let file = dir.open_read(name)?;
        #[cfg(target_os = "linux")]
        nix::unistd::fdatasync(&file)?;
        #[cfg(not(target_os = "linux"))]
        nix::unistd::fsync(&file)?;
    }
    #[cfg(not(unix))]
    let _ = (dir, name);
    Ok(())
}

/// Syncs the folder `dir` (`full`: with the drive's cache on macOS,
/// [`Dir::sync_all`]); a failure is logged, as a blob's is.
fn sync_folder(dir: &Dir, full: bool) {
    let sync = || {
        #[cfg(test)]
        test_sync(true)?;
        if full { dir.sync_all() } else { dir.sync() }
    };
    match sync() {
        Ok(()) => {
            #[cfg(test)]
            SYNCED.with(|s| s.borrow_mut().push(dir.path().to_path_buf()));
        }
        Err(e) => tracing::warn!(error = %e, "a checkpoint folder cannot be synced"),
    }
}

#[cfg(test)]
thread_local! {
    /// Blobs (by their digest's path) and folders a checkpoint synced, on
    /// this thread.
    static SYNCED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Every sync of a blob on this thread fails.
    static BLOB_SYNC_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Every sync of a checkpoint folder on this thread fails.
    static FOLDER_SYNC_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Every sync of a blob on this thread takes this long first.
    static SYNC_TAKES: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

#[cfg(test)]
fn test_sync(folder: bool) -> std::io::Result<()> {
    let fails = if folder {
        FOLDER_SYNC_FAILS.with(std::cell::Cell::get)
    } else {
        pass(SYNC_TAKES.with(std::cell::Cell::get));
        BLOB_SYNC_FAILS.with(std::cell::Cell::get)
    };
    if fails {
        return Err(std::io::Error::other("a sync that fails (test)"));
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// What the last start on this thread spent in what [`BUDGET`] bounds:
    /// from its deadline being set to the end of its read.
    static BUDGETED: std::cell::Cell<Duration> =
        const { std::cell::Cell::new(Duration::ZERO) };
}

#[cfg(test)]
thread_local! {
    /// [`Objects::flush`] calls that flushed, on this thread.
    static FLUSHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// Blobs kept as clones, on this thread.
    static CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// No clone made on this thread: blobs are copied.
    static NO_CLONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The most read of one blob of an old store: the old store's own limit
/// ([`MAX_CHECKPOINT_BYTES`]); a test can lower it.
fn old_blob_limit() -> u64 {
    #[cfg(test)]
    if let Some(limit) = OLD_BLOB_LIMIT.with(std::cell::Cell::get) {
        return limit;
    }
    MAX_CHECKPOINT_BYTES
}

#[cfg(test)]
thread_local! {
    /// [`old_blob_limit`] on this thread, when set.
    static OLD_BLOB_LIMIT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// Blobs hashed by [`Objects::holds`], on this thread.
    static HOLDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How a blob of an old store (#565) can be moved, told without reading
/// its bytes.
#[derive(Debug, PartialEq, Eq)]
enum OldBlob {
    /// A file under the old limit: it is read and copied.
    Readable,
    /// Nothing there, a link, a folder or no file at all (a FIFO): never
    /// a blob [`load`] reads (it opens a file only, no link followed), so
    /// no bytes to lose. Left behind.
    Spoilt,
    /// A file the move may not read whole now (no permission, an I/O
    /// error, past the old limit): its record waits in the old store.
    Waits,
}

/// The old store's `objects`: `None` when there is none, or it is a link
/// or no folder (no blob in it was ever read, [`load`]); `Err` when it
/// cannot be opened (no permission).
fn old_objects(old: &Ck) -> std::result::Result<Option<Dir>, ()> {
    match Dir::open(&old.base, Path::new(&old.rel(OBJECTS))) {
        Ok(dir) => Ok(Some(dir)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        // Told by what it is, not by the error (which differs by OS).
        Err(_) => match Dir::open(&old.base, Path::new(&old.prefix))
            .and_then(|d| d.kind_of(OsStr::new(OBJECTS)))
        {
            Ok(Some(Kind::Dir)) | Err(_) => Err(()),
            Ok(_) => Ok(None),
        },
    }
}

/// What the old blob `digest` in `objects` is ([`OldBlob`]). Told by its
/// kind first (the error opening a link or a folder differs by OS), then
/// by opening it, no link followed.
fn old_blob(objects: &Dir, digest: &str) -> OldBlob {
    let name = OsStr::new(digest);
    match objects.kind_of(name) {
        Ok(None | Some(Kind::Link | Kind::Dir)) => return OldBlob::Spoilt,
        Ok(Some(Kind::File)) => {}
        Err(_) => return OldBlob::Waits,
    }
    match objects.open_read(name) {
        Ok(file) => match file.metadata() {
            Ok(meta) if meta.len() <= old_blob_limit() => OldBlob::Readable,
            _ => OldBlob::Waits,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => OldBlob::Spoilt,
        // No regular file (a FIFO, a socket), as `open_read` says.
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => OldBlob::Spoilt,
        Err(_) => OldBlob::Waits,
    }
}

/// What [`Objects::copy_in`] made.
struct Copy {
    /// The digest of the bytes in the store; `None` past [`MAX_FILE_BYTES`].
    digest: Option<String>,
    /// The digest of the bytes read from the source, for a copy (a clone
    /// is the source's own blocks).
    source: Option<String>,
}

/// The time a deadline is set by and checked against.
fn clock() -> Instant {
    #[cfg(test)]
    if let Some(at) = CLOCK.with(std::cell::Cell::get) {
        return at;
    }
    Instant::now()
}

#[cfg(test)]
thread_local! {
    /// [`clock`] on this thread, when a test holds it: only [`pass`] moves
    /// it, so what a start reads in its budget is the same on every machine.
    static CLOCK: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    /// Every walk of a project on this thread takes this long.
    static WALK_TAKES: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// `time` goes by: on the held [`CLOCK`], else for real.
#[cfg(test)]
fn pass(time: Duration) {
    match CLOCK.with(std::cell::Cell::get) {
        Some(at) => CLOCK.with(|c| c.set(Some(at + time))),
        None => std::thread::sleep(time),
    }
}

/// A deadline no read meets.
fn far_off() -> Instant {
    clock() + Duration::from_secs(24 * 3600)
}

/// Hashes what `from` holds, writing it to `to` as it goes. `None` once
/// past `limit` bytes (the rest not read).
fn hash_copy(
    mut from: fs::File,
    mut to: Option<fs::File>,
    limit: u64,
    deadline: Instant,
) -> std::result::Result<Option<String>, NoCheckpoint> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut total = 0u64;
    loop {
        if clock() > deadline {
            return Err(NoCheckpoint::Slow);
        }
        let n = from.read(&mut buf).map_err(|_| NoCheckpoint::Error)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > limit {
            return Ok(None);
        }
        hasher.update(&buf[..n]);
        if let Some(out) = to.as_mut() {
            out.write_all(&buf[..n]).map_err(|_| NoCheckpoint::Error)?;
        }
    }
    Ok(Some(hex::encode(hasher.finalize())))
}

/// What a test does while the old store moves (#565): `fire` right after a
/// blob's copy landed (false: stop there, as a crash would), `landed` may
/// spoil the digest read back. Keyed by thread: tests running at once
/// never meet.
#[cfg(test)]
pub(crate) mod adopt_hook {
    use std::cell::RefCell;
    use std::path::Path;

    type Fire = Box<dyn FnMut(&Path) -> bool>;
    type Landed = Box<dyn FnMut(&Path, String) -> String>;

    thread_local! {
        static FIRE: RefCell<Option<Fire>> = RefCell::new(None);
        static LANDED: RefCell<Option<Landed>> = RefCell::new(None);
    }

    pub(crate) fn arm(fire: impl FnMut(&Path) -> bool + 'static) {
        FIRE.with(|f| *f.borrow_mut() = Some(Box::new(fire)));
    }

    pub(crate) fn arm_landed(landed: impl FnMut(&Path, String) -> String + 'static) {
        LANDED.with(|f| *f.borrow_mut() = Some(Box::new(landed)));
    }

    pub(crate) fn disarm() {
        FIRE.with(|f| *f.borrow_mut() = None);
        LANDED.with(|f| *f.borrow_mut() = None);
    }

    pub(super) fn fire(tmp: &Path) -> bool {
        FIRE.with(|f| f.borrow_mut().as_mut().is_none_or(|act| act(tmp)))
    }

    pub(super) fn landed(tmp: &Path, digest: String) -> String {
        LANDED.with(|f| match f.borrow_mut().as_mut() {
            Some(act) => act(tmp, digest),
            None => digest,
        })
    }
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
/// store's base and hashed again: `None` when gone, unreadable, or no
/// longer what was saved (never restored).
fn load(ck: &Ck, digest: &str) -> Option<Vec<u8>> {
    if !is_digest(digest) {
        return None;
    }
    let rel = ck.rel(&format!("{OBJECTS}/{digest}"));
    let read = od_fs::nofollow::read_file_under(&ck.base, Path::new(&rel), MAX_CHECKPOINT_BYTES)
        .ok()??;
    (hex::encode(Sha256::digest(&read.bytes)) == digest).then_some(read.bytes)
}

/// The project's files now, each one's bytes saved in `objects`. A file
/// stamped as in `cache` (and changed well before `cache_at_ns`) whose
/// bytes are saved whole (the blob's size is the file's) is not read
/// again. With no `objects`, each file is only hashed, nothing saved (a
/// keep's plan, [`Store::keep_point_plan`]).
fn take(
    project: &Path,
    objects: Option<&Objects>,
    cache: &[Entry],
    cache_at_ns: i64,
    deadline: Instant,
) -> Taken {
    let seen = match walk(project) {
        Ok(seen) => seen,
        Err(why) => return Taken::cut(Vec::new(), why),
    };
    #[cfg(test)]
    pass(WALK_TAKES.with(std::cell::Cell::get));
    // A file past [`MAX_FILE_BYTES`] is never kept: not counted.
    let total: u64 = seen
        .iter()
        .map(|(_, s)| s.size)
        .filter(|size| *size <= MAX_FILE_BYTES)
        .sum();
    if total > MAX_CHECKPOINT_BYTES {
        return Taken::cut(Vec::new(), NoCheckpoint::TooLarge);
    }
    let cache: HashMap<&str, &Entry> = cache.iter().map(|e| (e.path.as_str(), e)).collect();
    // First what needs no read, for every file: a start cut short below
    // keeps all the earlier ones read, not only up to where it stopped.
    // Else a slow file that changes each turn, early in name order, made a
    // large project start over, and it never got a checkpoint.
    let mut late = false;
    let mut files: Vec<(String, Stamp, Option<Entry>)> = Vec::with_capacity(seen.len());
    for (path, stamp) in seen {
        late = late || clock() > deadline;
        let entry = if stamp.size > MAX_FILE_BYTES {
            Some(Entry::large(path.clone(), stamp))
        } else {
            cache
                .get(path.as_str())
                .filter(|e| {
                    // Once late, its blob is not looked at: the next start
                    // does, before it takes the entry.
                    !e.large
                        && stamp_trusted(&e.stamp, &stamp, cache_at_ns)
                        && (late
                            || objects.is_none_or(|o| o.size_of(&e.digest) == Some(stamp.size)))
                })
                .map(|e| Entry {
                    path: path.clone(),
                    stamp,
                    digest: e.digest.clone(),
                    large: false,
                })
        };
        files.push((path, stamp, entry));
    }
    let mut cut = late.then_some(NoCheckpoint::Slow);
    for (path, stamp, entry) in &mut files {
        if cut.is_some() {
            break;
        }
        if entry.is_some() {
            continue;
        }
        if clock() > deadline {
            cut = Some(NoCheckpoint::Slow);
            break;
        }
        let read = match objects {
            Some(o) => o.keep(project, path, deadline),
            None => open_in(project, path)
                .map_err(|_| NoCheckpoint::Error)
                .and_then(|file| hash_copy(file, None, MAX_FILE_BYTES, deadline)),
        };
        match read {
            Ok(Some(digest)) => {
                *entry = Some(Entry {
                    path: path.clone(),
                    stamp: *stamp,
                    digest,
                    large: false,
                });
            }
            // Grown past the limit since the walk: not kept.
            Ok(None) => *entry = Some(Entry::large(path.clone(), *stamp)),
            // Gone since the walk (an agent's shell): not a file now.
            Err(NoCheckpoint::Error) if gone(project, path) => {}
            Err(why) => cut = Some(why),
        }
    }
    Taken {
        files: files.into_iter().filter_map(|(_, _, e)| e).collect(),
        cut,
    }
}

/// What [`take`] read: every file, or (`cut`) those the cache still tells
/// and those read before it had to stop, each one's bytes saved all the
/// same.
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
// Manifests (#602).

/// One file of a kept manifest: no stamp, so the same files with the same
/// bytes give the same manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PointFile {
    path: String,
    /// Empty for a file over [`MAX_FILE_BYTES`] (`large`): no bytes kept.
    #[serde(default)]
    digest: String,
    #[serde(default)]
    large: bool,
    /// A `large` file's stamp: told changed by it, as [`diff`] tells it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stamp: Option<Stamp>,
}

impl PointFile {
    /// As a manifest [`diff`] reads: a file not `large` is told changed by
    /// its digest alone, so its stamp is not needed.
    fn entry(&self) -> Entry {
        Entry {
            path: self.path.clone(),
            stamp: self.stamp.unwrap_or(Stamp {
                size: 0,
                mtime_ns: 0,
                ctime_ns: 0,
                ino: 0,
            }),
            digest: self.digest.clone(),
            large: self.large,
        }
    }
}

/// The store's `manifests`, opened from its base with no link followed.
/// A manifest is written as a blob is: a new temp file, synced, renamed
/// to `<digest>.json`; [`Self::flush`] syncs the folder once, before a
/// record names what it wrote.
struct Manifests {
    dir: Dir,
    wrote: std::cell::Cell<bool>,
}

impl Manifests {
    fn open(ck: &Ck) -> std::io::Result<Self> {
        let dir = Dir::open_made_each(&ck.base, Path::new(&ck.rel(MANIFESTS)), |parent| {
            sync_folder(parent, false);
            Ok(())
        })?;
        Ok(Self {
            dir,
            wrote: std::cell::Cell::new(false),
        })
    }

    /// Keeps the manifest of `files` and returns its digest: one there
    /// already, whole, is not written again. `None` when it cannot be
    /// written (logged): the turn then has no such point.
    fn keep(&self, ck: &Ck, files: &[Entry]) -> Option<String> {
        let point: Vec<PointFile> = files
            .iter()
            .map(|e| PointFile {
                path: e.path.clone(),
                digest: e.digest.clone(),
                large: e.large,
                stamp: e.large.then_some(e.stamp),
            })
            .collect();
        let bytes = serde_json::to_vec(&point).ok()?;
        let digest = hex::encode(Sha256::digest(&bytes));
        if manifest_holds(ck, &digest) {
            return Some(digest);
        }
        let tmp = format!(".tmp-{}", uuid::Uuid::new_v4().simple());
        let tmp = OsStr::new(&tmp);
        let written = self.dir.new_file(tmp).and_then(|mut f| f.write_all(&bytes));
        if let Err(e) = written {
            tracing::warn!(error = %e, "a turn's manifest cannot be saved");
            let _ = self.dir.remove_file(tmp);
            return None;
        }
        let name = manifest_name(&digest);
        match sync_blob(&self.dir, tmp) {
            Ok(()) => {
                #[cfg(test)]
                SYNCED.with(|s| s.borrow_mut().push(self.dir.path().join(&name)));
            }
            Err(e) => tracing::warn!(error = %e, "a turn's manifest cannot be synced"),
        }
        if let Err(e) = self.dir.rename(tmp, &self.dir, OsStr::new(&name)) {
            tracing::warn!(error = %e, "a turn's manifest cannot be saved");
            let _ = self.dir.remove_file(tmp);
            return None;
        }
        self.wrote.set(true);
        Some(digest)
    }

    /// Syncs `manifests` once, when a manifest was written: before a record
    /// names it.
    fn flush(&self) {
        if self.wrote.replace(false) {
            sync_folder(&self.dir, true);
        }
    }
}

fn manifest_name(digest: &str) -> String {
    format!("{digest}.json")
}

/// The manifest saved under `digest`, read with no link followed below the
/// store's base and hashed again: `None` when gone, unreadable, or no
/// longer what was saved.
fn read_manifest(ck: &Ck, digest: &str) -> Option<Vec<PointFile>> {
    serde_json::from_slice(&manifest_bytes(ck, digest)?).ok()
}

/// The manifest saved under `digest`, as [`read_manifest`] reads it, but
/// not parsed: bytes that hash to `digest` are what [`Manifests::keep`]
/// wrote (#640).
fn manifest_holds(ck: &Ck, digest: &str) -> bool {
    manifest_bytes(ck, digest).is_some()
}

/// The bytes of the manifest saved under `digest`, read with no link
/// followed below the store's base, when they still hash to `digest`.
fn manifest_bytes(ck: &Ck, digest: &str) -> Option<Vec<u8>> {
    if !is_digest(digest) {
        return None;
    }
    let read = od_fs::nofollow::read_file_under(
        &ck.base,
        Path::new(&manifest_rel(ck, digest)),
        MAX_RECORD_BYTES,
    )
    .ok()??;
    (hex::encode(Sha256::digest(&read.bytes)) == digest).then_some(read.bytes)
}

fn manifest_rel(ck: &Ck, digest: &str) -> String {
    ck.rel(&format!("{MANIFESTS}/{}", manifest_name(digest)))
}

/// The manifest `record` names for `side`, and its files, read and hashed
/// again; or why the point cannot be shown. A turn with no checkpoint
/// still has the side that was taken (its start, when its end was not).
fn point_files(
    ck: &Ck,
    record: &Record,
    side: PointSide,
) -> std::result::Result<(String, Vec<PointFile>), NoPoint> {
    let digest = point_named(ck, record, side)?;
    read_manifest(ck, digest)
        .map(|files| (digest.to_owned(), files))
        .ok_or(NoPoint::Gone)
}

/// The manifest `record` names for `side`, hashed again but not parsed
/// ([`manifest_holds`]); or why the point cannot be shown, as
/// [`point_files`] says. `seen` holds what each manifest read gave in this
/// call, by its path: a turn's start is most often the turn before's end,
/// so each is read once (#640).
fn point_manifest(
    ck: &Ck,
    record: &Record,
    side: PointSide,
    seen: &mut HashMap<PathBuf, bool>,
) -> std::result::Result<String, NoPoint> {
    let digest = point_named(ck, record, side)?;
    let holds = *seen
        .entry(ck.base.join(manifest_rel(ck, digest)))
        .or_insert_with(|| manifest_holds(ck, digest));
    if holds {
        Ok(digest.to_owned())
    } else {
        Err(NoPoint::Gone)
    }
}

/// The manifest digest `record` names for `side`, not read; or why the
/// point has none.
fn point_named<'r>(
    ck: &Ck,
    record: &'r Record,
    side: PointSide,
) -> std::result::Result<&'r str, NoPoint> {
    // A keep not done yet (cut short) goes on at the next keep.
    if record.state == CheckpointState::Running
        || (record.kept_from.is_some() && record.ended_at.is_none())
    {
        return Err(NoPoint::Running);
    }
    // An old store (before #565, so before #602) never held a manifest:
    // one named there was put by someone else in the project's folder.
    let named = match side {
        _ if ck.is_legacy() => &None,
        PointSide::Before => &record.start_manifest,
        PointSide::After => &record.end_manifest,
    };
    match named {
        Some(digest) => Ok(digest.as_str()),
        None if record.state == CheckpointState::None => {
            Err(NoPoint::of_reason(record.reason.as_deref()))
        }
        None => Err(NoPoint::NoManifest),
    }
}

/// The most manifests [`BlobCache`] holds: those of the turns kept in a
/// few projects.
const MAX_CACHED_MANIFESTS: usize = 4 * MAX_TURNS_KEPT;
/// The most blob digests [`BlobCache`] holds, 32 bytes each: 64 MiB.
const MAX_CACHED_BLOBS: usize = 1 << 21;

/// The length and modified time of a manifest's file.
type ManifestStamp = (u64, std::time::SystemTime);

/// The blob digests a manifest names, as bytes.
type ManifestBlobs = Arc<Vec<[u8; 32]>>;

/// The blob digests each manifest names, by the manifest's path, for
/// [`sweep`] (#641): a manifest is named by its own hash and never written
/// again, so each turn end would read, hash and parse the same files. An
/// entry is used only while its file has the same length and modified
/// time. It goes when sweep removes its manifest or keeps it no more, when
/// its file is not there, and with every other entry past
/// [`MAX_CACHED_MANIFESTS`] manifests or [`MAX_CACHED_BLOBS`] digests. A
/// manifest changed by hand to the same length and time keeps its old
/// digests: sweep then keeps more blobs, never fewer, and counts their
/// bytes in the limit, so an older turn may go sooner. The cache is the
/// process's: tests on other threads share it.
#[derive(Default)]
struct BlobCache {
    by_path: HashMap<PathBuf, (ManifestStamp, ManifestBlobs)>,
    blobs: usize,
}

impl BlobCache {
    fn get(&self, path: &Path, stamp: ManifestStamp) -> Option<ManifestBlobs> {
        self.by_path
            .get(path)
            .filter(|(at, _)| *at == stamp)
            .map(|(_, blobs)| Arc::clone(blobs))
    }

    fn put(&mut self, path: PathBuf, stamp: ManifestStamp, blobs: ManifestBlobs) {
        self.forget(&path);
        if blobs.len() > MAX_CACHED_BLOBS {
            return;
        }
        if self.by_path.len() >= MAX_CACHED_MANIFESTS || self.blobs + blobs.len() > MAX_CACHED_BLOBS
        {
            self.by_path.clear();
            self.blobs = 0;
        }
        self.blobs += blobs.len();
        self.by_path.insert(path, (stamp, blobs));
    }

    fn forget(&mut self, path: &Path) {
        if let Some((_, blobs)) = self.by_path.remove(path) {
            self.blobs -= blobs.len();
        }
    }

    /// Drops each manifest of the folder `dir` not named in `held`.
    fn forget_unheld(&mut self, dir: &Path, held: &HashSet<String>) {
        let mut freed = 0;
        self.by_path.retain(|path, (_, blobs)| {
            let keep = path.parent() != Some(dir)
                || path
                    .file_name()
                    .and_then(OsStr::to_str)
                    .and_then(|n| n.strip_suffix(".json"))
                    .is_some_and(|d| held.contains(d));
            if !keep {
                freed += blobs.len();
            }
            keep
        });
        self.blobs -= freed;
    }
}

fn blob_cache() -> std::sync::MutexGuard<'static, BlobCache> {
    static CACHE: OnceLock<Mutex<BlobCache>> = OnceLock::new();
    CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The paths [`BlobCache`] holds in the folder `dir`.
#[cfg(test)]
fn cached_in(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = blob_cache()
        .by_path
        .keys()
        .filter(|p| p.parent() == Some(dir))
        .cloned()
        .collect();
    out.sort();
    out
}

/// The blob digests the manifest saved under `digest` names, as
/// [`read_manifest`] reads them (hashed again), from [`BlobCache`] while
/// its file is as it was. The folders above the file are followed for the
/// stat: a hit only gives digests a read checked before.
fn manifest_blobs(ck: &Ck, digest: &str) -> Option<ManifestBlobs> {
    if !is_digest(digest) {
        return None;
    }
    let path = ck.base.join(manifest_rel(ck, digest));
    let stamp = fs::symlink_metadata(&path)
        .ok()
        .filter(fs::Metadata::is_file)
        .and_then(|m| Some((m.len(), m.modified().ok()?)));
    let hit = stamp.and_then(|stamp| blob_cache().get(&path, stamp));
    if hit.is_some() {
        return hit;
    }
    let blobs = read_manifest(ck, digest).map(|files| {
        Arc::new(
            files
                .iter()
                .filter_map(|f| digest_bytes(&f.digest))
                .collect(),
        )
    });
    let mut cache = blob_cache();
    match (stamp, &blobs) {
        (Some(stamp), Some(blobs)) => cache.put(path, stamp, Arc::clone(blobs)),
        _ => cache.forget(&path),
    }
    blobs
}

fn digest_bytes(digest: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    (is_digest(digest) && hex::decode_to_slice(digest, &mut out).is_ok()).then_some(out)
}

/// The most the turns kept may hold ([`MAX_CHECKPOINT_BYTES`]); a test can
/// lower it.
fn kept_limit() -> u64 {
    #[cfg(test)]
    if let Some(limit) = KEPT_LIMIT.with(std::cell::Cell::get) {
        return limit;
    }
    MAX_CHECKPOINT_BYTES
}

#[cfg(test)]
thread_local! {
    /// [`kept_limit`] on this thread, when set.
    static KEPT_LIMIT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

// ---------------------------------------------------------------------------
// Records.

fn record_rel(ck: &Ck, run_id: &str) -> String {
    ck.rel(&format!("{TURNS}/{run_id}.json"))
}

/// How a project's checkpoint folder reads.
enum Folder {
    /// No checkpoint was ever taken.
    Absent,
    /// The store or its `turns` is a link, or no folder.
    Linked,
    Turns(Dir),
}

fn turns_folder(ck: &Ck) -> Folder {
    match Dir::open(&ck.base, Path::new(&ck.rel(TURNS))) {
        Ok(dir) => Folder::Turns(dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Folder::Absent,
        Err(_) => Folder::Linked,
    }
}

/// The record of `run_id`: [`StoreError::CheckpointNotFound`] when there is
/// none, `TurnNotUndoable("linked")` when its folder or file is a link (or
/// cannot be read as one): never taken for none. A record names its run
/// as its file does ([`write_record`]); one that names another run was put
/// there by someone else (an old store is in the project's folder) and is
/// not read: else a move would write it over that run's record.
fn read_record(ck: &Ck, run_id: &str) -> Result<Record> {
    match found_record(ck, run_id) {
        FoundRecord::Read(record) => Ok(*record),
        FoundRecord::Missing => Err(StoreError::CheckpointNotFound),
        FoundRecord::Left | FoundRecord::Waits => Err(StoreError::TurnNotUndoable("linked")),
    }
}

/// What [`found_record`] found.
#[derive(Debug)]
enum FoundRecord {
    Missing,
    Read(Box<Record>),
    /// Never one Contour wrote, now or later: a link, a folder, a FIFO, a
    /// `turns` that is a link, bytes that are not a record, or a record
    /// that names another run.
    Left,
    /// A file there that cannot be read whole now (no permission, past
    /// [`MAX_RECORD_BYTES`], an I/O error): it may be read later, so a
    /// move keeps it, never taken for one to leave.
    Waits,
}

/// The record of `run_id`, as [`read_record`] reads it, with why it is not
/// read: a move tells a record that may be read later from one never ours.
fn found_record(ck: &Ck, run_id: &str) -> FoundRecord {
    let dir = match turns_folder(ck) {
        Folder::Absent => return FoundRecord::Missing,
        Folder::Linked => return FoundRecord::Left,
        Folder::Turns(dir) => dir,
    };
    let name = format!("{run_id}.json");
    match dir.kind_of(OsStr::new(&name)) {
        Ok(None) => return FoundRecord::Missing,
        Ok(Some(Kind::File)) => {}
        Ok(Some(_)) => return FoundRecord::Left,
        Err(_) => return FoundRecord::Waits,
    }
    let read = match od_fs::nofollow::read_file_under(
        &ck.base,
        Path::new(&record_rel(ck, run_id)),
        MAX_RECORD_BYTES,
    ) {
        Ok(Some(read)) => read,
        // A FIFO, or a link put at its name since.
        Ok(None) => return FoundRecord::Left,
        Err(_) => return FoundRecord::Waits,
    };
    match serde_json::from_slice::<Record>(&read.bytes) {
        Ok(record) if record.run_id == run_id => FoundRecord::Read(Box::new(record)),
        _ => FoundRecord::Left,
    }
}

fn write_record(ck: &Ck, record: &Record) -> Result<()> {
    let bytes = serde_json::to_vec(record)?;
    files::replace_atomic(&ck.base, &record_rel(ck, &record.run_id), &bytes)
}

/// Whether the store holds a record of `run_id` (a linked folder or entry
/// counts: reading it says so).
fn holds_record(ck: &Ck, run_id: &str) -> bool {
    match turns_folder(ck) {
        Folder::Absent => false,
        Folder::Linked => true,
        Folder::Turns(dir) => {
            !matches!(dir.kind_of(OsStr::new(&format!("{run_id}.json"))), Ok(None))
        }
    }
}

/// Removes the record of `run_id`, if any.
fn remove_record(ck: &Ck, run_id: &str) {
    if let Folder::Turns(dir) = turns_folder(ck) {
        let _ = dir.remove_file(OsStr::new(&format!("{run_id}.json")));
    }
}

fn read_baseline(ck: &Ck) -> Baseline {
    od_fs::nofollow::read_file_under(&ck.base, Path::new(&ck.rel(BASELINE)), MAX_RECORD_BYTES)
        .ok()
        .flatten()
        .and_then(|r| serde_json::from_slice(&r.bytes).ok())
        .unwrap_or_default()
}

fn write_baseline(ck: &Ck, baseline: &Baseline) {
    let written = serde_json::to_vec(baseline)
        .map_err(StoreError::from)
        .and_then(|bytes| files::replace_atomic(&ck.base, &ck.rel(BASELINE), &bytes));
    if let Err(e) = written {
        tracing::warn!(error = %e, "the checkpoint baseline cannot be saved");
    }
}

/// Drops the oldest turns past [`MAX_TURNS_KEPT`], then while the bytes
/// they hold pass [`MAX_CHECKPOINT_BYTES`]; then every manifest no turn
/// kept names, and every saved blob no turn kept, none of their manifests
/// and not the baseline names. A turn still going is kept. A turn's bytes
/// are its changes' blobs, its manifests' own bytes, and the blobs only its
/// manifests name (#602); a blob of the baseline counts only as a change's.
fn sweep(ck: &Ck) {
    let Folder::Turns(turns) = turns_folder(ck) else {
        return;
    };
    let Ok(objects) = Objects::open(ck) else {
        return;
    };
    let Some(records) = records_in(ck, &turns) else {
        return;
    };
    let mut records: Vec<(String, Record)> = records
        .into_iter()
        .map(|(run, record)| (format!("{run}.json"), record))
        .collect();
    records.sort_by_key(|(_, r)| std::cmp::Reverse(r.ended_at.unwrap_or(r.started_at)));
    let size_of = |d: &str| fs::symlink_metadata(objects.dir.path().join(d)).map_or(0, |m| m.len());
    // The project now: its blobs stay whatever the turns hold, and were
    // never counted in the limit (the start refuses a project past it).
    let baseline: HashSet<String> = read_baseline(ck)
        .files
        .into_iter()
        .map(|e| e.digest)
        .collect();
    let manifests = Dir::open(&ck.base, Path::new(&ck.rel(MANIFESTS))).ok();
    let manifest_size = |d: &str| {
        manifests.as_ref().map_or(0, |m| {
            fs::symlink_metadata(m.path().join(manifest_name(d))).map_or(0, |m| m.len())
        })
    };
    let mut kept: Vec<(String, Record)> = Vec::new();
    let mut held: HashSet<String> = HashSet::new();
    let mut held_manifests: HashSet<String> = HashSet::new();
    let mut bytes = 0u64;
    for (name, record) in records {
        let digests = digests_of(&record);
        let more: u64 = digests
            .iter()
            .filter(|d| !held.contains(*d))
            .map(|d| size_of(d))
            .sum();
        // Its manifests (#602): their own bytes, and the blobs only they
        // hold (a file changed by hand between turns), count as a blob a
        // change names does.
        let named: HashSet<String> = [&record.start_manifest, &record.end_manifest]
            .into_iter()
            .flatten()
            .filter(|d| is_digest(d) && !held_manifests.contains(*d))
            .cloned()
            .collect();
        let mut points: HashSet<String> = HashSet::new();
        for blobs in named.iter().filter_map(|d| manifest_blobs(ck, d)) {
            points.extend(
                blobs
                    .iter()
                    .map(hex::encode)
                    .filter(|d| !held.contains(d) && !digests.contains(d) && !baseline.contains(d)),
            );
        }
        let with_points = more
            + named.iter().map(|d| manifest_size(d)).sum::<u64>()
            + points.iter().map(|d| size_of(d)).sum::<u64>();
        let fits = |more: u64| kept.len() < MAX_TURNS_KEPT && bytes + more <= kept_limit();
        // A keep not done yet (cut short) holds the only bytes of what it
        // wrote over: kept as a turn going is.
        let running = record.state == CheckpointState::Running
            || (record.kept_from.is_some() && record.ended_at.is_none());
        if running || fits(with_points) {
            bytes += with_points;
            held.extend(digests);
            held.extend(points);
            held_manifests.extend(named);
            kept.push((name, record));
        } else if fits(more) {
            // Its manifests do not fit, its changes do (a baseline cut
            // short or unreadable counts the whole project): the turn
            // still undoes, as before #602; its points go.
            bytes += more;
            held.extend(digests);
            kept.push((name, record));
        } else {
            let _ = turns.remove_file(OsStr::new(&name));
        }
    }
    held.extend(baseline);
    blob_cache().forget_unheld(&ck.base.join(ck.rel(MANIFESTS)), &held_manifests);
    if let Some(manifests) = &manifests
        && let Ok(listed) = fs::read_dir(manifests.path())
    {
        for entry in listed.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name
                .strip_suffix(".json")
                .is_some_and(|d| is_digest(d) && !held_manifests.contains(d))
            {
                let _ = manifests.remove_file(OsStr::new(&name));
            }
        }
    }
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

/// Each record in `turns` (the store's, opened by [`turns_folder`]) that
/// reads, with the run id its file is named by; `None` when the folder
/// cannot be listed (never taken for no record).
fn records_in(ck: &Ck, turns: &Dir) -> Option<Vec<(String, Record)>> {
    let entries = fs::read_dir(turns.path()).ok()?;
    Some(
        entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|name| {
                let run = name.strip_suffix(".json")?.to_owned();
                if !is_safe_id(&run) {
                    return None;
                }
                let record = read_record(ck, &run).ok()?;
                Some((run, record))
            })
            .collect(),
    )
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
    // A file kept by its stamp alone names no blob.
    out.retain(|d| is_digest(d));
    out
}

// ---------------------------------------------------------------------------
// Undo and redo, one file.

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

/// What is at the project's `name` now, after a removal refused as not
/// found: its folder gone too (moved away, maybe to come back with the
/// file in it, as an agent's shell swaps a folder) is not "nothing there".
fn left_there(project: &Path, name: &str) -> std::result::Result<Option<Vec<u8>>, SkipReason> {
    match now_in(project, name)? {
        (None, false) => Err(SkipReason::ChangedSince),
        (now, _) => Ok(now),
    }
}

/// What one file holds now (`Ok(None)`: nothing there; a link, a FIFO, a
/// folder or a file too large to compare is `Unreadable`), and whether
/// the file's folder is there.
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

/// One side of a file a turn changed ([`Store::turn_side_file`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideBytes {
    /// The bytes saved, read and hashed again.
    Present(Vec<u8>),
    /// No file on that side.
    Absent,
    /// Not kept (over 25 MB), gone, not a file, or not what was saved.
    Unavailable,
}

/// Which side of a turn a point is (#602).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PointSide {
    /// The project as the turn found it.
    Before,
    /// The project as the turn left it.
    After,
}

/// A point Compare can show (#602): the project at one side of one turn.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    pub run_id: String,
    pub side: PointSide,
}

/// Why a point cannot be shown ([`Store::turn_points`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPoint {
    /// The turn still goes: its points are kept when it ends.
    Running,
    /// Reading the project took longer than [`BUDGET`].
    Slow,
    /// The project was over [`MAX_CHECKPOINT_BYTES`].
    TooLarge,
    /// The project had more than [`MAX_FILES`] files.
    TooMany,
    /// Contour stopped while the turn went.
    Interrupted,
    /// An error while the turn's start or end was read.
    Error,
    /// The record names no manifest: kept by an app before #602, which
    /// kept only the turn's own changes.
    NoManifest,
    /// Its manifest is not there, or not what was saved: it did not fit
    /// in [`MAX_CHECKPOINT_BYTES`], or it changed on disk.
    Gone,
}

impl NoPoint {
    /// The reason a record with no checkpoint (`none`) gives.
    fn of_reason(reason: Option<&str>) -> Self {
        match reason {
            Some("slow") => Self::Slow,
            Some("too_large") => Self::TooLarge,
            Some("too_many") => Self::TooMany,
            Some("interrupted") => Self::Interrupted,
            _ => Self::Error,
        }
    }
}

/// One point of a project's turns ([`Store::turn_points`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnPoint {
    pub point: Point,
    /// When the turn started (ms).
    pub started_at: i64,
    /// Another turn ran at the same time: the point is the project as it
    /// was, whoever wrote it.
    pub overlapped: bool,
    /// Why it cannot be shown; `None`: it can.
    pub unavailable: Option<NoPoint>,
    /// The project here is the one the next point of the list (older)
    /// shows: nothing changed between them (no file changed by hand
    /// between two turns).
    pub same_as_older: bool,
}

/// One file two points differ by ([`Store::points_diff`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointChange {
    pub path: String,
    /// From the first point to the second.
    pub kind: ChangeKind,
    /// A side over [`MAX_FILE_BYTES`]: no bytes kept, told changed by its
    /// stamp.
    pub too_large: bool,
}

/// A file a turn's Compare frame loads ([`Store::turn_compare_file`]).
#[derive(Debug, Clone)]
pub enum CompareFile {
    /// The turn changed it: that side.
    Side(SideBytes),
    /// The turn left it: the project's file now, and where it is.
    Current(Box<od_contracts::ProjectFile>, std::path::PathBuf),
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
        let budget_from = clock();
        let deadline = budget_from + self.checkpoint_budget;
        // The one way to the store: an old one not moved yet stays where
        // it is, and this turn writes nothing, no record either.
        let ck = match self.checkpoint_store(project_id, &project, deadline, true) {
            Ok(ck) => ck,
            Err(why) => {
                tracing::info!(
                    run = run_id,
                    reason = why.as_str(),
                    "no checkpoint for this turn: the old store is not moved yet"
                );
                return;
            }
        };
        let taken_at_ns = now_ns();
        let start = match Objects::open(&ck) {
            Ok(objects) => {
                let cache = read_baseline(&ck);
                let taken = take(
                    &project,
                    Some(&objects),
                    &cache.files,
                    cache.taken_at_ns,
                    deadline,
                );
                #[cfg(test)]
                BUDGETED.with(|t| t.set(clock() - budget_from));
                objects.flush();
                match taken.cut {
                    None => Ok(taken.files),
                    Some(why) => {
                        // What was read stays the baseline: the next turn
                        // reads only the rest (a large project).
                        if !taken.files.is_empty() {
                            write_baseline(
                                &ck,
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
            start_manifest: None,
            end_manifest: None,
            kept_from: None,
        };
        match start {
            Ok(files) => {
                let base = Baseline { taken_at_ns, files };
                write_baseline(&ck, &base);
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
        if let Err(e) = write_record(&ck, &record) {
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
        // At start-up nothing is moved (it may take long): the record is
        // ended where it is.
        let ck = self.located(&project_id, &project, run_id);
        let Ok(mut record) = read_record(&ck, run_id) else {
            return;
        };
        if open || record.state != CheckpointState::Running {
            return;
        }
        record.state = CheckpointState::None;
        record.reason = Some("interrupted".to_owned());
        record.start = None;
        record.ended_at = Some(crate::now_ms());
        if let Err(e) = write_record(&ck, &record) {
            tracing::warn!(run = run_id, error = %e, "the turn's checkpoint cannot be ended");
            return;
        }
        sweep(&ck);
    }

    /// Forgets the turn `run_id` began, never launched: no record stays.
    pub fn drop_checkpoint(&self, project_id: &str, run_id: &str) {
        let Ok(root) = self.root_for(project_id) else {
            return;
        };
        forget_open(&root.dir, run_id);
        // The start wrote only in the project's own store.
        if let Some(ck) = self.store_of(project_id) {
            remove_record(&ck, run_id);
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
        // Only where the start wrote its record: a start that could not
        // move an old store wrote none, and nothing is moved here.
        let Some(ck) = self.store_of(project_id) else {
            return;
        };
        let Ok(mut record) = read_record(&ck, run_id) else {
            return;
        };
        if record.state != CheckpointState::Running {
            // A start with none still saved bytes: those no baseline names
            // go.
            if record.state == CheckpointState::None {
                sweep(&ck);
            }
            return;
        }
        let start = record.start.take();
        let had_start = start.is_some();
        let start = start.unwrap_or_default();
        let taken_at_ns = now_ns();
        let end = match Objects::open(&ck) {
            Ok(objects) => {
                let taken = take(
                    &project,
                    Some(&objects),
                    &start.files,
                    start.taken_at_ns,
                    clock() + END_BUDGET,
                );
                objects.flush();
                taken.cut.map_or(Ok(taken.files), Err)
            }
            Err(_) => Err(NoCheckpoint::Error),
        };
        record.ended_at = Some(crate::now_ms());
        record.overlapped = overlapped;
        let end = match end {
            Ok(files) => {
                record.changes = diff(&start.files, &files, &app);
                record.state = CheckpointState::Done;
                Some(files)
            }
            Err(why) => {
                record.state = CheckpointState::None;
                record.reason = Some(why.as_str().to_owned());
                None
            }
        };
        let kept = !(record.state == CheckpointState::Done && record.changes.is_empty());
        // The project as the turn found it and left it (#602), each blob
        // they name saved and flushed above (its start's by the start):
        // synced before the record names them. Only the start's when its
        // end was not taken. Not one more read of the project.
        if kept {
            match Manifests::open(&ck) {
                Ok(manifests) => {
                    if had_start {
                        record.start_manifest = manifests.keep(&ck, &start.files);
                    }
                    if let Some(files) = &end {
                        record.end_manifest = manifests.keep(&ck, files);
                    }
                    manifests.flush();
                }
                Err(e) => tracing::warn!(error = %e, "a turn's manifests cannot be saved"),
            }
        }
        if let Some(files) = end {
            write_baseline(&ck, &Baseline { taken_at_ns, files });
        }
        if !kept {
            remove_record(&ck, run_id);
        } else if let Err(e) = write_record(&ck, &record) {
            tracing::warn!(run = run_id, error = %e, "the turn's checkpoint cannot be saved");
        }
        sweep(&ck);
    }

    /// The project a run belongs to (its message's conversation). A keep
    /// turn (`keep-<uuid>`, [`Self::keep_point`]) with no message is the
    /// project whose own store holds its record, as that record names it:
    /// a message of it, when one is added, is found first and says the
    /// same.
    ///
    /// # Errors
    /// [`StoreError::CheckpointNotFound`] for a run of no message and no
    /// keep turn.
    pub fn project_of_run(&self, run_id: &str) -> Result<String> {
        let found = self.with_conn(|conn| {
            let found = conn.query_row(
                "SELECT c.project_id FROM messages m JOIN conversations c ON c.id = m.conversation_id \
                 WHERE m.run_id = ?1 LIMIT 1",
                [run_id],
                |row| row.get::<_, String>(0),
            );
            match found {
                Ok(id) => Ok(Some(id)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(e.into()),
            }
        })?;
        match found {
            Some(id) => Ok(id),
            None if is_keep_id(run_id) => self.project_of_keep(run_id),
            None => Err(StoreError::CheckpointNotFound),
        }
    }

    /// The project whose own store holds the keep turn `run_id`, a record
    /// that names that project. Never an old store in a project's folder
    /// (a keep writes only in the data folder's).
    fn project_of_keep(&self, run_id: &str) -> Result<String> {
        if !is_safe_id(run_id) {
            return Err(StoreError::CheckpointNotFound);
        }
        let projects: Vec<String> = self.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT id FROM projects")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        projects
            .into_iter()
            .find(|id| {
                self.store_of(id).is_some_and(|ck| {
                    holds_record(&ck, run_id)
                        && read_record(&ck, run_id)
                            .is_ok_and(|r| r.project_id == *id && r.kept_from.is_some())
                })
            })
            .ok_or(StoreError::CheckpointNotFound)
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
        // Only reads: an old store not moved yet is read where it is.
        let ck = self.located(&project_id, &root.dir, run_id);
        Ok(read_record(&ck, run_id)?.shown())
    }

    /// [`Self::turn_checkpoint`], each change marked as the keep that
    /// writes (the undo of a turn done, the redo of one undone) would find
    /// it, by its own rule ([`found`], #599): `changed_since` when it would
    /// leave the file changed since, a file that cannot be read, or a path
    /// that is no plain path of the project (`BadPath`), so Keep names it
    /// before any write; `missing_blob` when the bytes it would put back are
    /// not there. A file never acted on (over 25 MB, written by the app) is
    /// not read. Only reads: an old store is read where it is.
    ///
    /// # Errors
    /// As [`Self::turn_checkpoint`].
    pub fn turn_checkpoint_changed(&self, run_id: &str) -> Result<TurnCheckpoint> {
        if !is_safe_id(run_id) {
            return Err(StoreError::CheckpointNotFound);
        }
        let project_id = self.project_of_run(run_id)?;
        let root = self.root_for(&project_id)?;
        let ck = self.located(&project_id, &root.dir, run_id);
        let record = read_record(&ck, run_id)?;
        let mut shown = record.shown();
        // The keep that writes: the undo of a turn done, the redo of one
        // undone, read with the rule it acts by (`found`), in its order.
        let way = match record.state {
            CheckpointState::Done => Way::Undo,
            CheckpointState::Undone => Way::Redo,
            _ => return Ok(shown),
        };
        let mut gone = HashSet::new();
        for (i, writes) in acted_order(&record, way) {
            let change = &record.changes[i];
            let res = if writes {
                found(&root.dir, &ck, change, way, &gone).map(|f| {
                    if f.to_bytes.is_none() {
                        gone.insert(path_key(&f.name));
                    }
                })
            } else {
                read_only(&root.dir, change, way, &gone)
            };
            let out = &mut shown.changes[i];
            out.changed_since = matches!(
                res,
                Err(SkipReason::ChangedSince | SkipReason::Unreadable | SkipReason::BadPath)
            );
            out.missing_blob = matches!(res, Err(SkipReason::MissingBlob));
        }
        Ok(shown)
    }

    /// One side of `path` as `run_id`'s turn changed it (#599: Compare):
    /// its saved bytes, read with no link followed below the store and
    /// hashed again ([`load`]). Only reads; an old store is read where it
    /// is, and nothing is moved.
    ///
    /// # Errors
    /// [`StoreError::CheckpointNotFound`] (no such turn), `FileNotFound`
    /// (the turn did not change `path`), `TurnNotUndoable("linked")`.
    pub fn turn_side_file(&self, run_id: &str, path: &str, after: bool) -> Result<SideBytes> {
        if !is_safe_id(run_id) {
            return Err(StoreError::CheckpointNotFound);
        }
        let project_id = self.project_of_run(run_id)?;
        let root = self.root_for(&project_id)?;
        let ck = self.located(&project_id, &root.dir, run_id);
        let record = read_record(&ck, run_id)?;
        // The path as asked first: a turn that renamed a page in case only
        // (`A.html` → `a.html`) changed both names.
        let key = name_key(path);
        let change = record
            .changes
            .iter()
            .find(|c| c.path == path)
            .or_else(|| record.changes.iter().find(|c| name_key(&c.path) == key))
            .ok_or(StoreError::FileNotFound)?;
        let digest = if after { &change.after } else { &change.before };
        Ok(match digest {
            None => SideBytes::Absent,
            Some(d) => load(&ck, d).map_or(SideBytes::Unavailable, SideBytes::Present),
        })
    }

    /// A file the page in a turn's Compare frame loads (#602): its `after`
    /// or before side from the checkpoint when the turn changed `path`
    /// ([`Self::turn_side_file`]), else the file the project holds now. With
    /// the project the run is in. Only reads.
    ///
    /// # Errors
    /// [`StoreError::CheckpointNotFound`] (no such turn), `FileNotFound`
    /// for a path that is not a plain project path, or that leaves the
    /// project (`..`, absolute, a link out), or no such file;
    /// `TurnNotUndoable("linked")`.
    pub fn turn_compare_file(
        &self,
        run_id: &str,
        path: &str,
        after: bool,
    ) -> Result<(String, CompareFile)> {
        if !is_safe_id(run_id) {
            return Err(StoreError::CheckpointNotFound);
        }
        let outside = |e: StoreError| match e {
            StoreError::InvalidPath | StoreError::ReservedPath | StoreError::PathEscape => {
                StoreError::FileNotFound
            }
            e => e,
        };
        let project_id = self.project_of_run(run_id)?;
        let file = match self.turn_side_file(run_id, path, after) {
            Ok(side) => CompareFile::Side(side),
            Err(StoreError::FileNotFound) => {
                let root = self.root_for(&project_id)?;
                let (file, full) = files::stat_file(&root, path).map_err(outside)?;
                CompareFile::Current(Box::new(file), full)
            }
            Err(e) => return Err(e),
        };
        Ok((project_id, file))
    }

    /// Every point of the turns kept in the project `run_id` is in (#602):
    /// after and before each turn, the newest turn first. A point that
    /// cannot be shown is listed with why. Each manifest is read with no
    /// link followed and hashed again ([`read_manifest`]). Records an old
    /// store not moved yet holds are read where they are (they name no
    /// manifest; one of another project that shared its folder is not
    /// listed); nothing is moved. Only reads.
    ///
    /// # Errors
    /// [`StoreError::CheckpointNotFound`] (no such run),
    /// `TurnNotUndoable("linked")` when the project's `turns` is a link or
    /// cannot be listed, project and DB errors.
    pub fn turn_points(&self, run_id: &str) -> Result<Vec<TurnPoint>> {
        if !is_safe_id(run_id) {
            return Err(StoreError::CheckpointNotFound);
        }
        let project_id = self.project_of_run(run_id)?;
        let root = self.root_for(&project_id)?;
        let order = self.run_order(&project_id)?;
        // The project's own store first: a run it holds is read there,
        // as `located` reads it.
        let mut seen = HashSet::new();
        let mut turns: Vec<(Ck, String, Record)> = Vec::new();
        for ck in self
            .store_of(&project_id)
            .into_iter()
            .chain(self.legacy_of(&project_id, &root.dir))
        {
            // The project's own `turns` a link, or not to be listed: said
            // so, never taken for no turn. An old one is never read then
            // (as its move does not).
            let listed = match turns_folder(&ck) {
                Folder::Absent => continue,
                Folder::Turns(dir) => records_in(&ck, &dir),
                Folder::Linked => None,
            };
            let Some(listed) = listed else {
                if ck.is_legacy() {
                    continue;
                }
                return Err(StoreError::TurnNotUndoable("linked"));
            };
            for (run, record) in listed {
                // An old store two projects shared holds the other's too;
                // it is in the project's folder, so a record of a run the
                // project never asked is not one Contour made.
                let theirs = ck.is_legacy()
                    && (record.project_id != project_id || !order.contains_key(&run));
                if !theirs && seen.insert(run.clone()) {
                    turns.push((ck.clone(), run, record));
                }
            }
        }
        turns.sort_by_key(|(_, run, record)| {
            std::cmp::Reverse((record.started_at, order.get(run).copied()))
        });
        let mut points = Vec::with_capacity(turns.len() * 2);
        let mut manifests: Vec<Option<String>> = Vec::with_capacity(turns.len() * 2);
        let mut read = HashMap::new();
        for (ck, run, record) in &turns {
            for side in [PointSide::After, PointSide::Before] {
                let found = point_manifest(ck, record, side, &mut read);
                manifests.push(found.as_ref().ok().cloned());
                points.push(TurnPoint {
                    point: Point {
                        run_id: run.clone(),
                        side,
                    },
                    started_at: record.started_at,
                    overlapped: record.overlapped,
                    unavailable: found.err(),
                    same_as_older: false,
                });
            }
        }
        for (i, pair) in manifests.windows(2).enumerate() {
            points[i].same_as_older = pair[0].is_some() && pair[0] == pair[1];
        }
        Ok(points)
    }

    /// The files `from` and `to` differ by (#602), each point's manifest
    /// read and hashed again, compared by digest ([`diff`]): no file of
    /// the project and no blob is read. `Ok(Err(why))` when a point
    /// cannot be shown (`from`'s first). Only reads.
    ///
    /// # Errors
    /// [`StoreError::CheckpointNotFound`] (no such run, or a point's turn
    /// not kept in that run's project), `TurnNotUndoable("linked")`.
    pub fn points_diff(
        &self,
        run_id: &str,
        from: &Point,
        to: &Point,
    ) -> Result<std::result::Result<Vec<PointChange>, NoPoint>> {
        let (from, to) = match (self.point_at(run_id, from)?, self.point_at(run_id, to)?) {
            (Ok((_, from)), Ok((_, to))) => (from, to),
            (Err(why), _) | (_, Err(why)) => return Ok(Err(why)),
        };
        let entries = |files: &[PointFile]| files.iter().map(PointFile::entry).collect::<Vec<_>>();
        Ok(Ok(diff(&entries(&from), &entries(&to), &[])
            .into_iter()
            .map(|c| PointChange {
                kind: c.kind(),
                path: c.path,
                too_large: c.too_large,
            })
            .collect()))
    }

    /// The bytes of `path` at `point` (#602): its saved blob, read with no
    /// link followed below the store and hashed again ([`load`]).
    /// `Unavailable` when the point cannot be shown, the file is over 25 MB
    /// there, or its blob is gone or not what was saved: never other bytes.
    /// `Absent` when the point has no file of that name, spelled as there
    /// (as [`Self::points_diff`] lists it). Only reads.
    ///
    /// # Errors
    /// As [`Self::points_diff`].
    pub fn point_side_file(&self, run_id: &str, point: &Point, path: &str) -> Result<SideBytes> {
        self.point_file(run_id, point, path, false)
    }

    /// The bytes of `path` at `point` as the page in Compare's frame of
    /// that point loads it (#602): the name spelled as the point holds it,
    /// else the one name there equal by [`name_key`] (a page's `Logo.png`
    /// for its `logo.png`, an NFD spelling), as the project's disk finds
    /// it (invariant 12). Two such names and none spelled so: `Absent`.
    /// Else as [`Self::point_side_file`]. Only reads.
    ///
    /// # Errors
    /// As [`Self::points_diff`].
    pub fn point_frame_file(&self, run_id: &str, point: &Point, path: &str) -> Result<SideBytes> {
        self.point_file(run_id, point, path, true)
    }

    fn point_file(
        &self,
        run_id: &str,
        point: &Point,
        path: &str,
        any_case: bool,
    ) -> Result<SideBytes> {
        let Ok((ck, files)) = self.point_at(run_id, point)? else {
            return Ok(SideBytes::Unavailable);
        };
        // The path as `points_diff` lists it, spelled as the point holds
        // it: a name changed in case only between two points is deleted
        // at one and added at the other, never the other name's bytes.
        let mut file = files.iter().find(|f| f.path == path);
        if file.is_none() && any_case {
            let key = name_key(path);
            let mut alike = files.iter().filter(|f| name_key(&f.path) == key);
            file = alike.next().filter(|_| alike.next().is_none());
        }
        let Some(file) = file else {
            return Ok(SideBytes::Absent);
        };
        // A file over 25 MB names no blob (an empty digest): not loaded.
        Ok(load(&ck, &file.digest).map_or(SideBytes::Unavailable, SideBytes::Present))
    }

    /// The store `point`'s turn is read from in the project of `run_id`,
    /// and the files of its manifest; or why it cannot be shown.
    fn point_at(
        &self,
        run_id: &str,
        point: &Point,
    ) -> Result<std::result::Result<(Ck, Vec<PointFile>), NoPoint>> {
        if !is_safe_id(run_id) || !is_safe_id(&point.run_id) {
            return Err(StoreError::CheckpointNotFound);
        }
        let project_id = self.project_of_run(run_id)?;
        let root = self.root_for(&project_id)?;
        let ck = self.located(&project_id, &root.dir, &point.run_id);
        let record = read_record(&ck, &point.run_id)?;
        // An old store is in the project's folder: its record counts only
        // for a run the project asked.
        if ck.is_legacy()
            && (record.project_id != project_id
                || !matches!(self.project_of_run(&point.run_id), Ok(id) if id == project_id))
        {
            return Err(StoreError::CheckpointNotFound);
        }
        Ok(point_files(&ck, &record, point.side).map(|(_, files)| (ck, files)))
    }

    /// The order the project's runs were asked in: each run's first
    /// message, by when it was added. Two turns started in the same
    /// millisecond are told apart by it.
    fn run_order(&self, project_id: &str) -> Result<HashMap<String, i64>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT m.run_id, MIN(m.rowid) FROM messages m \
                 JOIN conversations c ON c.id = m.conversation_id \
                 WHERE c.project_id = ?1 AND m.run_id IS NOT NULL GROUP BY m.run_id",
            )?;
            let rows = stmt.query_map([project_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
        })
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
    /// file still as the undo left it. The turn's other files that undo
    /// left are never written; each one not as the turn left it is listed.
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
        if self.turn_going(&project_id, &project) {
            return Err(StoreError::TurnNotUndoable("running"));
        }
        #[cfg(test)]
        if let Some(meanwhile) = BEFORE_LOCK.with(std::cell::RefCell::take) {
            meanwhile(self);
        }
        let _guard = self.versions_guard();
        let lock = project_lock(&project);
        let _held = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A turn that began while this waited for the lock.
        if self.turn_going(&project_id, &project) {
            return Err(StoreError::TurnNotUndoable("running"));
        }
        let ck = self.store_to_write(&project_id, &project)?;
        // A record that waits in the old store (a blob not to be read
        // whole, #565): as while no move was made. One moved is never
        // read again.
        let legacy = self.legacy_of(&project_id, &project);
        if !holds_record(&ck, run_id)
            && legacy.as_ref().is_some_and(|legacy| {
                matches!(turns_folder(legacy), Folder::Turns(_)) && holds_record(legacy, run_id)
            })
        {
            return Err(StoreError::TurnNotUndoable("error"));
        }
        let record = read_record(&ck, run_id)?;
        match (record.state, way) {
            (CheckpointState::Running, _) => return Err(StoreError::TurnNotUndoable("running")),
            (CheckpointState::None, _) => return Err(StoreError::TurnNotUndoable("none")),
            _ if record.overlapped => return Err(StoreError::TurnNotUndoable("overlapped")),
            (CheckpointState::Done | CheckpointState::Undoing, Way::Undo)
            | (CheckpointState::Undone | CheckpointState::Redoing, Way::Redo) => {}
            _ => return Err(StoreError::TurnNotUndoable("state")),
        }
        if !matches!(turns_folder(&ck), Folder::Turns(_)) {
            return Err(StoreError::TurnNotUndoable("linked"));
        }
        let record = self.apply_record(&root, &ck, &project_id, record, way, follow)?;
        if record.kept_from.is_some() {
            sweep(&ck);
        }
        Ok(record.shown())
    }

    /// Whether a run of the project goes, or a turn of it is open: an
    /// undo, redo or keep would be taken for its own.
    fn turn_going(&self, project_id: &str, project: &Path) -> bool {
        self.run_going(project_id) || open_turns().get(project).is_some_and(|t| !t.is_empty())
    }

    /// The project's store for an undo, redo or keep: an old one moved
    /// first ([`Self::checkpoint_store`]), else refused (`slow`, `error`).
    fn store_to_write(&self, project_id: &str, project: &Path) -> Result<Ck> {
        self.checkpoint_store(project_id, project, clock() + END_BUDGET, false)
            .map_err(|why| {
                StoreError::TurnNotUndoable(match why {
                    NoCheckpoint::Slow => "slow",
                    _ => "error",
                })
            })
    }

    /// Applies `record` `way` (an undo or a redo; a keep's own writes are
    /// its first redo), the project's lock held and the record's state
    /// checked. Returns the record as it now stands, saved.
    fn apply_record(
        &self,
        root: &ProjectRoot,
        ck: &Ck,
        project_id: &str,
        mut record: Record,
        way: Way,
        follow: Option<&SlideFollow<'_>>,
    ) -> Result<Record> {
        let project = &root.dir;
        let was = record.state;
        // A keep's first writes (or the rest of one cut short): the files
        // it left are listed with what these writes leave.
        let keeping = way == Way::Redo && record.kept_from.is_some() && record.ended_at.is_none();
        let planned_left = if keeping {
            std::mem::take(&mut record.skipped)
        } else {
            Vec::new()
        };
        let todo: Vec<(Change, bool)> = acted_order(&record, way)
            .into_iter()
            .map(|(i, writes)| (record.changes[i].clone(), writes))
            .collect();
        record.state = match way {
            Way::Undo => CheckpointState::Undoing,
            Way::Redo => CheckpointState::Redoing,
        };
        record.skipped.clone_from(&planned_left);
        // Saved before any file changes: one cut short is finished again.
        write_record(ck, &record)?;
        #[cfg(test)]
        if let Some(meanwhile) = BEFORE_WRITES.with(std::cell::RefCell::take) {
            meanwhile(self);
        }
        let mut applied = Vec::new();
        // What each file put back now holds, for the baseline.
        let mut wrote: Vec<(String, Option<String>)> = Vec::new();
        let mut skipped = Vec::new();
        // Files only read (a redo's, that the last undo left): listed, and
        // counted for neither rule below.
        let mut left = Vec::new();
        for (change, writes) in &todo {
            #[cfg(test)]
            if APPLY_STOPS_AFTER
                .with(std::cell::Cell::get)
                .is_some_and(|n| applied.len() + skipped.len() >= n)
            {
                // A crash here: the record as it was saved, nothing after.
                return Err(StoreError::Io(std::io::Error::other("stopped (test)")));
            }
            if !*writes {
                if let Err(reason) = read_only(project, change, way, &HashSet::new()) {
                    left.push(SkippedFile {
                        path: change.path.clone(),
                        reason,
                    });
                }
                continue;
            }
            match self.apply_one(root, ck, project_id, change, way, follow) {
                Ok(()) => {
                    applied.push(change.path.clone());
                    wrote.push((change.path.clone(), sides(change, way).1.map(str::to_owned)));
                }
                Err(reason) => skipped.push(SkippedFile {
                    path: change.path.clone(),
                    reason,
                }),
            }
        }
        // What was put back is what Contour last left there: a keep reads
        // it so, never as changed by hand.
        patch_baseline(ck, project, &wrote);
        // Nothing to put back, every file changed since (#569), or only
        // files never put back (over 25 MB, written by the app): the turn
        // stays as it was. A file always left counts for neither: a turn
        // with one is refused while its other files changed since, and
        // undoes once they are back (#565). Files left for other reasons
        // are listed in an answer, as before.
        let all_changed = skipped
            .iter()
            .filter(|s| !matches!(s.reason, SkipReason::TooLarge | SkipReason::WrittenByApp))
            .all(|s| s.reason == SkipReason::ChangedSince);
        skipped.extend(left);
        if applied.is_empty() && (todo.is_empty() || all_changed) {
            let skipped = planned_left.into_iter().chain(skipped).collect();
            return Err(self.nothing_applied(ck, record, was, way, skipped));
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
        record.skipped = planned_left.into_iter().chain(skipped).collect();
        if keeping {
            end_keep(ck, project, &mut record);
        }
        // The files are as they are now: a record that cannot follow is
        // logged; the next Undo or Redo reads them as done already.
        if let Err(e) = write_record(ck, &record) {
            tracing::warn!(run = %record.run_id, error = %e, "the turn's checkpoint cannot record its undo");
        }
        Ok(record)
    }

    /// Puts the project at `point` (#602) as a new turn, a keep turn: run
    /// id `keep-<uuid>`, its changes from the project now (D) to the point
    /// (T), undone and redone as a turn's ([`Self::undo_turn`]). `run_id` is
    /// any turn of the project (the one whose Compare asks). Refused while
    /// a run goes, as an undo is; the project's lock held throughout.
    ///
    /// A file D and T hold alike (by [`name_key`]) is not touched. One
    /// they differ by is left as it is and listed ([`keep_plan`]) when it
    /// changed since Contour last took the project (the baseline, R: a
    /// file changed by hand), is over 25 MB on a side, has no saved bytes
    /// at T (gone, or not what was saved), or shares its name with another
    /// file. An image of a comment not sent yet is neither written nor
    /// listed ([`Self::without_drafts`]). Every other one is written as a
    /// redo writes ([`Self::apply_one`]):
    /// over a file only while it holds D's bytes, made only where nothing
    /// is, sent to the trash, never through a link; a page gets a Restore
    /// version. Before the first write, every file of D is saved ([`take`]),
    /// D's manifest and the record (`redoing`) are kept: a keep cut short
    /// loses nothing, and the next keep (or a Redo of it) finishes it. Once
    /// done, the project is its end (`end_manifest`), and the baseline names
    /// what it wrote, nothing else.
    ///
    /// # Errors
    /// [`StoreError::CheckpointNotFound`] (no such run, or the point's turn
    /// is not kept in that project: refused before a keep cut short is
    /// finished, nothing written); `TurnNotUndoable`: `running`, `point`
    /// (the point cannot be shown), `slow`, `too_large`, `too_many`,
    /// `error` (the project could not be read whole), `linked`, `same` (the
    /// project is the point already), `changed_since` or `skipped` (every
    /// file it would write is left); project, DB and I/O errors before any
    /// file changed.
    pub fn keep_point(
        &self,
        run_id: &str,
        point: &Point,
        follow: Option<&SlideFollow<'_>>,
    ) -> Result<TurnCheckpoint> {
        if !is_safe_id(run_id) || !is_safe_id(&point.run_id) {
            return Err(StoreError::CheckpointNotFound);
        }
        let project_id = self.project_of_run(run_id)?;
        let root = self.root_for(&project_id)?;
        let project = root.dir.clone();
        if self.turn_going(&project_id, &project) {
            return Err(StoreError::TurnNotUndoable("running"));
        }
        #[cfg(test)]
        if let Some(meanwhile) = BEFORE_LOCK.with(std::cell::RefCell::take) {
            meanwhile(self);
        }
        let _guard = self.versions_guard();
        let lock = project_lock(&project);
        let _held = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A turn that began while this waited for the lock.
        if self.turn_going(&project_id, &project) {
            return Err(StoreError::TurnNotUndoable("running"));
        }
        let ck = self.store_to_write(&project_id, &project)?;
        let turns = match turns_folder(&ck) {
            Folder::Turns(dir) => dir,
            Folder::Absent => return Err(StoreError::CheckpointNotFound),
            Folder::Linked => return Err(StoreError::TurnNotUndoable("linked")),
        };
        // A point not kept in this project is refused before anything is
        // written, a keep cut short too (its own keep finishes it).
        let at = self.located(&project_id, &project, &point.run_id);
        if read_record(&at, &point.run_id)?.project_id != project_id {
            return Err(StoreError::CheckpointNotFound);
        }
        // A keep cut short goes first: it saved what it writes over, and
        // the project is not as either side until it is done.
        let listed = records_in(&ck, &turns).ok_or(StoreError::TurnNotUndoable("linked"))?;
        for (run, record) in listed {
            if record.kept_from.is_none()
                || record.ended_at.is_some()
                || record.state != CheckpointState::Redoing
            {
                continue;
            }
            let same = record.kept_from.as_ref() == Some(point);
            let finished =
                match self.apply_record(&root, &ck, &project_id, record, Way::Redo, follow) {
                    // Every file it has yet to write changed by hand since: it
                    // ends as it stands (its Undo puts back what it wrote), and
                    // never holds up the keeps after it.
                    Err(StoreError::TurnNotUndoable(_)) => close_keep(&ck, &project, &run),
                    finished => finished,
                };
            if same {
                sweep(&ck);
                return finished.map(|r| r.shown());
            }
            if let Err(e) = finished {
                tracing::warn!(run = %run, error = %e, "a keep cut short cannot be finished");
            }
        }
        let Sides { target, now, last } =
            self.keep_sides(&ck, &project_id, &project, point, true)?;
        let (changes, left) = keep_plan(&now, &target, &last, |d| load(&ck, d).is_some());
        let (changes, left) = self.without_drafts(&project_id, changes, left)?;
        if changes.is_empty() {
            return Err(StoreError::TurnNotUndoable(if left.is_empty() {
                "same"
            } else if left.iter().any(|s| s.reason == SkipReason::ChangedSince) {
                "changed_since"
            } else {
                "skipped"
            }));
        }
        // The project as the keep found it, each blob it names saved and
        // flushed by `take`: synced before the record names it.
        let manifests = Manifests::open(&ck).map_err(|_| StoreError::TurnNotUndoable("error"))?;
        let start_manifest = manifests.keep(&ck, &now);
        manifests.flush();
        let record = Record {
            run_id: format!("{KEEP_PREFIX}{}", uuid::Uuid::new_v4().simple()),
            project_id: project_id.clone(),
            started_at: crate::now_ms(),
            ended_at: None,
            state: CheckpointState::Redoing,
            reason: None,
            overlapped: false,
            start: None,
            undone: changes.iter().map(|c| c.path.clone()).collect(),
            changes,
            skipped: left,
            start_manifest,
            end_manifest: None,
            kept_from: Some(point.clone()),
        };
        // Saved before any file changes, by `apply_record`.
        let run = record.run_id.clone();
        match self.apply_record(&root, &ck, &project_id, record, Way::Redo, follow) {
            Ok(record) => {
                sweep(&ck);
                Ok(record.shown())
            }
            // Nothing written (every file changed since it was read): no
            // turn to undo.
            Err(StoreError::TurnNotUndoable(why)) => {
                remove_record(&ck, &run);
                Err(StoreError::TurnNotUndoable(why))
            }
            Err(e) => Err(e),
        }
    }

    /// The keep turns of `run_id`'s project cut short (the app stopped as
    /// one wrote: `redoing`, never ended), each with its point: the next
    /// keep finishes them ([`Self::keep_point`]). Only reads; none for a
    /// run of no project or a project with no store.
    ///
    /// # Errors
    /// DB errors.
    pub fn keeps_cut_short(&self, run_id: &str) -> Result<Vec<(String, Point)>> {
        if !is_safe_id(run_id) {
            return Ok(Vec::new());
        }
        let project_id = match self.project_of_run(run_id) {
            Ok(id) => id,
            Err(StoreError::CheckpointNotFound) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let Some(ck) = self.store_of(&project_id) else {
            return Ok(Vec::new());
        };
        let Folder::Turns(turns) = turns_folder(&ck) else {
            return Ok(Vec::new());
        };
        Ok(records_in(&ck, &turns)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, r)| r.ended_at.is_none() && r.state == CheckpointState::Redoing)
            .filter_map(|(run, r)| r.kept_from.map(|point| (run, point)))
            .collect())
    }

    /// What [`Self::keep_point`] would write and leave now, for Keep to
    /// list the files it leaves before it writes. Only reads: the project
    /// is hashed, never saved; an old store is not moved.
    ///
    /// # Errors
    /// As [`Self::keep_point`], but `same`, `changed_since` and `skipped`:
    /// those are plans too.
    pub fn keep_point_plan(&self, run_id: &str, point: &Point) -> Result<KeepPlan> {
        if !is_safe_id(run_id) || !is_safe_id(&point.run_id) {
            return Err(StoreError::CheckpointNotFound);
        }
        let project_id = self.project_of_run(run_id)?;
        let root = self.root_for(&project_id)?;
        let ck = self
            .store_of(&project_id)
            .ok_or(StoreError::CheckpointNotFound)?;
        let Sides { target, now, last } =
            self.keep_sides(&ck, &project_id, &root.dir, point, false)?;
        let (changes, left) = keep_plan(&now, &target, &last, |d| load(&ck, d).is_some());
        let (changes, left) = self.without_drafts(&project_id, changes, left)?;
        Ok(KeepPlan {
            writes: changes
                .into_iter()
                .map(|c| PointChange {
                    kind: c.kind(),
                    path: c.path,
                    too_large: false,
                })
                .collect(),
            left,
        })
    }

    /// A keep's plan without the images of comments not sent yet (draft
    /// uploads, od-server invariant 6): a keep never writes, trashes or
    /// lists one, by [`path_key`] (`Pin.png` for `pin.png`). It stays as the
    /// project holds it; its comment, sent or released, decides.
    fn without_drafts(
        &self,
        project_id: &str,
        mut changes: Vec<Change>,
        mut left: Vec<SkippedFile>,
    ) -> Result<(Vec<Change>, Vec<SkippedFile>)> {
        let drafts: HashSet<String> = self
            .unclaimed_draft_uploads(project_id)?
            .iter()
            .map(|p| path_key(p))
            .collect();
        changes.retain(|c| !drafts.contains(&path_key(&c.path)));
        left.retain(|s| !drafts.contains(&path_key(&s.path)));
        Ok((changes, left))
    }

    /// The point a keep goes to (T, its manifest read and hashed again),
    /// the project now (D: each file's bytes saved when `save`, else only
    /// hashed) and the baseline (R).
    fn keep_sides(
        &self,
        ck: &Ck,
        project_id: &str,
        project: &Path,
        point: &Point,
        save: bool,
    ) -> Result<Sides> {
        let at = self.located(project_id, project, &point.run_id);
        let record = read_record(&at, &point.run_id)?;
        if record.project_id != project_id {
            return Err(StoreError::CheckpointNotFound);
        }
        let (_, target) = point_files(&at, &record, point.side)
            .map_err(|_| StoreError::TurnNotUndoable("point"))?;
        let last = read_baseline(ck);
        let deadline = clock() + END_BUDGET;
        let taken = if save {
            let objects = Objects::open(ck).map_err(|_| StoreError::TurnNotUndoable("error"))?;
            let taken = take(
                project,
                Some(&objects),
                &last.files,
                last.taken_at_ns,
                deadline,
            );
            objects.flush();
            taken
        } else {
            take(project, None, &last.files, last.taken_at_ns, deadline)
        };
        if let Some(why) = taken.cut {
            return Err(StoreError::TurnNotUndoable(why.as_str()));
        }
        Ok(Sides {
            target,
            now: taken.files,
            last: last.files,
        })
    }

    /// An undo or redo that put no file back (#569): the turn stays as it
    /// was (Undo still offered, or Redo), and the answer says why: every
    /// file that may change changed since (`changed_since`), or nothing
    /// to put back, or only files never put back (`skipped`).
    fn nothing_applied(
        &self,
        ck: &Ck,
        mut record: Record,
        was: CheckpointState,
        way: Way,
        skipped: Vec<SkippedFile>,
    ) -> StoreError {
        record.state = match (way, was) {
            // An undo cut short stays one: what it did is kept.
            (Way::Undo, CheckpointState::Undoing) => CheckpointState::Undoing,
            (Way::Undo, _) => CheckpointState::Done,
            (Way::Redo, CheckpointState::Redoing) => CheckpointState::Redoing,
            (Way::Redo, _) => CheckpointState::Undone,
        };
        let why = if skipped.iter().any(|s| s.reason == SkipReason::ChangedSince) {
            "changed_since"
        } else {
            "skipped"
        };
        record.skipped = skipped;
        if let Err(e) = write_record(ck, &record) {
            tracing::warn!(run = %record.run_id, error = %e, "the turn's checkpoint cannot be put back");
        }
        StoreError::TurnNotUndoable(why)
    }

    /// Applies one file's change `way`. `Ok` when the file now holds the
    /// side it goes to (already did, too).
    fn apply_one(
        &self,
        root: &ProjectRoot,
        ck: &Ck,
        project_id: &str,
        change: &Change,
        way: Way,
        follow: Option<&SlideFollow<'_>>,
    ) -> std::result::Result<(), SkipReason> {
        let project = &root.dir;
        let Found {
            name,
            to_bytes,
            now,
            done,
        } = found(project, ck, change, way, &HashSet::new())?;
        if done {
            return Ok(());
        }
        let page = is_html_name(&name);
        match (now, to_bytes) {
            // The turn's file goes to the trash, as a delete the user asks.
            (Some(_), None) => {
                match self.delete_file_held(root, project_id, &name, Removal::Trash(self.bin())) {
                    Ok(()) => Ok(()),
                    Err(e) => removal_refused(&e, || left_there(project, &name)),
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

// ---------------------------------------------------------------------------
// Where a project's store is, and the move of an old one (#565).

/// Makes `<data>/checkpoints` (`base`) where it is not there, and syncs the
/// data folder its name is in. One there already (a link a user made to
/// keep it on another disk too) is taken as it is.
fn make_store_root(base: &Path) -> std::io::Result<()> {
    let Some(data) = base.parent() else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    fs::create_dir_all(data)?;
    match fs::create_dir(base) {
        Ok(()) => {
            sync_folder(&Dir::open(data, Path::new(""))?, false);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

/// Whether the project's own store `ck` is marked [`MOVED`], its folder
/// opened with no link followed: an error when it cannot be told (never
/// taken for "not moved").
fn is_moved(ck: &Ck) -> std::io::Result<bool> {
    let dir = match Dir::open(&ck.base, Path::new(&ck.prefix)) {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    Ok(dir.kind_of(OsStr::new(MOVED))?.is_some())
}

/// Marks the project's own store `ck` [`MOVED`]: an empty file, made new
/// in its folder. With `make` the folder is made first where it is not
/// there (another project of the folder with no turn yet: an old record
/// planted later for one of its runs must not move); else one not there
/// is not made (the moving project's store, made by a start: an undo or
/// redo makes none). One not made is logged: the next call looks at the
/// old folder again.
fn mark_moved(ck: &Ck, make: bool) {
    let open = if make {
        Dir::open_made_each(&ck.base, Path::new(&ck.prefix), |parent| {
            sync_folder(parent, false);
            Ok(())
        })
    } else {
        Dir::open(&ck.base, Path::new(&ck.prefix))
    };
    let made = open.and_then(|dir| match dir.new_file(OsStr::new(MOVED)) {
        Ok(file) => {
            drop(file);
            sync_folder(&dir, false);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    });
    if let Err(e) = made {
        tracing::warn!(error = %e, "the checkpoint store cannot be marked moved");
    }
}

/// Entries of an old store that Contour made: only these go once it moved.
const LEGACY_ENTRIES: [&str; 4] = [OBJECTS, TURNS, BASELINE, ".gitignore"];

impl Store {
    /// `<data>/checkpoints/<project id>`; `None` for an id that is no
    /// plain name.
    pub(crate) fn store_of(&self, project_id: &str) -> Option<Ck> {
        is_safe_id(project_id).then(|| Ck {
            base: self.data_dir().root().join(STORE_ROOT),
            prefix: project_id.to_owned(),
        })
    }

    /// The project's store, an old one in its folder moved into it first
    /// ([`Self::adopt`]): the one way a start, end, undo or redo reaches
    /// its store. While an old store is not moved (out of time, a copy
    /// that does not match), it is an error and nothing is written: the
    /// old store stays whole until a later call moves it. A record that
    /// waits (a blob not to be read whole) stops nothing: the store is
    /// used, the old one stays. A start (`make`) makes the project's own
    /// store first, so that the move can mark it ([`MOVED`]) before the
    /// turn's agent runs; an undo, redo or keep makes none.
    fn checkpoint_store(
        &self,
        project_id: &str,
        project: &Path,
        deadline: Instant,
        make: bool,
    ) -> std::result::Result<Ck, NoCheckpoint> {
        let ck = self.store_of(project_id).ok_or(NoCheckpoint::Error)?;
        // The app's own folder, in the data folder: made new, its name
        // synced before a blob below it is.
        make_store_root(&ck.base).map_err(|_| NoCheckpoint::Error)?;
        if make {
            Dir::open_made_each(&ck.base, Path::new(&ck.prefix), |parent| {
                sync_folder(parent, false);
                Ok(())
            })
            .map_err(|_| NoCheckpoint::Error)?;
        }
        self.adopt(project_id, project, deadline)?;
        Ok(ck)
    }

    /// Where the record of `run_id` is read, moving nothing (a `GET`, the
    /// start-up): the project's store, or the old one in its folder when
    /// only that holds it and it is not moved yet ([`Self::legacy_of`]).
    fn located(&self, project_id: &str, project: &Path, run_id: &str) -> Ck {
        // Never taken, so no mark is skipped here: `store_of` is `None`
        // only for an id that is no plain name (`is_safe_id`), whatever is
        // on the disk (a project with no store yet has its `Ck`). Each
        // caller got `project` from `root_for` with this id before, and
        // `get_project` refuses such an id (`ProjectNotFound`), a project
        // opened from a folder too.
        let Some(ck) = self.store_of(project_id) else {
            return Ck::legacy(project);
        };
        match self.legacy_of(project_id, project) {
            Some(legacy) if !holds_record(&ck, run_id) && holds_record(&legacy, run_id) => legacy,
            _ => ck,
        }
    }

    /// The old store in `project`'s folder, while it may still hold a
    /// record to move; `None` once the project's own store says it moved
    /// ([`MOVED`]), or cannot say: the old store is where an agent writes,
    /// so after its one move it is never read, listed or moved again.
    fn legacy_of(&self, project_id: &str, project: &Path) -> Option<Ck> {
        match self.store_of(project_id).map(|ck| is_moved(&ck)) {
            Some(Ok(true) | Err(_)) => None,
            // `None`: never, as in [`Self::located`].
            Some(Ok(false)) | None => Some(Ck::legacy(project)),
        }
    }

    /// Moves the old store `<project>/.checkpoints` (before #565) into the
    /// data folder. Each record goes to the store of its project (two
    /// projects opened from one folder shared it), unless that store has
    /// one of the same run already; its blobs go first, each copy read
    /// back and checked. Run again it carries on where it stopped. A
    /// record that cannot be read whole now, or one with a blob that
    /// cannot (no permission, past the old limit), or whose run or project
    /// the database cannot read now, waits: the others move, `Ok`. A blob that is a
    /// link, a folder or no file is left, as no undo ever read it. Only
    /// once every record is in does the old folder go: the entries
    /// Contour made in it, then the folder if nothing else is left. An old
    /// store or `turns` that is a link is never read or removed.
    /// Once every record is in, or there was no old store, the store of
    /// every project of the folder is marked [`MOVED`]
    /// ([`Self::mark_folder_moved`]): no later call reads the old folder.
    /// While a record waits, or the old folder cannot be read now (the
    /// project's folder away, `turns` not to be opened), none is marked.
    fn adopt(
        &self,
        project_id: &str,
        project: &Path,
        deadline: Instant,
    ) -> std::result::Result<(), NoCheckpoint> {
        let ck = self.store_of(project_id).ok_or(NoCheckpoint::Error)?;
        match is_moved(&ck) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            // The project's own store cannot be read (a link): nothing
            // moves into it, and its reads say why.
            Err(_) => return Ok(()),
        }
        let legacy = Ck::legacy(project);
        match Dir::open(project, Path::new("")).map(|d| d.kind_of(OsStr::new(CHECKPOINT_ROOT))) {
            Ok(Ok(Some(Kind::Dir))) => {}
            // None, a link, a file: nothing of ours to move, ever.
            Ok(Ok(_)) => {
                self.mark_folder_moved(project_id, project, &BTreeSet::new());
                return Ok(());
            }
            Ok(Err(_)) => return Err(NoCheckpoint::Error),
            // The project's folder is away (a disk not there now): nothing
            // to move now.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(NoCheckpoint::Error),
        }
        let runs: Vec<String> = match turns_folder(&legacy) {
            Folder::Absent => Vec::new(),
            // A `turns` that is a link (or cannot be opened, or listed):
            // no record of it is read or moved, nothing of the old store
            // goes, and new turns keep their own store (#565). A link was
            // never Contour's: no record of it ever will be.
            Folder::Linked => {
                if matches!(
                    Dir::open(project, Path::new(CHECKPOINT_ROOT))
                        .map(|d| d.kind_of(OsStr::new(TURNS))),
                    Ok(Ok(Some(Kind::Link)))
                ) {
                    self.mark_folder_moved(project_id, project, &BTreeSet::new());
                }
                return Ok(());
            }
            Folder::Turns(dir) => match fs::read_dir(dir.path()) {
                Ok(entries) => entries
                    .flatten()
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter_map(|n| n.strip_suffix(".json").map(str::to_owned))
                    .filter(|run| is_safe_id(run))
                    .collect(),
                Err(_) => return Ok(()),
            },
        };
        // A record with a blob not to be read whole now waits in the old
        // store, which then stays; the others move, and new turns go on.
        let mut waiting = false;
        // Each project a record went to: marked with the one moving.
        let mut owners = BTreeSet::new();
        for run in runs {
            if clock() > deadline {
                return Err(NoCheckpoint::Slow);
            }
            // A record that cannot be read now (no permission, too
            // large) waits, as a blob does: the old store stays with it.
            // One never ours (a link, not a record) was never undoable: left.
            let mut record = match found_record(&legacy, &run) {
                FoundRecord::Read(record) => *record,
                FoundRecord::Waits => {
                    tracing::warn!(run = %run, "an old checkpoint record cannot be read: it waits in the project folder");
                    waiting = true;
                    continue;
                }
                FoundRecord::Missing | FoundRecord::Left => continue,
            };
            // The old store is from before #565, so before #602: a keep
            // turn or a manifest named there was put by someone else in
            // the project's folder. The keep is left; no manifest moves.
            if record.kept_from.is_some() {
                continue;
            }
            record.start_manifest = None;
            record.end_manifest = None;
            // The database cannot say now whose record it is: it waits,
            // as the old store does with it, never taken for none of ours.
            let Some(owner) = self.owner_of(&record.project_id, project_id, project) else {
                waiting = true;
                continue;
            };
            if owner != record.project_id {
                record.project_id = owner.clone();
            }
            match self.project_of_run(&run) {
                Ok(id) if id == owner => {}
                // A run its project never asked: not a record Contour made.
                Ok(_) | Err(StoreError::CheckpointNotFound) => continue,
                Err(e) => {
                    tracing::warn!(run = %run, error = %e, "an old checkpoint's run cannot be read: it waits in the project folder");
                    waiting = true;
                    continue;
                }
            }
            let ck = self.store_of(&owner).ok_or(NoCheckpoint::Error)?;
            // A project of the same folder whose store is marked took its
            // records once: one found for it now was put there since. A
            // mark that cannot be read makes the record wait.
            match is_moved(&ck) {
                Ok(false) => {}
                Ok(true) => continue,
                Err(_) => {
                    waiting = true;
                    continue;
                }
            }
            if holds_record(&ck, &run) {
                continue;
            }
            let digests = digests_of(&record);
            let old = match old_objects(&legacy) {
                Ok(old) => old,
                Err(()) => {
                    waiting = true;
                    continue;
                }
            };
            // Told before any blob is hashed: a record that waits costs
            // each turn a look at its blobs, never a read of their bytes.
            let mut readable = Vec::new();
            let mut waits = false;
            if let Some(old) = &old {
                for digest in digests {
                    match old_blob(old, &digest) {
                        OldBlob::Readable => readable.push(digest),
                        OldBlob::Spoilt => {}
                        OldBlob::Waits => {
                            waits = true;
                            break;
                        }
                    }
                }
            }
            if waits {
                tracing::warn!(run = %run, "an old checkpoint cannot be read whole: it waits in the project folder");
                waiting = true;
                continue;
            }
            let objects = Objects::open(&ck).map_err(|_| NoCheckpoint::Error)?;
            if let Some(old) = &old {
                for digest in &readable {
                    objects.adopt_blob(old, digest, deadline)?;
                }
            }
            objects.flush();
            write_record(&ck, &record).map_err(|_| NoCheckpoint::Error)?;
            owners.insert(owner);
        }
        if waiting {
            return Ok(());
        }
        // Every record is in: what Contour made in the old folder goes.
        let dir =
            Dir::open(project, Path::new(CHECKPOINT_ROOT)).map_err(|_| NoCheckpoint::Error)?;
        for name in LEGACY_ENTRIES {
            match dir.remove_tree(OsStr::new(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    tracing::warn!(error = %e, "the old checkpoint folder cannot be removed");
                    // Its records are all in: what is left is never read.
                    self.mark_folder_moved(project_id, project, &owners);
                    return Ok(());
                }
                _ => {}
            }
        }
        // `rmdir`: never a link, never a folder that holds something else.
        if let Err(e) = fs::remove_dir(project.join(CHECKPOINT_ROOT)) {
            tracing::info!(error = %e, "the old checkpoint folder holds other files: left");
        }
        self.mark_folder_moved(project_id, project, &owners);
        Ok(())
    }

    /// Marks [`MOVED`] the store of `moving`, of each project in `owners`
    /// (a record of the old store went to it) and of every other project
    /// opened from the same folder `project`: the old store is the
    /// folder's, so once its move is done none of them reads it again.
    /// Else an agent of one project could plant there a record for a run
    /// of another, whose Undo would then write the agent's bytes. Called
    /// only once no record waits. A project the database cannot list now
    /// is not marked (its next call looks again); `owners` are marked all
    /// the same.
    fn mark_folder_moved(&self, moving: &str, project: &Path, owners: &BTreeSet<String>) {
        let mut marked = owners.clone();
        marked.insert(moving.to_owned());
        match self.list_projects() {
            Ok(all) => marked.extend(
                all.into_iter()
                    .filter(|p| {
                        self.project_root(p)
                            .is_ok_and(|root| root.dir.as_path() == project)
                    })
                    .map(|p| p.id),
            ),
            Err(e) => {
                tracing::warn!(error = %e, "the projects of the folder cannot be listed: only the moving one is marked");
            }
        }
        for id in &marked {
            if let Some(ck) = self.store_of(id) {
                mark_moved(&ck, id != moving);
            }
        }
    }

    /// The project an old record goes to: the one it names when that one
    /// is opened from this same folder, else the project moving it. `None`
    /// when the database cannot read the project it names (the record
    /// waits: it may be that one's).
    fn owner_of(&self, named: &str, moving: &str, project: &Path) -> Option<String> {
        if named == moving || !is_safe_id(named) {
            return Some(moving.to_owned());
        }
        match self.root_for(named) {
            Ok(root) if root.dir.as_path() == project => Some(named.to_owned()),
            Ok(_) | Err(StoreError::ProjectNotFound | StoreError::InvalidId) => {
                Some(moving.to_owned())
            }
            Err(_) => None,
        }
    }

    /// Removes the store of a project being deleted: the app's own data,
    /// so for good (od-store invariant 17).
    pub(crate) fn remove_checkpoints(&self, project_id: &str) {
        let Some(ck) = self.store_of(project_id) else {
            return;
        };
        blob_cache().forget_unheld(&ck.base.join(ck.rel(MANIFESTS)), &HashSet::new());
        match od_fs::at::remove_tree(&ck.base, Path::new(&ck.prefix)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                tracing::warn!(project = project_id, error = %e, "the project's checkpoints cannot be removed");
            }
            _ => {}
        }
    }
}

/// The changes an undo or redo acts on, as indexes into `record.changes`,
/// in the order it acts: files go first, then are written over, then made,
/// so a page the turn renamed in case only (`A.html` → `a.html`) is taken
/// away before it is made again. A redo acts on what the last undo took.
///
/// Each index comes with whether the keep writes it. A redo writes only
/// what the last undo took; the turn's other files it may act on (not over
/// 25 MB, not the app's), which that undo left, it only reads, to list each
/// one not as the turn left it ([`read_only`]): Keep B would leave them
/// (#599, after an undo that skipped a file).
fn acted_order(record: &Record, way: Way) -> Vec<(usize, bool)> {
    let undone: HashSet<String> = record.undone.iter().map(|p| path_key(p)).collect();
    let mut todo: Vec<(usize, bool)> = (0..record.changes.len())
        .filter_map(|i| {
            let change = &record.changes[i];
            let writes = way == Way::Undo || undone.contains(&path_key(&change.path));
            (writes || !(change.app_written || change.too_large)).then_some((i, writes))
        })
        .collect();
    todo.sort_by_key(|&(i, _)| {
        let (from, to) = sides(&record.changes[i], way);
        match (from.is_some(), to.is_some()) {
            (true, false) => 0,
            (true, true) => 1,
            _ => 2,
        }
    });
    todo
}

/// Whether a file a keep only reads ([`acted_order`]) holds the side it
/// goes to: `Ok` when it does, else why it is left (`ChangedSince`, a file
/// that cannot be read, `BadPath`). No saved bytes are read: nothing is
/// written, so a side's blob gone does not turn the keep off. `gone` as in
/// [`found`].
fn read_only(
    project: &Path,
    change: &Change,
    way: Way,
    gone: &HashSet<String>,
) -> std::result::Result<(), SkipReason> {
    if change.app_written {
        return Err(SkipReason::WrittenByApp);
    }
    if change.too_large {
        return Err(SkipReason::TooLarge);
    }
    let name = acted_name(project, &change.path).ok_or(SkipReason::BadPath)?;
    let (_, to) = sides(change, way);
    let now = if gone.contains(&path_key(&name)) {
        None
    } else {
        now_in(project, &name)?.0
    };
    if digest_of(now.as_deref()).as_deref() == to {
        Ok(())
    } else {
        Err(SkipReason::ChangedSince)
    }
}

/// What an undo or redo finds for one change before it writes.
struct Found {
    /// The name it acts on, spelled as on disk.
    name: String,
    /// The bytes it puts there; `None`: the file goes.
    to_bytes: Option<Vec<u8>>,
    /// What the file holds now.
    now: Option<Vec<u8>>,
    /// It holds the side it goes to already: nothing to write.
    done: bool,
}

/// One change applied `way`, read and not acted on: what [`Store::apply_one`]
/// would write, or why it leaves the file. The one rule of the undo and of
/// Compare's question (`changed_since`, #599). `gone` holds the path keys
/// of files the same undo took away before this one (read as no file).
fn found(
    project: &Path,
    ck: &Ck,
    change: &Change,
    way: Way,
    gone: &HashSet<String>,
) -> std::result::Result<Found, SkipReason> {
    if change.app_written {
        return Err(SkipReason::WrittenByApp);
    }
    if change.too_large {
        return Err(SkipReason::TooLarge);
    }
    let name = acted_name(project, &change.path).ok_or(SkipReason::BadPath)?;
    let (from, to) = sides(change, way);
    let to_bytes = match to {
        Some(d) => Some(load(ck, d).ok_or(SkipReason::MissingBlob)?),
        None => None,
    };
    let (now, folder_there) = if gone.contains(&path_key(&name)) {
        (None, true)
    } else {
        now_in(project, &name)?
    };
    let now_digest = digest_of(now.as_deref());
    let done = if now_digest.as_deref() == to {
        // Its folder gone too (moved away, maybe to come back): not
        // where the turn left it, so not taken for done.
        if to.is_none() && !folder_there && from.is_some() {
            return Err(SkipReason::ChangedSince);
        }
        true
    } else if now_digest.as_deref() == from {
        false
    } else {
        return Err(SkipReason::ChangedSince);
    };
    Ok(Found {
        name,
        to_bytes,
        now,
        done,
    })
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
/// A file over [`MAX_FILE_BYTES`] on either side is told changed by its
/// stamp, and the change is `too_large`.
fn diff(start: &[Entry], end: &[Entry], app: &[(String, bool)]) -> Vec<Change> {
    let mut sides: BTreeMap<&str, (Option<&Entry>, Option<&Entry>)> = BTreeMap::new();
    for e in start {
        sides.entry(&e.path).or_default().0 = Some(e);
    }
    for e in end {
        sides.entry(&e.path).or_default().1 = Some(e);
    }
    sides
        .into_iter()
        .filter(|(_, (b, a))| match (b, a) {
            (Some(b), Some(a)) if b.large || a.large => b.large != a.large || b.stamp != a.stamp,
            (Some(b), Some(a)) => b.digest != a.digest,
            (None, None) => false,
            _ => true,
        })
        .map(|(path, (before, after))| Change {
            path: path.to_owned(),
            before: before.map(|e| e.digest.clone()),
            after: after.map(|e| e.digest.clone()),
            app_written: written_by_app(app, path),
            too_large: before.is_some_and(|e| e.large) || after.is_some_and(|e| e.large),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Keep a point (#602).

/// What [`Store::keep_point_plan`] says a keep would do now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeepPlan {
    /// The files it writes, from the project now to the point.
    pub writes: Vec<PointChange>,
    /// The files it leaves as they are, with why.
    pub left: Vec<SkippedFile>,
}

/// The three sides a keep reads ([`Store::keep_sides`]).
struct Sides {
    /// The point it goes to.
    target: Vec<PointFile>,
    /// The project now.
    now: Vec<Entry>,
    /// The baseline: the project as Contour last took it.
    last: Vec<Entry>,
}

/// What a keep does to each name (by [`path_key`]) the project `now` (D)
/// or the point `target` (T) holds: the changes it writes, D → T, and the
/// files it leaves, with why. A file D and T hold alike is neither. Left:
/// over 25 MB on a side (`TooLarge`); not as the baseline `last` (R) has
/// it, so changed or added or deleted by hand since (`ChangedSince`); T's
/// bytes not saved whole (`blob_ok` false: `MissingBlob`); a name two
/// files of D or T share, on a disk that tells them apart (`NameTaken`). A
/// change names the file as T spells it (as D does when T has none): the
/// write acts on the name as on disk ([`acted_name`]).
fn keep_plan(
    now: &[Entry],
    target: &[PointFile],
    last: &[Entry],
    blob_ok: impl Fn(&str) -> bool,
) -> (Vec<Change>, Vec<SkippedFile>) {
    type Both<'a> = (Vec<&'a Entry>, Vec<&'a PointFile>);
    let mut names: BTreeMap<String, Both<'_>> = BTreeMap::new();
    for e in now {
        names.entry(path_key(&e.path)).or_default().0.push(e);
    }
    for f in target {
        names.entry(path_key(&f.path)).or_default().1.push(f);
    }
    let mut lasts: HashMap<String, Vec<&Entry>> = HashMap::new();
    for e in last {
        lasts.entry(path_key(&e.path)).or_default().push(e);
    }
    let leave = |path: &str, reason| SkippedFile {
        path: path.to_owned(),
        reason,
    };
    let mut writes = Vec::new();
    let mut left = Vec::new();
    for (key, (d, t)) in names {
        let (d, t) = match (d.as_slice(), t.as_slice()) {
            ([], [t]) => (None, Some(*t)),
            ([d], []) => (Some(*d), None),
            ([d], [t]) => (Some(*d), Some(*t)),
            _ => {
                let mut a: Vec<(&str, &str, bool)> = d
                    .iter()
                    .map(|e| (e.path.as_str(), e.digest.as_str(), e.large))
                    .collect();
                let mut b: Vec<(&str, &str, bool)> = t
                    .iter()
                    .map(|f| (f.path.as_str(), f.digest.as_str(), f.large))
                    .collect();
                a.sort_unstable();
                b.sort_unstable();
                if a != b {
                    let paths: std::collections::BTreeSet<&str> =
                        a.iter().chain(&b).map(|(p, _, _)| *p).collect();
                    left.extend(paths.into_iter().map(|p| leave(p, SkipReason::NameTaken)));
                }
                continue;
            }
        };
        let alike = match (d, t) {
            (Some(d), Some(t)) if d.large || t.large => {
                d.large && t.large && t.stamp == Some(d.stamp)
            }
            (Some(d), Some(t)) => d.digest == t.digest,
            _ => false,
        };
        if alike {
            continue;
        }
        let path = t.map_or_else(|| d.map(|e| e.path.clone()), |f| Some(f.path.clone()));
        let Some(path) = path else { continue };
        if d.is_some_and(|e| e.large) || t.is_some_and(|f| f.large) {
            left.push(leave(&path, SkipReason::TooLarge));
            continue;
        }
        let as_last = match (d, lasts.get(&key).map(Vec::as_slice)) {
            (None, None | Some([])) => true,
            (Some(d), Some([r])) => !r.large && r.digest == d.digest,
            _ => false,
        };
        if !as_last {
            left.push(leave(&path, SkipReason::ChangedSince));
            continue;
        }
        if t.is_some_and(|f| !blob_ok(&f.digest)) {
            left.push(leave(&path, SkipReason::MissingBlob));
            continue;
        }
        writes.push(Change {
            path,
            before: d.map(|e| e.digest.clone()),
            after: t.map(|f| f.digest.clone()),
            app_written: false,
            too_large: false,
        });
    }
    (writes, left)
}

/// Puts in the baseline what an undo, redo or keep wrote: each file of
/// `wrote` (its path, and the digest it now holds; `None`: it went)
/// replaces the baseline's entry of that name (by [`path_key`]). The rest
/// stays as the last take found it: a file changed by hand since is still
/// told so ([`keep_plan`]). An entry put here is stamped after the
/// baseline was taken, so never trusted by its stamp ([`stamp_trusted`]):
/// the next start reads it again.
fn patch_baseline(ck: &Ck, project: &Path, wrote: &[(String, Option<String>)]) {
    if wrote.is_empty() {
        return;
    }
    let mut baseline = read_baseline(ck);
    let keys: HashSet<String> = wrote.iter().map(|(p, _)| path_key(p)).collect();
    baseline
        .files
        .retain(|e| !keys.contains(&path_key(&e.path)));
    for (path, digest) in wrote {
        let (Some(digest), Some(name)) = (digest, acted_name(project, path)) else {
            continue;
        };
        let meta = Dir::parent_of(project, Path::new(&name))
            .and_then(|(dir, file)| fs::symlink_metadata(dir.path().join(file)));
        if let Ok(meta) = meta
            && meta.is_file()
        {
            baseline.files.push(Entry {
                path: name,
                stamp: Stamp::of(&meta),
                digest: digest.clone(),
                large: false,
            });
        }
    }
    baseline.files.sort_by(|a, b| a.path.cmp(&b.path));
    write_baseline(ck, &baseline);
}

/// Ends a keep turn's writes: when, and the project as it left them (its
/// end point, `end_manifest`, each blob saved as a turn's end saves it).
/// One not taken in time has no end point; the keep still undoes.
fn end_keep(ck: &Ck, project: &Path, record: &mut Record) {
    record.ended_at = Some(crate::now_ms());
    let Ok(objects) = Objects::open(ck) else {
        return;
    };
    let cache = read_baseline(ck);
    let taken = take(
        project,
        Some(&objects),
        &cache.files,
        cache.taken_at_ns,
        clock() + END_BUDGET,
    );
    objects.flush();
    if taken.cut.is_some() {
        return;
    }
    match Manifests::open(ck) {
        Ok(manifests) => {
            record.end_manifest = manifests.keep(ck, &taken.files);
            manifests.flush();
        }
        Err(e) => tracing::warn!(error = %e, "a keep's manifest cannot be saved"),
    }
}

/// Ends the keep `run` cut short whose rest wrote nothing (every file it
/// had yet to write changed since): `done` as it stands, its end taken. It
/// keeps every byte it wrote over, so its Undo puts back what it wrote.
fn close_keep(ck: &Ck, project: &Path, run: &str) -> Result<Record> {
    let mut record = read_record(ck, run)?;
    record.state = CheckpointState::Done;
    record.undone = Vec::new();
    end_keep(ck, project, &mut record);
    write_record(ck, &record)?;
    Ok(record)
}

/// What [`BEFORE_LOCK`] and [`BEFORE_WRITES`] run.
#[cfg(test)]
type Meanwhile = Box<dyn FnOnce(&Store)>;

#[cfg(test)]
thread_local! {
    /// An undo, redo or keep on this thread stops (as a crash would) once
    /// it acted on this many files (`Some(0)`: before the first).
    static APPLY_STOPS_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// Runs once as an undo, redo or keep on this thread, past its first
    /// check of a run going, is about to wait for the project's lock: a
    /// turn that begins then.
    static BEFORE_LOCK: std::cell::RefCell<Option<Meanwhile>> =
        const { std::cell::RefCell::new(None) };
    /// Runs once as an undo, redo or keep on this thread saved its record
    /// and is about to write its first file: an agent writing then.
    static BEFORE_WRITES: std::cell::RefCell<Option<Meanwhile>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
#[path = "checkpoint_tests.rs"]
mod tests;
