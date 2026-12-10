//! The text files of a project, for "Find in project" (#529): the walk and
//! the reads, no matching (the daemon matches, `od-server/src/search.rs`).
//!
//! The walk lists what the file list lists (no hidden entry, no generated
//! tree such as `node_modules`, no `.artifact.json` sidecar, no link: an
//! entry's type is read without following it), in natural name order (as
//! the Files tree, `od_contracts::name_order`: `2` before `10`), and leaves
//! out media and archives by extension. Each file is read through
//! [`od_fs::nofollow::read_file_under`] from the project folder: every
//! folder on the way opened `O_NOFOLLOW`, the file `O_NOFOLLOW|O_NONBLOCK`
//! and read only when regular, at most [`MAX_SEARCH_FILE_BYTES`]. A link, a
//! FIFO, a file too large or that cannot be read (permission), one with a
//! NUL byte near its start or that is not UTF-8 is skipped, never an
//! error, so one such file never fails or holds up the search. Nothing is
//! written.

use crate::error::Result;
use crate::files::ProjectRoot;
use crate::paths::{extension_lower, is_ignored_dir_name};
use od_contracts::name_order;
use od_fs::nofollow::DirUnder;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The most one file is read for a search.
pub const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// How far a file is looked into for a NUL byte (a binary).
const SNIFF_BYTES: usize = 8 * 1024;

/// Extensions of files that are never text: images, media, fonts,
/// archives, Office and PDF, databases and builds.
const BINARY_EXTENSIONS: [&str; 41] = [
    "png", "jpg", "jpeg", "gif", "webp", "avif", "ico", "bmp", "tif", "tiff", "heic", "psd", "mp4",
    "mov", "webm", "mkv", "avi", "mp3", "wav", "m4a", "ogg", "flac", "woff", "woff2", "ttf", "otf",
    "eot", "zip", "gz", "tgz", "tar", "7z", "pdf", "docx", "pptx", "xlsx", "sqlite", "db", "wasm",
    "dylib", "exe",
];

/// Whether `name` is a file a search reads at all, by its extension.
#[must_use]
pub fn is_searchable_name(name: &str) -> bool {
    let ext = extension_lower(name);
    !BINARY_EXTENSIONS.contains(&ext.as_str())
}

/// Whether `bytes` hold a NUL byte near their start (a binary file).
#[must_use]
pub fn looks_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(SNIFF_BYTES)].contains(&0)
}

/// What a search does with one file's text (its project path, its text):
/// what it found and how many hits that is, or `None`.
pub type ScanFile<'a, T> = dyn Fn(&str, &str) -> Option<(T, usize)> + Sync + 'a;

/// What [`scan_text_files`] found: each file's result, in path order, and
/// how many files it read as text.
#[derive(Debug)]
pub struct Scanned<T> {
    pub found: Vec<(String, T)>,
    pub files: usize,
}

/// Reads each text file of `root` (in path order, on up to `workers`
/// threads) and gives its project path (`/` separated) and text to `scan`,
/// which answers its result and how many hits it holds, or `None` for
/// none. Once the files read hold `stop_after` hits, no file further on is
/// started, so the results kept are those of every file up to some point:
/// the first `stop_after` hits in path order are all there. `cancel` stops
/// it before the next file.
///
/// # Errors
/// Only when the project folder itself cannot be listed (a missing one is
/// no file at all); a folder or file below it that cannot be read is
/// skipped.
pub fn scan_text_files<T: Send>(
    root: &ProjectRoot,
    cancel: &AtomicBool,
    workers: usize,
    stop_after: usize,
    scan: &ScanFile<'_, T>,
) -> Result<Scanned<T>> {
    let entries = match std::fs::read_dir(&root.dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Scanned {
                found: Vec::new(),
                files: 0,
            });
        }
        Err(err) => return Err(err.into()),
    };
    let mut units = Vec::new();
    list_dir(&root.dir, entries, "", &mut units);
    let next = AtomicUsize::new(0);
    let hits = AtomicUsize::new(0);
    let files = AtomicUsize::new(0);
    let work = || {
        let mut mine = Vec::new();
        // A unit is taken only while the hits so far are not enough; every
        // unit taken is read to its end, so those taken are a prefix.
        while !cancel.load(Ordering::Relaxed) && hits.load(Ordering::Relaxed) < stop_after {
            let u = next.fetch_add(1, Ordering::Relaxed);
            let Some(unit) = units.get(u) else { break };
            let Ok(Some(dir)) = DirUnder::open(&root.dir, Path::new(&unit.dir)) else {
                continue;
            };
            for (k, name) in unit.names.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let Some(text) = read_text(&dir, name) else {
                    continue;
                };
                files.fetch_add(1, Ordering::Relaxed);
                let rel = unit.path(name);
                if let Some((found, n)) = scan(&rel, &text) {
                    hits.fetch_add(n, Ordering::Relaxed);
                    mine.push(((u, k), rel, found));
                }
            }
        }
        mine
    };
    let mut found: Vec<((usize, usize), String, T)> = if workers <= 1 {
        work()
    } else {
        std::thread::scope(|s| {
            let running: Vec<_> = (0..workers).map(|_| s.spawn(work)).collect();
            running
                .into_iter()
                .flat_map(|w| w.join().unwrap_or_default())
                .collect()
        })
    };
    found.sort_by_key(|(at, _, _)| *at);
    Ok(Scanned {
        found: found.into_iter().map(|(_, rel, t)| (rel, t)).collect(),
        files: files.into_inner(),
    })
}

