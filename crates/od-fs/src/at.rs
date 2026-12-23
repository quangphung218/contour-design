//! Changing files in a folder an agent's shell can change at any moment,
//! never through a link it swaps in meanwhile.
//!
//! A check by path ("is any folder of `a/b/c` a link?") then an act by path
//! (`remove_dir_all("a/b/c")`) leaves a window: the shell can swap `a` for
//! a link to a folder outside between the two, and the act resolves the
//! path again and lands there (od-store invariant 1). Here a [`Dir`] is
//! opened from a base folder one folder at a time, each with `O_NOFOLLOW`
//! (unix `openat`), and every act names one entry in it through its
//! descriptor (`unlinkat`, `renameat`, `linkat`, `mkdirat`): whatever the
//! path names afterwards, the act happens in the folder that was opened.
//! A link swapped in before the open is refused (`ELOOP`/`ENOTDIR`); a
//! link at the entry acted on is that link (removed or moved as a link,
//! never written through).
//!
//! The base itself is followed (a project folder may be the user's own
//! link, macOS temp folders are under `/var`, a link to `/private/var`).
//!
//! Windows has no `openat`: each folder on the way is checked with
//! `symlink_metadata` (a symlink or a junction is refused, as od-store's
//! `through_link` does) and the act goes by path, so a swap between the
//! check and the act is still possible there.

use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};

/// `rel`'s folders and last name, when it is a plain relative path (no
/// `..`, no root, not empty).
///
/// # Errors
/// `InvalidInput` for any other path.
pub fn split(rel: &Path) -> std::io::Result<(Vec<&OsStr>, &OsStr)> {
    let mut names = Vec::new();
    for c in rel.components() {
        match c {
            std::path::Component::Normal(n) => names.push(n),
            _ => return Err(not_plain(rel)),
        }
    }
    let name = names.pop().ok_or_else(|| not_plain(rel))?;
    Ok((names, name))
}

fn not_plain(rel: &Path) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        format!("{} is no plain relative path", rel.display()),
    )
}

/// A folder under a base, opened with no link below the base followed.
#[derive(Debug)]
pub struct Dir {
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
    /// Where it was opened (messages; the acts on Windows).
    path: PathBuf,
}

#[cfg(unix)]
const DIR: nix::fcntl::OFlag = nix::fcntl::OFlag::O_RDONLY
    .union(nix::fcntl::OFlag::O_DIRECTORY)
    .union(nix::fcntl::OFlag::O_CLOEXEC);

#[cfg(unix)]
const NOFOLLOW_DIR: nix::fcntl::OFlag = DIR.union(nix::fcntl::OFlag::O_NOFOLLOW);

impl Dir {
    /// The folder `dirs` (a relative path of folders; empty: `base`
    /// itself) under `base`.
    ///
    /// # Errors
    /// `NotFound` when one is not there; a folder on the way that is a
    /// link or no folder (`ELOOP`/`ENOTDIR` on unix, `NotADirectory` on
    /// Windows); `InvalidInput` for `dirs` not plain.
    pub fn open(base: &Path, dirs: &Path) -> std::io::Result<Self> {
        let names = folders(dirs)?;
        Self::open_names(base, &names)
    }

    /// [`Dir::open`], making the folders not there (as `create_dir_all`,
    /// each through the one above it: none is made through a link).
    ///
    /// # Errors
    /// As [`Dir::open`], and the `mkdir`'s (`base` must be there).
    pub fn open_made(base: &Path, dirs: &Path) -> std::io::Result<Self> {
        Self::open_made_each(base, dirs, |_| Ok(()))
    }

    /// [`Dir::open_made`], calling `made` with the folder each new one was
    /// made in, right after it was made (a caller syncs it: the new name
    /// is on the disk). Not for a folder another writer made meanwhile.
    ///
    /// # Errors
    /// As [`Dir::open_made`], and `made`'s.
    pub fn open_made_each(
        base: &Path,
        dirs: &Path,
        made: impl FnMut(&Self) -> std::io::Result<()>,
    ) -> std::io::Result<Self> {
        let names = folders(dirs)?;
        Self::open_made_names(base, &names, made)
    }

