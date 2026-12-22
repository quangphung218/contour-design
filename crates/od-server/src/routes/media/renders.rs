//! The MP4s rendered into a project and what each was rendered from, so an
//! MP4 export can hand over the film already there instead of capturing it
//! again (PO 28/11: 19.5 s for a film that sat in the project unchanged).
//!
//! A film is reused only when this is certain: its record's key is the key
//! of what would be rendered now (the bundled page byte for byte, fps, size,
//! length, every audio track's settings and bytes), and the MP4 on disk is
//! still the one written (its sha256). Anything else renders.
//!
//! The records live in the data folder (`media-renders/<project>.json`),
//! never in the project: an imported folder takes no hidden files. Losing
//! the file only costs a render.
//!
//! A film downloaded (not saved into the project) is kept too, in
//! `mp4-cache/` of the data folder, by its key and this app's version: an
//! export of the same source again hands it over (perf 01/12: 22.5 s → a
//! file read). The key holds every asset the film uses: the renderer loads
//! nothing but the bundled page and what its scripts ask of the project
//! (`od-render-cdp` `gate`), and a film that asked for such a file gets no
//! key (`Scratch::is_whole`), so it is rendered each time. The folder is kept under [`FILM_CACHE_BYTES`], the film used
//! longest ago going first; films of a deleted project stay until then.

use crate::cas::tag_of;
use od_export::hyperframes::Composition;
use od_render_cdp::ffmpeg::AudioTrack;
use od_store::ProjectRoot;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// What one MP4 in the project was rendered from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    /// [`render_key`] of the render that wrote it; `None` when what it
    /// shows or mixes is not known for sure (a script loaded project files,
    /// a track changed during the render):
    /// still a film of `source`, never handed over.
    #[serde(default)]
    pub key: Option<String>,
    /// sha256 of the MP4 written.
    pub mp4: String,
    /// The composition (`…/index.html`) it was rendered from.
    pub source: String,
}

/// One project's records, by the MP4's project path.
type Book = BTreeMap<String, Record>;

/// Holds the read-modify-write of a book: two renders of one project end
/// at once (one daemon per data folder: `daemon.lock`).
static BOOK_LOCK: Mutex<()> = Mutex::new(());

/// The key of a render: what decides every frame and sample of the film.
/// `v2`: films of `v1` lack the pictures their scripts load (#661).
/// `html_sha` is the sha256 of the bundled page the renderer loads (all
/// scripts, styles and images inlined); `audio` is [`audio_digest`].
pub(crate) fn render_key(html_sha: &str, fps: u32, comp: &Composition, audio: &str) -> String {
    let duration = comp
        .duration_ms
        .map_or_else(|| "measured".to_owned(), |ms| ms.to_string());
    tag_of(
        format!(
            "od-mp4-render v2\nhtml {html_sha}\nfps {fps}\nsize {}x{}\nduration {duration}\naudio {audio}\n",
            comp.width, comp.height
        )
        .as_bytes(),
    )
}

/// The audio tracks a render mixes, with each file's bytes.
///
/// # Errors
/// A track that cannot be read (then nothing is reused or recorded).
pub(crate) fn audio_digest(tracks: &[AudioTrack]) -> io::Result<String> {
    let mut text = String::new();
    for t in tracks {
        let bytes = std::fs::read(&t.path)?;
        text.push_str(&format!(
            "{} {} {} {:?} {} {}\n",
            t.path.display(),
            t.format,
            t.start,
            t.duration,
            t.volume,
            tag_of(&bytes)
        ));
    }
    Ok(tag_of(text.as_bytes()))
}

/// A project id safe as a file name; `None` for anything else.
fn book_path(data_root: &Path, project: &str) -> Option<PathBuf> {
    let safe = !project.is_empty()
        && project
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    safe.then(|| {
        data_root
            .join("media-renders")
            .join(format!("{project}.json"))
    })
}

