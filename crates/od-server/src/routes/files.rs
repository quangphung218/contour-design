use crate::error::{ApiErr, ApiJson, ApiResult};
use crate::routes::preview_tools::{MAX_EDITS, MAX_HELD};
use crate::slide_follow::follow_slides;
use crate::state::AppState;
use crate::version_diff;
use axum::body::Bytes;
use axum::extract::{FromRequest, Multipart, Path, Query, Request, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use od_contracts::{
    ContentEncoding, CreateVersionRequest, FileResponse, FilesResponse, OkResponse,
    RenameFileRequest, RestoreVersionRequest, RestoreVersionResponse, UploadResponse,
    VersionContentResponse, VersionDiffResponse, VersionResponse, WriteFileRequest,
};
use od_preview::source_patch::follow_restore;
use od_store::paths::{sanitize_path, upload_name};

const NO_STORE: [(header::HeaderName, &str); 1] = [(header::CACHE_CONTROL, "no-store")];

/// What a `files/<rest>` URL addresses. Matches the original route order:
/// `<file>/versions`, then `<file>/versions/diff` (#526), then
/// `<file>/versions/<vid>[/restore]`, then a file.
#[derive(Debug, PartialEq, Eq)]
enum Target<'a> {
    File(&'a str),
    Versions(&'a str),
    Diff(&'a str),
    Version(&'a str, &'a str),
    Restore(&'a str, &'a str),
}

fn parse_target(rest: &str) -> Target<'_> {
    if let Some(file) = rest.strip_suffix("/versions").filter(|f| !f.is_empty()) {
        return Target::Versions(file);
    }
    // Before `<vid>`: `diff` passes as a version id.
    if let Some(file) = rest
        .strip_suffix("/versions/diff")
        .filter(|f| !f.is_empty())
    {
        return Target::Diff(file);
    }
    if let Some((file, tail)) = rest
        .rsplit_once("/versions/")
        .filter(|(f, _)| !f.is_empty())
    {
        if let Some(vid) = tail
            .strip_suffix("/restore")
            .filter(|v| !v.is_empty() && !v.contains('/'))
        {
            return Target::Restore(file, vid);
        }
        if !tail.is_empty() && !tail.contains('/') {
            return Target::Version(file, tail);
        }
    }
    Target::File(rest)
}

pub async fn list(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    // Images of comments not sent yet are no part of the project (the
    // UI's chips, the agent's `list_files`): like the handoff and exports.
    let files = state
        .blocking(move |s| {
            let drafts = s.unclaimed_draft_uploads(&id)?;
            let mut files = s.list_files(&id)?;
            files.retain(|f| !drafts.contains(&f.path));
            Ok(files)
        })
        .await?;
    Ok((NO_STORE, ApiJson(FilesResponse { files })).into_response())
}

/// `GET /api/projects/{id}/search` query: `q`, flags `case`, `word`,
/// `regex` (`1`/`true`), a path `glob`, `limit` (1–1000, default 500).
#[derive(Debug, Default, serde::Deserialize)]
pub struct SearchParams {
    #[serde(default)]
    q: String,
    case: Option<String>,
    word: Option<String>,
    regex: Option<String>,
    glob: Option<String>,
    limit: Option<usize>,
}

fn flag(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true" | "on" | "yes"))
}

/// Sets its flag when dropped: a request the client gave up (its future
/// dropped) stops the walk at the next file.
#[derive(Debug)]
pub(crate) struct CancelOnDrop(pub(crate) std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// `GET /api/projects/{id}/search` (#529): the text of the project's files,
/// folded as `/api/search` folds (`crate::search`). Only reads; runs on the
/// blocking pool, outside every lock but the one finding the project.
pub async fn search(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<SearchParams>,
) -> ApiResult<Response> {
    let q = crate::search::Query {
        text: params.q,
        case: flag(params.case.as_deref()),
        word: flag(params.word.as_deref()),
        regex: flag(params.regex.as_deref()),
        glob: params.glob.filter(|g| !g.trim().is_empty()),
        limit: params
            .limit
            .unwrap_or(od_contracts::files::DEFAULT_SEARCH_HITS)
            .min(od_contracts::files::MAX_SEARCH_LIMIT),
    };
    let matcher = crate::search::Matcher::new(&q).map_err(|e| {
        ApiErr::new(
            axum::http::StatusCode::BAD_REQUEST,
            od_contracts::ErrorCode::InvalidSearchPattern,
            format!("invalid regular expression: {e}"),
        )
    })?;
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _stop = CancelOnDrop(std::sync::Arc::clone(&cancel));
    let body = state
        .blocking(move |s| crate::search::search(s, &id, &q, &matcher, &cancel))
        .await?;
    Ok((NO_STORE, ApiJson(body)).into_response())
}

/// The query of `GET files/<path>`: `a` and `b` of a version diff;
/// `compare=1` on a version for the compare view's frame.
#[derive(Debug, Default, serde::Deserialize)]
pub struct VersionQuery {
    a: Option<String>,
    b: Option<String>,
    compare: Option<String>,
}

/// `GET files/<path>`: the file bytes, or version history routes.
pub async fn get(
    State(state): State<AppState>,
    Path((id, rest)): Path<(String, String)>,
    Query(q): Query<VersionQuery>,
) -> ApiResult<Response> {
    match parse_target(&rest) {
        Target::Diff(file) => {
            let (Some(a), Some(b)) = (q.a, q.b) else {
                return Err(ApiErr::bad_request("a and b version ids required"));
            };
            let file = file.to_owned();
            let body = state
                .blocking(move |s| {
                    let (a, before) = s.read_version(&id, &file, &a)?;
                    let (b, after) = s.read_version(&id, &file, &b)?;
                    let (d, changed_slides) =
                        version_diff::compare(&before, &after, version_diff::DIFF_BUDGET);
                    Ok(VersionDiffResponse {
                        a,
                        b,
                        rows: d.rows,
                        added: d.added,
                        removed: d.removed,
                        changed_slides,
                        approximate: d.approximate,
                        truncated: d.truncated,
                    })
                })
                .await?;
            Ok((NO_STORE, ApiJson(body)).into_response())
        }
        Target::Versions(file) => {
            let file = file.to_owned();
            let body = state.blocking(move |s| s.list_versions(&id, &file)).await?;
            Ok((NO_STORE, ApiJson(body)).into_response())
        }
        Target::Version(file, vid) => {
            let (file, vid) = (file.to_owned(), vid.to_owned());
            let (version, content) = state
                .blocking(move |s| s.read_version(&id, &file, &vid))
                .await?;
            // The compare view's frame: the bridge (slides) and the compare
            // script (linked scrolling); a page too large for them as it is.
            let (content, bridged) = match q.compare.as_deref() {
                Some("1") => match od_preview::inject_compare(content.as_bytes()) {
                    Ok(page) => (String::from_utf8(page).unwrap_or(content), true),
                    Err(_) => (content, false),
                },
                _ => (content, false),
            };
            Ok((
                NO_STORE,
                ApiJson(VersionContentResponse {
                    version,
                    content,
                    bridged,
                }),
            )
                .into_response())
        }
        Target::Restore(..) => Err(ApiErr::new(
            axum::http::StatusCode::METHOD_NOT_ALLOWED,
            od_contracts::ErrorCode::BadRequest,
            "restore requires POST",
        )),
        Target::File(file) => {
            let file = file.to_owned();
            let (meta, bytes) = state.blocking(move |s| s.read_file(&id, &file)).await?;
            // Opened as a page (a link, a tab), a project's HTML runs under
            // the same no-network sandbox as from `raw`, never as the app
            // (#429).
            let csp = crate::routes::raw::is_document(&meta.mime).then_some(od_preview::RAW_CSP);
            let mut res = ([(header::CONTENT_TYPE, meta.mime)], bytes).into_response();
            let headers = res.headers_mut();
            headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                header::HeaderValue::from_static("nosniff"),
            );
            if let Some(csp) = csp {
                headers.insert(
                    header::CONTENT_SECURITY_POLICY,
                    header::HeaderValue::from_static(csp),
                );
            }
            Ok(res)
        }
    }
}

/// `POST files/<path>/versions` and `POST files/<path>/versions/<vid>/restore`.
pub async fn post(
    State(state): State<AppState>,
    Path((id, rest)): Path<(String, String)>,
    body: Bytes,
) -> ApiResult<Response> {
    fn json_or_default<T: serde::de::DeserializeOwned + Default>(body: &[u8]) -> ApiResult<T> {
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(T::default());
        }
        serde_json::from_slice(body).map_err(|e| ApiErr::bad_request(e.to_string()))
    }
    if rest == "rename" {
        let req: RenameFileRequest =
            serde_json::from_slice(&body).map_err(|e| ApiErr::bad_request(e.to_string()))?;
        let file = state
            .blocking(move |s| s.rename_file(&id, &req.from, &req.to))
            .await?;
        return Ok(ApiJson(FileResponse { file }).into_response());
    }
    match parse_target(&rest) {
        Target::Versions(file) => {
            let req: CreateVersionRequest = json_or_default(&body)?;
            let file = file.to_owned();
            // An agent writes the page itself; the version after its turn is
            // where its reorder of the slides is seen.
            let version = state
                .blocking(move |s| s.create_version_seen(&id, &file, req, &follow_slides(None)))
                .await?;
            Ok(ApiJson(VersionResponse { version }).into_response())
        }
        Target::Restore(file, vid) => {
            let req: RestoreVersionRequest = json_or_default(&body)?;
            let (file, vid) = (file.to_owned(), vid.to_owned());
            let (file, version, followed) = state
                .blocking(move |s| {
                    let expect = req.expect_version_id.as_deref();
                    // Told before the page is written, as its reload may ask
                    // at once. The restore goes on only if the page is
                    // `expect` byte for byte, and leaves it as `vid`.
                    let read = |v: &str| s.read_version(&id, &file, v).ok().map(|(_, html)| html);
                    let told = !req.held.is_empty() && (1..=MAX_EDITS).contains(&req.edits.len());
                    let held = &req.held[..req.held.len().min(MAX_HELD)];
                    let followed = expect
                        .filter(|_| told)
                        .and_then(|expect| read(expect).zip(read(&vid)))
                        .map(|(before, after)| follow_restore(&before, &after, &req.edits, held))
                        .unwrap_or_default();
                    // The order before a move restored: its comments go back.
                    let (restored, version) = s.restore_version_seen(
                        &id,
                        &file,
                        &vid,
                        req.prompt,
                        expect,
                        &follow_slides(None),
                    )?;
                    Ok((restored, version, followed))
                })
                .await?;
            Ok(ApiJson(RestoreVersionResponse {
                file,
                version,
                followed,
            })
            .into_response())
        }
        _ => Err(ApiErr::not_found("no such route")),
    }
}

pub async fn delete(
    State(state): State<AppState>,
    Path((id, rest)): Path<(String, String)>,
    Query(q): Query<crate::routes::file_ops::DeleteQuery>,
) -> ApiResult<ApiJson<OkResponse>> {
    state
        .blocking(move |s| {
            if q.permanent {
                s.delete_file_permanently(&id, &rest)
            } else {
                s.delete_file(&id, &rest)
            }
        })
        .await?;
    Ok(ApiJson(OkResponse { ok: true }))
}

/// `POST files`: JSON `{name, content, encoding?, overwrite?}` or multipart
/// with a `file` part and optional `name` field.
pub async fn write(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<ApiJson<FileResponse>> {
    let is_multipart = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("multipart/form-data"));
    // The app's own new files (New file, a sketch, a preview capture) come
    // from the browser, which sends `Origin`; an agent's `od files write`
    // does not, and stays the turn's (UI-012). A file that was there
    // already stays the turn's only if the agent changed it (wrote it this
    // turn, then the user saved): a page from before the run that the user
    // edits in the preview is not "Wrote page.html".
    let from_app = req.headers().contains_key(header::ORIGIN);
    let note =
        move |state: &AppState,
              id: &str,
              (prior, file): &(Option<(u64, f64)>, od_contracts::ProjectFile)| {
            if from_app {
                state
                    .runs
                    .engine
                    .note_saved(id, &file.path, *prior, file.size, file.mtime);
            }
        };
    if is_multipart {
        let mut multipart = Multipart::from_request(req, &state)
            .await
            .map_err(|e| ApiErr::bad_request(e.body_text()))?;
        let mut name: Option<String> = None;
        let mut upload: Option<(String, Bytes)> = None;
        while let Some(field) = next_field(&mut multipart).await? {
            match field.name() {
                Some("name") => name = Some(field.text().await.map_err(multipart_err)?),
                Some("file") => {
                    let original = field.file_name().unwrap_or("file").to_owned();
                    upload = Some((original, field.bytes().await.map_err(multipart_err)?));
                }
                _ => {}
            }
        }
        let (original, bytes) = upload.ok_or_else(|| ApiErr::bad_request("file part required"))?;
        let target = match name.filter(|n| !n.trim().is_empty()) {
            Some(n) => sanitize_path(&n)?,
            None => upload_name(&original),
        };
        let project = id.clone();
        let written = state
            .blocking(move |s| {
                let prior = s
                    .stat_file(&project, &target)
                    .ok()
                    .map(|(f, _)| (f.size, f.mtime));
                let file =
                    s.write_file_seen(&project, &target, &bytes, true, None, &follow_slides(None))?;
                Ok((prior, file))
            })
            .await?;
        note(&state, &id, &written);
        return Ok(ApiJson(FileResponse { file: written.1 }));
    }
    let ApiJson(body) = ApiJson::<WriteFileRequest>::from_request(req, &state).await?;
    let bytes = match body.encoding {
        ContentEncoding::Utf8 => body.content.into_bytes(),
        ContentEncoding::Base64 => base64::engine::general_purpose::STANDARD
            .decode(body.content.trim())
            .map_err(|e| ApiErr::bad_request(format!("invalid base64 content: {e}")))?,
    };
    let overwrite = body.overwrite.unwrap_or(true);
    let manifest = body.artifact_manifest;
    let name = body.name;
    let project = id.clone();
    let written = state
        .blocking(move |s| {
            let prior = s
                .stat_file(&project, &name)
                .ok()
                .map(|(f, _)| (f.size, f.mtime));
            let file = s.write_file_seen(
                &project,
                &name,
                &bytes,
                overwrite,
                manifest.as_ref(),
                &follow_slides(None),
            )?;
            Ok((prior, file))
        })
        .await?;
    note(&state, &id, &written);
    Ok(ApiJson(FileResponse { file: written.1 }))
}

/// `POST upload`: multipart with an optional `dir` field and file parts.
/// Names are sanitized and never overwrite an existing file. A `draft`
/// field names the Studio page's draft session the files are for (a
/// comment's images): they are recorded as a draft's, and one landing
/// after that session was released is deleted at once and not listed.
pub async fn upload(
    State(state): State<AppState>,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult<ApiJson<UploadResponse>> {
    let mut dir: Option<String> = None;
    let mut draft: Option<String> = None;
    let mut parts: Vec<(String, Bytes)> = Vec::new();
    while let Some(field) = next_field(&mut multipart).await? {
        if field.name() == Some("dir") && field.file_name().is_none() {
            dir = Some(field.text().await.map_err(multipart_err)?);
            continue;
        }
        if field.name() == Some("draft") && field.file_name().is_none() {
            draft = Some(field.text().await.map_err(multipart_err)?);
            continue;
        }
        if let Some(original) = field.file_name().map(str::to_owned) {
            parts.push((original, field.bytes().await.map_err(multipart_err)?));
        }
    }
    if parts.is_empty() {
        return Err(ApiErr::bad_request("no files in upload"));
    }
    if let Some(session) = &draft
        && !od_store::drafts::valid_session(session)
    {
        return Err(ApiErr::bad_request("bad draft session"));
    }
    let project = id.clone();
    let files: Vec<od_contracts::UploadedFile> = state
        .blocking(move |s| s.upload_files(&project, dir.as_deref(), &parts, draft.as_deref()))
        .await?;
    // A run going now must not list the user's upload as its own (UI-012).
    for f in &files {
        state.runs.engine.note_placed(&id, &f.path, f.size, f.mtime);
    }
    Ok(ApiJson(UploadResponse { files }))
}

/// `POST drafts/<session>/release`: the Studio page that session is
/// went (left, reloaded, closed): the images it uploaded for drafts that
/// nothing took are deleted, and so is any that lands later.
pub async fn release_drafts(
    State(state): State<AppState>,
    Path((id, session)): Path<(String, String)>,
) -> ApiResult<ApiJson<OkResponse>> {
    state
        .blocking(move |s| s.release_draft_session(&id, &session))
        .await?;
    Ok(ApiJson(OkResponse { ok: true }))
}

async fn next_field(m: &mut Multipart) -> ApiResult<Option<axum::extract::multipart::Field<'_>>> {
    m.next_field().await.map_err(multipart_err)
}

fn multipart_err(e: axum::extract::multipart::MultipartError) -> ApiErr {
    ApiErr::multipart(&e)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A search whose request is dropped stops: the guard the handler holds
    /// across its wait sets the walk's flag as it goes, whether the
    /// request ended or was given up.
    #[tokio::test]
    async fn a_search_given_up_sets_its_stop_flag() {
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let held = std::sync::Arc::clone(&flag);
        let waiting = async move {
            let _stop = CancelOnDrop(held);
            std::future::pending::<()>().await;
        };
        // Polled once, then dropped as axum drops a request's future.
        let _ = tokio::time::timeout(std::time::Duration::from_millis(1), waiting).await;
        assert!(flag.load(std::sync::atomic::Ordering::Relaxed));
        assert!(flag_is_on());
    }

    fn flag_is_on() -> bool {
        flag(Some("1")) && flag(Some("true")) && !flag(Some("0")) && !flag(None)
    }

    #[test]
    fn target_parsing_follows_original_route_order() {
        assert_eq!(parse_target("index.html"), Target::File("index.html"));
        assert_eq!(
            parse_target("a/index.html/versions"),
            Target::Versions("a/index.html")
        );
        assert_eq!(
            parse_target("i.html/versions/v1"),
            Target::Version("i.html", "v1")
        );
        assert_eq!(
            parse_target("i.html/versions/v1/restore"),
            Target::Restore("i.html", "v1")
        );
        assert_eq!(
            parse_target("versions/a.png"),
            Target::File("versions/a.png")
        );
        assert_eq!(parse_target("i.html/versions/diff"), Target::Diff("i.html"));
        assert_eq!(
            parse_target("i.html/versions/diff/restore"),
            Target::Restore("i.html", "diff")
        );
        assert_eq!(parse_target("versions/diff"), Target::File("versions/diff"));
    }
}
