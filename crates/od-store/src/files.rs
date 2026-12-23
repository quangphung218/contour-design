//! File operations inside one project folder. All names go through
//! [`resolve_safe_real`]; listing skips hidden entries, generated trees,
//! symlinks and `.artifact.json` sidecars. Reads follow a symlink; nothing
//! is written, deleted or moved through one (see `through_link`), so the
//! file or folder it points to is never changed under another name.
//!
//! `through_link` checks by path, for the error a caller sees; the act
//! itself goes through descriptors opened from the project folder with no
//! link followed ([`od_fs::at`]): an agent's shell that swaps a folder on
//! the way for a link after the check gets the act refused, never landed
//! in the folder the link points at. No `std::fs` write, delete or rename
//! by path here (`tests/name_key.rs`, `Rule::PathWrite`).

use crate::error::{Result, StoreError};
use crate::paths::{
    as_on_disk, assert_visible_for_import, is_app_dir_name, is_ignored_dir_name,
    is_uncopied_dir_name, kind_for, mime_for, resolve_safe_real, sanitize_path, through_link,
    to_project_path, upload_name, validate_project_path,
};
use od_contracts::{ProjectFile, UploadedFile};
use od_fs::at::{self, Dir};
use serde_json::Value;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub(crate) const ARTIFACT_SUFFIX: &str = ".artifact.json";

/// The most read of one sidecar; the app writes 16 KB of metadata at most.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

/// A project folder plus whether it is a user folder (folder import), which
/// tightens the hidden-segment rule.
#[derive(Debug, Clone)]
pub struct ProjectRoot {
    pub dir: PathBuf,
    pub imported: bool,
}

impl ProjectRoot {
    fn resolve(&self, name: &str) -> Result<PathBuf> {
        assert_visible_for_import(name, self.imported)?;
        resolve_safe_real(&self.dir, name)
    }

    /// The HTML file to show for the project: `preferred` (its declared
    /// entry) if it exists, else `index.html`, else the first top-level
    /// HTML file by name. Looks at one directory only, so it stays cheap
    /// for a whole project list.
    #[must_use]
    pub fn cover_html(&self, preferred: Option<&str>) -> Option<String> {
        let is_html = |n: &str| {
            let n = n.to_ascii_lowercase();
            n.ends_with(".html") || n.ends_with(".htm")
        };
        let exists = |n: &str| self.resolve(n).is_ok_and(|p| p.is_file());
        if let Some(p) = preferred.filter(|p| is_html(p) && exists(p)) {
            return Some(p.to_owned());
        }
        if exists("index.html") {
            return Some("index.html".to_owned());
        }
        let mut names: Vec<String> = fs::read_dir(&self.dir)
            .ok()?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| !n.starts_with('.') && is_html(n))
            .collect();
        names.sort();
        names.into_iter().next()
    }

    fn real_dir(&self) -> PathBuf {
        fs::canonicalize(&self.dir).unwrap_or_else(|_| self.dir.clone())
    }

    /// Makes sure the root exists before a write. A managed folder is
    /// created; an imported (user) folder must already exist, so a write
    /// never recreates e.g. an unplugged drive's path on the system disk.
    ///
    /// # Errors
    /// [`StoreError::ProjectFolderMissing`] for a missing imported folder.
    pub fn ensure_exists(&self) -> Result<()> {
        if self.imported {
            if self.dir.is_dir() {
                Ok(())
            } else {
                Err(StoreError::ProjectFolderMissing)
            }
        } else {
            Ok(fs::create_dir_all(&self.dir)?)
        }
    }
}

