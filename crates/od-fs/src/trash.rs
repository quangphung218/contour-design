//! Moving a user's file or folder to the system's trash (#449): macOS
//! Trash (Finder's Put Back takes it back), the Windows Recycle Bin, the
//! freedesktop trash on Linux.
//!
//! The folder holding the entry is opened from the base one folder at a
//! time, no link followed ([`Dir::parent_of`]), and the entry itself must
//! be a file or a folder, not a link: a link swapped in on the way is
//! refused, as for every other act in [`crate::at`].
//!
//! - Linux: the entry is renamed from that descriptor into
//!   `$XDG_DATA_HOME/Trash/files` with `RENAME_NOREPLACE`, after its
//!   `info/<name>.trashinfo` is made `O_EXCL` (what reserves the name). No
//!   link is followed at any step. An entry on another disk than the trash
//!   is [`TrashError::Unavailable`]: never copied over (a copy reads every
//!   file, a FIFO among them, and removes by path).
//! - macOS and Windows have no trash call that takes a descriptor, only a
//!   path: the folder's real path is read from its descriptor and the entry
//!   at that path checked to be the one opened (device, inode) right before
//!   the call. A folder swapped for a link in between would get the entry
//!   it then names moved to the Trash, never deleted (Put Back takes it
//!   back). Windows, which has no descriptors here, checks each folder on
//!   the way as every act does there.
//!
//! A trash that cannot take the entry, with the entry still in place, is
//! [`TrashError::Unavailable`]: the caller asks the user before deleting it
//! for good.

use crate::at::{Dir, Kind};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Names where the trash goes instead (tests, e2e): a folder, or `none`
/// for no trash at all. Unset: the system's trash.
pub const TRASH_DIR_ENV: &str = "OD_TRASH_DIR";

/// Why an entry did not go to the trash.
#[derive(Debug)]
pub enum TrashError {
    /// No trash takes it here (none on this system or disk, or the trash
    /// refused it); the entry is still where it was.
    Unavailable(std::io::Error),
    /// The entry is not there, is a link, or the move failed otherwise.
    Failed(std::io::Error),
}

impl std::fmt::Display for TrashError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(e) => write!(f, "the trash is not available here: {e}"),
            Self::Failed(e) => write!(f, "could not move to the trash: {e}"),
        }
    }
}

impl std::error::Error for TrashError {}

/// A trash an entry is moved to.
pub trait Bin: Send + Sync + std::fmt::Debug {
    /// Moves the file or folder `name` in `dir` to the trash.
    ///
    /// # Errors
    /// [`TrashError::Unavailable`] when this trash cannot take it and it is
    /// still in `dir`; [`TrashError::Failed`] otherwise.
    fn put(&self, dir: &Dir, name: &OsStr) -> Result<(), TrashError>;
}

/// Moves the file or folder `rel` under `base` to `bin`, no folder on the
/// way followed.
///
/// # Errors
/// [`TrashError::Failed`] with `NotFound` when nothing is there (or a
/// folder on the way is gone), `InvalidInput` when `rel` is a link (or not
/// plain), a folder on the way that is a link; the bin's.
pub fn to_trash(base: &Path, rel: &Path, bin: &dyn Bin) -> Result<(), TrashError> {
    let (dir, name) = Dir::parent_of(base, rel).map_err(TrashError::Failed)?;
    match dir.kind_of(name).map_err(TrashError::Failed)? {
        None => Err(TrashError::Failed(std::io::ErrorKind::NotFound.into())),
        Some(Kind::Link) => Err(TrashError::Failed(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "a link is not moved to the trash",
        ))),
        Some(Kind::File | Kind::Dir) => bin.put(&dir, name),
    }
}

/// The trash `OD_TRASH_DIR` names, else the system's.
#[must_use]
pub fn from_env() -> Arc<dyn Bin> {
    match std::env::var_os(TRASH_DIR_ENV) {
        Some(v) if v == "none" => Arc::new(NoBin),
        Some(v) if !v.is_empty() => Arc::new(FolderBin::new(PathBuf::from(v))),
        _ => os_bin(),
    }
}

/// The system's trash.
#[must_use]
pub fn os_bin() -> Arc<dyn Bin> {
    #[cfg(target_os = "linux")]
    {
        match Freedesktop::from_env() {
            Some(bin) => Arc::new(bin),
            None => Arc::new(NoBin),
        }
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        Arc::new(OsTrash)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Arc::new(NoBin)
    }
}

/// No trash: every entry is [`TrashError::Unavailable`].
#[derive(Debug, Clone, Copy, Default)]
pub struct NoBin;

