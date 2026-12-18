//! `POST /api/import/claude-design`: a multipart `file` (a Claude Design
//! `.zip` export) becomes a new project, like the original's importer.
//!
//! Entries go through the store's path validation (no `..`, absolute or
//! reserved paths) and keep their names, so the pages' relative links
//! resolve; only hidden segments are renamed (`.git` becomes `_git`).
//! What macOS adds to a zip (`__MACOSX/`, `.DS_Store`, `._name`) is left
//! out, and one folder holding everything (Finder's `proj/`) is dropped.
//! Entries naming one file on a case-insensitive disk are refused. Stored
//! and deflate entries only, no encryption, at most
//! [`MAX_FILES`] files, [`MAX_FILE_BYTES`] each and [`MAX_TOTAL_BYTES`] in
//! all. The entry file is `index.html` at the root, else the first
//! root-level HTML file, else the first HTML file anywhere; an archive
//! without HTML is refused. The project is listed only once every file is
//! written; a failed import leaves no project behind.

use crate::error::{ApiErr, ApiJson, ApiResult};
use crate::state::AppState;
use axum::body::Bytes;
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use od_contracts::{CreateProjectRequest, ErrorCode, Project, ProjectKind, ProjectMetadata};
use od_store::paths::{sanitize_name, validate_project_path};
use od_store::{Store, StoreError};
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::io::{Cursor, Read};

pub const MAX_FILES: usize = 5000;
pub const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;
const MAX_FILE_MB: u64 = MAX_FILE_BYTES / (1024 * 1024);
const MAX_TOTAL_MB: u64 = MAX_TOTAL_BYTES / (1024 * 1024);
const CONVERSATION_TITLE: &str = "Imported Claude Design project";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportZipResponse {
    pub project: Project,
    pub conversation_id: String,
    pub entry_file: String,
    pub files: Vec<String>,
}

fn is_html(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".html") || lower.ends_with(".htm")
}

/// The page a project opens on (see the module docs).
#[must_use]
pub fn entry_file(paths: &[String]) -> Option<String> {
    let root = |p: &&String| !p.contains('/');
    paths
        .iter()
        .find(|p| root(p) && p.eq_ignore_ascii_case("index.html"))
        .or_else(|| paths.iter().filter(root).find(|p| is_html(p)))
        .or_else(|| paths.iter().find(|p| is_html(p)))
        .cloned()
}

/// What Finder ▸ Compress adds beside the files: resource forks under
/// `__MACOSX/` and as `._name`, and `.DS_Store`. Never part of a design.
fn is_mac_junk(name: &str) -> bool {
    name.split('/').any(|s| s == "__MACOSX")
        || name
            .rsplit('/')
            .next()
            .is_some_and(|last| last == ".DS_Store" || last.starts_with("._"))
}

/// A file in one of Contour's own folders (`.open-design/project.json`,
/// a page's `.file-versions/`): opening a folder writes them there, so a
/// Finder ZIP of it holds them (#514). Never part of a design, and a path
/// the store refuses: left out, before it counts toward any limit.
fn is_contours_own(name: &str) -> bool {
    name.split('/').any(od_store::paths::is_reserved_segment)
}

/// The entries without the one folder they all sit in (`proj/index.html`
/// becomes `index.html`), when they share one.
fn without_common_folder(entries: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
    let top = |name: &str| name.split_once('/').map(|(t, _)| t.to_owned());
    // A plain name only: `../x` stays as sent, for the path check to refuse.
    let Some(first) = entries
        .first()
        .and_then(|(n, _)| top(n))
        .filter(|t| !matches!(t.as_str(), "" | "." | ".."))
    else {
        return entries;
    };
    if !entries
        .iter()
        .all(|(n, _)| top(n).as_deref() == Some(first.as_str()))
    {
        return entries;
    }
    entries
        .into_iter()
        .map(|(n, d)| (n[first.len() + 1..].to_owned(), d))
        .collect()
}

