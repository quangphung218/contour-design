//! Files panel operations (Studio files, export). Mounted with one `merge`
//! in [`crate::router`].
//!
//! - `GET/POST /api/projects/:id/folders`: list folders (empty ones too),
//!   create one.
//! - `DELETE /api/projects/:id/folders/*path`: a folder and its files.
//! - `POST /api/projects/:id/move-folder {from, to}`: a folder, whole.
//! - `POST /api/projects/:id/archive/selection`: ZIP of the chosen files.
//! - `GET  /api/projects/:id/content/*path`: an editor opens a file, with
//!   the `ETag` its saves send back (`crate::cas`, #438).
//! - `PUT  /api/projects/:id/content/*path`: overwrite an existing file at
//!   exactly that path (HTML gets a manual version), only over the copy
//!   its `If-Match` tags, else 412 with nothing written.
//! - `GET  /api/projects/:id/office-text/*path`: text of a docx, pptx or
//!   xlsx, per slide or sheet.
//! - `POST /api/projects/:id/save-template`: an HTML file, bundled to one
//!   file, becomes a user design template (`<data>/design-templates`).

use crate::cas::IfMatch;
use crate::error::{ApiErr, ApiJson, ApiResult};
use crate::routes::export::{
    ExportRequest, ExportResult, ZipPack, bundle, resolve_entry, zip_response,
};
use crate::state::AppState;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use od_contracts::{
    ArchiveSelectionRequest, CreateFolderRequest, FileResponse, FolderResponse, FoldersResponse,
    MoveFolderRequest, MoveFolderResponse, OfficeSection, OfficeTextResponse, ProjectKind,
    SaveTemplateRequest, SaveTemplateResponse,
};
use od_export::archive::sanitize_filename;
use od_store::StoreError;
use od_store::paths::validate_project_path;
use serde::Deserialize;

/// Most files and folders one selection ZIP takes.
const MAX_SELECTION: usize = 2000;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/projects/{id}/folders",
            get(list_folders).post(create_folder),
        )
        .route("/api/projects/{id}/folders/{*path}", delete(delete_folder))
        .route("/api/projects/{id}/move-folder", post(move_folder))
        .route(
            "/api/projects/{id}/archive/selection",
            post(archive_selection),
        )
        .route("/api/projects/{id}/save-template", post(save_template))
        .route(
            "/api/projects/{id}/content/{*path}",
            get(read_content).put(replace_content),
        )
        .route("/api/projects/{id}/office-text/{*path}", get(office_text))
}

/// Largest Office file read for its text.
const MAX_OFFICE_BYTES: u64 = 64 * 1024 * 1024;

