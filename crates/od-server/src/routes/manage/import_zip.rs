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
use od_contracts::{CreateProjectRequest, Project, ProjectKind, ProjectMetadata};
use od_store::paths::{sanitize_name, validate_project_path};
use od_store::{Store, StoreError};
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::io::{Cursor, Read};

pub const MAX_FILES: usize = 5000;
pub const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;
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

/// Reads every file entry, enforcing the limits.
///
/// # Errors
/// A readable message for a corrupt, encrypted, oversized or unsafe archive.
pub fn read_entries(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not a zip archive: {e}"))?;
    let mut out = Vec::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("unreadable entry: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .name()
            .map_err(|e| format!("unreadable entry name: {e}"))?
            .replace('\\', "/");
        if is_mac_junk(&name) {
            continue;
        }
        if entry.encrypted() {
            return Err("encrypted archives are not supported".to_owned());
        }
        if !matches!(
            entry.compression(),
            zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
        ) {
            return Err(format!("{name}: unsupported compression"));
        }
        if name.starts_with('/') || name.contains('\0') || name.get(1..2) == Some(":") {
            return Err(format!("{name}: unsafe path"));
        }
        if out.len() >= MAX_FILES {
            return Err(format!("more than {MAX_FILES} files"));
        }
        if entry.size() > MAX_FILE_BYTES {
            return Err(format!("{name} is larger than 25 MB"));
        }
        let mut data = Vec::new();
        entry
            .by_ref()
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut data)
            .map_err(|e| format!("{name}: {e}"))?;
        let len = data.len() as u64;
        if len > MAX_FILE_BYTES {
            return Err(format!("{name} is larger than 25 MB"));
        }
        if entry.size() != 0 && entry.size() != len {
            return Err(format!("{name}: size does not match the archive"));
        }
        total += len;
        if total > MAX_TOTAL_BYTES {
            return Err("the archive is larger than 100 MB".to_owned());
        }
        out.push((name, data));
    }
    Ok(out)
}

/// Creates the project and writes the files; deletes it again on failure.
///
/// # Errors
/// [`StoreError::BadRequest`] for an unusable archive or unsafe path.
pub fn import(
    store: &Store,
    file_name: &str,
    bytes: &[u8],
) -> Result<ImportZipResponse, StoreError> {
    let bad = |m: String| StoreError::BadRequest(m);
    if !file_name.to_ascii_lowercase().ends_with(".zip") {
        return Err(bad("the file must be a .zip".to_owned()));
    }
    let entries = without_common_folder(read_entries(bytes).map_err(bad)?);
    let paths = entries
        .iter()
        .map(|(p, _)| stored_path(p))
        .collect::<Result<Vec<_>, _>>()?;
    let mut seen = HashMap::with_capacity(paths.len());
    for path in &paths {
        if let Some(first) = seen.insert(od_store::paths::name_key(path), path) {
            return Err(bad(format!("{first} and {path} name the same file")));
        }
    }
    let entry =
        entry_file(&paths).ok_or_else(|| bad("the archive has no HTML file to open".to_owned()))?;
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
    // Written off the list, no sync per file, and listed once whole
    // (`Store::create_project_staged`, #439).
    let (project, conversation_id, (entry, files)) =
        store.create_project_staged(req, |root, req| {
            let mut files = Vec::with_capacity(entries.len());
            let mut names = od_store::files::StagedNames::default();
            for (path, (_, data)) in paths.iter().zip(&entries) {
                store.keep_going()?;
                let file = od_store::files::create_file_exact_staged(root, &mut names, path, data)?;
                files.push(file.name);
            }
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
        })?;
    if let Err(e) = store.update_conversation(
        &project.id,
        &conversation_id,
        od_contracts::UpdateConversationRequest {
            title: Some(CONVERSATION_TITLE.to_owned()),
            session_mode: None,
        },
    ) {
        if let Err(cleanup) = store.delete_project(&project.id) {
            tracing::warn!(error = %cleanup, "removing a failed ZIP import");
        }
        return Err(e);
    }
    Ok(ImportZipResponse {
        project,
        conversation_id,
        entry_file: entry,
        files,
    })
}

pub async fn import_route(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> ApiResult<ApiJson<ImportZipResponse>> {
    let mut upload: Option<(String, Bytes)> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiErr::bad_request(e.body_text()))?
    {
        if field.name() == Some("file") {
            let name = field.file_name().unwrap_or("import.zip").to_owned();
            let bytes = field
                .bytes()
                .await
                .map_err(|e| ApiErr::bad_request(e.body_text()))?;
            upload = Some((name, bytes));
        }
    }
    let (name, bytes) = upload.ok_or_else(|| ApiErr::bad_request("no file in the upload"))?;
    let res = state.blocking(move |s| import(s, &name, &bytes)).await?;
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
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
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
}