/// The most files one thread reads from a folder before another may take
/// the next ones (a folder is opened once for them).
const UNIT_FILES: usize = 64;

/// Files of one folder a thread reads in a row.
#[derive(Debug)]
struct Unit {
    /// The folder's project path (`""`: the project folder).
    dir: String,
    names: Vec<String>,
}

impl Unit {
    fn path(&self, name: &str) -> String {
        if self.dir.is_empty() {
            name.to_owned()
        } else {
            format!("{}/{name}", self.dir)
        }
    }
}

/// The files a search reads under `dir` (project path `rel_dir`), in path
/// order: what the file list lists, less what is never text or too large.
fn list_dir(root: &Path, entries: std::fs::ReadDir, rel_dir: &str, out: &mut Vec<Unit>) {
    let mut listed: Vec<(String, std::fs::FileType, Option<u64>)> = entries
        .filter_map(std::result::Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            // `DirEntry::file_type` does not follow a link: a link, a FIFO
            // or a socket has no length here, and is never listed.
            let file_type = entry.file_type().ok()?;
            let len = file_type
                .is_file()
                .then(|| entry.metadata().ok().map(|m| m.len()))
                .flatten();
            Some((name, file_type, len))
        })
        .filter(|(name, _, _)| !name.starts_with('.'))
        .collect();
    listed.sort_by(|a, b| name_order::by_name(&a.0, &b.0));
    for (name, file_type, len) in listed {
        let rel = if rel_dir.is_empty() {
            name.clone()
        } else {
            format!("{rel_dir}/{name}")
        };
        if file_type.is_dir() {
            // Listed by path: a folder swapped for a link after its type
            // was read lists names from elsewhere, but every read opens
            // each folder from the project's with `O_NOFOLLOW`.
            if !is_ignored_dir_name(&name)
                && let Ok(entries) = std::fs::read_dir(root.join(&rel))
            {
                list_dir(root, entries, &rel, out);
            }
            continue;
        }
        if !name.ends_with(".artifact.json")
            && is_searchable_name(&name)
            && len.is_some_and(|l| l <= MAX_SEARCH_FILE_BYTES)
        {
            // Files after a subfolder start a unit of their own: units
            // stay in path order.
            match out.last_mut() {
                Some(unit) if unit.dir == rel_dir && unit.names.len() < UNIT_FILES => {
                    unit.names.push(name);
                }
                _ => out.push(Unit {
                    dir: rel_dir.to_owned(),
                    names: vec![name],
                }),
            }
        }
    }
}