/// `GET office-text/<path>`: text of a Word, PowerPoint or Excel file, per
/// slide or sheet, for the Studio viewer (no preview otherwise).
async fn office_text(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
) -> ApiResult<ApiJson<OfficeTextResponse>> {
    if od_export::office::OfficeKind::of(&path).is_none() {
        return Err(ApiErr::bad_request(
            "not an Office file (docx, pptx or xlsx)",
        ));
    }
    let (file, bytes) = state
        .blocking(move |s| {
            let (file, _) = s.stat_file(&id, &path)?;
            if file.size > MAX_OFFICE_BYTES {
                return Ok((file, None));
            }
            let (_, bytes) = s.read_file(&id, &path)?;
            Ok((file, Some(bytes)))
        })
        .await?;
    let Some(bytes) = bytes else {
        return Err(ApiErr::new(
            axum::http::StatusCode::BAD_REQUEST,
            od_contracts::ErrorCode::FileTooLarge,
            "file too large to read",
        )
        .with("name", &file.name)
        .with("maxMb", MAX_OFFICE_BYTES / (1024 * 1024)));
    };
    let (kind, sections) = crate::spawn::spawn_blocking_in_span(move || {
        od_export::office::extract(&file.name, &bytes)
    })
    .await
    .map_err(|e| ApiErr::internal(e.to_string()))?
    .map_err(|e| {
        // The zip library's words stay in `message`; the UI says the file
        // cannot be read (#441).
        ApiErr::new(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            od_contracts::ErrorCode::OfficeUnreadable,
            e.to_string(),
        )
    })?;
    Ok(ApiJson(OfficeTextResponse {
        kind: kind.as_str().to_owned(),
        sections: sections
            .into_iter()
            .map(|s| OfficeSection {
                title: s.title,
                text: s.text,
            })
            .collect(),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplaceQuery {
    /// Version label for HTML files.
    #[serde(default)]
    label: Option<String>,
    /// `copy`: a save refused as changed since keeps its body as a new file
    /// beside the file ([`od_store::Store::keep_unsaved_copy`]), named in
    /// [`KEPT_AS`]. An editor sends it when no window is left to show the
    /// conflict (the view went, the page unloads).
    #[serde(default)]
    on_conflict: Option<String>,
}

/// The header of a 412 that kept the body as a new file: its path.
pub const KEPT_AS: &str = "x-od-kept-as";

/// `path` for the [`KEPT_AS`] header: percent-encoded UTF-8 (a header
/// holds ASCII only; `notes (unsaved copy).md` in any language).
fn kept_as(path: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// `GET content/<path>`: the bytes an editor opens on, with their `ETag`
/// (sha256), read as the save compares them ([`od_store::Store::read_content`]).
/// Sent as text, never as a page: no sniffing, the `raw` sandbox.
async fn read_content(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
) -> ApiResult<Response> {
    let (_, bytes) = state.blocking(move |s| s.read_content(&id, &path)).await?;
    let tag = crate::cas::tag_of(&bytes);
    let mut res = (
        crate::cas::etag(&tag),
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        bytes,
    )
        .into_response();
    let headers = res.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(od_preview::RAW_CSP),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

/// `PUT content/<path>`: the raw body becomes the existing file's content,
/// at exactly that path (editors save with it: Markdown, sketches, notes),
/// only over the copy its `If-Match` tags (`*`: whatever is there). A file
/// changed since (another window, the agent) is a 412 with nothing written
/// (#438); with `?onConflict=copy` the body is kept as a new file beside
/// it, named in the [`KEPT_AS`] header. Answers the `ETag` of what it wrote.
async fn replace_content(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
    Query(q): Query<ReplaceQuery>,
    if_match: IfMatch,
    body: Bytes,
) -> ApiResult<Response> {
    let label = q
        .label
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| "Edited in Contour".to_owned());
    let keep = q.on_conflict.as_deref() == Some("copy");
    let tag = crate::cas::tag_of(&body);
    let res = crate::routes::preview_tools::blocking(&state, move |s| {
        let written = s.replace_file_if(&id, &path, &body, &label, |now| {
            // Under the store's lock: nothing it writes lands between.
            if_match.check(&crate::cas::tag_of(now))
        });
        match written {
            Ok(file) => Ok(Ok(file)),
            Err(e) if keep && e.status == StatusCode::PRECONDITION_FAILED => {
                let kept = s
                    .keep_unsaved_copy(&id, &path, &body)
                    .map_err(ApiErr::from)?;
                Ok(Err(kept.path))
            }
            Err(e) => Err(e),
        }
    })
    .await?;
    match res {
        Ok(file) => Ok((crate::cas::etag(&tag), ApiJson(FileResponse { file })).into_response()),
        Err(kept) => {
            let mut res = crate::cas::changed().into_response();
            if let Ok(v) = HeaderValue::from_str(&kept_as(&kept)) {
                res.headers_mut().insert(KEPT_AS, v);
            }
            Ok(res)
        }
    }
}

async fn list_folders(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<ApiJson<FoldersResponse>> {
    let folders = state.blocking(move |s| s.list_folders(&id)).await?;
    Ok(ApiJson(FoldersResponse { folders }))
}

async fn create_folder(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<CreateFolderRequest>,
) -> ApiResult<ApiJson<FolderResponse>> {
    let folder = state
        .blocking(move |s| s.create_folder(&id, &req.path))
        .await?;
    Ok(ApiJson(FolderResponse { folder }))
}

/// `?permanent=true` on a `DELETE` of a file, folder or project: delete for
/// good, what the user asks once the trash could not take it (a
/// `TRASH_UNAVAILABLE` 409). Without it the delete goes to the trash (#449).
#[derive(Debug, Default, Deserialize)]
pub struct DeleteQuery {
    #[serde(default)]
    pub permanent: bool,
}

async fn delete_folder(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
    Query(q): Query<DeleteQuery>,
) -> ApiResult<ApiJson<FolderResponse>> {
    let folder = state
        .blocking(move |s| {
            if q.permanent {
                s.delete_folder_permanently(&id, &path)
            } else {
                s.delete_folder(&id, &path)
            }
        })
        .await?;
    Ok(ApiJson(FolderResponse { folder }))
}

/// One rename for the whole folder: a file-by-file move would leave behind
/// (and a delete would then lose) what the files list skips.
async fn move_folder(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<MoveFolderRequest>,
) -> ApiResult<ApiJson<MoveFolderResponse>> {
    let (folder, files) = state
        .blocking(move |s| s.move_folder(&id, &req.from, &req.to))
        .await?;
    Ok(ApiJson(MoveFolderResponse { folder, files }))
}

/// A ZIP of the selected files and folders (`site/`) under their project
/// paths, named after the project. A folder brings all a project ZIP takes
/// of it ([`ZipPack`]), files the panel does not list too (#662).
async fn archive_selection(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<ArchiveSelectionRequest>,
) -> ApiResult<Response> {
    let max_bytes = req.max_bytes;
    let mut wanted = req.files;
    wanted.sort();
    wanted.dedup();
    if wanted.is_empty() {
        return Err(ApiErr::bad_request("files required"));
    }
    if wanted.len() > MAX_SELECTION {
        return Err(ApiErr::bad_request(format!(
            "at most {MAX_SELECTION} files and folders per ZIP"
        )));
    }
    let (name, pack) = state
        .blocking(move |s| {
            let project = s.get_project(&id)?;
            // Images of comments not sent yet are no part of the project.
            let drafts = s.unclaimed_draft_uploads(&id)?;
            let (folders, files): (Vec<_>, Vec<_>) =
                wanted.into_iter().partition(|f| f.ends_with('/'));
            let folders = folders
                .iter()
                .map(|f| validate_project_path(f))
                .collect::<od_store::Result<Vec<_>>>()?;
            // No folder ticked: none to walk ([`ZipPack::of`] takes all).
            let mut pack = if folders.is_empty() {
                ZipPack::new(s.project_root(&project)?)
            } else {
                ZipPack::of(s, &project, &folders)?.ok_or(StoreError::FileNotFound)?
            };
            for file in files {
                if !drafts.contains(file.trim_matches('/')) {
                    match s.stat_file(&id, &file) {
                        Ok((file, _)) => pack.add(file.name, file.size)?,
                        Err(StoreError::NoReadPermission) => pack.leave(file),
                        Err(e) => return Err(e),
                    }
                }
            }
            Ok((project.name, pack))
        })
        .await?;
    pack.fits(max_bytes)?;
    let base = sanitize_filename(&name);
    let filename = format!("{}.zip", if base.is_empty() { "files" } else { &base });
    Ok(zip_response(&filename, pack, 0))
}

/// A template id from its name: lowercase ASCII letters, digits and `-`.
fn template_slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "template".to_owned()
    } else {
        out.chars().take(48).collect()
    }
}

/// `SKILL.md` of a saved template. Strings are JSON-quoted, which YAML
/// reads as double-quoted scalars, so any name is safe in the front matter.
fn template_skill_md(id: &str, name: &str, description: &str, mode: &str) -> String {
    let q = |s: &str| serde_json::Value::from(s).to_string();
    format!(
        "---\nname: {}\nen_name: {}\ndescription: {}\nod:\n  mode: {mode}\n  preview:\n    type: html\n    entry: example.html\n  design_system:\n    requires: false\n---\n\n# {name}\n\nStart from `example.html`: the saved design, in one file. Keep its layout and visual language; change the content to fit the brief.\n",
        q(id),
        q(name),
        q(description),
    )
}

async fn save_template(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<SaveTemplateRequest>,
) -> ExportResult<ApiJson<SaveTemplateResponse>> {
    let name = req.name.trim().to_owned();
    if name.is_empty() {
        return Err(ApiErr::bad_request("name required").into());
    }
    let export: ExportRequest =
        serde_json::from_value(serde_json::json!({ "fileName": req.file_name }))
            .map_err(|e| ApiErr::bad_request(e.to_string()))?;
    let entry = resolve_entry(&state, id, &export).await?;
    let html = bundle(&entry, true).await?.html;
    let mode = match entry.project.metadata.as_ref().and_then(|m| m.kind) {
        Some(ProjectKind::Deck) => "deck",
        _ => "prototype",
    };
    let description = req
        .description
        .map(|d| d.trim().to_owned())
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| format!("Saved from the project \"{}\".", entry.project.name));
    let root = state.store.data_dir().user_design_templates_dir();
    let slug = template_slug(&name);
    let skill = move |tid: &str| template_skill_md(tid, &name, &description, mode);
    let id = crate::spawn::spawn_blocking_in_span(move || -> std::io::Result<String> {
        use od_content::user_store::{Expect, UserRoot, WriteError};
        let store = UserRoot::open(&root, od_content::user_content::MAX_PLUGIN_BYTES);
        store.make_root()?;
        let one = store.lock();
        // `make_dir` claims the id (made new, never one there in any case
        // the disk folds): two saves of one name never share it.
        let tid = (1..1000)
            .map(|n| {
                if n == 1 {
                    format!("my-{slug}")
                } else {
                    format!("my-{slug}-{n}")
                }
            })
            .find(|tid| one.make_dir(std::path::Path::new(tid)).is_ok())
            .ok_or_else(|| std::io::Error::other("no free template id"))?;
        let dir = std::path::Path::new(&tid);
        for (file, bytes) in [
            ("example.html", html.into_bytes()),
            ("SKILL.md", skill(&tid).into_bytes()),
        ] {
            one.write(&dir.join(file), &bytes, Expect::Absent)
                .map_err(|e| match e {
                    WriteError::Io(e) => e,
                    WriteError::Stale => std::io::Error::other(format!("{file} made meanwhile")),
                })?;
        }
        Ok(tid)
    })
    .await
    .map_err(|e| ApiErr::internal(e.to_string()))?
    .map_err(|e| ApiErr::internal(e.to_string()))?;
    state.content.reload();
    Ok(ApiJson(SaveTemplateResponse { id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_plain_ascii() {
        assert_eq!(template_slug("  Tea Shop: Landing!  "), "tea-shop-landing");
        assert_eq!(template_slug("Trà sữa"), "tr-s-a");
        assert_eq!(template_slug("…"), "template");
    }

    #[test]
    fn front_matter_quotes_the_name() {
        let md = template_skill_md("my-x", "A \"quoted\": name", "d", "deck");
        assert!(md.contains("en_name: \"A \\\"quoted\\\": name\""), "{md}");
        assert!(md.contains("  mode: deck\n"));
    }
}