/// Where entry `raw` is stored: its validated path, hidden segments renamed.
fn stored_path(raw: &str) -> Result<String, StoreError> {
    Ok(validate_project_path(raw)?
        .split('/')
        .map(|s| {
            if s.starts_with('.') {
                sanitize_name(s)
            } else {
                s.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("/"))
}

/// A refused archive: 400 with `code`, the English `message` for logs
/// and the CLI (the UI words it from the code and its params, #441).
fn refused(code: ErrorCode, message: impl Into<String>) -> ApiErr {
    ApiErr::new(StatusCode::BAD_REQUEST, code, message)
}

/// The archive cannot be read. The zip library's words stay in the log
/// and `message`; the user reads "not a ZIP, or damaged".
fn unreadable(what: &str, e: impl std::fmt::Display) -> ApiErr {
    refused(ErrorCode::NotAnArchive, format!("{what}: {e}"))
}

/// Reads every file entry, enforcing the limits.
///
/// # Errors
/// A coded refusal for a corrupt, encrypted, oversized or unsafe archive.
pub fn read_entries(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, ApiErr> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| unreadable("not a zip archive", e))?;
    let mut out = Vec::new();
    let mut total = 0u64;
    let too_large = |name: &str| {
        refused(
            ErrorCode::FileTooLarge,
            format!("{name} is larger than {MAX_FILE_MB} MB"),
        )
        .with("name", name)
        .with("maxMb", MAX_FILE_MB)
    };
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| unreadable("unreadable entry", e))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .name()
            .map_err(|e| unreadable("unreadable entry name", e))?
            .replace('\\', "/");
        if is_mac_junk(&name) || is_contours_own(&name) {
            continue;
        }
        if entry.encrypted() {
            return Err(refused(
                ErrorCode::ArchiveEncrypted,
                "encrypted archives are not supported",
            ));
        }
        if !matches!(
            entry.compression(),
            zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
        ) {
            return Err(refused(
                ErrorCode::ArchiveEntryRefused,
                format!("{name}: unsupported compression"),
            )
            .with("name", &name));
        }
        if name.starts_with('/') || name.contains('\0') || name.get(1..2) == Some(":") {
            return Err(refused(
                ErrorCode::ArchiveEntryRefused,
                format!("{name}: unsafe path"),
            )
            .with("name", name.replace('\0', "")));
        }
        if out.len() >= MAX_FILES {
            return Err(refused(
                ErrorCode::ArchiveTooManyFiles,
                format!("more than {MAX_FILES} files"),
            )
            .with("max", MAX_FILES));
        }
        if entry.size() > MAX_FILE_BYTES {
            return Err(too_large(&name));
        }
        let mut data = Vec::new();
        entry
            .by_ref()
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut data)
            .map_err(|e| unreadable(&name, e))?;
        let len = data.len() as u64;
        if len > MAX_FILE_BYTES {
            return Err(too_large(&name));
        }
        if entry.size() != 0 && entry.size() != len {
            return Err(unreadable(&name, "size does not match the archive"));
        }
        total += len;
        if total > MAX_TOTAL_BYTES {
            return Err(archive_too_large(MAX_TOTAL_MB));
        }
        out.push((name, data));
    }
    Ok(out)
}

/// The archive (its upload, or its files together) is over `max_mb`.
fn archive_too_large(max_mb: u64) -> ApiErr {
    refused(
        ErrorCode::ArchiveTooLarge,
        format!("the archive is larger than {max_mb} MB"),
    )
    .with("maxMb", max_mb)
}

/// An archive read and checked, ready to be written as a project.
pub struct Checked {
    file_name: String,
    entries: Vec<(String, Vec<u8>)>,
    paths: Vec<String>,
    entry: String,
}

/// Reads and checks the archive `file_name` holding `bytes`; writes
/// nothing.
///
/// # Errors
/// A coded refusal ([`ErrorCode::NotAnArchive`], …) for an unusable
/// archive, [`ErrorCode::InvalidFileName`] for an unsafe path.
pub fn check(file_name: &str, bytes: &[u8]) -> Result<Checked, ApiErr> {
    if !file_name.to_ascii_lowercase().ends_with(".zip") {
        return Err(refused(ErrorCode::NotAnArchive, "the file must be a .zip"));
    }
    let entries = without_common_folder(read_entries(bytes)?);
    let paths = entries
        .iter()
        .map(|(p, _)| stored_path(p).map_err(|e| ApiErr::from(e).with("name", p)))
        .collect::<Result<Vec<_>, _>>()?;
    let mut seen = HashMap::with_capacity(paths.len());
    for path in &paths {
        if let Some(first) = seen.insert(od_store::paths::name_key(path), path) {
            return Err(refused(
                ErrorCode::NamesCollide,
                format!("{first} and {path} name the same file"),
            )
            .with("a", first)
            .with("b", path));
        }
    }
    let entry = entry_file(&paths).ok_or_else(|| {
        refused(
            ErrorCode::NoHtmlEntry,
            "the archive has no HTML file to open",
        )
    })?;
    Ok(Checked {
        file_name: file_name.to_owned(),
        entries,
        paths,
        entry,
    })
}