pub(crate) fn mtime_ms(meta: &fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// The sidecar of `rel`. An agent can write the folder: no link below `root`
/// is followed (a copy would hold what it points at), no FIFO waited on.
fn read_artifact_manifest(root: &Path, rel: &str) -> Option<Value> {
    let sidecar = format!("{rel}{ARTIFACT_SUFFIX}");
    let raw = od_fs::nofollow::read_text_under(root, Path::new(&sidecar), MAX_MANIFEST_BYTES)?;
    serde_json::from_str::<Value>(&raw)
        .ok()
        .filter(Value::is_object)
}

fn describe(root: &Path, rel: String, meta: &fs::Metadata) -> ProjectFile {
    let manifest = read_artifact_manifest(root, &rel);
    let artifact_kind = manifest
        .as_ref()
        .and_then(|m| m.get("kind"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    ProjectFile {
        kind: kind_for(&rel),
        mime: mime_for(&rel).to_owned(),
        name: rel.clone(),
        path: rel,
        entry_type: "file".to_owned(),
        size: meta.len(),
        mtime: mtime_ms(meta),
        artifact_kind,
        artifact_manifest: manifest,
    }
}

/// Recursive listing, newest first.
///
/// # Errors
/// I/O errors other than a missing project folder.
pub fn list_files(root: &ProjectRoot) -> Result<Vec<ProjectFile>> {
    let mut out = Vec::new();
    collect(&root.dir, "", &mut out, None)?;
    newest_first(&mut out);
    Ok(out)
}

fn newest_first(files: &mut [ProjectFile]) {
    files.sort_by(|a, b| {
        b.mtime
            .total_cmp(&a.mtime)
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// What a Duplicate or a ZIP of a project takes ([`files_to_copy`]).
#[derive(Debug, Default)]
pub struct CopyList {
    /// Newest first.
    pub files: Vec<ProjectFile>,
    pub left_out: LeftPaths,
}

impl CopyList {
    /// The size of its files together.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// Paths a copy does not hold, for the user: never the app's own folders
/// ([`is_app_dir_name`]).
#[derive(Debug, Default)]
pub struct LeftPaths {
    /// Links, files whose name the copy cannot take, files and folders this
    /// user cannot read, and those gone (or renamed) since they were listed.
    pub files: Vec<String>,
    /// Folders left out by name ([`is_uncopied_dir_name`]).
    pub folders: Vec<String>,
    /// Every `.artifact.json` seen, not named by [`Self::into_names`]: a
    /// Duplicate names each it has not made again with its file.
    pub(crate) sidecars: Vec<String>,
}

impl LeftPaths {
    /// The paths, what the user is least likely to expect first, as a
    /// message names only a few: files, then folders, hidden ones last.
    #[must_use]
    pub fn into_names(mut self) -> Vec<String> {
        let hidden = |f: &str| f.rsplit('/').next().is_some_and(|n| n.starts_with('.'));
        self.files.sort();
        // One asked for by itself and with its folder.
        self.files.dedup();
        self.folders
            .sort_by(|a, b| hidden(a).cmp(&hidden(b)).then_with(|| a.cmp(b)));
        self.files.append(&mut self.folders);
        self.files
    }
}

/// Every file a copy of the project must hold: what [`list_files`] lists,
/// and the folders it does not show (`vendor`, `dist`, `build`…), whose
/// files a page can load (#662). Hidden files stay out, and no link is
/// followed, as in the listing. A folder that cannot be read is left out
/// and named; a file is opened only to be copied ([`open_to_copy`]).
///
/// # Errors
/// As [`list_files`].
pub fn files_to_copy(root: &ProjectRoot) -> Result<CopyList> {
    let mut list = CopyList::default();
    collect(&root.dir, "", &mut list.files, Some(&mut list.left_out))?;
    newest_first(&mut list.files);
    Ok(list)
}

/// Opens `name` of a [`CopyList`] to copy it, long after the listing as may
/// be: no link put there since, at any level, is followed. `None` when no
/// regular file has that name now: the copy names it, as its folder may
/// only have a new name.
///
/// # Errors
/// The open's; `PermissionDenied` for a file this user cannot read, which a
/// copy leaves out and names.
pub fn open_to_copy(root: &ProjectRoot, name: &str) -> std::io::Result<Option<fs::File>> {
    od_fs::at::open_regular(&root.dir, Path::new(name))
}

/// Whether the disk of `dir` has room for `bytes` more; a disk that does
/// not say (Windows here) is tried.
///
/// # Errors
/// [`StoreError::StorageFull`].
pub(crate) fn room_for(dir: &Path, bytes: u64) -> Result<()> {
    #[cfg(unix)]
    if let Ok(disk) = nix::sys::statvfs::statvfs(dir) {
        // Their widths differ by system (u32 blocks on macOS).
        #[allow(clippy::useless_conversion)]
        let (blocks, size) = (
            u64::from(disk.blocks_available()),
            u64::from(disk.fragment_size()),
        );
        if blocks.saturating_mul(size) < bytes {
            return Err(StoreError::StorageFull);
        }
    }
    #[cfg(not(unix))]
    let _ = (dir, bytes);
    Ok(())
}

/// Lists `dir` into `out`: for the files panel, or for a copy when
/// `left_out` is given, which then gets what the copy does not take.
fn collect(
    dir: &Path,
    rel_dir: &str,
    out: &mut Vec<ProjectFile>,
    mut left_out: Option<&mut LeftPaths>,
) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        // The project's own folder: not made yet, or an error.
        Err(err) if rel_dir.is_empty() => {
            return match err.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(StoreError::from_read_io(err)),
            };
        }
        // One folder no one may read (a database's data in `build`) stops
        // no copy of the rest.
        Err(err) => return leave_unread(err, rel_dir.to_owned(), left_out),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // A hidden file is never listed or copied; a hidden folder left out
        // of a copy is told, below.
        if name.starts_with('.') && (left_out.is_none() || !entry.file_type()?.is_dir()) {
            continue;
        }
        let rel = if rel_dir.is_empty() {
            name.clone()
        } else {
            format!("{rel_dir}/{name}")
        };
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            match left_out.as_deref_mut() {
                None if is_ignored_dir_name(&name) => {}
                Some(left) if is_uncopied_dir_name(&name) => {
                    if !is_app_dir_name(&name) {
                        left.folders.push(rel);
                    }
                }
                // Its files would have no path that opens them (below).
                Some(left) if entry.file_name().to_str().is_none() => left.files.push(rel),
                left => collect(&entry.path(), &rel, out, left)?,
            }
            continue;
        }
        // A name that is no UTF-8 (Linux) opens nothing by its lossy form.
        if (file_type.is_symlink() || entry.file_name().to_str().is_none())
            && let Some(left) = left_out.as_deref_mut()
        {
            left.files.push(rel);
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        if name.ends_with(ARTIFACT_SUFFIX) {
            if let Some(left) = left_out.as_deref_mut() {
                left.sidecars.push(rel);
            }
            continue;
        }
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            // A folder that lists its names and opens none of them.
            Err(err) => {
                leave_unread(err, rel, left_out.as_deref_mut())?;
                continue;
            }
        };
        let project_root = project_root_of(dir, rel_dir);
        out.push(describe(&project_root, rel, &meta));
    }
    Ok(())
}

/// `rel`, seen in the folder above it, could not be read: a copy names it
/// and goes on, gone too (it may only have a new name). The files panel
/// passes over one gone.
fn leave_unread(err: std::io::Error, rel: String, left_out: Option<&mut LeftPaths>) -> Result<()> {
    use std::io::ErrorKind as K;
    match (err.kind(), left_out) {
        (K::NotFound | K::NotADirectory | K::PermissionDenied, Some(left)) => {
            left.files.push(rel);
            Ok(())
        }
        (K::NotFound | K::NotADirectory, None) => Ok(()),
        _ => Err(StoreError::from_read_io(err)),
    }
}

/// Walks `rel_dir`'s segment count back up from `dir` to the project root.
fn project_root_of(dir: &Path, rel_dir: &str) -> PathBuf {
    let depth = rel_dir.split('/').filter(|s| !s.is_empty()).count();
    let mut root = dir.to_path_buf();
    for _ in 0..depth {
        root.pop();
    }
    root
}

/// Resolves an existing file and describes it without reading its bytes.
///
/// # Errors
/// Path errors, [`StoreError::FileNotFound`] when it is missing or not a
/// regular file, [`StoreError::NoReadPermission`] when the OS refuses.
pub fn stat_file(root: &ProjectRoot, name: &str) -> Result<(ProjectFile, PathBuf)> {
    let full = root.resolve(name).map_err(|err| match err {
        // A folder on the way that cannot be opened: nothing is written here.
        StoreError::NoWritePermission(_) => StoreError::NoReadPermission,
        err => err,
    })?;
    let meta = fs::metadata(&full).map_err(StoreError::from_read_io)?;
    if !meta.is_file() {
        return Err(StoreError::FileNotFound);
    }
    let real_root = root.real_dir();
    let rel = to_project_path(&real_root, &full);
    Ok((describe(&real_root, rel, &meta), full))
}

/// # Errors
/// See [`stat_file`].
pub fn read_file(root: &ProjectRoot, name: &str) -> Result<(ProjectFile, Vec<u8>)> {
    let (file, full) = stat_file(root, name)?;
    let bytes = fs::read(&full).map_err(StoreError::from_read_io)?;
    Ok((file, bytes))
}

/// The most an editor opens of one file (Markdown, a sketch): what
/// [`read_regular`] reads at most.
pub const MAX_EDIT_BYTES: u64 = 32 * 1024 * 1024;

/// Reads `name` (spelled as on disk by the caller) for an editor and for
/// the compare of its save, one function for both (#438): a regular file
/// only, no link at its last component, no wait on a FIFO swapped in
/// after the stat, at most [`MAX_EDIT_BYTES`]. A file there that cannot be
/// read so is a 400 (`BadRequest`), never taken for a missing one.
///
/// # Errors
/// [`StoreError::FileNotFound`] when there is no file; `BadRequest` for a
/// link, a FIFO or a file too large; read errors.
pub fn read_regular(root: &ProjectRoot, name: &str) -> Result<(ProjectFile, Vec<u8>)> {
    let (file, full) = stat_file(root, name)?;
    match od_fs::nofollow::read_file(&full, MAX_EDIT_BYTES) {
        Ok(Some(read)) => Ok((file, read.bytes)),
        Ok(None) => Err(StoreError::BadRequest(
            "not a regular file (a link or a FIFO): it cannot be edited here".to_owned(),
        )),
        Err(od_fs::nofollow::TreeError::TooLarge) => Err(StoreError::BadRequest(
            "file too large to edit here".to_owned(),
        )),
        Err(od_fs::nofollow::TreeError::Io(e)) => Err(StoreError::from_read_io(e)),
    }
}

/// When a write reaches the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Durability {
    /// Each file synced before it is put in place.
    Now,
    /// Into a folder nobody sees yet (a staged project, #439): its caller
    /// flushes the whole folder once, [`flush_staged`]. A sync per file
    /// cost about 6 ms each on a Mac (`F_FULLFSYNC`).
    Later,
}

#[cfg(test)]
thread_local! {
    /// Files synced by this thread (a test counts a copy's syncs).
    pub(crate) static SYNCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn sync_now(file: &fs::File, durability: Durability) -> std::io::Result<()> {
    if durability == Durability::Later {
        return Ok(());
    }
    #[cfg(test)]
    SYNCS.with(|n| n.set(n.get() + 1));
    file.sync_data()
}

/// Puts what was written into `dir` (a staged project) on the disk at
/// once: Linux `syncfs` on its file system; macOS `sync` then one
/// `F_FULLFSYNC` (the drive's cache); elsewhere the OS writes it out in its
/// own time. It syncs the whole disk, so it waits on what other programs
/// wrote too (seconds, past 120 s on a busy CI runner): logged past
/// [`SLOW_FLUSH`]. A checkpoint syncs its own files instead.
///
/// # Errors
/// The open's or the sync's.
pub fn flush_staged(dir: &Path) -> Result<()> {
    let started = std::time::Instant::now();
    let flushed = flush_disk(dir);
    let took = started.elapsed();
    if is_slow_flush(took) {
        tracing::warn!(
            ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
            "a copied project's flush to the disk was slow: another program is writing much"
        );
    }
    flushed
}

/// A [`flush_staged`] past this is logged.
const SLOW_FLUSH: std::time::Duration = std::time::Duration::from_secs(1);

fn is_slow_flush(took: std::time::Duration) -> bool {
    took > SLOW_FLUSH
}

fn flush_disk(dir: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let folder = fs::File::open(dir)?;
        nix::unistd::syncfs(&folder).map_err(std::io::Error::from)?;
    }
    #[cfg(target_os = "macos")]
    {
        nix::unistd::sync();
        fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = dir;
    Ok(())
}

/// A test's agent: a write straight to disk (an agent's shell, no store,
/// no lock) made at the moment [`write_atomic`] has its temp file for a
/// path ready and has not yet moved it into place. Built for this crate's
/// tests and, with the `test-hooks` feature (a dev-dependency only), for
/// the daemon's.
#[cfg(any(test, feature = "test-hooks"))]
pub mod agent_hook {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    type Hook = (PathBuf, usize, Box<dyn FnMut() + Send>);

    /// Keyed by the whole path: tests running at once never meet.
    static HOOKS: Mutex<Vec<Hook>> = Mutex::new(Vec::new());

    fn hooks() -> std::sync::MutexGuard<'static, Vec<Hook>> {
        HOOKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Runs `write` the next `times` times the store writes `path`.
    pub fn arm(path: &Path, times: usize, write: impl FnMut() + Send + 'static) {
        let mut hooks = hooks();
        hooks.retain(|(at, _, _)| at != path);
        hooks.push((path.to_owned(), times, Box::new(write)));
    }

    /// Whether a write armed at `path` has not run yet.
    #[must_use]
    pub fn armed(path: &Path) -> bool {
        hooks().iter().any(|(at, _, _)| at == path)
    }

    /// Forgets what is armed at `path`.
    pub fn disarm(path: &Path) {
        hooks().retain(|(at, _, _)| at != path);
    }

    pub(super) fn fire(path: &Path) {
        let hook = {
            let mut hooks = hooks();
            hooks
                .iter()
                .position(|(at, _, _)| at == path)
                .map(|i| hooks.swap_remove(i))
        };
        // Run with the list unlocked: the write may go through the store.
        if let Some((at, times, mut write)) = hook {
            write();
            if times > 1 {
                hooks().push((at, times - 1, write));
            }
        }
    }
}

/// How [`write_atomic`] puts the finished temp file in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Replace whatever is at the target.
    Overwrite,
    /// Fail with [`StoreError::FileExists`] if the target exists, atomically
    /// (no check-then-write race between concurrent writers).
    CreateNew,
    /// [`Place::CreateNew`] into a staged project nobody sees yet (#439,
    /// [`create_file_exact_staged`] only): no temp file, the target itself
    /// is made new (`O_EXCL`, no link followed) and written; a write that
    /// fails removes what it made. Nobody reads the folder until it is
    /// flushed and renamed in, and a copy cut short is swept whole (#523).
    CreateStaged,
}

/// Writes `rel` under `base` (both spelled by the caller) through a temp
/// file in its folder, then moves it into place: `rename` to overwrite,
/// [`place_new`] (fails if the target exists) to create. The folder (made
/// where missing) is opened from `base` with no link followed, and the
/// temp file and the move go through its descriptor ([`Dir`]): a folder on
/// the way swapped for a link meanwhile is refused, never written in.
fn write_atomic(
    base: &Path,
    rel: &str,
    bytes: &[u8],
    place: Place,
    durability: Durability,
) -> Result<()> {
    match write_atomic_over(base, rel, bytes, place, durability, None)? {
        Over::Written(()) => Ok(()),
        // Nothing was expected, so nothing moved.
        Over::Moved(_) => Err(StoreError::Conflict("the file moved on".to_owned())),
    }
}

/// What a write over a page found once its bytes were ready.
#[derive(Debug)]
pub enum Over<T> {
    /// Written.
    Written(T),
    /// Not written: the file no longer held what the caller read (an
    /// agent's shell wrote or deleted it meanwhile). It holds this now
    /// (`None`: no file).
    Moved(Option<Vec<u8>>),
}

/// The most [`holds_now`] reads to compare: a page past it cannot be
/// compared, so it is not written over.
const MAX_COMPARE_BYTES: u64 = 64 * 1024 * 1024;

/// What `name` in `dir` holds, read with no link followed and no wait on a
/// FIFO (`None`: nothing there). A link, a FIFO, a folder or a file past
/// [`MAX_COMPARE_BYTES`] there cannot be compared: `BadRequest`.
fn holds_now(dir: &Dir, name: &OsStr) -> Result<Option<Vec<u8>>> {
    let unreadable =
        || StoreError::BadRequest("the file is no longer one that can be written over".to_owned());
    match od_fs::nofollow::read_file(&dir.path().join(name), MAX_COMPARE_BYTES) {
        Ok(Some(read)) => Ok(Some(read.bytes)),
        // Not opened: no file there, or one that is no regular file (a
        // link, a FIFO, a folder), which cannot be compared.
        Ok(None) if matches!(dir.kind_of(name), Ok(None)) => Ok(None),
        Ok(None) | Err(od_fs::nofollow::TreeError::TooLarge) => Err(unreadable()),
        Err(od_fs::nofollow::TreeError::Io(e)) => Err(StoreError::from_read_io(e)),
    }
}

/// [`write_atomic`]; with `was` given (an overwrite only), the target is
/// read again once the temp file is ready, right before the rename, and
/// replaced only while it still holds `was` (`None`: no file). An agent's
/// shell writes a page with no lock of the store, so this compare is what
/// keeps its write from being overwritten unseen. The window left is from
/// that read to the `rename`: no write, no sync between them.
fn write_atomic_over(
    base: &Path,
    rel: &str,
    bytes: &[u8],
    place: Place,
    durability: Durability,
    was: Option<Option<&[u8]>>,
) -> Result<Over<()>> {
    // A turn open now never undoes what the app writes (#525).
    crate::checkpoints::note_app_write(base, rel, false);
    let (dirs, name) = at::split(Path::new(rel)).map_err(|_| StoreError::InvalidPath)?;
    let dir = Dir::open_made(base, &dirs.iter().collect::<PathBuf>())?;
    if place == Place::CreateStaged {
        #[cfg(any(test, feature = "test-hooks"))]
        agent_hook::fire(&base.join(rel));
        return match write_new_in_place(&dir, name, bytes) {
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(StoreError::FileExists)
            }
            other => Ok(Over::Written(other?)),
        };
    }
    let tmp = format!(".od-tmp-{}", uuid::Uuid::new_v4().simple());
    let tmp = OsStr::new(&tmp);
    let ready = (|| -> std::io::Result<()> {
        let mut file = dir.new_file(tmp)?;
        file.write_all(bytes)?;
        sync_now(&file, durability)?;
        drop(file);
        Ok(())
    })();
    #[cfg(any(test, feature = "test-hooks"))]
    agent_hook::fire(&base.join(rel));
    let moved = match (&ready, was) {
        (Ok(()), Some(was)) if place == Place::Overwrite => match holds_now(&dir, name) {
            Ok(now) if now.as_deref() == was => None,
            Ok(now) => Some(Ok(now)),
            Err(err) => Some(Err(err)),
        },
        _ => None,
    };
    if let Some(moved) = moved {
        let _ = dir.remove_file(tmp);
        return moved.map(Over::Moved);
    }
    let result = ready.and_then(|()| match place {
        Place::Overwrite => dir.rename(tmp, &dir, name).map(|()| Placed::Renamed),
        Place::CreateNew | Place::CreateStaged => place_new(
            bytes,
            durability,
            || claim_new(&dir, tmp, name),
            || dir.hard_link(tmp, &dir, name),
            || dir.new_file(name),
        ),
    });
    #[cfg(test)]
    place_hooks::PLACED.with(|p| p.set(result.as_ref().ok().copied()));
    // Renamed, the temp name is the file's now: nothing of ours to remove.
    if !matches!(result, Ok(Placed::Renamed)) {
        let _ = dir.remove_file(tmp);
    }
    match result {
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(StoreError::FileExists),
        other => Ok(Over::Written(other.map(drop)?)),
    }
}

/// Makes `name` in `dir` new (`O_EXCL`, no link followed) and writes
/// `bytes` there, unsynced ([`Place::CreateStaged`]). A write that fails
/// removes the file it made, never one that was there.
fn write_new_in_place(dir: &Dir, name: &OsStr, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = dir.new_file(name)?;
    let written = file.write_all(bytes);
    #[cfg(test)]
    let written = written.and_then(|()| place_hooks::staged_write());
    drop(file);
    if written.is_err() {
        let _ = dir.remove_file(name);
    }
    written
}

/// Moves the finished temp file `tmp` to `name` in one step, never over
/// anything there ([`Dir::rename_no_replace`]). Elsewhere (Windows):
/// `Unsupported`, so [`place_new`] links it as before.
fn claim_new(dir: &Dir, tmp: &OsStr, name: &OsStr) -> std::io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        dir.rename_no_replace(tmp, dir, name)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (dir, tmp, name);
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// Replaces `rel` under `base` with `bytes` through a temp file and a
/// rename: a reader never sees a partial file, and a link at `rel` is
/// replaced (the rename acts on the name), never written through; no
/// folder on the way that is a link is followed.
///
/// # Errors
/// I/O errors.
pub(crate) fn replace_atomic(base: &Path, rel: &str, bytes: &[u8]) -> Result<()> {
    write_atomic(base, rel, bytes, Place::Overwrite, Durability::Now)
}

/// How [`place_new`] put the file at its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placed {
    /// The temp file was renamed there: its temp name is gone.
    Renamed,
    /// Hard-linked there: the temp name is still to remove.
    Linked,
    /// Written in place: the temp name is still to remove.
    Written,
}