    /// The folder holding `rel` under `base`, and `rel`'s last name.
    ///
    /// # Errors
    /// As [`Dir::open`].
    pub fn parent_of<'a>(base: &Path, rel: &'a Path) -> std::io::Result<(Self, &'a OsStr)> {
        let (dirs, name) = split(rel)?;
        Ok((Self::open_names(base, &dirs)?, name))
    }

    /// Opens `names` one at a time; never makes one (a scan that tells
    /// writers by name, `od-server/tests/user_file_writes.rs`, reads this
    /// as no writer, as it is).
    #[cfg(unix)]
    fn open_names(base: &Path, names: &[&OsStr]) -> std::io::Result<Self> {
        use nix::fcntl::{open, openat};
        use nix::sys::stat::Mode;
        let mut fd = open(base, DIR, Mode::empty())?;
        let mut path = base.to_path_buf();
        for name in names {
            path.push(name);
            fd = openat(&fd, *name, NOFOLLOW_DIR, Mode::empty())?;
        }
        Ok(Self { fd, path })
    }

    #[cfg(not(unix))]
    fn open_names(base: &Path, names: &[&OsStr]) -> std::io::Result<Self> {
        let mut path = base.to_path_buf();
        if !std::fs::metadata(&path)?.is_dir() {
            return Err(std::io::ErrorKind::NotADirectory.into());
        }
        for name in names {
            path.push(name);
            folder_no_link(&path)?;
        }
        Ok(Self { path })
    }

    /// [`Dir::open_names`], making each folder not there through the one
    /// above it ([`Dir::make_dir`]).
    fn open_made_names(
        base: &Path,
        names: &[&OsStr],
        mut made: impl FnMut(&Self) -> std::io::Result<()>,
    ) -> std::io::Result<Self> {
        let mut dir = Self::open_names(base, &[])?;
        for name in names {
            dir = match dir.child(name) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    #[cfg(all(test, unix))]
                    tests::before_make(&dir, name);
                    match dir.make_dir(name) {
                        Ok(()) => made(&dir)?,
                        // Made meanwhile by another writer: open it.
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(e),
                    }
                    dir.child(name)?
                }
                other => other?,
            };
        }
        Ok(dir)
    }

    /// Puts its entries (names made, renamed or removed in it) on the
    /// disk: `fsync` of the folder. On macOS this reaches the drive, not
    /// its cache (`F_FULLFSYNC` does that). Windows cannot sync a folder:
    /// nothing is done there.
    ///
    /// # Errors
    /// The `fsync`'s.
    pub fn sync(&self) -> std::io::Result<()> {
        #[cfg(unix)]
        nix::unistd::fsync(&self.fd)?;
        Ok(())
    }

    /// [`Dir::sync`], and on macOS the drive's cache too (`F_FULLFSYNC`,
    /// as `File::sync_all`): everything synced before it on that drive is
    /// then on the disk.
    ///
    /// # Errors
    /// The sync's.
    pub fn sync_all(&self) -> std::io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            nix::fcntl::fcntl(&self.fd, nix::fcntl::FcntlArg::F_FULLFSYNC)?;
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        self.sync()
    }

    /// Where it was opened.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The folder `name` in it, opened (no link followed).
    ///
    /// # Errors
    /// As [`Dir::open`].
    pub fn child(&self, name: &OsStr) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            let fd =
                nix::fcntl::openat(&self.fd, name, NOFOLLOW_DIR, nix::sys::stat::Mode::empty())?;
            Ok(Self {
                fd,
                path: self.path.join(name),
            })
        }
        #[cfg(not(unix))]
        {
            let path = self.path.join(name);
            folder_no_link(&path)?;
            Ok(Self { path })
        }
    }

    /// Lstat of `name` in it: `None` when nothing is there.
    ///
    /// # Errors
    /// The stat's, but `NotFound`.
    pub fn kind_of(&self, name: &OsStr) -> std::io::Result<Option<Kind>> {
        #[cfg(unix)]
        {
            use nix::fcntl::AtFlags;
            use nix::sys::stat::{SFlag, fstatat};
            match fstatat(&self.fd, name, AtFlags::AT_SYMLINK_NOFOLLOW) {
                Ok(st) => {
                    let fmt = SFlag::from_bits_truncate(st.st_mode) & SFlag::S_IFMT;
                    Ok(Some(if fmt == SFlag::S_IFDIR {
                        Kind::Dir
                    } else if fmt == SFlag::S_IFLNK {
                        Kind::Link
                    } else {
                        Kind::File
                    }))
                }
                Err(nix::errno::Errno::ENOENT) => Ok(None),
                Err(e) => Err(e.into()),
            }
        }
        #[cfg(not(unix))]
        {
            match std::fs::symlink_metadata(self.path.join(name)) {
                Ok(m) if m.file_type().is_symlink() => Ok(Some(Kind::Link)),
                Ok(m) if m.is_dir() => Ok(Some(Kind::Dir)),
                Ok(_) => Ok(Some(Kind::File)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        }
    }

    /// Makes the new file `name` in it for writing: `O_CREAT|O_EXCL` (and
    /// `O_NOFOLLOW`), so anything there (a link planted) is never opened.
    ///
    /// # Errors
    /// `AlreadyExists` when anything is there; the open's.
    pub fn new_file(&self, name: &OsStr) -> std::io::Result<File> {
        #[cfg(unix)]
        {
            use nix::fcntl::{OFlag, openat};
            let flags = OFlag::O_WRONLY
                | OFlag::O_CREAT
                | OFlag::O_EXCL
                | OFlag::O_NOFOLLOW
                | OFlag::O_CLOEXEC;
            let fd = openat(
                &self.fd,
                name,
                flags,
                nix::sys::stat::Mode::from_bits_truncate(0o666),
            )?;
            Ok(File::from(fd))
        }
        #[cfg(not(unix))]
        {
            self.check()?;
            crate::nofollow::new_file(&self.path.join(name))
        }
    }

    /// Opens the regular file `name` in it for reading: `O_NOFOLLOW` (a
    /// link there is never read through) and `O_NONBLOCK` (a FIFO there is
    /// never waited on).
    ///
    /// # Errors
    /// `NotFound` when nothing is there; a link there (`ELOOP` on unix);
    /// `InvalidInput` for anything but a regular file; the open's.
    pub fn open_read(&self, name: &OsStr) -> std::io::Result<File> {
        #[cfg(unix)]
        let file = {
            use nix::fcntl::{OFlag, openat};
            let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
            File::from(openat(
                &self.fd,
                name,
                flags,
                nix::sys::stat::Mode::empty(),
            )?)
        };
        #[cfg(not(unix))]
        let file = {
            self.check()?;
            let path = self.path.join(name);
            if std::fs::symlink_metadata(&path)?.file_type().is_symlink() {
                return Err(std::io::ErrorKind::InvalidInput.into());
            }
            File::open(path)?
        };
        if !file.metadata()?.is_file() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        Ok(file)
    }

    /// Makes the folder `name` in it.
    ///
    /// # Errors
    /// `AlreadyExists` when anything is there; the `mkdir`'s.
    pub fn make_dir(&self, name: &OsStr) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            nix::sys::stat::mkdirat(
                &self.fd,
                name,
                nix::sys::stat::Mode::from_bits_truncate(0o777),
            )
            .map_err(Into::into)
        }
        #[cfg(not(unix))]
        {
            self.check()?;
            std::fs::create_dir(self.path.join(name))
        }
    }

    /// Removes the file or link `name` in it (a link goes as a link).
    ///
    /// # Errors
    /// `NotFound`; a folder there; the `unlink`'s.
    pub fn remove_file(&self, name: &OsStr) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use nix::unistd::{UnlinkatFlags, unlinkat};
            unlinkat(&self.fd, name, UnlinkatFlags::NoRemoveDir).map_err(Into::into)
        }
        #[cfg(not(unix))]
        {
            self.check()?;
            let path = self.path.join(name);
            if std::fs::symlink_metadata(&path).is_ok_and(|m| is_folder_link(&m)) {
                return std::fs::remove_dir(&path);
            }
            std::fs::remove_file(path)
        }
    }

    /// Removes `name` in it: a folder with all it holds (no link in it
    /// followed: each folder below is opened from the one above, a link is
    /// removed as a link), else the file or link itself.
    ///
    /// # Errors
    /// `NotFound` when nothing is there; the first remove that fails
    /// (what was removed before it stays removed).
    pub fn remove_tree(&self, name: &OsStr) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use nix::errno::Errno;
            use nix::unistd::{UnlinkatFlags, unlinkat};
            match self.child(name) {
                Ok(dir) => {
                    dir.empty()?;
                    drop(dir);
                    unlinkat(&self.fd, name, UnlinkatFlags::RemoveDir).map_err(Into::into)
                }
                // A link (ELOOP; ENOTDIR or EMLINK on some systems for
                // `O_NOFOLLOW` on a link) or a file: itself.
                Err(e)
                    if matches!(
                        Errno::from_raw(e.raw_os_error().unwrap_or(0)),
                        Errno::ELOOP | Errno::ENOTDIR | Errno::EMLINK
                    ) =>
                {
                    unlinkat(&self.fd, name, UnlinkatFlags::NoRemoveDir).map_err(Into::into)
                }
                Err(e) => Err(e),
            }
        }
        #[cfg(not(unix))]
        {
            self.check()?;
            let path = self.path.join(name);
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() || is_folder_link(&meta) {
                if is_folder_link(&meta) {
                    std::fs::remove_dir(&path)
                } else {
                    std::fs::remove_file(&path)
                }
            } else if meta.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            }
        }
    }

    /// Removes all it holds, through its descriptor.
    #[cfg(unix)]
    fn empty(&self) -> std::io::Result<()> {
        let names: Vec<std::ffi::OsString> = {
            use std::os::unix::ffi::OsStrExt;
            let mut list = nix::dir::Dir::from_fd(self.fd.try_clone()?)?;
            list.iter()
                .filter_map(Result::ok)
                .map(|e| OsStr::from_bytes(e.file_name().to_bytes()).to_owned())
                .filter(|n| n != "." && n != "..")
                .collect()
        };
        for name in names {
            match self.remove_tree(&name) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                other => other?,
            }
        }
        Ok(())
    }

    /// Renames `from` in it to `to_name` in `to` (a link moves as a link).
    ///
    /// # Errors
    /// The rename's.
    pub fn rename(&self, from: &OsStr, to: &Self, to_name: &OsStr) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            nix::fcntl::renameat(&self.fd, from, &to.fd, to_name).map_err(Into::into)
        }
        #[cfg(not(unix))]
        {
            self.check()?;
            to.check()?;
            std::fs::rename(self.path.join(from), to.path.join(to_name))
        }
    }

    /// [`Dir::rename`] that never replaces what is at `to_name` (Linux and
    /// macOS: [`Dir::rename_no_replace`]; elsewhere a check, then the
    /// rename, which is not atomic).
    ///
    /// # Errors
    /// `AlreadyExists` when anything is at `to_name`; the rename's.
    pub fn rename_new(&self, from: &OsStr, to: &Self, to_name: &OsStr) -> std::io::Result<()> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.rename_no_replace(from, to, to_name)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            if to.kind_of(to_name)?.is_some() {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            self.rename(from, to, to_name)
        }
    }

    /// Renames `from` in it to `to_name` in `to` only while nothing is at
    /// `to_name`, in one step (macOS `renameatx_np(RENAME_EXCL)`, Linux
    /// `renameat2(RENAME_NOREPLACE)`): a file, a folder or a link there is
    /// refused, never replaced and never followed.
    ///
    /// # Errors
    /// `AlreadyExists` when anything is at `to_name`; a file system or
    /// kernel without such a rename: `EINVAL`, `ENOTSUP` or `ENOSYS`; the
    /// rename's.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn rename_no_replace(
        &self,
        from: &OsStr,
        to: &Self,
        to_name: &OsStr,
    ) -> std::io::Result<()> {
        use rustix::fs::{RenameFlags, renameat_with};
        renameat_with(&self.fd, from, &to.fd, to_name, RenameFlags::NOREPLACE).map_err(Into::into)
    }

    /// Makes the new file `name` in it a clone of `src` (#565): the two
    /// share their blocks until one side changes, so the copy takes no
    /// room (macOS `fclonefileat` on APFS, Linux `FICLONE` on Btrfs or
    /// XFS). Nothing at `name` is replaced or followed.
    ///
    /// # Errors
    /// `AlreadyExists` when anything is at `name`; `src` on another volume,
    /// or a file system with no clones (`EXDEV`, `ENOTSUP`, `EOPNOTSUPP`,
    /// `EINVAL`); `Unsupported` on other systems. A failed clone leaves
    /// nothing at `name`: copy the bytes instead.
    pub fn clone_new(&self, src: &File, name: &OsStr) -> std::io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            use rustix::fs::{CloneFlags, fclonefileat};
            fclonefileat(src, &self.fd, name, CloneFlags::NOFOLLOW).map_err(Into::into)
        }
        #[cfg(target_os = "linux")]
        {
            let dst = self.new_file(name)?;
            if let Err(e) = rustix::fs::ioctl_ficlone(&dst, src) {
                drop(dst);
                let _ = self.remove_file(name);
                return Err(e.into());
            }
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (src, name);
            Err(std::io::ErrorKind::Unsupported.into())
        }
    }

    /// `(device, inode)` of `name` in it, the name itself not followed.
    ///
    /// # Errors
    /// The stat's (`NotFound` when nothing is there).
    #[cfg(unix)]
    pub fn identity_of(&self, name: &OsStr) -> std::io::Result<(u64, u64)> {
        let st = nix::sys::stat::fstatat(&self.fd, name, nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW)?;
        #[allow(clippy::useless_conversion, clippy::cast_sign_loss)]
        Ok((st.st_dev as u64, u64::from(st.st_ino)))
    }

    /// `(device, inode)` of the folder itself.
    ///
    /// # Errors
    /// The stat's.
    #[cfg(unix)]
    pub fn identity(&self) -> std::io::Result<(u64, u64)> {
        let st = nix::sys::stat::fstat(&self.fd)?;
        #[allow(clippy::useless_conversion, clippy::cast_sign_loss)]
        Ok((st.st_dev as u64, u64::from(st.st_ino)))
    }

    /// The path the folder has now, read from its descriptor: no link in
    /// it (Linux `/proc/self/fd`, macOS `F_GETPATH`).
    ///
    /// # Errors
    /// `Unsupported` on another system; the read's.
    #[cfg(unix)]
    pub fn real_path(&self) -> std::io::Result<PathBuf> {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            std::fs::read_link(format!("/proc/self/fd/{}", self.fd.as_raw_fd()))
        }
        #[cfg(target_os = "macos")]
        {
            let mut path = PathBuf::new();
            nix::fcntl::fcntl(&self.fd, nix::fcntl::FcntlArg::F_GETPATH(&mut path))?;
            Ok(path)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            Err(std::io::ErrorKind::Unsupported.into())
        }
    }

    /// Makes `to_name` in `to` a hard link of the file `from` in it (no link
    /// followed).
    ///
    /// # Errors
    /// `AlreadyExists` when anything is at `to_name`; the link's (a file
    /// system without hard links: `Unsupported`, `EPERM`…).
    pub fn hard_link(&self, from: &OsStr, to: &Self, to_name: &OsStr) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            nix::unistd::linkat(
                &self.fd,
                from,
                &to.fd,
                to_name,
                nix::fcntl::AtFlags::empty(),
            )
            .map_err(Into::into)
        }
        #[cfg(not(unix))]
        {
            self.check()?;
            to.check()?;
            std::fs::hard_link(self.path.join(from), to.path.join(to_name))
        }
    }

    /// Windows: the folder, and each one up to the base, is still no link.
    #[cfg(not(unix))]
    pub(crate) fn check(&self) -> std::io::Result<()> {
        folder_no_link(&self.path)
    }
}