/// The text of file `name` of `dir`, or `None` for anything a search
/// skips.
fn read_text(dir: &DirUnder, name: &str) -> Option<String> {
    let read = dir.read_file(std::ffi::OsStr::new(name), MAX_SEARCH_FILE_BYTES);
    // Too large (grown since it was listed), no permission, a link, a
    // FIFO: skipped alike.
    let bytes = read.ok()??.bytes;
    if looks_binary(&bytes) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The files read, in order, on `workers` threads.
    fn scanned(root: &ProjectRoot, cancel: bool, workers: usize) -> (Vec<String>, usize) {
        let cancel = AtomicBool::new(cancel);
        let out =
            scan_text_files(root, &cancel, workers, usize::MAX, &|_, _| Some(((), 1))).unwrap();
        (out.found.into_iter().map(|(p, ())| p).collect(), out.files)
    }

    fn project(dir: &Path) -> ProjectRoot {
        ProjectRoot {
            dir: dir.to_path_buf(),
            imported: false,
        }
    }

    /// Links, FIFOs, files too large or unreadable and binaries are
    /// skipped, never followed, waited on or an error; the rest is read in
    /// path order.
    #[test]
    fn only_regular_text_files_inside_the_project_are_read() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        fs::create_dir_all(outside.join("dir")).unwrap();
        fs::write(outside.join("secret.html"), "lorem outside").unwrap();
        fs::write(outside.join("dir/inner.html"), "lorem outside").unwrap();
        let dir = tmp.path().join("p");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::create_dir_all(dir.join(".hidden")).unwrap();
        fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        fs::write(dir.join("index.html"), "<p>lorem</p>").unwrap();
        fs::write(dir.join("sub/b.css"), "/* lorem */").unwrap();
        fs::write(dir.join(".hidden/x.html"), "lorem").unwrap();
        fs::write(dir.join("node_modules/pkg/i.js"), "lorem").unwrap();
        fs::write(dir.join("index.html.artifact.json"), "{}").unwrap();
        fs::write(dir.join("photo.png"), "lorem").unwrap();
        fs::write(dir.join("nul.txt"), b"lorem\0ipsum").unwrap();
        fs::write(dir.join("latin1.txt"), b"caf\xe9 lorem").unwrap();
        let big = vec![b'a'; usize::try_from(MAX_SEARCH_FILE_BYTES).unwrap() + 1];
        fs::write(dir.join("big.txt"), big).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::os::unix::fs::symlink(outside.join("secret.html"), dir.join("link.html")).unwrap();
            std::os::unix::fs::symlink(outside.join("dir"), dir.join("linked")).unwrap();
            nix::unistd::mkfifo(&dir.join("pipe.html"), nix::sys::stat::Mode::S_IRWXU).unwrap();
            fs::write(dir.join("locked.txt"), "lorem").unwrap();
            fs::set_permissions(dir.join("locked.txt"), fs::Permissions::from_mode(0o000)).unwrap();
        }
        let mut want = vec!["index.html".to_owned(), "sub/b.css".to_owned()];
        // Root reads a 0000 file all the same.
        if cfg!(unix) && fs::read(dir.join("locked.txt")).is_ok() {
            want.insert(1, "locked.txt".to_owned());
        }
        for workers in [1, 3] {
            let (seen, files) = scanned(&project(&dir), false, workers);
            assert_eq!(seen, want, "{workers} workers");
            assert_eq!(files, want.len());
        }
    }

    /// The listing alone (the read checks again): a link, a FIFO, a linked
    /// folder or a file past the cap is never a unit's name.
    #[test]
    #[cfg(unix)]
    fn the_listing_takes_only_regular_files_under_the_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::create_dir_all(tmp.path().join("out")).unwrap();
        fs::write(tmp.path().join("out/o.html"), "x").unwrap();
        fs::write(dir.join("a.html"), "x").unwrap();
        fs::write(dir.join("sub/b.html"), "x").unwrap();
        let big = vec![b'a'; usize::try_from(MAX_SEARCH_FILE_BYTES).unwrap() + 1];
        fs::write(dir.join("big.txt"), big).unwrap();
        std::os::unix::fs::symlink(dir.join("a.html"), dir.join("l.html")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("out"), dir.join("linked")).unwrap();
        nix::unistd::mkfifo(&dir.join("pipe.html"), nix::sys::stat::Mode::S_IRWXU).unwrap();
        let mut units = Vec::new();
        list_dir(&dir, fs::read_dir(&dir).unwrap(), "", &mut units);
        let names: Vec<String> = units
            .iter()
            .flat_map(|u| u.names.iter().map(|n| u.path(n)))
            .collect();
        assert_eq!(names, ["a.html", "sub/b.html"]);
    }

    /// A file grown past the cap after the listing, or swapped for a FIFO
    /// or a link, is skipped by its read; so is a folder swapped for a link.
    #[test]
    fn a_read_skips_what_the_listing_did_not_see() {
        let tmp = tempfile::tempdir().unwrap();
        let big = vec![b'a'; usize::try_from(MAX_SEARCH_FILE_BYTES).unwrap() + 1];
        fs::write(tmp.path().join("grown.txt"), big).unwrap();
        fs::write(tmp.path().join("ok.txt"), "lorem").unwrap();
        let top = DirUnder::open(tmp.path(), Path::new("")).unwrap().unwrap();
        assert_eq!(read_text(&top, "grown.txt"), None);
        assert_eq!(read_text(&top, "ok.txt").as_deref(), Some("lorem"));
        #[cfg(unix)]
        {
            nix::unistd::mkfifo(&tmp.path().join("pipe.txt"), nix::sys::stat::Mode::S_IRWXU)
                .unwrap();
            assert_eq!(read_text(&top, "pipe.txt"), None);
            std::os::unix::fs::symlink(tmp.path().join("ok.txt"), tmp.path().join("l.txt"))
                .unwrap();
            assert_eq!(read_text(&top, "l.txt"), None);
            fs::create_dir(tmp.path().join("real")).unwrap();
            std::os::unix::fs::symlink(tmp.path().join("real"), tmp.path().join("ld")).unwrap();
            assert!(
                DirUnder::open(tmp.path(), Path::new("ld"))
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn a_search_cancelled_reads_no_more_files() {
        let tmp = tempfile::tempdir().unwrap();
        for n in 0..5 {
            fs::write(tmp.path().join(format!("{n}.html")), "lorem").unwrap();
        }
        let (seen, files) = scanned(&project(tmp.path()), true, 2);
        assert!(seen.is_empty());
        assert_eq!(files, 0);
        // Cancelled while it runs: no file after the one it was on.
        let cancel = AtomicBool::new(false);
        let out = scan_text_files(&project(tmp.path()), &cancel, 1, usize::MAX, &|path, _| {
            cancel.store(true, Ordering::Relaxed);
            Some((path.to_owned(), 1))
        })
        .unwrap();
        assert_eq!(out.files, 1);
    }

    /// Enough hits stop it; what it kept is every file up to a point, so
    /// the first hits in path order are all there, on any thread count.
    #[test]
    fn enough_hits_stop_it_with_every_file_before_kept() {
        let tmp = tempfile::tempdir().unwrap();
        for n in 0..400 {
            fs::write(tmp.path().join(format!("{n:03}.html")), "x").unwrap();
        }
        for workers in [1, 4] {
            let cancel = AtomicBool::new(false);
            let out = scan_text_files(&project(tmp.path()), &cancel, workers, 5, &|path, _| {
                Some((path.to_owned(), 1))
            })
            .unwrap();
            let names: Vec<String> = out.found.into_iter().map(|(p, _)| p).collect();
            assert!(
                names.len() >= 5 && names.len() < 400,
                "{workers}: {}",
                names.len()
            );
            let want: Vec<String> = (0..names.len()).map(|n| format!("{n:03}.html")).collect();
            assert_eq!(names, want, "{workers} workers");
        }
        assert_eq!(scanned(&project(&tmp.path().join("gone")), false, 2).1, 0);
    }

    /// #569: names in natural order, any case, as the Files tree lists
    /// them (`2` before `10`); a folder's files where its name falls, as
    /// the quick switcher's flat list.
    #[test]
    fn files_are_read_in_natural_order() {
        let tmp = tempfile::tempdir().unwrap();
        for n in [11, 3, 10, 1, 2] {
            fs::write(tmp.path().join(format!("trang-con-so-{n}-dai.html")), "x").unwrap();
        }
        for dir in ["p10", "p2"] {
            fs::create_dir(tmp.path().join(dir)).unwrap();
            fs::write(tmp.path().join(dir).join("a.html"), "x").unwrap();
        }
        fs::write(tmp.path().join("B.html"), "x").unwrap();
        fs::write(tmp.path().join("c.html"), "x").unwrap();
        let mut want = vec!["B.html".to_owned(), "c.html".to_owned()];
        want.extend(["p2/a.html", "p10/a.html"].map(str::to_owned));
        want.extend([1, 2, 3, 10, 11].map(|n| format!("trang-con-so-{n}-dai.html")));
        for workers in [1, 3] {
            assert_eq!(scanned(&project(tmp.path()), false, workers).0, want);
        }
    }
}