/// Claims the target without overwriting, readers never seeing a partial
/// file: `claim` renames the finished temp file there in one step, never
/// over anything (macOS `RENAME_EXCL`, Linux `RENAME_NOREPLACE`: a third of
/// a `linkat` + `unlinkat`, #523). Where it fails for any other reason than
/// a name taken (a file system or kernel without it: `EINVAL`, `ENOTSUP`,
/// `ENOSYS`; Windows), nothing moved, and `link` hard-links the temp file
/// there instead. File systems without hard links (exFAT, FAT, many SMB
/// shares) fall back to `create` (a new file, `O_EXCL`) and writing in
/// place: still never overwrites, but a reader could see a partial file.
fn place_new(
    bytes: &[u8],
    durability: Durability,
    claim: impl FnOnce() -> std::io::Result<()>,
    link: impl FnOnce() -> std::io::Result<()>,
    create: impl FnOnce() -> std::io::Result<fs::File>,
) -> std::io::Result<Placed> {
    let taken = |err: &std::io::Error| err.kind() == std::io::ErrorKind::AlreadyExists;
    match claim() {
        Ok(()) => return Ok(Placed::Renamed),
        Err(err) if taken(&err) => return Err(err),
        Err(err) => tracing::debug!(error = %err, "no exclusive rename; using a hard link"),
    }
    match link() {
        Ok(()) => Ok(Placed::Linked),
        Err(err) if taken(&err) => Err(err),
        Err(err) => {
            tracing::debug!(error = %err, "hard link unavailable; using create_new");
            let mut file = create()?;
            file.write_all(bytes)?;
            sync_now(&file, durability)?;
            Ok(Placed::Written)
        }
    }
}

/// Writes `bytes` to a sanitized `name`. With `overwrite == false` an
/// existing file is an error. An object `artifact_manifest` is stored as the
/// `<name>.artifact.json` sidecar.
///
/// # Errors
/// Path errors, [`StoreError::FileExists`], or I/O errors.
pub fn write_file(
    root: &ProjectRoot,
    name: &str,
    bytes: &[u8],
    overwrite: bool,
    artifact_manifest: Option<&Value>,
) -> Result<ProjectFile> {
    assert_visible_for_import(name, root.imported)?;
    // `logo.png` over `Logo.png` writes `Logo.png` (or is refused, when
    // new) on every disk, as on the Mac: never a second file beside it.
    let rel = as_on_disk(&root.dir, &sanitize_path(name)?);
    write_named(
        root,
        rel,
        bytes,
        if overwrite {
            Place::Overwrite
        } else {
            Place::CreateNew
        },
        artifact_manifest,
        Durability::Now,
    )
}

/// The names a staged project holds, as [`as_on_disk`] would spell them:
/// only its writer fills the folder (hidden, made new), so what it wrote
/// is all there is, and no folder is read again per file (a scan per file
/// of a 2 000-file folder took 2 s).
#[derive(Debug, Default)]
pub struct StagedNames(std::collections::HashMap<(String, String), String>);

impl StagedNames {
    /// `rel` with each segment spelled as the first one written of its
    /// [`crate::paths::name_key`] in its folder.
    pub(crate) fn as_on_disk(&mut self, rel: &str) -> String {
        let mut spelled = String::new();
        for seg in rel.split('/') {
            let key = (spelled.clone(), crate::paths::name_key(seg));
            let seg = self.0.entry(key).or_insert_with(|| seg.to_owned());
            if !spelled.is_empty() {
                spelled.push('/');
            }
            spelled.push_str(seg);
        }
        spelled
    }
}

/// [`create_file_exact_staged`] with the file's artifact manifest: a file
/// of a project being duplicated. Its name is kept as it is, since the
/// pages load it by that name (`vendor/@scope/a b.css`, #662).
///
/// # Errors
/// As [`create_file_exact_staged`]; [`StoreError::FileExists`] for a second
/// name equal to one written by [`crate::paths::name_key`], never written
/// over the first.
pub fn write_file_staged(
    root: &ProjectRoot,
    names: &mut StagedNames,
    name: &str,
    bytes: &[u8],
    artifact_manifest: Option<&Value>,
) -> Result<ProjectFile> {
    assert_visible_for_import(name, root.imported)?;
    let exact = names.as_on_disk(&validate_project_path(name)?);
    write_named(
        root,
        exact,
        bytes,
        Place::CreateStaged,
        artifact_manifest,
        Durability::Later,
    )
}

/// Overwrites the file at exactly `name` (validated, not sanitized). For
/// writing back to a file that already exists under a name the sanitizer
/// would change, e.g. restoring `My Page.html`.
///
/// # Errors
/// Path or I/O errors.
pub fn write_file_exact(root: &ProjectRoot, name: &str, bytes: &[u8]) -> Result<ProjectFile> {
    let exact = as_on_disk(&root.dir, &validate_project_path(name)?);
    write_named(root, exact, bytes, Place::Overwrite, None, Durability::Now)
}

/// [`write_file_exact`] only over a file that still holds `was` (`None`:
/// no file) once the new bytes are ready to move into place: else nothing
/// is written and [`Over::Moved`] tells what the file holds now.
///
/// # Errors
/// As [`write_file_exact`]; `BadRequest` when the file there can no
/// longer be compared (a link, a FIFO, too large).
pub fn write_file_exact_if(
    root: &ProjectRoot,
    name: &str,
    bytes: &[u8],
    was: Option<&[u8]>,
) -> Result<Over<ProjectFile>> {
    let exact = as_on_disk(&root.dir, &validate_project_path(name)?);
    write_named_over(
        root,
        exact,
        bytes,
        Place::Overwrite,
        None,
        Durability::Now,
        Some(was),
    )
}