impl Bin for NoBin {
    fn put(&self, _: &Dir, _: &OsStr) -> Result<(), TrashError> {
        Err(TrashError::Unavailable(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "no trash on this system",
        )))
    }
}

/// A folder standing for the trash (tests, `OD_TRASH_DIR`): each entry
/// goes into a new folder of its own in it, so two of one name never meet.
#[derive(Debug, Clone)]
pub struct FolderBin {
    root: PathBuf,
}

impl FolderBin {
    /// The trash at `root` (made when the first entry comes).
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// The names of the entries in it, sorted (each folder's one entry).
    #[must_use]
    pub fn names(&self) -> Vec<OsString> {
        let mut out: Vec<OsString> = std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .flat_map(|slot| std::fs::read_dir(slot.path()).into_iter().flatten())
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect();
        out.sort();
        out
    }

    /// Where the entry `name` went (the first one of that name).
    #[must_use]
    pub fn find(&self, name: &str) -> Option<PathBuf> {
        std::fs::read_dir(&self.root)
            .ok()?
            .filter_map(Result::ok)
            .map(|slot| slot.path().join(name))
            .find(|p| std::fs::symlink_metadata(p).is_ok())
    }
}

impl Bin for FolderBin {
    fn put(&self, dir: &Dir, name: &OsStr) -> Result<(), TrashError> {
        let unavailable = TrashError::Unavailable;
        let parent = self.root.parent().unwrap_or(Path::new("/"));
        let root_name = self.root.file_name().unwrap_or(OsStr::new("trash"));
        let base = Dir::open_made(parent, Path::new(root_name)).map_err(unavailable)?;
        let slot = OsString::from(crate::nofollow::random_tag());
        base.make_dir(&slot).map_err(unavailable)?;
        let to = base.child(&slot).map_err(unavailable)?;
        dir.rename(name, &to, name).map_err(|e| {
            if e.kind() == std::io::ErrorKind::CrossesDevices {
                TrashError::Unavailable(e)
            } else {
                TrashError::Failed(e)
            }
        })
    }
}

/// The freedesktop.org trash in `<data home>/Trash` (Linux; built on other
/// systems for its tests).
#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
#[derive(Debug, Clone)]
pub struct Freedesktop {
    data_home: PathBuf,
}

#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
impl Freedesktop {
    /// The trash under `data_home` (`$XDG_DATA_HOME`, `~/.local/share`).
    #[must_use]
    pub fn new(data_home: PathBuf) -> Self {
        Self { data_home }
    }

    /// `$XDG_DATA_HOME` when absolute, else `$HOME/.local/share`.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        let xdg = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let home = || {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|h| h.join(".local/share"))
        };
        xdg.or_else(home).map(Self::new)
    }
}

#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
impl Bin for Freedesktop {
    fn put(&self, dir: &Dir, name: &OsStr) -> Result<(), TrashError> {
        use std::io::Write;
        let unavailable = TrashError::Unavailable;
        // `data_home` may be missing (made as `mkdir -p` would), not a link
        // below it.
        std::fs::create_dir_all(&self.data_home).map_err(unavailable)?;
        let files =
            Dir::open_made(&self.data_home, Path::new("Trash/files")).map_err(unavailable)?;
        let info = Dir::open_made(&self.data_home, Path::new("Trash/info")).map_err(unavailable)?;
        let (entry_dev, _) = dir.identity_of(name).map_err(TrashError::Failed)?;
        let (trash_dev, _) = files.identity().map_err(unavailable)?;
        if entry_dev != trash_dev {
            return Err(TrashError::Unavailable(std::io::Error::new(
                std::io::ErrorKind::CrossesDevices,
                "the trash is on another disk",
            )));
        }
        let original = dir.real_path().map_err(unavailable)?.join(name);
        let record = trash_info(&original, &deletion_date());
        for candidate in trash_names(name) {
            let mut info_name = candidate.clone();
            info_name.push(".trashinfo");
            let mut file = match info.new_file(&info_name) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(TrashError::Unavailable(e)),
            };
            let written = file
                .write_all(record.as_bytes())
                .and_then(|()| file.sync_all());
            drop(file);
            if let Err(e) = written {
                let _ = info.remove_file(&info_name);
                return Err(TrashError::Unavailable(e));
            }
            match dir.rename_new(name, &files, &candidate) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    let _ = info.remove_file(&info_name);
                    match e.kind() {
                        // An entry with no record there (another app's, or
                        // one a crash left): try the next name.
                        std::io::ErrorKind::AlreadyExists => {}
                        std::io::ErrorKind::CrossesDevices | std::io::ErrorKind::Unsupported => {
                            return Err(TrashError::Unavailable(e));
                        }
                        _ => return Err(TrashError::Failed(e)),
                    }
                }
            }
        }
        Err(TrashError::Unavailable(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "no free name in the trash",
        )))
    }
}

