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

use crate::cas::tag_of;
use od_export::hyperframes::Composition;
use od_render_cdp::ffmpeg::AudioTrack;
use od_store::ProjectRoot;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What one MP4 in the project was rendered from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    /// [`render_key`] of the render that wrote it; `None` when what it
    /// mixed is not known for sure (a track changed during the render):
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
/// `html_sha` is the sha256 of the bundled page the renderer loads (all
/// scripts, styles and images inlined); `audio` is [`audio_digest`].
pub(crate) fn render_key(html_sha: &str, fps: u32, comp: &Composition, audio: &str) -> String {
    let duration = comp
        .duration_ms
        .map_or_else(|| "measured".to_owned(), |ms| ms.to_string());
    tag_of(
        format!(
            "od-mp4-render v1\nhtml {html_sha}\nfps {fps}\nsize {}x{}\nduration {duration}\naudio {audio}\n",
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

#[cfg(test)]
mod tests {
    use super::{Record, audio_digest, forget, note, render_key, rendered_from, reusable};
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