/// [`write_file`] (overwriting) only over a file that still holds `was`,
/// as [`write_file_exact_if`].
///
/// # Errors
/// As [`write_file_exact_if`].
pub fn write_file_if(
    root: &ProjectRoot,
    name: &str,
    bytes: &[u8],
    artifact_manifest: Option<&Value>,
    was: Option<&[u8]>,
) -> Result<Over<ProjectFile>> {
    assert_visible_for_import(name, root.imported)?;
    let rel = as_on_disk(&root.dir, &sanitize_path(name)?);
    write_named_over(
        root,
        rel,
        bytes,
        Place::Overwrite,
        artifact_manifest,
        Durability::Now,
        Some(was),
    )
}

/// Creates `name` at exactly that path (validated, not sanitized), never
/// overwriting: an import keeps the names its pages link to.
///
/// # Errors
/// Path or I/O errors, [`StoreError::FileExists`] when the path is taken.
pub fn create_file_exact(root: &ProjectRoot, name: &str, bytes: &[u8]) -> Result<ProjectFile> {
    assert_visible_for_import(name, root.imported)?;
    let exact = as_on_disk(&root.dir, &validate_project_path(name)?);
    write_named(root, exact, bytes, Place::CreateNew, None, Durability::Now)
}

/// [`create_file_exact`] into a staged project: no sync per file, the
/// caller flushes the folder once ([`flush_staged`]).
///
/// # Errors
/// As [`create_file_exact`].
pub fn create_file_exact_staged(
    root: &ProjectRoot,
    names: &mut StagedNames,
    name: &str,
    bytes: &[u8],
) -> Result<ProjectFile> {
    assert_visible_for_import(name, root.imported)?;
    let exact = names.as_on_disk(&validate_project_path(name)?);
    write_named(
        root,
        exact,
        bytes,
        Place::CreateStaged,
        None,
        Durability::Later,
    )
}

/// Writes `rel`, spelled as on disk by the caller ([`as_on_disk`]).
fn write_named(
    root: &ProjectRoot,
    rel: String,
    bytes: &[u8],
    place: Place,
    artifact_manifest: Option<&Value>,
    durability: Durability,
) -> Result<ProjectFile> {
    match write_named_over(root, rel, bytes, place, artifact_manifest, durability, None)? {
        Over::Written(file) => Ok(file),
        Over::Moved(_) => Err(StoreError::Conflict("the file moved on".to_owned())),
    }
}

/// [`write_named`]; with `was`, only over a file that still holds it
/// ([`write_atomic_over`]).
fn write_named_over(
    root: &ProjectRoot,
    rel: String,
    bytes: &[u8],
    place: Place,
    artifact_manifest: Option<&Value>,
    durability: Durability,
    was: Option<Option<&[u8]>>,
) -> Result<Over<ProjectFile>> {
    root.ensure_exists()?;
    let target = root.resolve(&rel)?;
    if target.is_dir() {
        return Err(StoreError::BadRequest("path is a directory".to_owned()));
    }
    let manifest = artifact_manifest.filter(|m| m.is_object());
    let sidecar_rel = format!("{rel}{ARTIFACT_SUFFIX}");
    refuse_link(root, &rel)?;
    if manifest.is_some() {
        refuse_link(root, &sidecar_rel)?;
    }
    if let Over::Moved(now) = write_atomic_over(&root.dir, &rel, bytes, place, durability, was)? {
        return Ok(Over::Moved(now));
    }
    if let Some(manifest) = manifest {
        root.resolve(&sidecar_rel)?;
        write_atomic(
            &root.dir,
            &sidecar_rel,
            &serde_json::to_vec_pretty(manifest)?,
            Place::Overwrite,
            durability,
        )?;
    }
    let meta = fs::metadata(&target)?;
    Ok(Over::Written(describe(&root.real_dir(), rel, &meta)))
}

/// How a delete the user asked for removes what it names (#449).
#[derive(Debug, Clone, Copy)]
pub enum Removal<'a> {
    /// To the system's trash (Finder's Put Back takes it back); a trash
    /// that cannot take it is [`StoreError::TrashUnavailable`], nothing
    /// changed.
    Trash(&'a dyn od_fs::trash::Bin),
    /// For good: the user said so once the trash could not take it, or the
    /// app removes what it made itself (a draft image, a half-made copy).
    Permanent,
}

impl Removal<'_> {
    /// Removes `rel` under `base` this way, no folder on the way followed.
    fn apply(self, base: &Path, rel: &str) -> Result<()> {
        match self {
            Self::Permanent => {
                at::remove_tree(base, Path::new(rel)).map_err(StoreError::from_file_io)
            }
            Self::Trash(bin) => {
                od_fs::trash::to_trash(base, Path::new(rel), bin).map_err(|e| match e {
                    od_fs::trash::TrashError::Unavailable(err) => {
                        tracing::info!(file = %rel, error = %err, "the trash cannot take it");
                        StoreError::TrashUnavailable
                    }
                    od_fs::trash::TrashError::Failed(err) => StoreError::from_file_io(err),
                })
            }
        }
    }
}

/// Deletes a file ([`Removal`]: to the trash or for good) and its artifact
/// sidecar (app data, removed).
///
/// # Errors
/// Path errors, [`StoreError::FileNotFound`], or
/// [`StoreError::TrashUnavailable`] with nothing changed.
pub fn delete_file(root: &ProjectRoot, name: &str, how: Removal<'_>) -> Result<String> {
    // `B.html` sent for `b.html` deletes `b.html` on every disk, and the
    // name returned is that one, whose history closes.
    let rel = as_on_disk(&root.dir, &validate_project_path(name)?);
    crate::checkpoints::note_app_write(&root.dir, &rel, false);
    let full = root.resolve(&rel)?;
    // A link, or a file in a linked folder, is not listed: deleting it
    // would delete the file it points to.
    if through_link(&root.dir, &rel) {
        return Err(StoreError::FileNotFound);
    }
    let meta = fs::symlink_metadata(&full).map_err(StoreError::from_file_io)?;
    if meta.is_dir() {
        return Err(StoreError::BadRequest("path is a directory".to_owned()));
    }
    // Through its folder's descriptor: a folder on the way swapped for a
    // link since the check is refused, its file never removed. The file
    // itself must still be one (`remove_file` takes no folder).
    let (dir, name) =
        Dir::parent_of(&root.dir, Path::new(&rel)).map_err(StoreError::from_file_io)?;
    match how {
        Removal::Permanent => dir.remove_file(name).map_err(StoreError::from_file_io)?,
        Removal::Trash(_) => {
            if dir.kind_of(name).map_err(StoreError::from_file_io)? != Some(at::Kind::File) {
                return Err(StoreError::FileNotFound);
            }
            how.apply(&root.dir, &rel)?;
        }
    }
    let mut sidecar = name.to_os_string();
    sidecar.push(ARTIFACT_SUFFIX);
    let _ = dir.remove_file(&sidecar);
    Ok(to_project_path(&root.real_dir(), &full))
}

/// Renames `from` to a sanitized `to`, moving the artifact sidecar along.
///
/// Returns the old name, the file, and whether a sidecar moved (what
/// [`put_back`] must move back).
///
/// # Errors
/// Path errors, [`StoreError::FileNotFound`] for a missing source or one
/// through a link, [`StoreError::FileExists`] when the target exists,
/// [`StoreError::BadRequest`] for a target through a link.
pub fn rename_file(
    root: &ProjectRoot,
    from: &str,
    to: &str,
) -> Result<(String, ProjectFile, bool)> {
    assert_visible_for_import(to, root.imported)?;
    // `B.html` sent for `b.html`: what is recorded by path follows from
    // `b.html`, the name on disk.
    let old_name = as_on_disk(&root.dir, &validate_project_path(from)?);
    let new_name = renamed_as(root, &old_name, &sanitize_path(to)?);
    crate::checkpoints::note_app_write(&root.dir, &old_name, false);
    crate::checkpoints::note_app_write(&root.dir, &new_name, false);
    let source = root.resolve(&old_name)?;
    let source_meta = fs::metadata(&source).map_err(StoreError::from_file_io)?;
    if !source_meta.is_file() {
        return Err(StoreError::FileNotFound);
    }
    let mut target = root.resolve(&new_name)?;
    let mut new_name = new_name;
    if source == target {
        if old_name == new_name {
            return Ok((
                old_name,
                describe(&root.real_dir(), new_name, &source_meta),
                false,
            ));
        }
        // One file under both names: a file system that folds case
        // (APFS: `a.html` → `A.html`), or a link. The file takes the new
        // name on disk too, not only in what is recorded by path.
        if fs::symlink_metadata(root.dir.join(&old_name))
            .map_err(StoreError::from_file_io)?
            .is_symlink()
        {
            return Err(StoreError::FileExists);
        }
        target = root.real_dir().join(&new_name);
    } else if fs::symlink_metadata(&target).is_ok() {
        return Err(StoreError::FileExists);
    }
    // A link, or a file in a linked folder, is not listed: renaming it
    // would rename the file it points to, under another name than the
    // one what is recorded by path follows.
    if through_link(&root.dir, &old_name) {
        return Err(StoreError::FileNotFound);
    }
    refuse_link(root, &new_name)?;
    // Each name through its folder's descriptor, opened from the project
    // with no link followed (the target's made where missing): a folder
    // swapped for a link since the checks above is refused.
    let (from_dir, from_file) =
        Dir::parent_of(&root.dir, Path::new(&old_name)).map_err(StoreError::from_file_io)?;
    let (to_dirs, to_file) =
        at::split(Path::new(&new_name)).map_err(|_| StoreError::InvalidPath)?;
    let to_dir = Dir::open_made(&root.dir, &to_dirs.iter().collect::<PathBuf>())?;
    from_dir.rename(from_file, &to_dir, to_file)?;
    let real_dir = root.real_dir();
    if let Some((name, real)) = stored_name(&real_dir, &target) {
        new_name = name;
        target = real;
    }
    let sidecar = |name: &str| {
        let last = name.rsplit('/').next().unwrap_or(name);
        std::ffi::OsString::from(format!("{last}{ARTIFACT_SUFFIX}"))
    };
    let mut sidecar_moved = false;
    let mut follow = || -> std::io::Result<fs::Metadata> {
        // A sidecar that is a link moves as the link, never the file it
        // points to; a folder there is no sidecar.
        let old_sidecar = sidecar(&old_name);
        if from_dir
            .kind_of(&old_sidecar)?
            .is_some_and(|k| k != at::Kind::Dir)
        {
            from_dir.rename(&old_sidecar, &to_dir, &sidecar(&new_name))?;
            sidecar_moved = true;
        }
        fs::metadata(&target)
    };
    match follow() {
        Ok(meta) => Ok((
            old_name,
            describe(&root.real_dir(), new_name, &meta),
            sidecar_moved,
        )),
        Err(err) => {
            // All or nothing: the file back where its sidecar and what is
            // recorded by path still are.
            put_back(root, &new_name, &old_name, sidecar_moved);
            Err(err.into())
        }
    }
}