fn read_book(path: &Path) -> Book {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Records that `mp4` (a project path) now holds a render described by
/// `record`; `None` drops what was recorded for it (written by other means).
///
/// # Errors
/// The book could not be written.
pub(crate) fn note(
    data_root: &Path,
    project: &str,
    mp4: &str,
    record: Option<Record>,
) -> io::Result<()> {
    let Some(path) = book_path(data_root, project) else {
        return Ok(());
    };
    let _held = BOOK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut book = read_book(&path);
    match record {
        Some(r) => book.insert(mp4.to_owned(), r),
        None => book.remove(mp4),
    };
    let dir = path.parent().unwrap_or(data_root);
    std::fs::create_dir_all(dir)?;
    // A new temp file renamed over the book: a daemon stopped halfway
    // leaves the old book or the new one, never half of one.
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::fs::write(tmp.path(), serde_json::to_vec_pretty(&book)?)?;
    tmp.persist(&path).map_err(|e| e.error)?;
    Ok(())
}

/// The composition `mp4` was rendered from, while the file there is still
/// the film recorded (its sha256): an upload or a copy put at that path
/// since is not that film.
pub(crate) fn rendered_from(
    data_root: &Path,
    root: &ProjectRoot,
    project: &str,
    mp4: &str,
) -> Option<String> {
    let path = book_path(data_root, project)?;
    let record = read_book(&path).remove(mp4)?;
    let (_, bytes) = od_store::files::read_file(root, mp4).ok()?;
    (tag_of(&bytes) == record.mp4).then_some(record.source)
}

/// Drops a project's records (the project was deleted).
///
/// # Errors
/// The book could not be removed.
pub(crate) fn forget(data_root: &Path, project: &str) -> io::Result<()> {
    let Some(path) = book_path(data_root, project) else {
        return Ok(());
    };
    let _held = BOOK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// An MP4 of the project rendered with `key` and unchanged since: its path
/// and bytes (the bytes hashed are the bytes handed over).
pub(crate) fn reusable(
    data_root: &Path,
    root: &ProjectRoot,
    project: &str,
    key: &str,
) -> Option<(String, Vec<u8>)> {
    let path = book_path(data_root, project)?;
    read_book(&path)
        .into_iter()
        .filter(|(_, r)| r.key.as_deref() == Some(key))
        .find_map(|(mp4, r)| {
            let (_, bytes) = od_store::files::read_file(root, &mp4).ok()?;
            (tag_of(&bytes) == r.mp4).then_some((mp4, bytes))
        })
}

/// The most the downloaded films kept take on disk (`mp4-cache/`).
pub(crate) const FILM_CACHE_BYTES: u64 = 1 << 30;

/// Holds a write and the clean-up after it, and a read and its touch, apart.
static FILM_CACHE_LOCK: Mutex<()> = Mutex::new(());

/// A temp file a write cut short left is removed once this old.
const FILM_TEMP_AGE: Duration = Duration::from_secs(3600);

/// Where the film rendered with `key` is kept: named by the key and this
/// app's version (a new version may capture or encode otherwise). The key
/// stays version-free: the films recorded in a project outlive an update.
/// `None` for a key that is no sha256.
fn film_cache_path(data_root: &Path, key: &str) -> Option<PathBuf> {
    let sha = key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit());
    sha.then(|| {
        let name = tag_of(format!("{key}\napp {}\n", env!("CARGO_PKG_VERSION")).as_bytes());
        data_root.join("mp4-cache").join(format!("{name}.mp4"))
    })
}

/// An MP4 starts with its `ftyp` box; an empty or cut file does not.
fn looks_like_mp4(bytes: &[u8]) -> bool {
    bytes.get(4..8) == Some(b"ftyp".as_slice())
}

/// The film downloaded before with `key`, made the newest used. A file
/// that is no MP4 (cut short) is removed and renders again.
pub(crate) fn cached_film(data_root: &Path, key: &str) -> Option<Vec<u8>> {
    let path = film_cache_path(data_root, key)?;
    let _held = FILM_CACHE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let bytes = std::fs::read(&path).ok()?;
    if !looks_like_mp4(&bytes) {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    // Write access: Windows refuses to set the time on a read-only handle.
    let touched = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .and_then(|f| f.set_modified(SystemTime::now()));
    if let Err(e) = touched {
        tracing::warn!(error = %e, "could not mark the cached film as used");
    }
    Some(bytes)
}

/// Keeps `bytes`, the film rendered with `key`, then removes the films
/// used longest ago until the folder holds at most `cap` bytes. A film
/// larger than `cap` is not kept (it would push out every other).
///
/// # Errors
/// The film could not be written.
pub(crate) fn keep_film(data_root: &Path, key: &str, bytes: &[u8], cap: u64) -> io::Result<()> {
    let Some(path) = film_cache_path(data_root, key) else {
        return Ok(());
    };
    if u64::try_from(bytes.len()).map_or(true, |n| n > cap) {
        return Ok(());
    }
    let dir = path.parent().unwrap_or(data_root);
    let _held = FILM_CACHE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::fs::create_dir_all(dir)?;
    // Written whole and synced before the rename: a stop halfway leaves
    // no film, never part of one.
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.as_file_mut().write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(&path).map_err(|e| e.error)?;
    evict_films(dir, cap, SystemTime::now());
    Ok(())
}

/// Removes the films used longest ago (oldest modified) until the `*.mp4`
/// in `dir` take at most `cap` bytes, and temp files a write cut short left
/// over an hour ago. A file that cannot be removed (open on Windows) is
/// passed over.
fn evict_films(dir: &Path, cap: u64, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut films = Vec::new();
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if name.ends_with(".mp4") {
            films.push((modified, meta.len(), entry.path()));
        } else if name.starts_with(".tmp")
            && now.duration_since(modified).unwrap_or_default() > FILM_TEMP_AGE
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let mut total: u64 = films.iter().map(|(_, len, _)| len).sum();
    films.sort_by_key(|f| f.0);
    for (_, len, path) in films {
        if total <= cap {
            break;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => total -= len,
            Err(e) => tracing::warn!(error = %e, "could not remove a cached film"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FILM_TEMP_AGE, Record, audio_digest, cached_film, evict_films, film_cache_path, forget,
        keep_film, note, render_key, rendered_from, reusable,
    };
    use std::time::{Duration, SystemTime};

    /// An MP4-looking film of `len` bytes.
    fn film(len: usize, fill: u8) -> Vec<u8> {
        let mut b = vec![fill; len.max(8)];
        b[4..8].copy_from_slice(b"ftyp");
        b
    }

    fn key(n: u8) -> String {
        crate::cas::tag_of(&[n])
    }

    fn set_time(path: &std::path::Path, secs_ago: u64) {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(secs_ago))
            .unwrap();
    }

    #[test]
    fn a_film_kept_is_handed_back_for_its_key_only() {
        let data = tempfile::tempdir().unwrap();
        keep_film(data.path(), &key(1), &film(100, 1), 1000).unwrap();
        assert_eq!(cached_film(data.path(), &key(1)), Some(film(100, 1)));
        assert_eq!(cached_film(data.path(), &key(2)), None, "another key");
        // A key that is no sha256 names no file.
        assert!(film_cache_path(data.path(), "../x").is_none());
        keep_film(data.path(), "../x", &film(100, 1), 1000).unwrap();
        assert!(cached_film(data.path(), "../x").is_none());
    }

    #[test]
    fn the_cache_file_follows_the_app_version_not_the_key() {
        let data = tempfile::tempdir().unwrap();
        let path = film_cache_path(data.path(), &key(1)).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        assert_ne!(name, format!("{}.mp4", key(1)), "named with the version");
        let expected = crate::cas::tag_of(
            format!("{}\napp {}\n", key(1), env!("CARGO_PKG_VERSION")).as_bytes(),
        );
        assert_eq!(name, format!("{expected}.mp4"));
    }

    #[test]
    fn a_cut_or_empty_cached_film_renders_again() {
        let data = tempfile::tempdir().unwrap();
        keep_film(data.path(), &key(1), &film(100, 1), 1000).unwrap();
        let path = film_cache_path(data.path(), &key(1)).unwrap();
        for cut in [&b""[..], &b"\0\0\0\x20ft"[..]] {
            std::fs::write(&path, cut).unwrap();
            assert_eq!(cached_film(data.path(), &key(1)), None);
            assert!(!path.exists(), "removed");
        }
    }

    #[test]
    fn past_the_cap_the_film_used_longest_ago_goes_first() {
        let data = tempfile::tempdir().unwrap();
        let cap = 300;
        for n in 1..=3 {
            keep_film(data.path(), &key(n), &film(100, n), cap).unwrap();
        }
        let path = |n| film_cache_path(data.path(), &key(n)).unwrap();
        // 1 written first, 3 last; then 1 used again: 2 is the oldest used.
        set_time(&path(1), 30);
        set_time(&path(2), 20);
        set_time(&path(3), 10);
        assert!(cached_film(data.path(), &key(1)).is_some());
        keep_film(data.path(), &key(4), &film(100, 4), cap).unwrap();
        assert!(!path(2).exists(), "the film used longest ago goes");
        for n in [1, 3, 4] {
            assert!(path(n).exists(), "film {n} stays");
        }
        // Two over: the two oldest go, the newest stays.
        set_time(&path(1), 30);
        set_time(&path(3), 20);
        set_time(&path(4), 10);
        keep_film(data.path(), &key(5), &film(200, 5), cap).unwrap();
        assert!(!path(1).exists() && !path(3).exists());
        assert!(path(4).exists() && path(5).exists());
    }

    #[test]
    fn a_film_larger_than_the_cap_is_not_kept_and_pushes_nothing_out() {
        let data = tempfile::tempdir().unwrap();
        keep_film(data.path(), &key(1), &film(100, 1), 300).unwrap();
        keep_film(data.path(), &key(2), &film(400, 2), 300).unwrap();
        assert!(cached_film(data.path(), &key(1)).is_some());
        assert!(cached_film(data.path(), &key(2)).is_none());
        assert!(!film_cache_path(data.path(), &key(2)).unwrap().exists());
    }

    #[test]
    fn eviction_removes_old_temp_files_and_keeps_other_files() {
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join("mp4-cache");
        std::fs::create_dir_all(&dir).unwrap();
        let old_tmp = dir.join(".tmpOLD");
        let new_tmp = dir.join(".tmpNEW");
        let other = dir.join("notes.txt");
        for p in [&old_tmp, &new_tmp, &other] {
            std::fs::write(p, b"x").unwrap();
        }
        set_time(&old_tmp, FILM_TEMP_AGE.as_secs() + 60);
        evict_films(&dir, 0, SystemTime::now());
        assert!(!old_tmp.exists(), "a temp file left an hour ago goes");
        assert!(new_tmp.exists(), "a write going on now keeps its temp file");
        assert!(other.exists());
    }

    #[test]
    fn the_render_key_holds_no_app_version() {
        // The films recorded in a project are handed over after an update.
        assert_eq!(
            render_key("aa", 30, &comp(), "none"),
            "a3269a16d1fe4c310f5ba1fd4b2b9b1e92709f4acb7550f90ea407a52c26ae29"
        );
    }
    use od_export::hyperframes::Composition;
    use od_render_cdp::ffmpeg::AudioTrack;
    use od_store::ProjectRoot;

    fn comp() -> Composition {
        Composition {
            id: "film".into(),
            width: 1920,
            height: 1080,
            fps: 30,
            duration_ms: Some(6000),
        }
    }

    #[test]
    fn the_key_changes_with_anything_that_changes_the_film() {
        let base = render_key("aa", 30, &comp(), "none");
        assert_eq!(base, render_key("aa", 30, &comp(), "none"));
        assert_ne!(base, render_key("ab", 30, &comp(), "none"), "page");
        assert_ne!(base, render_key("aa", 24, &comp(), "none"), "fps");
        let mut wide = comp();
        wide.width = 1280;
        assert_ne!(base, render_key("aa", 30, &wide, "none"), "size");
        let mut longer = comp();
        longer.duration_ms = Some(7000);
        assert_ne!(base, render_key("aa", 30, &longer, "none"), "length");
        let mut measured = comp();
        measured.duration_ms = None;
        assert_ne!(
            base,
            render_key("aa", 30, &measured, "none"),
            "measured length"
        );
        assert_ne!(base, render_key("aa", 30, &comp(), "other"), "audio");
    }

    #[test]
    fn the_audio_digest_follows_the_bytes_and_settings_of_each_track() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp3");
        std::fs::write(&path, b"one").unwrap();
        let track = |volume| AudioTrack {
            path: path.clone(),
            format: "mp3",
            start: 0.0,
            duration: None,
            volume,
        };
        let first = audio_digest(&[track(1.0)]).unwrap();
        assert_eq!(first, audio_digest(&[track(1.0)]).unwrap());
        assert_ne!(first, audio_digest(&[track(0.5)]).unwrap(), "volume");
        assert_ne!(first, audio_digest(&[]).unwrap(), "no track");
        std::fs::write(&path, b"two").unwrap();
        assert_ne!(first, audio_digest(&[track(1.0)]).unwrap(), "bytes");
        std::fs::remove_file(&path).unwrap();
        assert!(
            audio_digest(&[track(1.0)]).is_err(),
            "a missing track is no key"
        );
    }

    #[test]
    fn a_film_is_reused_only_while_it_is_the_one_written() {
        let data = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = ProjectRoot {
            dir: project.path().to_path_buf(),
            imported: false,
        };
        std::fs::write(project.path().join("film.mp4"), b"film bytes").unwrap();
        let record = Record {
            key: Some("k1".into()),
            mp4: crate::cas::tag_of(b"film bytes"),
            source: "motion-source/film/index.html".into(),
        };
        note(data.path(), "p1", "film.mp4", Some(record)).unwrap();
        assert_eq!(
            rendered_from(data.path(), &root, "p1", "film.mp4").as_deref(),
            Some("motion-source/film/index.html")
        );
        let (path, bytes) = reusable(data.path(), &root, "p1", "k1").unwrap();
        assert_eq!(
            (path.as_str(), bytes.as_slice()),
            ("film.mp4", &b"film bytes"[..])
        );
        // Another key (the source changed): render.
        assert!(reusable(data.path(), &root, "p1", "k2").is_none());
        // Another project's book is its own.
        assert!(reusable(data.path(), &root, "p2", "k1").is_none());
        // The MP4 replaced by other means (an upload, a restore): render.
        std::fs::write(project.path().join("film.mp4"), b"other bytes").unwrap();
        assert!(reusable(data.path(), &root, "p1", "k1").is_none());
        // ...and is no film of that source any more.
        assert!(rendered_from(data.path(), &root, "p1", "film.mp4").is_none());
        // Gone: render.
        std::fs::remove_file(project.path().join("film.mp4")).unwrap();
        assert!(reusable(data.path(), &root, "p1", "k1").is_none());
        // Rendered with a sound not known for sure: a film of its source,
        // never handed over.
        std::fs::write(project.path().join("film.mp4"), b"film bytes").unwrap();
        let unsure = Record {
            key: None,
            mp4: crate::cas::tag_of(b"film bytes"),
            source: "motion-source/film/index.html".into(),
        };
        note(data.path(), "p1", "film.mp4", Some(unsure)).unwrap();
        assert!(rendered_from(data.path(), &root, "p1", "film.mp4").is_some());
        assert!(reusable(data.path(), &root, "p1", "k1").is_none());
        // Dropped: nothing left.
        std::fs::write(project.path().join("film.mp4"), b"film bytes").unwrap();
        note(data.path(), "p1", "film.mp4", None).unwrap();
        assert!(rendered_from(data.path(), &root, "p1", "film.mp4").is_none());
    }

    #[test]
    fn a_deleted_projects_records_go() {
        let data = tempfile::tempdir().unwrap();
        let record = Record {
            key: Some("k".into()),
            mp4: "m".into(),
            source: "s".into(),
        };
        note(data.path(), "p1", "film.mp4", Some(record.clone())).unwrap();
        note(data.path(), "p2", "film.mp4", Some(record)).unwrap();
        let book = |p: &str| data.path().join("media-renders").join(format!("{p}.json"));
        assert!(book("p1").exists());
        forget(data.path(), "p1").unwrap();
        assert!(!book("p1").exists());
        assert!(book("p2").exists(), "another project's records stay");
        forget(data.path(), "p1").unwrap();
        forget(data.path(), "../p2").unwrap();
        assert!(book("p2").exists());
    }

    #[test]
    fn a_project_id_that_is_no_file_name_keeps_no_book() {
        let data = tempfile::tempdir().unwrap();
        let record = Record {
            key: Some("k".into()),
            mp4: "m".into(),
            source: "s".into(),
        };
        note(data.path(), "../x", "film.mp4", Some(record)).unwrap();
        assert!(!data.path().join("x.json").exists());
        assert!(!data.path().join("media-renders").exists());
    }
}