/// `name`, then `name.2`, `name.3`… (the name a file manager shows is the
/// record's path, not this one).
#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
fn trash_names(name: &OsStr) -> impl Iterator<Item = OsString> + '_ {
    std::iter::once(name.to_owned()).chain((2..1000).map(move |n| {
        let mut s = name.to_owned();
        s.push(format!(".{n}"));
        s
    }))
}

/// The `.trashinfo` record of `original` (freedesktop.org Trash spec 1.0).
#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
fn trash_info(original: &Path, date: &str) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut path = String::new();
    for &b in original.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            path.push(char::from(b));
        } else {
            path.push_str(&format!("%{b:02X}"));
        }
    }
    format!("[Trash Info]\nPath={path}\nDeletionDate={date}\n")
}

/// Now as `YYYY-MM-DDThh:mm:ss`, in UTC (the spec asks for local time;
/// reading the time zone needs `libc`, and unsafe code is forbidden: a
/// file manager shows the date off by the zone's offset).
#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
fn deletion_date() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    utc_date(secs)
}

/// `secs` after 1970 as `YYYY-MM-DDThh:mm:ss` (UTC; Howard Hinnant's
/// `civil_from_days`).
#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
fn utc_date(secs: u64) -> String {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// The system trash through the `trash` crate (macOS `NSFileManager`,
/// Windows `IFileOperation`).
#[cfg(any(target_os = "macos", windows))]
#[derive(Debug, Clone, Copy, Default)]
pub struct OsTrash;

#[cfg(any(target_os = "macos", windows))]
impl Bin for OsTrash {
    fn put(&self, dir: &Dir, name: &OsStr) -> Result<(), TrashError> {
        let path = checked_path(dir, name)?;
        #[allow(unused_mut)]
        let mut ctx = trash::TrashContext::default();
        #[cfg(target_os = "macos")]
        {
            use trash::macos::{DeleteMethod, TrashContextExtMacos};
            // Not Finder's AppleScript (the crate's default): that asks for
            // leave to control Finder. `trashItemAtURL` keeps Put Back.
            ctx.set_delete_method(DeleteMethod::NsFileManager);
        }
        match ctx.delete(&path) {
            Ok(()) => Ok(()),
            Err(e) => {
                let err = std::io::Error::other(e.to_string());
                if still_there(dir, name) {
                    Err(TrashError::Unavailable(err))
                } else {
                    Err(TrashError::Failed(err))
                }
            }
        }
    }
}

/// The path of `name` in `dir` to hand a path-only trash call: read from
/// the folder's descriptor, and checked to name the entry opened.
///
/// # Errors
/// [`TrashError::Failed`] when the path no longer leads to that entry.
#[cfg(any(unix, windows))]
pub fn checked_path(dir: &Dir, name: &OsStr) -> Result<PathBuf, TrashError> {
    #[cfg(unix)]
    {
        let real = dir.real_path().map_err(TrashError::Unavailable)?;
        let path = real.join(name);
        let moved = || {
            TrashError::Failed(std::io::Error::other(
                "the folder changed while it was moved to the trash",
            ))
        };
        let want = dir.identity_of(name).map_err(TrashError::Failed)?;
        let here = ids(&std::fs::symlink_metadata(&path).map_err(|_| moved())?);
        let folder = dir.identity().map_err(TrashError::Failed)?;
        let folder_here = ids(&std::fs::metadata(&real).map_err(|_| moved())?);
        if here != want || folder_here != folder || std::fs::canonicalize(&real).ok() != Some(real)
        {
            return Err(moved());
        }
        Ok(path)
    }
    #[cfg(windows)]
    {
        dir.check().map_err(TrashError::Failed)?;
        let path = dir.path().join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if !m.file_type().is_symlink() => Ok(path),
            Ok(_) => Err(TrashError::Failed(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "a link is not moved to the trash",
            ))),
            Err(e) => Err(TrashError::Failed(e)),
        }
    }
}

#[cfg(unix)]
fn ids(m: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (m.dev(), m.ino())
}

#[cfg(any(target_os = "macos", windows))]
fn still_there(dir: &Dir, name: &OsStr) -> bool {
    dir.kind_of(name).is_ok_and(|k| k.is_some())
}

#[cfg(test)]
#[path = "trash_tests.rs"]
mod tests;