/// The name a file renamed to `target` is stored under (a folder's case is
/// the folder's own), and its real path: `None` when `target` (read by
/// path) is no longer in the project, a folder on the way swapped for a
/// link since the rename; the name asked for is kept then.
fn stored_name(real_dir: &Path, target: &Path) -> Option<(String, PathBuf)> {
    let real = fs::canonicalize(target).ok()?;
    real.starts_with(real_dir)
        .then(|| (to_project_path(real_dir, &real), real))
}

/// The name `old` is renamed or moved to when asked for `new`, as every
/// disk takes it: its folders as they are on disk, and its last segment
/// as asked when it names `old` itself (`a.html` → `A.html` changes the
/// case), else as on disk (`logo.png` where `Logo.png` is: that name,
/// which the caller then finds taken).
pub(crate) fn renamed_as(root: &ProjectRoot, old: &str, new: &str) -> String {
    let on_disk = as_on_disk(&root.dir, new);
    if on_disk != as_on_disk(&root.dir, old) {
        return on_disk;
    }
    let last = new.rsplit('/').next().unwrap_or(new);
    match on_disk.rsplit_once('/') {
        Some((parent, _)) => format!("{parent}/{last}"),
        None => last.to_owned(),
    }
}

/// [`StoreError::BadRequest`] when `rel` goes through a link: writing
/// there would change the file or folder it points to.
fn refuse_link(root: &ProjectRoot, rel: &str) -> Result<()> {
    if through_link(&root.dir, rel) {
        return Err(StoreError::BadRequest(
            "this path goes through a link; Contour does not change what a link points to"
                .to_owned(),
        ));
    }
    Ok(())
}

/// Undoes [`rename_file`] or [`move_folder`] (`now` back to `was`) when what
/// follows the rename failed. Best effort: the error being reported is the
/// one that made the undo needed. The sidecar moves back only when the
/// rename moved it (`sidecar_moved`): one found at `now` otherwise is another
/// file's, left by a file gone outside the app.
pub fn put_back(root: &ProjectRoot, now: &str, was: &str, sidecar_moved: bool) {
    crate::checkpoints::note_app_write(&root.dir, now, false);
    crate::checkpoints::note_app_write(&root.dir, was, false);
    let back = |from: &str, to: &str| at::rename(&root.dir, Path::new(from), Path::new(to));
    if back(now, was).is_err() || !sidecar_moved {
        return;
    }
    let sidecar = |p: &str| format!("{p}{ARTIFACT_SUFFIX}");
    let real = root.real_dir();
    if real.join(was).is_file()
        && fs::symlink_metadata(real.join(sidecar(now))).is_ok_and(|m| !m.is_dir())
    {
        let _ = back(&sidecar(now), &sidecar(was));
    }
}

/// Candidate names `name`, `name-1`, `name-2`…
fn candidate_names(safe: &str) -> impl Iterator<Item = String> + '_ {
    let path = Path::new(safe);
    let stem = path
        .file_stem()
        .map_or_else(|| "file".to_owned(), |s| s.to_string_lossy().into_owned());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (0..10_000).map(move |i| {
        if i == 0 {
            safe.to_owned()
        } else {
            format!("{stem}-{i}{ext}")
        }
    })
}

/// Stores an uploaded file under optional subfolder `dir`, never overwriting.
/// Each candidate name is claimed atomically, so concurrent uploads with the
/// same name all land under distinct names.
///
/// # Errors
/// Path or I/O errors.
pub fn upload_file(
    root: &ProjectRoot,
    dir: Option<&str>,
    original_name: &str,
    bytes: &[u8],
) -> Result<UploadedFile> {
    let rel_dir = match dir.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => {
            assert_visible_for_import(d, root.imported)?;
            // `Assets` where `assets` is: that folder, on every disk.
            as_on_disk(&root.dir, &sanitize_path(d)?)
        }
        None => String::new(),
    };
    root.ensure_exists()?;
    if !rel_dir.is_empty() {
        root.resolve(&rel_dir)?;
        refuse_link(root, &rel_dir)?;
        at::make_dirs(&root.dir, Path::new(&rel_dir))?;
    }
    let safe = upload_name(original_name);
    for file_name in candidate_names(&safe) {
        let rel = if rel_dir.is_empty() {
            file_name
        } else {
            format!("{rel_dir}/{file_name}")
        };
        // A name taken under another case or Unicode form is taken: the
        // upload is `logo-1.png` beside `Logo.png` on every disk.
        let rel = as_on_disk(&root.dir, &rel);
        let target = root.resolve(&rel)?;
        match write_atomic(&root.dir, &rel, bytes, Place::CreateNew, Durability::Now) {
            Ok(()) => {
                let meta = fs::metadata(&target)?;
                return Ok(UploadedFile {
                    name: rel.clone(),
                    path: rel,
                    size: meta.len(),
                    mtime: mtime_ms(&meta),
                    original_name: original_name.to_owned(),
                });
            }
            Err(StoreError::FileExists) => {}
            Err(err) => return Err(err),
        }
    }
    Err(StoreError::FileExists)
}

/// Every folder in the project, sorted, skipping the same hidden and
/// generated trees as [`list_files`]. Empty folders are listed too, so a
/// folder made in the files panel shows before anything is put in it.
///
/// # Errors
/// I/O errors other than a missing project folder.
pub fn list_folders(root: &ProjectRoot) -> Result<Vec<String>> {
    fn walk(dir: &Path, rel_dir: &str, out: &mut Vec<String>) -> Result<()> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err.into()),
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || is_ignored_dir_name(&name) || !entry.file_type()?.is_dir() {
                continue;
            }
            let rel = if rel_dir.is_empty() {
                name
            } else {
                format!("{rel_dir}/{name}")
            };
            walk(&entry.path(), &rel, out)?;
            out.push(rel);
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(&root.dir, "", &mut out)?;
    out.sort();
    Ok(out)
}

/// Creates folder `path` (sanitized like file names) and its parents.
///
/// # Errors
/// Path errors, [`StoreError::FileExists`] when a file holds the name.
pub fn create_folder(root: &ProjectRoot, path: &str) -> Result<String> {
    assert_visible_for_import(path, root.imported)?;
    let rel = sanitize_path(path)?;
    root.ensure_exists()?;
    // `Assets` where `assets` is: that folder, on every disk.
    let rel = as_on_disk(&root.dir, &rel);
    let full = root.resolve(&rel)?;
    if full.exists() && !full.is_dir() {
        return Err(StoreError::FileExists);
    }
    refuse_link(root, &rel)?;
    at::make_dirs(&root.dir, Path::new(&rel))?;
    Ok(rel)
}

/// Deletes folder `path` with everything in it ([`Removal`]: to the trash
/// or for good). Returns its project path and the files it held, so their
/// histories can be closed.
///
/// # Errors
/// Path errors, [`StoreError::FileNotFound`] when it is not a folder,
/// [`StoreError::ReservedPath`] for hidden folders (app state lives there),
/// [`StoreError::TrashUnavailable`] with nothing changed.
pub fn delete_folder(
    root: &ProjectRoot,
    path: &str,
    how: Removal<'_>,
) -> Result<(String, Vec<String>)> {
    // `pages` sent for `Pages`: the files it held are named under `Pages`.
    let rel = as_on_disk(&root.dir, &validate_project_path(path)?);
    if rel.split('/').any(|s| s.starts_with('.')) {
        return Err(StoreError::ReservedPath);
    }
    crate::checkpoints::note_app_write(&root.dir, &rel, true);
    let full = root.resolve(&rel)?;
    let meta = fs::symlink_metadata(&full).map_err(StoreError::from_file_io)?;
    // A link (or a folder in a linked one) is not a listed folder: the
    // folder it points to, and all in it, would go.
    if !meta.is_dir() || through_link(&root.dir, &rel) {
        return Err(StoreError::FileNotFound);
    }
    let mut held = Vec::new();
    collect(&full, &rel, &mut held, None)?;
    // Through descriptors from the project, no link on the way or in it
    // followed: a folder above it swapped for a link since the check above
    // is refused, never what the link points at removed or trashed.
    how.apply(&root.dir, &rel)?;
    Ok((rel, held.into_iter().map(|f| f.name).collect()))
}

/// Moves folder `from` to exactly `to` with one rename, so everything in
/// it moves: hidden files, ignored trees, empty folders, symlinks (as
/// links). Returns the new project path and the `(old, new)` names of the
/// listed files it held, so their histories can follow.
///
/// # Errors
/// Path errors, [`StoreError::FileNotFound`] when `from` is not a folder
/// (a symlink, or a folder in a linked one, is not one),
/// [`StoreError::ReservedPath`] for hidden folders,
/// [`StoreError::FileExists`] when `to` exists, [`StoreError::BadRequest`]
/// for a move into itself or into a linked folder.
pub fn move_folder(
    root: &ProjectRoot,
    from: &str,
    to: &str,
) -> Result<(String, Vec<(String, String)>)> {
    // `pages` sent for `Pages`: the files it held move from `Pages/…`.
    let from = as_on_disk(&root.dir, &validate_project_path(from)?);
    let to = renamed_as(root, &from, &validate_project_path(to)?);
    if [&from, &to]
        .iter()
        .any(|p| p.split('/').any(|s| s.starts_with('.')))
    {
        return Err(StoreError::ReservedPath);
    }
    crate::checkpoints::note_app_write(&root.dir, &from, true);
    crate::checkpoints::note_app_write(&root.dir, &to, true);
    let source = root.resolve(&from)?;
    let meta = fs::symlink_metadata(root.dir.join(&from)).map_err(StoreError::from_file_io)?;
    // A folder in a linked folder is not listed: the folder that would
    // move is not the one named.
    if !meta.is_dir() || through_link(&root.dir, &from) {
        return Err(StoreError::FileNotFound);
    }
    refuse_link(root, &to)?;
    // Only its name changes (`a` → `A`): where a disk folds case, `to`
    // resolves to the folder itself, which it does not move into.
    let case_only = to != from && as_on_disk(&root.dir, &to) == as_on_disk(&root.dir, &from);
    let target = if case_only {
        root.real_dir().join(&to)
    } else {
        root.resolve(&to)?
    };
    if !case_only && target.starts_with(&source) {
        return Err(StoreError::BadRequest(
            "a folder cannot move into itself".to_owned(),
        ));
    }
    if !case_only && fs::symlink_metadata(&target).is_ok() {
        return Err(StoreError::FileExists);
    }
    let mut held = Vec::new();
    collect(&source, &from, &mut held, None)?;
    // Each name through its folder's descriptor, no link on the way
    // followed (the target's folders made where missing).
    if let Some((parent, _)) = to.rsplit_once('/') {
        at::make_dirs(&root.dir, Path::new(parent))?;
    }
    at::rename(&root.dir, Path::new(&from), Path::new(&to)).map_err(StoreError::from_file_io)?;
    let renamed = held
        .into_iter()
        .map(|f| {
            let new = format!("{to}{}", &f.name[from.len()..]);
            (f.name, new)
        })
        .collect();
    Ok((to, renamed))
}