/// Creates the project and writes the files of `checked`; deletes it
/// again on failure.
///
/// # Errors
/// A store error creating the project or writing a file; a name the disk
/// refuses as too long carries that entry's name (#514).
pub fn import(store: &Store, checked: Checked) -> Result<ImportZipResponse, ApiErr> {
    let Checked {
        file_name,
        entries,
        paths,
        entry,
    } = checked;
    let file_name = file_name.as_str();
    let stem = file_name[..file_name.len() - ".zip".len()].trim();
    let name = if stem.is_empty() {
        "Claude Design import"
    } else {
        stem
    };
    let mut extra = serde_json::Map::new();
    extra.insert("sourceFileName".to_owned(), json!(file_name));
    // No pending prompt: the Studio would send it as a first turn.
    let req = CreateProjectRequest {
        name: name.to_owned(),
        metadata: Some(ProjectMetadata {
            kind: Some(ProjectKind::Prototype),
            imported_from: Some("claude-design".to_owned()),
            entry_file: Some(entry.clone()),
            extra,
            ..ProjectMetadata::default()
        }),
        ..CreateProjectRequest::default()
    };
    // The entry being written, to name in a refusal of its name.
    let mut writing: Option<&str> = None;
    // Written off the list, no sync per file, and listed once whole
    // (`Store::create_project_staged`, #439).
    let staged = store.create_project_staged(req, |root, req| {
        let mut files = Vec::with_capacity(entries.len());
        let mut names = od_store::files::StagedNames::default();
        for (path, (raw, data)) in paths.iter().zip(&entries) {
            store.keep_going()?;
            writing = Some(raw);
            let file = od_store::files::create_file_exact_staged(root, &mut names, path, data)?;
            files.push(file.name);
        }
        writing = None;
        // The entry as written: `a/index.html` lands in `A/` when
        // `A/logo.png` came first, on every disk.
        let entry = paths
            .iter()
            .position(|p| *p == entry)
            .and_then(|i| files.get(i))
            .cloned()
            .unwrap_or(entry);
        if let Some(m) = req.metadata.as_mut() {
            m.entry_file = Some(entry.clone());
        }
        Ok((entry, files))
    });
    let (project, conversation_id, (entry, files)) = staged.map_err(|e| {
        let named = matches!(e, StoreError::NameTooLong)
            .then_some(writing)
            .flatten();
        let err = ApiErr::from(e);
        match named {
            Some(name) => err.with("name", name),
            None => err,
        }
    })?;
    if let Err(e) = store.update_conversation(
        &project.id,
        &conversation_id,
        od_contracts::UpdateConversationRequest {
            title: Some(CONVERSATION_TITLE.to_owned()),
            session_mode: None,
        },
    ) {
        // The app's own half-made project: for good, never the trash.
        if let Err(cleanup) = store.delete_project_permanently(&project.id) {
            tracing::warn!(error = %cleanup, "removing a failed ZIP import");
        }
        return Err(e.into());
    }
    Ok(ImportZipResponse {
        project,
        conversation_id,
        entry_file: entry,
        files,
    })
}

/// An upload that could not be read; past the body limit, the archive is
/// too large (worded by the UI, #441).
fn upload_refused(e: &axum::extract::multipart::MultipartError) -> ApiErr {
    let err = ApiErr::multipart(e);
    if err.code == ErrorCode::FileTooLarge {
        ApiErr {
            status: err.status,
            ..archive_too_large(crate::MAX_BODY_MB)
        }
    } else {
        err
    }
}