/// What is at a name, its last part not followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dir,
    Link,
    File,
}

fn folders(dirs: &Path) -> std::io::Result<Vec<&OsStr>> {
    dirs.components()
        .map(|c| match c {
            std::path::Component::Normal(n) => Ok(n),
            _ => Err(not_plain(dirs)),
        })
        .collect()
}

/// Windows: `path` is a folder, not a symlink or a junction (od-store's
/// `through_link` rule: other reparse points, OneDrive's, are folders).
#[cfg(not(unix))]
fn folder_no_link(path: &Path) -> std::io::Result<()> {
    let m = std::fs::symlink_metadata(path)?;
    if m.file_type().is_symlink() || !m.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotADirectory,
            format!("{} is a link or no folder", path.display()),
        ));
    }
    Ok(())
}

/// Whether `meta` is of a link to a folder that only a folder's remove
/// takes (a directory symlink or a junction on Windows).
#[cfg(windows)]
fn is_folder_link(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::FileTypeExt;
    meta.file_type().is_symlink_dir()
}

#[cfg(all(not(unix), not(windows)))]
fn is_folder_link(_: &std::fs::Metadata) -> bool {
    false
}

/// Removes `rel` under `base` ([`Dir::remove_tree`]), no folder on the way
/// followed.
///
/// # Errors
/// As [`Dir::open`] and [`Dir::remove_tree`].
pub fn remove_tree(base: &Path, rel: &Path) -> std::io::Result<()> {
    let (dir, name) = Dir::parent_of(base, rel)?;
    dir.remove_tree(name)
}