/// Test hooks of the new-file writes; after every line of code the source
/// scans read (`tests/name_key.rs` stops at the first `#[cfg(test)] mod`).
#[cfg(test)]
mod place_hooks {
    use std::cell::Cell;
    thread_local! {
        /// A staged write on this thread fails once its bytes are written.
        pub(super) static FAIL_STAGED: Cell<bool> = const { Cell::new(false) };
        /// How this thread's last temp file was put in place.
        pub(super) static PLACED: Cell<Option<super::Placed>> = const { Cell::new(None) };
    }
    pub(super) fn staged_write() -> std::io::Result<()> {
        if FAIL_STAGED.with(Cell::get) {
            return Err(std::io::Error::other("staged write failed (test)"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The flush opens the folder it is given and returns the error: one
    /// not there fails it. Elsewhere it does nothing.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_flush_of_a_folder_not_there_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let err = flush_staged(&tmp.path().join("none")).unwrap_err();
        assert!(
            matches!(&err, StoreError::Io(e) if e.kind() == std::io::ErrorKind::NotFound),
            "{err:?}"
        );
    }

    /// A folder or file seen in the listing and gone (or renamed) before it
    /// is read itself: a copy names it, the files panel passes over it.
    #[test]
    fn what_goes_during_the_listing_is_named_for_a_copy() {
        let tmp = tempfile::tempdir().unwrap();
        // A file by its name now: a build tool made its folder again.
        fs::write(tmp.path().join("dist"), "").unwrap();
        for name in ["css", "dist"] {
            let folder = tmp.path().join(name);
            let mut left = LeftPaths::default();
            collect(&folder, name, &mut Vec::new(), Some(&mut left)).unwrap();
            assert_eq!(left.files, [name]);
            collect(&folder, name, &mut Vec::new(), None).unwrap();
        }
        // The project's own folder, not made yet: nothing to name.
        let mut left = LeftPaths::default();
        let own = tmp.path().join("new");
        collect(&own, "", &mut Vec::new(), Some(&mut left)).unwrap();
        assert!(left.files.is_empty());
    }

    #[test]
    fn a_flush_is_slow_only_past_the_limit() {
        let step = std::time::Duration::from_nanos(1);
        assert!(!is_slow_flush(SLOW_FLUSH - step));
        assert!(!is_slow_flush(SLOW_FLUSH));
        assert!(is_slow_flush(SLOW_FLUSH + step));
    }

    /// The writer `write_atomic_is_found_old_or_new_whole` kills (does nothing unless asked).
    #[cfg(unix)]
    #[test]
    fn write_atomic_writes_when_asked() {
        od_testkit::atomic::child(|path: &Path, bytes: &[u8]| {
            let (base, name) = (path.parent().unwrap(), path.file_name().unwrap());
            write_atomic(
                base,
                name.to_str().unwrap(),
                bytes,
                Place::Overwrite,
                Durability::Now,
            )
            .map_err(std::io::Error::other)
        });
    }

    /// A project file (`write_atomic`, `Place::Overwrite`) is read whole while written over, and found whole after
    /// its writer is killed at any moment (`od_testkit::atomic`).
    #[cfg(unix)]
    #[test]
    fn write_atomic_is_found_old_or_new_whole() {
        od_testkit::atomic::check(
            module_path!(),
            "write_atomic_writes_when_asked",
            16,
            |path: &Path, bytes: &[u8]| {
                let (base, name) = (path.parent().unwrap(), path.file_name().unwrap());
                write_atomic(
                    base,
                    name.to_str().unwrap(),
                    bytes,
                    Place::Overwrite,
                    Durability::Now,
                )
                .map_err(std::io::Error::other)
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
    }

    fn unsupported() -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }

    #[test]
    fn cover_html_prefers_the_entry_then_index_then_first_html() {
        let tmp = tempfile::tempdir().unwrap();
        let root = ProjectRoot {
            dir: tmp.path().to_path_buf(),
            imported: false,
        };
        assert_eq!(root.cover_html(None), None);
        fs::write(tmp.path().join("notes.txt"), b"x").unwrap();
        fs::write(tmp.path().join(".hidden.html"), b"x").unwrap();
        fs::write(tmp.path().join("b.html"), b"x").unwrap();
        fs::write(tmp.path().join("a.htm"), b"x").unwrap();
        assert_eq!(root.cover_html(None).as_deref(), Some("a.htm"));
        fs::write(tmp.path().join("index.html"), b"x").unwrap();
        assert_eq!(root.cover_html(None).as_deref(), Some("index.html"));
        assert_eq!(root.cover_html(Some("b.html")).as_deref(), Some("b.html"));
        // A declared entry that is missing, not HTML or outside the folder
        // falls back.
        assert_eq!(
            root.cover_html(Some("gone.html")).as_deref(),
            Some("index.html")
        );
        assert_eq!(
            root.cover_html(Some("notes.txt")).as_deref(),
            Some("index.html")
        );
        assert_eq!(
            root.cover_html(Some("../x.html")).as_deref(),
            Some("index.html")
        );
    }

    /// A target that resolves outside the project (a folder on the way
    /// swapped for a link after the rename) gives no stored name: the one
    /// asked for stays, never a path outside recorded as the file's.
    #[cfg(unix)]
    #[test]
    fn a_renamed_file_resolving_outside_keeps_the_name_asked_for() {
        let tmp = tempfile::tempdir().unwrap();
        let (proj, out) = (tmp.path().join("proj"), tmp.path().join("out"));
        fs::create_dir_all(proj.join("Pages")).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(proj.join("Pages/a.html"), b"<p>").unwrap();
        fs::write(out.join("a.html"), b"<p>").unwrap();
        let real = fs::canonicalize(&proj).unwrap();
        let (name, _) = stored_name(&real, &real.join("Pages/a.html")).unwrap();
        assert_eq!(name, "Pages/a.html");
        std::os::unix::fs::symlink(&out, proj.join("away")).unwrap();
        assert_eq!(stored_name(&real, &real.join("away/a.html")), None);
    }

    /// `place_new` over every outcome of its three steps (#523): claim
    /// (rename, never over) ∈ {done, name taken, other failure} × link ∈ {…}
    /// × create ∈ {done, name taken, write fails}. A name taken at any step
    /// ends it with `AlreadyExists`, never a later step.
    #[test]
    fn place_new_over_every_outcome_of_its_steps() {
        use std::cell::RefCell;
        use std::io::ErrorKind::{AlreadyExists, InvalidInput, Unsupported};
        #[derive(Clone, Copy, Debug)]
        enum Step {
            Done,
            Taken,
            Fails,
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = Dir::open(tmp.path(), Path::new("")).unwrap();
        let out = |s: Step, other| match s {
            Step::Done => Ok(()),
            Step::Taken => Err(std::io::Error::from(AlreadyExists)),
            Step::Fails => Err(std::io::Error::from(other)),
        };
        use Step::{Done, Fails, Taken};
        // (claim, link, create) → (result, steps run)
        type Cell = (
            (Step, Step, Step),
            Result<Placed, std::io::ErrorKind>,
            &'static str,
        );
        let cells: &[Cell] = &[
            ((Done, Done, Done), Ok(Placed::Renamed), "c"),
            ((Taken, Done, Done), Err(AlreadyExists), "c"),
            ((Fails, Done, Done), Ok(Placed::Linked), "cl"),
            ((Fails, Taken, Done), Err(AlreadyExists), "cl"),
            ((Fails, Fails, Done), Ok(Placed::Written), "clw"),
            ((Fails, Fails, Taken), Err(AlreadyExists), "clw"),
            ((Fails, Fails, Fails), Err(std::io::ErrorKind::Other), "clw"),
        ];
        for (i, &((claim, link, create), want, steps)) in cells.iter().enumerate() {
            let name = format!("f{i}");
            let ran = RefCell::new(String::new());
            let got = place_new(
                b"data",
                Durability::Now,
                || {
                    ran.borrow_mut().push('c');
                    out(claim, InvalidInput)
                },
                || {
                    ran.borrow_mut().push('l');
                    out(link, Unsupported)
                },
                || {
                    ran.borrow_mut().push('w');
                    match create {
                        Done => dir.new_file(OsStr::new(&name)),
                        Taken => Err(AlreadyExists.into()),
                        // Opened for reading only: the write fails.
                        Fails => {
                            fs::write(tmp.path().join(&name), b"").unwrap();
                            fs::File::open(tmp.path().join(&name))
                        }
                    }
                },
            );
            let cell = format!("{claim:?} {link:?} {create:?}");
            // Any failure but a name taken is told apart only from it.
            let kind = |e: std::io::Error| match e.kind() {
                AlreadyExists => AlreadyExists,
                _ => std::io::ErrorKind::Other,
            };
            assert_eq!(got.map_err(kind), want, "{cell}");
            assert_eq!(*ran.borrow(), steps, "{cell}");
            if want == Ok(Placed::Written) {
                assert_eq!(fs::read(tmp.path().join(&name)).unwrap(), b"data", "{cell}");
            }
        }
    }

    /// No exclusive rename here (a file system without `RENAME_NOREPLACE`,
    /// simulated `EINVAL`): the file is linked in, still never over one.
    #[test]
    fn create_new_without_an_exclusive_rename_links_the_file_in() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = Dir::open(tmp.path(), Path::new("")).unwrap();
        fs::write(tmp.path().join(".t"), b"data").unwrap();
        let einval = || Err(std::io::Error::from_raw_os_error(22));
        let link = || dir.hard_link(OsStr::new(".t"), &dir, OsStr::new("a.png"));
        let create = || dir.new_file(OsStr::new("a.png"));
        let placed = place_new(b"data", Durability::Now, einval, link, create).unwrap();
        assert_eq!(placed, Placed::Linked);
        assert_eq!(fs::read(tmp.path().join("a.png")).unwrap(), b"data");
        // A new temp file (the first is linked at `a.png` now).
        fs::remove_file(tmp.path().join(".t")).unwrap();
        fs::write(tmp.path().join(".t"), b"other").unwrap();
        let link = || dir.hard_link(OsStr::new(".t"), &dir, OsStr::new("a.png"));
        let err = place_new(b"other", Durability::Now, einval, link, create).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(tmp.path().join("a.png")).unwrap(), b"data");
    }

    #[test]
    fn create_new_falls_back_when_hard_links_are_unsupported() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = Dir::open(tmp.path(), Path::new("")).unwrap();
        let target = tmp.path().join("a.png");
        let create = || dir.new_file(OsStr::new("a.png"));
        place_new(b"data", Durability::Now, unsupported, unsupported, create).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"data");
        // Still never overwrites.
        let err =
            place_new(b"other", Durability::Now, unsupported, unsupported, create).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&target).unwrap(), b"data");
    }

    #[test]
    fn create_new_keeps_already_exists_from_link() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("a.png");
        let dir = Dir::open(tmp.path(), Path::new("")).unwrap();
        let err = place_new(
            b"x",
            Durability::Now,
            unsupported,
            || Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists)),
            || dir.new_file(OsStr::new("a.png")),
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(!target.exists(), "no fallback write when the name is taken");
    }

    fn temp_names(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".od-tmp-"))
            .collect()
    }

    /// A link planted at a new file's name (to a file outside, to nothing)
    /// is refused and stays: nothing replaced, nothing written outside, no
    /// temp file left; on both the synced and the staged way (#523).
    #[cfg(unix)]
    #[test]
    fn a_link_planted_at_a_new_files_name_is_refused_not_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let (proj, out) = (tmp.path().join("proj"), tmp.path().join("out"));
        fs::create_dir_all(proj.join("p")).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("g"), b"out").unwrap();
        let root = ProjectRoot {
            dir: proj.clone(),
            imported: false,
        };
        let create = |name: &str| create_file_exact(&root, name, b"new");
        let staged =
            |name: &str| create_file_exact_staged(&root, &mut StagedNames::default(), name, b"new");
        type Write<'a> = &'a dyn Fn(&str) -> Result<ProjectFile>;
        let ways: [(&str, Write<'_>); 2] = [("synced", &create), ("staged", &staged)];
        for (way, write) in ways {
            for (link, to) in [
                ("p/to-file.html", out.join("g")),
                ("p/to-nothing.html", out.join("n")),
            ] {
                // Planted after the check by path, right before the file is
                // put at its name: the act itself refuses it.
                let _ = fs::remove_file(proj.join(link));
                let (at, planted) = (proj.join(link), to.clone());
                agent_hook::arm(&at.clone(), 1, move || {
                    std::os::unix::fs::symlink(&planted, &at).unwrap();
                });
                let res = write(link);
                assert!(
                    !agent_hook::armed(&proj.join(link)),
                    "{way} {link}: not planted"
                );
                assert!(
                    matches!(res, Err(StoreError::FileExists)),
                    "{way} {link}: {res:?}"
                );
                assert!(proj.join(link).is_symlink(), "{way} {link}");
                assert_eq!(fs::read_link(proj.join(link)).unwrap(), to, "{way} {link}");
            }
            assert_eq!(fs::read(out.join("g")).unwrap(), b"out", "{way}");
            assert!(!out.join("n").exists(), "{way}");
            assert!(temp_names(&proj.join("p")).is_empty(), "{way}");
        }
    }

    /// A new file synced (`create_file_exact`) goes through a temp file put
    /// in place by the exclusive rename; a staged one is written at its
    /// name with no temp file (#523).
    #[test]
    fn a_new_file_is_renamed_in_and_a_staged_one_written_at_its_name() {
        let tmp = tempfile::tempdir().unwrap();
        let root = ProjectRoot {
            dir: tmp.path().to_path_buf(),
            imported: false,
        };
        place_hooks::PLACED.with(|p| p.set(None));
        create_file_exact(&root, "a.html", b"a").unwrap();
        let want = if cfg!(any(target_os = "linux", target_os = "macos")) {
            Placed::Renamed
        } else {
            Placed::Linked
        };
        assert_eq!(place_hooks::PLACED.with(std::cell::Cell::get), Some(want));
        place_hooks::PLACED.with(|p| p.set(None));
        let mut names = StagedNames::default();
        create_file_exact_staged(&root, &mut names, "b.html", b"b").unwrap();
        assert_eq!(place_hooks::PLACED.with(std::cell::Cell::get), None);
        assert_eq!(fs::read(tmp.path().join("a.html")).unwrap(), b"a");
        assert_eq!(fs::read(tmp.path().join("b.html")).unwrap(), b"b");
        assert!(temp_names(tmp.path()).is_empty());
    }

    /// A staged new file over one there is `FileExists`, and the one there
    /// is kept as it was, never removed.
    #[test]
    fn a_staged_new_file_over_one_there_leaves_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = ProjectRoot {
            dir: tmp.path().to_path_buf(),
            imported: false,
        };
        let mut names = StagedNames::default();
        create_file_exact_staged(&root, &mut names, "a.html", b"first").unwrap();
        let res = create_file_exact_staged(&root, &mut names, "a.html", b"second");
        assert!(matches!(res, Err(StoreError::FileExists)), "{res:?}");
        assert_eq!(fs::read(tmp.path().join("a.html")).unwrap(), b"first");
    }

    /// A staged write that fails part way leaves no file at its name: an
    /// import that went on would never hold a partial file.
    #[test]
    fn a_staged_write_that_fails_leaves_nothing_at_its_name() {
        let tmp = tempfile::tempdir().unwrap();
        let root = ProjectRoot {
            dir: tmp.path().to_path_buf(),
            imported: false,
        };
        place_hooks::FAIL_STAGED.with(|f| f.set(true));
        let res = create_file_exact_staged(&root, &mut StagedNames::default(), "a.html", b"a");
        place_hooks::FAIL_STAGED.with(|f| f.set(false));
        assert!(res.is_err(), "{res:?}");
        assert!(!tmp.path().join("a.html").exists());
        // The name is free again.
        create_file_exact_staged(&root, &mut StagedNames::default(), "a.html", b"a").unwrap();
        assert_eq!(fs::read(tmp.path().join("a.html")).unwrap(), b"a");
    }

    /// A link renamed to the name of the file it points at is not that
    /// file renamed (what is recorded by path must not move to it).
    #[cfg(unix)]
    #[test]
    fn a_link_renamed_onto_its_own_target_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("a.html"), b"<p>").unwrap();
        std::os::unix::fs::symlink("a.html", tmp.path().join("b.html")).unwrap();
        let root = ProjectRoot {
            dir: tmp.path().to_path_buf(),
            imported: false,
        };
        assert!(matches!(
            rename_file(&root, "b.html", "a.html"),
            Err(StoreError::FileExists)
        ));
        assert!(
            fs::symlink_metadata(tmp.path().join("b.html"))
                .unwrap()
                .is_symlink()
        );
    }

    /// A link (as the agent's shell makes) is not a listed file: renaming
    /// it renames neither it nor the file it points to.
    #[cfg(unix)]
    #[test]
    fn a_link_or_a_file_in_a_linked_folder_is_not_renamed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("a.html"), b"<p>").unwrap();
        std::os::unix::fs::symlink("a.html", dir.join("l.html")).unwrap();
        fs::create_dir(dir.join("real")).unwrap();
        fs::write(dir.join("real/b.html"), b"<p>").unwrap();
        std::os::unix::fs::symlink("real", dir.join("ld")).unwrap();
        let root = ProjectRoot {
            dir: dir.to_path_buf(),
            imported: false,
        };
        assert!(matches!(
            rename_file(&root, "l.html", "m.html"),
            Err(StoreError::FileNotFound)
        ));
        assert!(matches!(
            rename_file(&root, "ld/b.html", "c.html"),
            Err(StoreError::FileNotFound)
        ));
        assert!(dir.join("a.html").is_file() && dir.join("real/b.html").is_file());
        assert!(!dir.join("m.html").exists() && !dir.join("c.html").exists());
        // The file itself still renames.
        rename_file(&root, "a.html", "m.html").unwrap();
        assert!(dir.join("m.html").is_file());
    }

    /// A project with `a.html`, `real/b.html`, the link `l.html` → `a.html`
    /// and the link `ld` → `real` (as the agent's shell makes them).
    #[cfg(unix)]
    fn linked(tmp: &tempfile::TempDir) -> ProjectRoot {
        let dir = tmp.path();
        fs::write(dir.join("a.html"), b"a").unwrap();
        fs::create_dir_all(dir.join("real/sub")).unwrap();
        fs::write(dir.join("real/b.html"), b"b").unwrap();
        fs::write(dir.join("real/sub/c.html"), b"c").unwrap();
        std::os::unix::fs::symlink("a.html", dir.join("l.html")).unwrap();
        std::os::unix::fs::symlink("real", dir.join("ld")).unwrap();
        managed(tmp)
    }

    /// What `linked` made is all still there, the links as links.
    #[cfg(unix)]
    fn untouched(tmp: &tempfile::TempDir) {
        let dir = tmp.path();
        assert_eq!(fs::read(dir.join("a.html")).unwrap(), b"a");
        assert_eq!(fs::read(dir.join("real/b.html")).unwrap(), b"b");
        assert_eq!(fs::read(dir.join("real/sub/c.html")).unwrap(), b"c");
        for link in ["l.html", "ld"] {
            assert!(fs::symlink_metadata(dir.join(link)).unwrap().is_symlink());
        }
        let mut real: Vec<_> = fs::read_dir(dir.join("real"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        real.sort();
        assert_eq!(
            real,
            ["b.html", "sub"],
            "nothing added to the linked folder"
        );
    }

    /// Deleting a link, or a file or folder in a linked folder, never
    /// deletes what it points to.
    #[cfg(unix)]
    #[test]
    fn deleting_through_a_link_spares_what_it_points_to() {
        let tmp = tempfile::tempdir().unwrap();
        let root = linked(&tmp);
        let bin = od_fs::trash::FolderBin::new(tmp.path().join("trash"));
        for how in [Removal::Permanent, Removal::Trash(&bin)] {
            for name in ["l.html", "ld/b.html"] {
                assert!(
                    matches!(delete_file(&root, name, how), Err(StoreError::FileNotFound)),
                    "{name}"
                );
            }
            for path in ["ld", "ld/sub"] {
                assert!(
                    matches!(
                        delete_folder(&root, path, how),
                        Err(StoreError::FileNotFound)
                    ),
                    "{path}"
                );
            }
        }
        assert!(bin.names().is_empty());
        untouched(&tmp);
    }

    /// A folder in a linked folder, or a move into one, is refused: the
    /// folder that would move (or land) is not the one named.
    #[cfg(unix)]
    #[test]
    fn moving_a_folder_through_a_link_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = linked(&tmp);
        fs::create_dir(tmp.path().join("pages")).unwrap();
        assert!(matches!(
            move_folder(&root, "ld/sub", "moved"),
            Err(StoreError::FileNotFound)
        ));
        assert!(matches!(
            move_folder(&root, "pages", "ld/pages"),
            Err(StoreError::BadRequest(_))
        ));
        assert!(!tmp.path().join("moved").exists());
        assert!(tmp.path().join("pages").is_dir());
        untouched(&tmp);
    }

    /// Writing at a link, or in a linked folder, is refused rather than
    /// changing the file or folder it points to.
    #[cfg(unix)]
    #[test]
    fn writing_through_a_link_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = linked(&tmp);
        let refused = |res: Result<ProjectFile>, what: &str| {
            assert!(
                matches!(res, Err(StoreError::BadRequest(_))),
                "{what}: {res:?}"
            );
        };
        refused(write_file(&root, "l.html", b"x", true, None), "l.html");
        refused(
            write_file(&root, "ld/b.html", b"x", true, None),
            "ld/b.html",
        );
        refused(
            write_file(&root, "ld/new.html", b"x", false, None),
            "ld/new",
        );
        refused(write_file_exact(&root, "l.html", b"x"), "exact");
        refused(create_file_exact(&root, "ld/new.html", b"x"), "create");
        // The sidecar a link holds is not written through either.
        std::os::unix::fs::symlink("a.html", tmp.path().join("m.html.artifact.json")).unwrap();
        let manifest = serde_json::json!({"kind": "page"});
        refused(
            write_file(&root, "m.html", b"m", true, Some(&manifest)),
            "sidecar",
        );
        assert!(matches!(
            upload_file(&root, Some("ld"), "new.png", b"x"),
            Err(StoreError::BadRequest(_))
        ));
        for path in ["ld", "ld/new"] {
            assert!(
                matches!(create_folder(&root, path), Err(StoreError::BadRequest(_))),
                "{path}"
            );
        }
        assert!(matches!(
            rename_file(&root, "a.html", "ld/a.html"),
            Err(StoreError::BadRequest(_))
        ));
        untouched(&tmp);
    }

    /// A sidecar that is a link moves as the link: the file it points to
    /// stays where it is.
    #[cfg(unix)]
    #[test]
    fn a_sidecar_that_is_a_link_moves_as_the_link() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("a.html"), b"<p>").unwrap();
        fs::write(dir.join("notes.json"), b"{}").unwrap();
        std::os::unix::fs::symlink("notes.json", dir.join(format!("a.html{ARTIFACT_SUFFIX}")))
            .unwrap();
        rename_file(&managed(&tmp), "a.html", "b.html").unwrap();
        assert_eq!(fs::read(dir.join("notes.json")).unwrap(), b"{}");
        assert!(
            fs::symlink_metadata(dir.join(format!("b.html{ARTIFACT_SUFFIX}")))
                .unwrap()
                .is_symlink()
        );
    }

    /// Undoing a rename whose sidecar did not move leaves the sidecar at
    /// the new name where it is: it is another file's (one gone outside
    /// the app), not the renamed file's.
    #[test]
    fn putting_back_a_rename_leaves_a_sidecar_it_did_not_move() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("b.html"), b"<p>").unwrap();
        fs::write(dir.join(format!("b.html{ARTIFACT_SUFFIX}")), b"stale").unwrap();
        put_back(&managed(&tmp), "b.html", "a.html", false);
        assert!(dir.join("a.html").is_file());
        assert!(!dir.join(format!("a.html{ARTIFACT_SUFFIX}")).exists());
        assert_eq!(
            fs::read(dir.join(format!("b.html{ARTIFACT_SUFFIX}"))).unwrap(),
            b"stale"
        );
    }

    /// Windows refuses to replace a read-only file (std renames without
    /// `FILE_RENAME_FLAG_IGNORE_READONLY_ATTRIBUTE`): the sidecar cannot
    /// follow, and the stale one at the new name must not replace the
    /// renamed file's own.
    #[cfg(windows)]
    #[test]
    fn a_sidecar_that_cannot_replace_a_read_only_one_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("a.html"), b"<p>").unwrap();
        fs::write(dir.join(format!("a.html{ARTIFACT_SUFFIX}")), b"own").unwrap();
        let stale = dir.join(format!("b.html{ARTIFACT_SUFFIX}"));
        fs::write(&stale, b"stale").unwrap();
        let mut perms = fs::metadata(&stale).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&stale, perms.clone()).unwrap();
        let res = rename_file(&managed(&tmp), "a.html", "b.html");
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = fs::set_permissions(&stale, perms);
        assert!(res.is_err(), "the read-only sidecar was replaced");
        assert_eq!(
            fs::read(dir.join(format!("a.html{ARTIFACT_SUFFIX}"))).unwrap(),
            b"own"
        );
        assert!(dir.join("a.html").is_file());
        assert_eq!(fs::read(&stale).unwrap(), b"stale");
    }

    /// The sidecar cannot take the new name (a folder holds it): the file
    /// goes back to its old name, with its sidecar.
    #[test]
    fn a_rename_whose_sidecar_cannot_follow_puts_the_file_back() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("a.html"), b"<p>").unwrap();
        fs::write(dir.join(format!("a.html{ARTIFACT_SUFFIX}")), b"{}").unwrap();
        fs::create_dir(dir.join(format!("b.html{ARTIFACT_SUFFIX}"))).unwrap();
        fs::write(dir.join(format!("b.html{ARTIFACT_SUFFIX}/x")), b"").unwrap();
        let root = ProjectRoot {
            dir: dir.to_path_buf(),
            imported: false,
        };
        assert!(rename_file(&root, "a.html", "b.html").is_err());
        assert!(dir.join("a.html").is_file(), "back at its old name");
        assert!(!dir.join("b.html").exists());
        assert!(dir.join(format!("a.html{ARTIFACT_SUFFIX}")).is_file());
    }

    #[test]
    fn listing_hides_leftover_temp_files() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(".od-tmp-abc"), b"partial").unwrap();
        fs::write(tmp.path().join("index.html"), b"<p>").unwrap();
        let root = ProjectRoot {
            dir: tmp.path().to_path_buf(),
            imported: false,
        };
        let names: Vec<_> = list_files(&root)
            .unwrap()
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(names, ["index.html"]);
    }

    /// QA-085: a file the user cannot read is a read refusal, not a write
    /// one. Root reads anything, so the check needs a plain user.
    #[cfg(unix)]
    #[test]
    fn unreadable_file_is_a_read_refusal() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let page = tmp.path().join("index.html");
        fs::write(&page, b"<p>").unwrap();
        fs::set_permissions(&page, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&page).is_ok() {
            return; // running as root
        }
        let err = read_file(&managed(&tmp), "index.html").unwrap_err();
        fs::set_permissions(&page, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(err, StoreError::NoReadPermission), "{err:?}");
    }

    fn managed(tmp: &tempfile::TempDir) -> ProjectRoot {
        ProjectRoot {
            dir: tmp.path().to_path_buf(),
            imported: false,
        }
    }

    #[test]
    fn folders_are_listed_even_when_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let root = managed(&tmp);
        assert_eq!(
            create_folder(&root, "assets/My Icons").unwrap(),
            "assets/My-Icons"
        );
        create_folder(&root, "notes").unwrap();
        fs::create_dir_all(tmp.path().join(".od/versions")).unwrap();
        fs::create_dir_all(tmp.path().join("node_modules/x")).unwrap();
        assert_eq!(
            list_folders(&root).unwrap(),
            ["assets", "assets/My-Icons", "notes"]
        );
        fs::write(tmp.path().join("page.html"), b"<p>").unwrap();
        assert!(matches!(
            create_folder(&root, "page.html"),
            Err(StoreError::FileExists)
        ));
        assert!(create_folder(&root, "../out").is_err());
    }

    #[test]
    fn deleting_a_folder_reports_its_files_and_spares_app_state() {
        let tmp = tempfile::tempdir().unwrap();
        let root = managed(&tmp);
        fs::create_dir_all(tmp.path().join("a/b")).unwrap();
        fs::write(tmp.path().join("a/one.html"), b"1").unwrap();
        fs::write(tmp.path().join("a/b/two.css"), b"2").unwrap();
        let (rel, mut held) = delete_folder(&root, "a", Removal::Permanent).unwrap();
        held.sort();
        assert_eq!(rel, "a");
        assert_eq!(held, ["a/b/two.css", "a/one.html"]);
        assert!(!tmp.path().join("a").exists());

        fs::create_dir_all(tmp.path().join(".od")).unwrap();
        assert!(matches!(
            delete_folder(&root, ".od", Removal::Permanent),
            Err(StoreError::ReservedPath)
        ));
        assert!(tmp.path().join(".od").exists());
        fs::write(tmp.path().join("f.txt"), b"x").unwrap();
        assert!(matches!(
            delete_folder(&root, "f.txt", Removal::Permanent),
            Err(StoreError::FileNotFound)
        ));
        assert!(delete_folder(&root, "", Removal::Permanent).is_err());
    }

    /// A staged copy spells each name as `as_on_disk` would on the folder
    /// it fills: the first of a folding wins, on every disk.
    #[test]
    fn staged_names_spell_as_the_disk_would() {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let root = ProjectRoot {
            dir: tmp.path().to_path_buf(),
            imported: false,
        };
        let mut names = StagedNames::default();
        for name in [
            "A/logo.png",
            "a/index.html",
            "a/B/c.txt",
            "A/b/C.TXT",
            "Stra\u{df}e.html",
            "STRASSE.html",
            "m\u{1ebf}u/x",
            "me\u{302}\u{301}u/y",
            "plain.css",
        ] {
            let by_disk = as_on_disk(&root.dir, name);
            let staged = names.as_on_disk(name);
            assert_eq!(staged, by_disk, "{name}");
            write_named(
                &root,
                staged,
                b"x",
                Place::Overwrite,
                None,
                Durability::Later,
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
}