pub async fn import_route(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> ApiResult<ApiJson<ImportZipResponse>> {
    let mut upload: Option<(String, Bytes)> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| upload_refused(&e))?
    {
        if field.name() == Some("file") {
            let name = field.file_name().unwrap_or("import.zip").to_owned();
            let bytes = field.bytes().await.map_err(|e| upload_refused(&e))?;
            upload = Some((name, bytes));
        }
    }
    let (name, bytes) = upload.ok_or_else(|| ApiErr::bad_request("no file in the upload"))?;
    let checked = crate::spawn::spawn_blocking_in_span(move || check(&name, &bytes))
        .await
        .map_err(|e| ApiErr::internal(format!("worker failed: {e}")))??;
    let res = state.blocking(move |s| Ok(import(s, checked))).await??;
    tracing::info!(project = %res.project.id, files = res.files.len(), "imported a Claude Design zip");
    Ok(ApiJson(res))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_prefers_root_index_then_root_html_then_any() {
        let p = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            entry_file(&p(&["a/index.html", "Index.HTML", "b.html"])).as_deref(),
            Some("Index.HTML")
        );
        assert_eq!(
            entry_file(&p(&["a/index.html", "style.css", "page.htm"])).as_deref(),
            Some("page.htm")
        );
        assert_eq!(
            entry_file(&p(&["x.css", "deep/a.html"])).as_deref(),
            Some("deep/a.html")
        );
        assert_eq!(entry_file(&p(&["x.css"])), None);
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        zip_with(entries, zip::write::SimpleFileOptions::default())
    }

    fn zip_with(entries: &[(&str, &[u8])], options: zip::write::SimpleFileOptions) -> Vec<u8> {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn param(e: &ApiErr, key: &str) -> String {
        e.params.get(key).cloned().unwrap_or_default()
    }

    /// #441: every refusal of an archive has its code and the values the
    /// UI words it with; none carries the zip library's words in `params`.
    #[test]
    fn each_refused_archive_has_its_code_and_values() {
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let big = vec![b'x'; usize::try_from(MAX_FILE_BYTES).unwrap() + 1];
        let e = read_entries(&zip_with(&[("big.png", &big)], stored)).unwrap_err();
        assert_eq!(e.code, ErrorCode::FileTooLarge);
        assert_eq!(
            (param(&e, "name"), param(&e, "maxMb")),
            ("big.png".into(), "25".into())
        );

        let part = vec![b'x'; 21 * 1024 * 1024];
        let five: Vec<(String, &[u8])> = (0..5)
            .map(|i| (format!("p{i}.png"), part.as_slice()))
            .collect();
        let five: Vec<(&str, &[u8])> = five.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        let e = read_entries(&zip_with(&five, stored)).unwrap_err();
        assert_eq!(e.code, ErrorCode::ArchiveTooLarge);
        assert_eq!(param(&e, "maxMb"), "100");

        let e = read_entries(b"PK\x03\x04 broken").unwrap_err();
        assert_eq!(e.code, ErrorCode::NotAnArchive);
        assert!(e.params.is_empty(), "{:?}", e.params);

        let e = read_entries(&zip_with(&[("C:/x.html", b"x")], stored)).unwrap_err();
        assert_eq!(e.code, ErrorCode::ArchiveEntryRefused);
        assert_eq!(param(&e, "name"), "C:/x.html");

        let e = check("notes.txt", &zip_with(&[("a.html", b"x")], stored))
            .err()
            .unwrap();
        assert_eq!(e.code, ErrorCode::NotAnArchive);
        let e = check("x.zip", &zip_with(&[("a.css", b"x")], stored))
            .err()
            .unwrap();
        assert_eq!(e.code, ErrorCode::NoHtmlEntry);
    }

    fn names(entries: &[(String, Vec<u8>)]) -> Vec<&str> {
        entries.iter().map(|(n, _)| n.as_str()).collect()
    }

    /// A zip made by Finder ▸ Compress (#443): its resource forks and
    /// `.DS_Store` are no files of the design, and its one folder goes.
    #[test]
    fn a_finder_zip_imports_only_the_design() {
        let bytes = zip_of(&[
            ("proj/index.html", b"<p>hi</p>"),
            ("proj/.DS_Store", b"junk"),
            ("proj/img/._logo.png", b"fork"),
            ("proj/img/logo.png", b"png"),
            ("__MACOSX/proj/._index.html", b"fork"),
            ("__MACOSX/._proj", b"fork"),
        ]);
        let entries = without_common_folder(read_entries(&bytes).unwrap());
        assert_eq!(names(&entries), ["index.html", "img/logo.png"]);
    }

    /// #514: a Finder ZIP of a folder opened in Contour holds its
    /// `.open-design/` and page histories; they are left out, in any case,
    /// resource forks of them too, and the design imports.
    #[test]
    fn a_finder_zip_of_a_folder_opened_in_contour_imports_the_design() {
        let bytes = zip_of(&[
            ("site/index.html", b"<p>hi</p>"),
            ("site/.open-design/project.json", b"{}"),
            ("site/style.css", b"p{}"),
            ("site/.file-versions/ab12/manifest.json", b"{}"),
            ("site/.file-versions/ab12/1.html", b"<p>old</p>"),
            ("site/.OPEN-DESIGN/x.json", b"{}"),
            ("__MACOSX/site/.open-design/._project.json", b"fork"),
        ]);
        let checked = check("site.zip", &bytes).unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(checked.paths, ["index.html", "style.css"]);
        assert_eq!(checked.entry, "index.html");
    }

    /// A page's old version is never the page a project opens on, and a
    /// ZIP of nothing but Contour's own folder has no page.
    #[test]
    fn contours_own_files_are_never_the_entry() {
        let bytes = zip_of(&[
            ("site/.file-versions/ab12/1.html", b"<p>old</p>"),
            ("site/css/a.css", b"p{}"),
        ]);
        assert_eq!(
            check("site.zip", &bytes).err().unwrap().code,
            ErrorCode::NoHtmlEntry
        );
        let bytes = zip_of(&[(".open-design/index.html", b"<p>x</p>")]);
        assert_eq!(
            check("od.zip", &bytes).err().unwrap().code,
            ErrorCode::NoHtmlEntry
        );
    }

    /// Contour's own files are left out before the limits count: a design
    /// of `MAX_FILES` files with its history beside it still imports.
    #[test]
    fn contours_own_files_count_toward_no_limit() {
        let names: Vec<String> = (0..MAX_FILES)
            .map(|i| format!("f{i}.css"))
            .chain((0..3).map(|i| format!(".file-versions/h{i}/1.html")))
            .collect();
        let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
        let read = read_entries(&zip_of(&entries)).unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(read.len(), MAX_FILES);
    }

    /// Only the exact names are Contour's: `open-design/` or a
    /// `.open-designs` of the user's stays.
    #[test]
    fn only_contours_own_folders_are_left_out() {
        for own in [
            ".open-design/project.json",
            "a/.open-design/x",
            "a/.Open-Design/x",
            "a/.file-versions/h/1.html",
        ] {
            assert!(is_contours_own(own), "{own}");
        }
        for segment in od_store::paths::RESERVED_SEGMENTS {
            let own = format!("site/{}/x", segment.to_uppercase());
            assert!(is_contours_own(&own), "{own}");
        }
        for kept in [
            "open-design/x",
            "a/.open-designs/x",
            "a/x.open-design",
            ".open-design.html",
            "a/file-versions/x",
        ] {
            assert!(!is_contours_own(kept), "{kept}");
        }
    }

    /// `../escape.html` alone is no folder to drop: it stays, and is refused.
    #[test]
    fn a_path_out_of_the_project_is_never_made_plain() {
        for name in ["../escape.html", "./x/../../escape.html", "/abs.html"] {
            let bytes = zip_of(&[(name, b"x")]);
            let entries = read_entries(&bytes).map(without_common_folder);
            assert!(
                entries.is_err()
                    || entries
                        .as_deref()
                        .is_ok_and(|e| stored_path(&e[0].0).is_err()),
                "{name}"
            );
        }
    }

    #[test]
    fn files_in_several_folders_keep_their_folders() {
        let bytes = zip_of(&[("a/index.html", b"x"), ("b/style.css", b"x")]);
        let entries = without_common_folder(read_entries(&bytes).unwrap());
        assert_eq!(names(&entries), ["a/index.html", "b/style.css"]);
        let bytes = zip_of(&[("index.html", b"x"), ("a/style.css", b"x")]);
        let entries = without_common_folder(read_entries(&bytes).unwrap());
        assert_eq!(names(&entries), ["index.html", "a/style.css"]);
    }

    /// Only those exact names are junk: a `_DS_Store` or a `MACOSX` folder
    /// of the user's stays.
    #[test]
    fn only_macs_own_names_are_left_out() {
        for junk in ["__MACOSX/x", "a/__MACOSX/b", ".DS_Store", "a/._b", "._b"] {
            assert!(is_mac_junk(junk), "{junk}");
        }
        for kept in [
            "MACOSX/x",
            "a/_DS_Store",
            "a/b._c",
            "a/.gitkeep",
            "__MACOSX.html",
        ] {
            assert!(!is_mac_junk(kept), "{kept}");
        }
    }

    /// #441: an upload past the body limit is the archive too large, with
    /// the body limit and the 413 kept; any other unreadable upload stays
    /// the plain 400.
    #[tokio::test]
    async fn an_upload_past_the_body_limit_is_an_archive_too_large() {
        let e = upload_refused(&crate::error::multipart_error(true).await);
        assert_eq!(
            (e.status, e.code),
            (
                axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                ErrorCode::ArchiveTooLarge
            )
        );
        assert_eq!(param(&e, "maxMb"), crate::MAX_BODY_MB.to_string());
        let e = upload_refused(&crate::error::multipart_error(false).await);
        assert_eq!(
            (e.status, e.code),
            (axum::http::StatusCode::BAD_REQUEST, ErrorCode::BadRequest)
        );
    }
}