/// Removes the file or link `rel` under `base`, no folder on the way
/// followed.
///
/// # Errors
/// As [`Dir::open`] and [`Dir::remove_file`].
pub fn remove_file(base: &Path, rel: &Path) -> std::io::Result<()> {
    let (dir, name) = Dir::parent_of(base, rel)?;
    dir.remove_file(name)
}

/// The regular file `rel` under `base`, opened for reading with no link
/// followed at any level below `base` ([`Dir::parent_of`],
/// [`Dir::open_read`]). `None` when no regular file has that path now: gone,
/// or it or a folder on the way is a link, a FIFO…
///
/// # Errors
/// The open's, a refusal (`PermissionDenied`) first of all.
pub fn open_regular(base: &Path, rel: &Path) -> std::io::Result<Option<File>> {
    match Dir::parent_of(base, rel).and_then(|(dir, name)| dir.open_read(name)) {
        Ok(file) => Ok(Some(file)),
        Err(e) if no_regular_file(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn no_regular_file(e: &std::io::Error) -> bool {
    use std::io::ErrorKind as K;
    if matches!(e.kind(), K::NotFound | K::NotADirectory | K::InvalidInput) {
        return true;
    }
    #[cfg(unix)]
    {
        use nix::libc;
        // A link (`EMLINK` on some systems), a socket.
        matches!(
            e.raw_os_error(),
            Some(libc::ELOOP | libc::EMLINK | libc::ENXIO | libc::EOPNOTSUPP)
        )
    }
    #[cfg(not(unix))]
    false
}

/// Renames `from` to `to` (both under `base`), no folder on the way of
/// either followed; `to`'s folders must be there.
///
/// # Errors
/// As [`Dir::open`] and [`Dir::rename`].
pub fn rename(base: &Path, from: &Path, to: &Path) -> std::io::Result<()> {
    let (from_dir, from_name) = Dir::parent_of(base, from)?;
    let (to_dir, to_name) = Dir::parent_of(base, to)?;
    from_dir.rename(from_name, &to_dir, to_name)
}

/// The folder `rel` under `base` and the folders on the way, made where
/// not there (`create_dir_all`, through descriptors).
///
/// # Errors
/// As [`Dir::open_made`].
pub fn make_dirs(base: &Path, rel: &Path) -> std::io::Result<()> {
    Dir::open_made(base, rel).map(drop)
}

/// The folder `dirs` under `root`, opened link-free below `root`; the
/// first one (an entry of a user root, unless hidden) is followed when
/// `follow_entry`: a user's own linked skill. `Ok(None)` when one of them
/// is not there.
#[cfg(unix)]
pub(crate) fn folder(
    root: &Path,
    dirs: &[&OsStr],
    follow_entry: bool,
) -> Result<Option<std::os::fd::OwnedFd>, nix::errno::Errno> {
    use nix::errno::Errno;
    use nix::fcntl::{open, openat};
    use nix::sys::stat::Mode;
    let mut fd = match open(root, DIR, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::ENOENT) => return Ok(None),
        Err(e) => return Err(e),
    };
    for (depth, dir) in dirs.iter().enumerate() {
        let flags = if follow_entry && depth == 0 && !dir.as_encoded_bytes().starts_with(b".") {
            DIR
        } else {
            NOFOLLOW_DIR
        };
        fd = match openat(&fd, *dir, flags, Mode::empty()) {
            Ok(next) => next,
            Err(Errno::ENOENT) => return Ok(None),
            Err(e) => return Err(e),
        };
    }
    Ok(Some(fd))
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    thread_local! {
        /// This thread's next [`Dir::open_made_names`] that found a folder
        /// not there meets another writer who makes it first.
        static MADE_MEANWHILE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Between the look for `name` in `dir` and its `mkdir`.
    pub(super) fn before_make(dir: &Dir, name: &OsStr) {
        if MADE_MEANWHILE.take() {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
    }

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("base");
        let out = tmp.path().join("out");
        std::fs::create_dir_all(base.join("a/b")).unwrap();
        std::fs::write(base.join("a/b/f"), "f").unwrap();
        std::fs::create_dir_all(out.join("b")).unwrap();
        std::fs::write(out.join("b/f"), "out").unwrap();
        std::fs::write(out.join("g"), "out").unwrap();
        (tmp, base, out)
    }

    #[test]
    fn a_folder_on_the_way_that_is_a_link_is_never_followed() {
        let (_t, base, out) = setup();
        std::fs::rename(base.join("a"), base.join("a2")).unwrap();
        symlink(&out, base.join("a")).unwrap();
        for r in [
            remove_tree(&base, Path::new("a/b")),
            remove_file(&base, Path::new("a/g")),
            rename(&base, Path::new("a/g"), Path::new("g")),
            make_dirs(&base, Path::new("a/new")),
        ] {
            assert!(r.is_err(), "{r:?}");
        }
        assert_eq!(std::fs::read(out.join("b/f")).unwrap(), b"out");
        assert_eq!(std::fs::read(out.join("g")).unwrap(), b"out");
        assert!(!out.join("new").exists());
    }

    #[test]
    fn a_link_in_a_tree_is_removed_as_a_link() {
        let (_t, base, out) = setup();
        symlink(&out, base.join("a/b/to-out")).unwrap();
        symlink(out.join("g"), base.join("a/g")).unwrap();
        remove_tree(&base, Path::new("a")).unwrap();
        assert!(!base.join("a").exists());
        assert_eq!(std::fs::read(out.join("b/f")).unwrap(), b"out");
        assert_eq!(std::fs::read(out.join("g")).unwrap(), b"out");
        // A link as the tree removed goes as a link.
        symlink(&out, base.join("l")).unwrap();
        remove_tree(&base, Path::new("l")).unwrap();
        assert!(out.join("b/f").is_file());
    }

    #[test]
    fn an_opened_folder_stays_the_one_acted_in_after_a_swap() {
        let (_t, base, out) = setup();
        let dir = Dir::open(&base, Path::new("a/b")).unwrap();
        std::fs::rename(base.join("a"), base.join("a2")).unwrap();
        symlink(&out, base.join("a")).unwrap();
        dir.remove_file(OsStr::new("f")).unwrap();
        assert!(!base.join("a2/b/f").exists());
        assert_eq!(std::fs::read(out.join("b/f")).unwrap(), b"out");
    }

    #[test]
    fn make_dirs_makes_what_is_missing_and_takes_what_is_there() {
        let (_t, base, _) = setup();
        make_dirs(&base, Path::new("a/b/c/d")).unwrap();
        assert!(base.join("a/b/c/d").is_dir());
        make_dirs(&base, Path::new("a/b/c/d")).unwrap();
        assert!(
            make_dirs(&base, Path::new("a/b/f/x")).is_err(),
            "a file on the way"
        );
    }

    /// `made` is told each folder a new one was made in, once, and none
    /// for folders already there.
    #[test]
    fn open_made_each_tells_the_folders_it_made_in() {
        let (_t, base, _) = setup();
        let mut told = Vec::new();
        let dir = Dir::open_made_each(&base, Path::new("a/b/c/d"), |parent| {
            told.push(parent.path().to_path_buf());
            parent.sync().and_then(|()| parent.sync_all())
        })
        .unwrap();
        assert_eq!(dir.path(), base.join("a/b/c/d"));
        assert_eq!(told, [base.join("a/b"), base.join("a/b/c")]);
        told.clear();
        Dir::open_made_each(&base, Path::new("a/b/c/d"), |parent| {
            told.push(parent.path().to_path_buf());
            Ok(())
        })
        .unwrap();
        assert!(told.is_empty(), "{told:?}");
    }

    /// A folder another writer made between the look and the `mkdir` is
    /// opened, and not told as made here; the ones below it are made.
    #[test]
    fn open_made_each_takes_a_folder_made_meanwhile() {
        let (_t, base, _) = setup();
        let mut told = Vec::new();
        MADE_MEANWHILE.set(true);
        let dir = Dir::open_made_each(&base, Path::new("a/new/c"), |parent| {
            told.push(parent.path().to_path_buf());
            Ok(())
        })
        .unwrap();
        assert!(!MADE_MEANWHILE.get(), "no writer came in between");
        assert_eq!(dir.path(), base.join("a/new/c"));
        assert!(base.join("a/new/c").is_dir());
        assert_eq!(told, [base.join("a/new")]);
    }

    /// A `mkdir` that fails is the error returned, not the `NotFound` of
    /// the folder it did not make.
    #[test]
    fn open_made_returns_the_error_of_a_mkdir_that_fails() {
        let (_t, base, _) = setup();
        let mode = |m| {
            std::fs::set_permissions(base.join("a"), std::fs::Permissions::from_mode(m)).unwrap();
        };
        mode(0o555);
        let res = Dir::open_made(&base, Path::new("a/new"));
        mode(0o755);
        assert_eq!(
            res.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }

    /// Both syncs reach the descriptor and return what it answers: a
    /// socket cannot be synced, so a sync that does nothing shows here.
    #[test]
    fn a_sync_returns_the_error_of_its_descriptor() {
        let (socket, _other) = std::os::unix::net::UnixStream::pair().unwrap();
        let dir = Dir {
            fd: socket.into(),
            path: PathBuf::from("a socket"),
        };
        assert!(dir.sync().is_err());
        assert!(dir.sync_all().is_err());
    }

    #[test]
    fn a_new_file_is_never_one_there() {
        let (_t, base, out) = setup();
        let dir = Dir::open(&base, Path::new("a")).unwrap();
        symlink(out.join("g"), base.join("a/n")).unwrap();
        assert_eq!(
            dir.new_file(OsStr::new("n")).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(out.join("g")).unwrap(), b"out");
    }

    /// Nothing at the name is replaced or followed: a link (to a file, to a
    /// folder, to nothing), a file, a folder (#523).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_rename_no_replace_never_takes_what_is_at_the_name() {
        let (_t, base, out) = setup();
        let dir = Dir::open(&base, Path::new("a")).unwrap();
        symlink(out.join("g"), base.join("a/to-file")).unwrap();
        symlink(&out, base.join("a/to-folder")).unwrap();
        symlink(out.join("none"), base.join("a/to-nothing")).unwrap();
        std::fs::write(base.join("a/file"), "there").unwrap();
        std::fs::write(base.join("a/tmp"), "new").unwrap();
        for name in ["to-file", "to-folder", "to-nothing", "file", "b"] {
            let err = dir
                .rename_no_replace(OsStr::new("tmp"), &dir, OsStr::new(name))
                .unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists, "{name}");
        }
        assert_eq!(std::fs::read(out.join("g")).unwrap(), b"out");
        assert!(!out.join("none").exists());
        assert!(!out.join("tmp").exists() && !out.join("b/tmp").exists());
        assert_eq!(std::fs::read(base.join("a/file")).unwrap(), b"there");
        assert_eq!(std::fs::read(base.join("a/b/f")).unwrap(), b"f");
        for name in ["to-file", "to-folder", "to-nothing"] {
            assert!(base.join("a").join(name).is_symlink(), "{name}");
        }
        // A free name takes it, and the old name is gone.
        dir.rename_no_replace(OsStr::new("tmp"), &dir, OsStr::new("n"))
            .unwrap();
        assert_eq!(std::fs::read(base.join("a/n")).unwrap(), b"new");
        assert!(!base.join("a/tmp").exists());
    }

    #[test]
    fn a_followed_entry_is_followed_only_when_asked() {
        let (_t, base, out) = setup();
        symlink(&out, base.join("e")).unwrap();
        let e = [OsStr::new("e"), OsStr::new("b")];
        assert!(folder(&base, &e, true).unwrap().is_some());
        assert!(folder(&base, &e, false).is_err());
    }

    /// #565: a clone holds the source's bytes and never replaces or
    /// follows what is at its name; a failed one leaves nothing there.
    /// macOS temp folders are APFS, so the clone is taken there.
    #[test]
    fn a_clone_is_made_only_where_nothing_is() {
        let (_t, base, out) = setup();
        let dir = Dir::open(&base, Path::new("a")).unwrap();
        let src = File::open(base.join("a/b/f")).unwrap();
        let made = dir.clone_new(&src, OsStr::new("copy"));
        #[cfg(target_os = "macos")]
        made.as_ref().unwrap();
        if made.is_ok() {
            assert_eq!(std::fs::read(base.join("a/copy")).unwrap(), b"f");
        } else {
            assert!(!base.join("a/copy").exists(), "{made:?}");
        }
        symlink(out.join("g"), base.join("a/link")).unwrap();
        assert!(dir.clone_new(&src, OsStr::new("link")).is_err());
        assert_eq!(std::fs::read(out.join("g")).unwrap(), b"out");
        assert!(
            std::fs::symlink_metadata(base.join("a/link"))
                .unwrap()
                .is_symlink()
        );
    }

    /// #662: a file to copy out of the project is opened as itself or not
    /// at all, whatever it or a folder over it was made since it was listed.
    #[test]
    fn a_regular_file_is_opened_through_no_link_at_any_level() {
        use std::os::unix::fs::PermissionsExt;
        let (_t, base, out) = setup();
        let open = |rel: &str| open_regular(&base, Path::new(rel));
        assert!(open("a/b/f").unwrap().is_some());
        symlink(out.join("g"), base.join("a/file")).unwrap();
        symlink(&out, base.join("a/folder")).unwrap();
        symlink(&out, base.join("top")).unwrap();
        nix::unistd::mkfifo(&base.join("a/fifo"), nix::sys::stat::Mode::S_IRWXU).unwrap();
        for rel in [
            "a/file",
            "a/folder/g",
            "top/g",
            "a/fifo",
            "a/b",
            "a/no",
            "no/f",
            "a/b/f/x",
            "../g",
        ] {
            assert!(open(rel).unwrap().is_none(), "{rel}");
        }
        let f = base.join("a/b/f");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o000)).unwrap();
        let refused = open("a/b/f").unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
    }
}
