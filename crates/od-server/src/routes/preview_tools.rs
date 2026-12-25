//! Preview tools (spec 1.2). Mounted with one `merge` in [`crate::router`].
//!
//! - `POST /api/artifacts/lint`: anti-slop lint of posted HTML.
//! - `GET /api/projects/:id/lint/<path>`: the same for a project file.
//! - `POST /api/projects/:id/lint/<path>`: that lint and the accessibility
//!   check of the page as Chrome renders it (#527), what `od lint` asks. A
//!   `POST`, since it starts Chrome (invariant 22).
//! - `POST /api/projects/:id/source-edits`: style, text, attribute, element
//!   HTML and removal edits made in the
//!   preview, written back to the file as a manual version.
//! - `GET /api/projects/:id/slides/<path>` and `POST …/slides/move`: a
//!   deck's slides in its source, and one moved to another place (with
//!   `If-Match`), written as a manual version.
//! - `GET /api/runs/:id/deliverable`: did the run deliver its entry file?

use crate::cas::{self, IfMatch};
use crate::error::{ApiErr, ApiJson, ApiResult};
use crate::state::AppState;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Extension, Router};
use od_contracts::speaker_notes::move_json_note;
use od_contracts::{
    A11yPage, DeliverableResponse, DeliverableValidation, ErrorCode, FileKind, LintFinding,
    LintRequest, LintResponse, MoveSlideRequest, MoveSlideResponse, Project, ProjectFile,
    ProjectKind, RunStatus, SlidesResponse, SourceEditRequest, SourceEditResponse, a11y_findings,
    join_agent_blocks, render_a11y_for_agent,
};
use od_export::Renderer;
use od_preview::A11Y_JS;
use od_preview::lint::{lint_artifact, render_for_agent};
use od_preview::slide_order::{move_slide, moved_place, slide_count};
use od_preview::source_patch::{PatchError, follow_places, is_made, try_edits};
use od_store::Store;
use std::collections::HashSet;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

/// Label of the version an edit in the preview creates.
const DEFAULT_EDIT_LABEL: &str = "Edited in preview";
/// Edits accepted in one request.
pub(crate) const MAX_EDITS: usize = 200;
/// The elements a write says its effect on the place of.
pub(crate) const MAX_HELD: usize = 64;

/// The whole accessibility check of one page, Chrome's start and every
/// slide included: past it the lint answers without it (`a11yError`), so
/// `od lint` gets the source lint well within its own 120 s.
pub const A11Y_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Routes with the Chrome renderer the export routes share
/// ([`crate::Platform::renderer`]).
pub fn routes(state: &AppState) -> Router<AppState> {
    routes_with(Arc::new(state.platform.renderer.clone()))
}

/// Routes with any renderer (tests use a fake).
pub fn routes_with(renderer: Arc<dyn Renderer>) -> Router<AppState> {
    routes_with_limit(renderer, A11Y_LIMIT)
}

/// [`routes_with`] giving the accessibility check `limit` instead of
/// [`A11Y_LIMIT`] (a test of the limit).
pub fn routes_with_limit(
    renderer: Arc<dyn Renderer>,
    limit: std::time::Duration,
) -> Router<AppState> {
    Router::new()
        .route("/api/artifacts/lint", post(lint_posted))
        .route(
            "/api/projects/{id}/lint/{*path}",
            get(lint_file).post(lint_file_rendered),
        )
        .route("/api/projects/{id}/source-edits", post(source_edits))
        .route("/api/projects/{id}/slides/move", post(move_slide_route))
        .route("/api/projects/{id}/slides/{*path}", get(slides))
        .route("/api/runs/{id}/deliverable", get(deliverable))
        .layer(Extension(renderer))
        .layer(Extension(A11yLimit(limit)))
}

#[derive(Clone, Copy)]
struct A11yLimit(std::time::Duration);

fn lint_response(html: &str) -> LintResponse {
    let findings = lint_artifact(html);
    let agent_message = render_for_agent(&findings);
    LintResponse {
        findings,
        agent_message,
        a11y_error: None,
    }
}

/// Runs `f` on the blocking pool with errors already mapped to HTTP.
pub(crate) async fn blocking<T, F>(state: &AppState, f: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce(&Store) -> ApiResult<T> + Send + 'static,
{
    let store = Arc::clone(&state.store);
    crate::spawn::spawn_blocking_in_span(move || f(&store))
        .await
        .map_err(|e| ApiErr::internal(format!("worker failed: {e}")))?
}

async fn lint_posted(ApiJson(req): ApiJson<LintRequest>) -> ApiResult<ApiJson<LintResponse>> {
    if req.html.is_empty() {
        return Err(ApiErr::bad_request("html required"));
    }
    let res = crate::spawn::spawn_blocking_in_span(move || lint_response(&req.html))
        .await
        .map_err(|e| ApiErr::internal(format!("worker failed: {e}")))?;
    Ok(ApiJson(res))
}

async fn lint_file(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
) -> ApiResult<ApiJson<LintResponse>> {
    lint_stored(&state, id, path).await.map(ApiJson)
}

/// [`lint_file`] and the accessibility check of the page as Chrome renders
/// it, its findings after the lint's and its block after the lint's in the
/// agent's message. A check that cannot run (no Chrome, past
/// [`A11Y_LIMIT`]) leaves the lint as it is and says why.
async fn lint_file_rendered(
    State(state): State<AppState>,
    Extension(renderer): Extension<Arc<dyn Renderer>>,
    Extension(A11yLimit(limit)): Extension<A11yLimit>,
    Path((id, path)): Path<(String, String)>,
) -> ApiResult<ApiJson<LintResponse>> {
    let mut res = lint_stored(&state, id.clone(), path.clone()).await?;
    let checked = tokio::time::timeout(limit, check_rendered(&state, &*renderer, id, path))
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "the page did not finish rendering within {:.1} s",
                limit.as_secs_f32()
            ))
        });
    let a11y = match checked {
        Ok(findings) => findings,
        Err(e) => {
            tracing::warn!(error = %e, "accessibility check did not run");
            res.a11y_error = Some(e);
            Vec::new()
        }
    };
    let block = render_a11y_for_agent(&a11y, res.a11y_error.as_deref());
    res.agent_message = join_agent_blocks(&res.agent_message, &block);
    res.findings.extend(a11y);
    Ok(ApiJson(res))
}

/// The accessibility findings of project file `path`, bundled as the
/// export renders it (its own files inlined, no network), slide by slide.
async fn check_rendered(
    state: &AppState,
    renderer: &dyn Renderer,
    id: String,
    path: String,
) -> Result<Vec<LintFinding>, String> {
    use crate::routes::export::{ExportRequest, resolve_entry, scratch};
    let entry = resolve_entry(state, id, &ExportRequest::for_file(path))
        .await
        .map_err(|e| e.message().to_owned())?;
    let page = scratch(state, &entry, &ExportRequest::default())
        .await
        .map_err(|e| e.message().to_owned())?;
    let js = format!("({A11Y_JS})({{}})");
    let values = renderer
        .evaluate_slides(&page.target, &js)
        .await
        .map_err(|e| e.to_string())?;
    let pages = values
        .into_iter()
        .map(serde_json::from_value::<A11yPage>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("the check answered something else: {e}"))?;
    Ok(a11y_findings(pages))
}

async fn lint_stored(state: &AppState, id: String, path: String) -> ApiResult<LintResponse> {
    blocking(state, move |s| {
        let (file, bytes) = s.read_file(&id, &path)?;
        if file.kind != FileKind::Html {
            return Err(ApiErr::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                ErrorCode::UnsupportedMediaType,
                "only HTML files are linted",
            ));
        }
        Ok(lint_response(&String::from_utf8_lossy(&bytes)))
    })
    .await
}

pub(crate) fn patch_err(err: PatchError) -> ApiErr {
    match err {
        PatchError::InvalidSelector(_)
        | PatchError::InvalidStyle(_)
        | PatchError::Empty
        | PatchError::InvalidAttribute(_)
        | PatchError::ProtectedAttribute(_)
        | PatchError::InvalidEdit(_)
        | PatchError::InvalidHtml(_)
        | PatchError::NotRemovable(_)
        | PatchError::LastElement => ApiErr::bad_request(err.to_string()),
        PatchError::Rewrite(_) => ApiErr::internal(err.to_string()),
        PatchError::NotFound(_)
        | PatchError::Ambiguous { .. }
        | PatchError::NotTextOnly
        | PatchError::TextMismatch { .. }
        | PatchError::Moved
        | PatchError::TagMismatch { .. }
        | PatchError::NoEndTag => {
            ApiErr::new(StatusCode::CONFLICT, ErrorCode::Conflict, err.to_string())
        }
    }
}

/// [`patch_err`] of an element the preview shows. One the source does not
/// have gets a code of its own (#692), unless it `was_there`, or may have
/// been: then the file changed since, as for the other refusals. One that a
/// script made never was. `shown`: the file is the page the preview shows, so
/// an element that reads otherwise there was changed by a script too (#705).
pub(crate) fn element_err(err: PatchError, was_there: bool, shown: bool) -> ApiErr {
    let by_script = match &err {
        PatchError::NotFound(at) => !was_there || is_made(at),
        PatchError::TextMismatch { .. } | PatchError::TagMismatch { .. } => shown,
        _ => false,
    };
    if by_script {
        return ApiErr::new(
            StatusCode::CONFLICT,
            ErrorCode::ElementNotInSource,
            err.to_string(),
        );
    }
    patch_err(err)
}

/// Whether the source may have had the element `err` misses when its edit
/// began: the app read its place there, or `html` is not the page it shows.
fn was_there(err: &PatchError, html: &str, req: &SourceEditRequest) -> bool {
    let other_page = || {
        req.page
            .as_ref()
            .is_some_and(|page| *page != cas::tag_of(html.as_bytes()))
    };
    matches!(err, PatchError::NotFound(at)
        if req.edits.iter().any(|e| e.expect_place.is_some() && e.selector.trim() == at)
            || other_page())
}

async fn source_edits(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(mut req): ApiJson<SourceEditRequest>,
) -> ApiResult<ApiJson<SourceEditResponse>> {
    // More are not followed: their next write may be refused.
    req.held.truncate(MAX_HELD);
    if req.edits.is_empty() || req.edits.len() > MAX_EDITS {
        return Err(ApiErr::bad_request(format!(
            "between 1 and {MAX_EDITS} edits required"
        )));
    }
    let label = req
        .label
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .unwrap_or(DEFAULT_EDIT_LABEL)
        .chars()
        .take(120)
        .collect::<String>();
    let (file, version, previous, (tag_before, tag, followed)) = blocking(&state, move |s| {
        // The drafts' images it puts in the page are the page's before it
        // is written: a release after this deletes none of them.
        let taken = s.take_draft_uploads(&id, &req.claim)?;
        // Once the new text is made, the page may be written even if a
        // later step fails (its version: the page is put back then, but
        // putting back can fail too): the images stay the page's, kept
        // rather than released. Only a write that failed before that gives
        // them back.
        let made = std::cell::Cell::new(false);
        // An element's HTML may hold slides in another order.
        let follow = crate::slide_follow::follow_slides(None);
        let left = std::cell::RefCell::new((String::new(), String::new(), Vec::new()));
        let res = s.edit_html_tracked(&id, &req.file, &label, &follow, |html| {
            // Run again on the page an agent wrote meanwhile: only the last
            // run decides whether the page may be written.
            made.set(false);
            let out = try_edits(html, &req.edits).map_err(|(at, e)| {
                let there = was_there(&e, html, &req);
                // A style or an attribute says what the source read then.
                let shown = req.edits.iter().all(|e| e.text.is_some())
                    && req.page.as_deref() == Some(cas::tag_of(html.as_bytes()).as_str());
                // Which of them, for a write of several elements.
                element_err(e, there, shown).with("edit", at)
            })?;
            // Before the page is written, and the page only once they are
            // marked: an unmarked hold goes back to the draft at the next
            // start, so a mark that fails writes no page (`made` stays
            // false: they are given back at once).
            s.draft_uploads_written(&taken)?;
            made.set(true);
            *left.borrow_mut() = (
                cas::tag_of(html.as_bytes()),
                cas::tag_of(out.as_bytes()),
                follow_places(html, &out, &req.edits, &req.held),
            );
            Ok(out)
        });
        if res.is_err() && !made.get() {
            s.give_back_draft_uploads(&id, taken);
        }
        res.map(|(file, version, previous)| (file, version, previous, left.into_inner()))
    })
    .await?;
    Ok(ApiJson(SourceEditResponse {
        file,
        version,
        previous_version_id: Some(previous.id),
        tag_before,
        tag,
        followed,
    }))
}

/// The slides of `bytes` (an HTML page) as the source has them.
fn source_slides(bytes: &[u8]) -> ApiResult<usize> {
    let html = std::str::from_utf8(bytes).map_err(|_| ApiErr::bad_request("not UTF-8 text"))?;
    slide_count(html).map_err(patch_err)
}

async fn slides(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
) -> ApiResult<impl IntoResponse> {
    let res = blocking(&state, move |s| {
        // The read a move makes: the same file, the same bytes.
        let (_, bytes) = s.read_page(&id, &path)?;
        let count = source_slides(&bytes)?;
        Ok(SlidesResponse {
            count: u32::try_from(count).unwrap_or(u32::MAX),
            tag: cas::tag_of(&bytes),
        })
    })
    .await?;
    Ok((cas::etag(&res.tag), ApiJson(res)))
}

async fn move_slide_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    if_match: IfMatch,
    ApiJson(req): ApiJson<MoveSlideRequest>,
) -> ApiResult<ApiJson<MoveSlideResponse>> {
    // A place out of range, or no move, is `move_slide`'s 400, after the
    // tag and the count: one read decides all three.
    let label = req
        .label
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map_or_else(
            || format!("Move slide {} → {}", req.from + 1, req.to + 1),
            |l| l.chars().take(120).collect(),
        );
    let (file, version, previous, stale, tag, anchors) = blocking(&state, move |s| {
        let stale = std::cell::Cell::new(false);
        let tag = std::cell::RefCell::new(String::new());
        let pages = std::cell::RefCell::new((String::new(), String::new()));
        // The comments on its slides follow (place, and the selector's step
        // through the slide) under the history's lock, each from the page
        // it was made on. The move knows where each slide of the page on
        // disk went: slides alike follow by place.
        let (from, to) = (req.from as usize, req.to as usize);
        let places: Vec<usize> = (0..req.count as usize)
            .map(|i| moved_place(i, from, to))
            .collect();
        let follow = crate::slide_follow::follow_slides(Some(&places));
        let (file, version, previous) = s.edit_html_tracked(&id, &req.file, &label, &follow, |html| {
            // Under the history's lock, and the page is written only while
            // it holds these bytes (an agent's write meanwhile runs this
            // again on its page): nothing lands between this compare and
            // the write.
            if_match.check(&cas::tag_of(html.as_bytes()))?;
            let count = slide_count(html).map_err(patch_err)?;
            if count != req.count as usize {
                return Err(ApiErr::new(
                    StatusCode::CONFLICT,
                    ErrorCode::Conflict,
                    format!(
                        "the source has {count} slides, the preview {}: slides a script makes cannot be moved here",
                        req.count
                    ),
                ));
            }
            let (from, to) = (req.from as usize, req.to as usize);
            let moved = move_slide(html, from, to).map_err(patch_err)?;
            stale.set(moved.numbering_stale);
            // Speaker notes kept as JSON go by place: the slide's note
            // moves with it, in the same write.
            let written = move_json_note(&moved.html, from, to).unwrap_or(moved.html);
            *tag.borrow_mut() = cas::tag_of(written.as_bytes());
            *pages.borrow_mut() = (html.to_owned(), written.clone());
            Ok(written)
        })?;
        // So do the anchors of the drafts the app keeps.
        let (before, after) = pages.into_inner();
        let anchors =
            crate::slide_follow::follow_anchors(&before, &after, Some(&places), &req.anchors);
        Ok((file, version, previous, stale.get(), tag.into_inner(), anchors))
    })
    .await?;
    Ok(ApiJson(MoveSlideResponse {
        file,
        version,
        previous_version_id: Some(previous.id),
        numbering_stale: stale,
        tag,
        anchors,
    }))
}

async fn deliverable(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<ApiJson<DeliverableResponse>> {
    let run = state.runs.registry.get(&id).ok_or_else(|| {
        ApiErr::new(
            StatusCode::NOT_FOUND,
            ErrorCode::RunNotFound,
            "run not found",
        )
    })?;
    let end = run.end_payload();
    let project_id = run.meta().project_id.clone();
    let res = blocking(&state, move |s| {
        let checked = check_run(s, &id, project_id.as_deref(), end);
        // Local log only: how often a run writes another page than its
        // entry (the Studio then opens that page instead of warning).
        let other_page = wrote_other_page(
            &checked.touched,
            checked.dir.as_deref(),
            checked.res.entry_file.as_deref(),
        );
        tracing::info!(validation = ?checked.res.validation, other_page, "deliverable checked");
        Ok(checked.res)
    })
    .await?;
    Ok(ApiJson(res))
}

/// A finished run's deliverable check with what it read.
struct Checked {
    res: DeliverableResponse,
    project: Option<Project>,
    dir: Option<PathBuf>,
    touched: Vec<String>,
    /// The page of an accepted kind this run wrote, when it wrote one only.
    only_page: Option<String>,
}

/// The deliverable check of run `run_id`, from its end and the project
/// folder as it is now.
fn check_run(
    s: &Store,
    run_id: &str,
    project_id: Option<&str>,
    end: Option<od_contracts::RunEndPayload>,
) -> Checked {
    let succeeded = end
        .as_ref()
        .is_some_and(|e| e.status == RunStatus::Succeeded);
    let mut touched = end.map(|e| e.artifact_paths).unwrap_or_default();
    // What its media tasks rendered (`od media generate`) is the run's
    // output too: a Motion run delivers the MP4.
    for path in crate::routes::w3::media_tasks::run_outputs(s, run_id) {
        if !touched.contains(&path) {
            touched.push(path);
        }
    }
    let project = project_id.and_then(|p| s.get_project(p).ok());
    let listing = project.as_ref().and_then(|p| {
        let dir = s.project_root(p).ok()?.dir;
        let files = s.list_files(&p.id).ok()?;
        Some((dir, files))
    });
    let res = validate(&RunFacts {
        succeeded,
        touched: &touched,
        project: project.as_ref(),
        listing: listing.as_ref().map(|(d, f)| (d.as_path(), f.as_slice())),
    });
    let only_page = project
        .as_ref()
        .zip(listing.as_ref())
        .and_then(|(p, (dir, files))| {
            let rel: HashSet<String> = touched.iter().filter_map(|t| relative_to(dir, t)).collect();
            only_page(files, accepted_kinds(p), &rel)
        });
    Checked {
        res,
        project,
        dir: listing.map(|(d, _)| d),
        touched,
        only_page,
    }
}

/// When a run ends, the project's `entryFile` follows the page it
/// delivered (see [`next_entry`]), so the next turns, the cover, export and
/// handoff open that page, not a guess among several. Here, not in
/// `GET …/deliverable`: a GET only reads.
pub(crate) fn pin_entry(
    s: &Store,
    run_id: &str,
    project_id: &str,
    end: Option<od_contracts::RunEndPayload>,
) {
    let Checked {
        res,
        project,
        only_page,
        ..
    } = check_run(s, run_id, Some(project_id), end);
    let Some(project) = project else {
        return;
    };
    let meta = project.metadata.as_ref();
    let Some(entry) = next_entry(&res, meta, only_page.as_deref()) else {
        return;
    };
    let seen = meta.and_then(|m| m.entry_file.clone());
    // Read again so that metadata changed during the check is kept, and an
    // entry set meanwhile is not replaced.
    let Ok(fresh) = s.get_project(project_id) else {
        return;
    };
    let Some(meta) = with_entry(fresh.metadata, seen.as_deref(), entry) else {
        return;
    };
    let patch = od_contracts::UpdateProjectRequest {
        metadata: Some(Some(meta)),
        ..od_contracts::UpdateProjectRequest::default()
    };
    if let Err(err) = s.update_project(project_id, patch) {
        tracing::warn!(run = %run_id, error = %err, "could not keep the entry file");
    }
}

/// The `entryFile` a run's verdict `res` leaves the project with, when it
/// changes; `meta` is the project's metadata, `only_page` the one page of
/// an accepted kind the run wrote.
/// - A valid run whose entry is not `entryFile` (none, or a file gone)
///   keeps its entry. A root `index.html` with nothing declared is left
///   undeclared: inference always finds it first.
/// - A run that left an entry the daemon set itself (`entryPinned`) and
///   wrote one other page moves the entry to that page (`cafe.html` →
///   `cafe-v2.html`). An entry set otherwise stays.
/// - Any other verdict (another kind, unreadable, nothing written) changes
///   nothing.
fn next_entry(
    res: &DeliverableResponse,
    meta: Option<&od_contracts::ProjectMetadata>,
    only_page: Option<&str>,
) -> Option<String> {
    let declared = meta.and_then(|m| m.entry_file.as_deref());
    if res.valid {
        let entry = res.entry_file.as_deref()?;
        let undeclared_index = declared.is_none() && entry == "index.html";
        return (Some(entry) != declared && !undeclared_index).then(|| entry.to_owned());
    }
    let pinned_by_us =
        meta.is_some_and(|m| m.entry_pinned.is_some() && m.entry_pinned == m.entry_file);
    let page = only_page.filter(|p| Some(*p) != declared)?;
    (res.validation == DeliverableValidation::EntryNotTouched && pinned_by_us)
        .then(|| page.to_owned())
}

/// `fresh` (the project's metadata read again) with `entry` as its entry
/// file, marked as set by the daemon (`entryPinned`); `None` when its entry
/// file is no longer `seen` (what the check read): set meanwhile, it is kept.
fn with_entry(
    fresh: Option<od_contracts::ProjectMetadata>,
    seen: Option<&str>,
    entry: String,
) -> Option<od_contracts::ProjectMetadata> {
    let mut meta = fresh.unwrap_or_default();
    if meta.entry_file.as_deref() != seen {
        return None;
    }
    meta.entry_pinned = Some(entry.clone());
    meta.entry_file = Some(entry);
    Some(meta)
}

/// What the deliverable check reads about a finished run.
struct RunFacts<'a> {
    succeeded: bool,
    /// Absolute (or project-relative) paths the run wrote.
    touched: &'a [String],
    project: Option<&'a Project>,
    /// Project folder and its files; `None` when it cannot be listed.
    listing: Option<(&'a FsPath, &'a [ProjectFile])>,
}

fn verdict(validation: DeliverableValidation, entry: Option<&ProjectFile>) -> DeliverableResponse {
    DeliverableResponse {
        valid: validation == DeliverableValidation::Valid,
        validation,
        entry_file: entry.map(|f| f.path.clone()),
        artifact_kind: entry.map(|f| f.kind),
    }
}

/// The file kinds a project delivers as its entry; `None` accepts any.
fn accepted_kinds(project: &Project) -> Option<&'static [FileKind]> {
    let meta = project.metadata.as_ref()?;
    let hyperframes = meta.intent.as_deref() == Some("hyperframes")
        || meta.extra.get("videoModel").and_then(|v| v.as_str()) == Some("hyperframes");
    Some(match meta.kind? {
        ProjectKind::Prototype | ProjectKind::Template => &[FileKind::Html],
        ProjectKind::Deck => &[FileKind::Html, FileKind::Presentation, FileKind::Pdf],
        ProjectKind::Image => &[FileKind::Image],
        ProjectKind::Video if hyperframes => &[FileKind::Video, FileKind::Html],
        ProjectKind::Video => &[FileKind::Video],
        ProjectKind::Audio => &[FileKind::Audio],
        ProjectKind::Other => return None,
    })
}

/// A relative path with no empty, `.` or `..` segment.
fn safe_relative(path: &str) -> Option<String> {
    let p = path.trim().replace('\\', "/");
    let ok = !p.is_empty()
        && !p.starts_with('/')
        && p.split('/').all(|s| !s.is_empty() && s != "." && s != "..");
    ok.then_some(p)
}

/// The entry when none is declared: root `index.html`, else the only root
/// HTML file, else the only file of an accepted kind, else the only file.
fn inferred_entry<'f>(
    files: &'f [ProjectFile],
    accepted: Option<&[FileKind]>,
) -> Option<&'f ProjectFile> {
    let only = |mut it: Vec<&'f ProjectFile>| (it.len() == 1).then(|| it.remove(0));
    files
        .iter()
        .find(|f| f.path == "index.html")
        .or_else(|| {
            only(
                files
                    .iter()
                    .filter(|f| !f.path.contains('/') && f.kind == FileKind::Html)
                    .collect(),
            )
        })
        .or_else(|| {
            accepted
                .and_then(|kinds| only(files.iter().filter(|f| kinds.contains(&f.kind)).collect()))
        })
        .or_else(|| only(files.iter().collect()))
}

/// The entry when inference finds none (pages named after their content
/// beside older ones, pages only in folders): the file of an accepted kind
/// (any HTML page when the project names no kind) that this run wrote. Of
/// several, an `index.html`, else the one written last, else by path.
fn written_entry<'f>(
    files: &'f [ProjectFile],
    accepted: Option<&[FileKind]>,
    touched: &HashSet<String>,
) -> Option<&'f ProjectFile> {
    let is_index = |f: &ProjectFile| f.path == "index.html" || f.path.ends_with("/index.html");
    written_pages(files, accepted, touched).max_by(|a, b| {
        is_index(a)
            .cmp(&is_index(b))
            .then(a.mtime.total_cmp(&b.mtime))
            .then_with(|| b.path.cmp(&a.path))
    })
}

/// The page of an accepted kind the run wrote, when it wrote that one only.
fn only_page(
    files: &[ProjectFile],
    accepted: Option<&[FileKind]>,
    touched: &HashSet<String>,
) -> Option<String> {
    let mut pages = written_pages(files, accepted, touched);
    let page = pages.next()?;
    pages.next().is_none().then(|| page.path.clone())
}

/// The files of an accepted kind (any HTML page when the project names no
/// kind) among `touched`, the project-relative paths a run wrote.
fn written_pages<'f>(
    files: &'f [ProjectFile],
    accepted: Option<&[FileKind]>,
    touched: &HashSet<String>,
) -> impl Iterator<Item = &'f ProjectFile> {
    let fits =
        move |f: &ProjectFile| accepted.map_or(f.kind == FileKind::Html, |k| k.contains(&f.kind));
    files
        .iter()
        .filter(move |f| fits(f) && touched.contains(&f.path))
}

/// `path` relative to `dir`, both resolved through symlinks (macOS temp
/// folders live under `/private`). `None` outside `dir`.
fn relative_to(dir: &FsPath, path: &str) -> Option<String> {
    let p = PathBuf::from(path);
    let abs = if p.is_absolute() { p } else { dir.join(p) };
    let canon = |x: &FsPath| std::fs::canonicalize(x).unwrap_or_else(|_| x.to_path_buf());
    let rel = canon(&abs).strip_prefix(canon(dir)).ok()?.to_path_buf();
    let rel = rel.to_string_lossy().replace('\\', "/");
    safe_relative(&rel)
}

/// Whether the run wrote an HTML page other than `entry`, comparing paths
/// relative to the project folder `dir` (`old/index.html` is not
/// `index.html`). A page outside the folder is another page.
fn wrote_other_page(touched: &[String], dir: Option<&FsPath>, entry: Option<&str>) -> bool {
    touched
        .iter()
        .filter(|t| t.ends_with(".html") || t.ends_with(".htm"))
        .any(|t| {
            let rel = dir.and_then(|d| relative_to(d, t));
            entry.is_none_or(|e| rel.as_deref() != Some(e))
        })
}

/// Whether the entry page links to a page the run wrote (a multi-page
/// prototype where this turn changed another page).
fn links_to_touched(dir: &FsPath, entry: &str, touched: &HashSet<String>) -> bool {
    let Ok(html) = std::fs::read_to_string(dir.join(entry)) else {
        return false;
    };
    let base = entry.rsplit_once('/').map_or("", |(d, _)| d);
    touched
        .iter()
        .filter(|t| t.ends_with(".html") || t.ends_with(".htm"))
        .any(|t| {
            let local = if base.is_empty() {
                t.as_str()
            } else {
                t.strip_prefix(base)
                    .and_then(|r| r.strip_prefix('/'))
                    .unwrap_or(t)
            };
            [
                format!("href=\"{local}"),
                format!("href=\"./{local}"),
                format!("href='{local}"),
            ]
            .iter()
            .any(|needle| html.contains(needle.as_str()))
        })
}

/// The run-scoped deliverable check of the original app
/// (`run-deliverable-validation.ts`): the run succeeded, wrote files, and
/// one canonical entry of the right kind exists, was written by this run,
/// and can be read.
fn validate(facts: &RunFacts<'_>) -> DeliverableResponse {
    use DeliverableValidation as V;
    if !facts.succeeded {
        return verdict(V::NotSucceeded, None);
    }
    if facts.touched.is_empty() {
        return verdict(V::NoArtifact, None);
    }
    let (Some(project), Some((dir, files))) = (facts.project, facts.listing) else {
        return verdict(V::ProjectMissing, None);
    };
    let meta = project.metadata.as_ref();
    let accepted = accepted_kinds(project);
    let declared = meta
        .and_then(|m| m.entry_file.as_deref())
        .and_then(safe_relative);
    let motion: Vec<&ProjectFile> =
        if meta.and_then(|m| m.intent.as_deref()) == Some("motion-design") {
            files.iter().filter(|f| f.kind == FileKind::Html).collect()
        } else {
            Vec::new()
        };
    let touched: HashSet<String> = facts
        .touched
        .iter()
        .filter_map(|t| relative_to(dir, t))
        .collect();
    // A declared entry renamed or deleted since is found again.
    let selected = declared
        .as_ref()
        .and_then(|d| files.iter().find(|f| &f.path == d))
        .or_else(|| (motion.len() == 1).then(|| motion[0]))
        .or_else(|| inferred_entry(files, accepted))
        .or_else(|| written_entry(files, accepted, &touched));
    let Some(entry) = selected else {
        return verdict(V::EntryMissing, None);
    };
    if !touched.contains(&entry.path) {
        let prototype = meta.and_then(|m| m.kind) == Some(ProjectKind::Prototype);
        let linked = prototype
            && entry.kind == FileKind::Html
            && links_to_touched(dir, &entry.path, &touched);
        if !linked {
            return verdict(V::EntryNotTouched, Some(entry));
        }
    }
    if accepted.is_some_and(|kinds| !kinds.contains(&entry.kind)) {
        return verdict(V::TypeMismatch, Some(entry));
    }
    let readable = relative_to(dir, &entry.path).is_some()
        && std::fs::File::open(dir.join(&entry.path))
            .and_then(|f| f.metadata())
            .is_ok_and(|m| m.is_file());
    if !readable {
        return verdict(V::EntryUnreadable, Some(entry));
    }
    verdict(V::Valid, Some(entry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use od_contracts::ProjectMetadata;

    fn file(path: &str, kind: FileKind) -> ProjectFile {
        serde_json::from_value(serde_json::json!({
            "name": path.rsplit('/').next().unwrap(),
            "path": path,
            "type": "file",
            "size": 1,
            "mtime": 0.0,
            "kind": kind,
            "mime": "text/html",
        }))
        .unwrap()
    }

    fn project(kind: Option<ProjectKind>, entry: Option<&str>) -> Project {
        serde_json::from_value(serde_json::json!({
            "id": "p", "name": "p", "skillId": null, "designSystemId": null,
            "createdAt": 0, "updatedAt": 0,
            "metadata": ProjectMetadata {
                kind,
                entry_file: entry.map(str::to_owned),
                ..ProjectMetadata::default()
            },
        }))
        .unwrap()
    }

    struct Fixture {
        dir: tempfile::TempDir,
        files: Vec<ProjectFile>,
    }

    impl Fixture {
        fn new(files: &[(&str, FileKind, &str)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            for (path, _, body) in files {
                let p = dir.path().join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, body).unwrap();
            }
            let files = files.iter().map(|(p, k, _)| file(p, *k)).collect();
            Self { dir, files }
        }

        fn abs(&self, rel: &str) -> String {
            self.dir.path().join(rel).to_string_lossy().into_owned()
        }

        fn check(&self, project: &Project, touched: &[String]) -> DeliverableResponse {
            validate(&RunFacts {
                succeeded: true,
                touched,
                project: Some(project),
                listing: Some((self.dir.path(), &self.files)),
            })
        }
    }

    use DeliverableValidation as V;

    #[test]
    fn run_gates_come_first() {
        let p = project(Some(ProjectKind::Prototype), None);
        let base = RunFacts {
            succeeded: false,
            touched: &[],
            project: Some(&p),
            listing: None,
        };
        assert_eq!(validate(&base).validation, V::NotSucceeded);
        let ok = RunFacts {
            succeeded: true,
            ..base
        };
        assert_eq!(validate(&ok).validation, V::NoArtifact);
        let t = ["/x/index.html".to_owned()];
        let missing = RunFacts { touched: &t, ..ok };
        assert_eq!(validate(&missing).validation, V::ProjectMissing);
    }

    #[test]
    fn prototype_entry_written_by_the_run_is_valid() {
        let fx = Fixture::new(&[
            ("index.html", FileKind::Html, "<h1>x</h1>"),
            ("a.css", FileKind::Code, "p{}"),
        ]);
        let p = project(Some(ProjectKind::Prototype), None);
        let res = fx.check(&p, &[fx.abs("index.html")]);
        assert_eq!(res.validation, V::Valid);
        assert!(res.valid);
        assert_eq!(res.entry_file.as_deref(), Some("index.html"));
        assert_eq!(res.artifact_kind, Some(FileKind::Html));
        // Relative paths and paths outside the folder.
        assert_eq!(fx.check(&p, &["index.html".into()]).validation, V::Valid);
        assert_eq!(
            fx.check(&p, &["/elsewhere/index.html".into()]).validation,
            V::EntryNotTouched
        );
        assert_eq!(
            fx.check(&p, &[fx.abs("a.css")]).validation,
            V::EntryNotTouched
        );
    }

    #[test]
    fn another_page_is_told_apart_by_its_whole_path() {
        let fx = Fixture::new(&[
            ("index.html", FileKind::Html, "<h1>x</h1>"),
            ("old/index.html", FileKind::Html, "<h1>old</h1>"),
        ]);
        let dir = Some(fx.dir.path());
        let other = |t: &[String]| wrote_other_page(t, dir, Some("index.html"));
        assert!(!other(&[fx.abs("index.html")]));
        assert!(!other(&["index.html".into(), fx.abs("a.css")]));
        assert!(other(&[fx.abs("old/index.html")]));
        assert!(other(&["old/index.html".into()]));
        assert!(other(&["/elsewhere/index.html".into()]));
        assert!(wrote_other_page(&[fx.abs("index.html")], dir, None));
    }

    #[test]
    fn linked_page_counts_for_prototypes() {
        let fx = Fixture::new(&[
            (
                "index.html",
                FileKind::Html,
                "<a href=\"about.html\">About</a>",
            ),
            ("about.html", FileKind::Html, "<h1>About</h1>"),
            ("other.html", FileKind::Html, "<h1>Other</h1>"),
        ]);
        let p = project(Some(ProjectKind::Prototype), None);
        assert_eq!(fx.check(&p, &[fx.abs("about.html")]).validation, V::Valid);
        assert_eq!(
            fx.check(&p, &[fx.abs("other.html")]).validation,
            V::EntryNotTouched
        );
        let deck = project(Some(ProjectKind::Deck), None);
        assert_eq!(
            fx.check(&deck, &[fx.abs("about.html")]).validation,
            V::EntryNotTouched
        );
    }

    #[test]
    fn declared_entry_kind_and_inference() {
        let fx = Fixture::new(&[
            (
                "deck.html",
                FileKind::Html,
                "<section class=slide></section>",
            ),
            ("cover.png", FileKind::Image, "png"),
        ]);
        let declared = project(Some(ProjectKind::Deck), Some("deck.html"));
        assert_eq!(
            fx.check(&declared, &[fx.abs("deck.html")]).validation,
            V::Valid
        );
        // A declared entry gone: inference picks deck.html.
        let gone = project(Some(ProjectKind::Deck), Some("missing.html"));
        assert_eq!(fx.check(&gone, &[fx.abs("deck.html")]).validation, V::Valid);
        let escape = project(Some(ProjectKind::Deck), Some("../deck.html"));
        // An unsafe declared entry is ignored: inference picks deck.html.
        assert_eq!(
            fx.check(&escape, &[fx.abs("deck.html")]).validation,
            V::Valid
        );
        let image = project(Some(ProjectKind::Image), None);
        // Only root HTML file wins inference; an image project wants images.
        assert_eq!(
            fx.check(&image, &[fx.abs("deck.html")]).validation,
            V::TypeMismatch
        );
        let other = project(Some(ProjectKind::Other), None);
        assert_eq!(
            fx.check(&other, &[fx.abs("deck.html")]).validation,
            V::Valid
        );
        let two = Fixture::new(&[
            ("a.html", FileKind::Html, "a"),
            ("b.html", FileKind::Html, "b"),
        ]);
        // Two root pages and nothing declared: the one the run wrote.
        assert_eq!(
            two.check(&project(None, None), &[two.abs("a.html")])
                .entry_file
                .as_deref(),
            Some("a.html")
        );
    }

    /// A prototype named after its content next to older pages (no
    /// `index.html`, no `entryFile`): the page the run wrote is the entry.
    #[test]
    fn of_several_root_pages_the_one_the_run_wrote_is_the_entry() {
        let fx = Fixture::new(&[
            ("may-cafe-investor-deck.html", FileKind::Html, "deck"),
            ("draft.html", FileKind::Html, "draft"),
            ("old-version.html", FileKind::Html, "old"),
            ("style.css", FileKind::Code, "p{}"),
        ]);
        let p = project(Some(ProjectKind::Prototype), None);
        let res = fx.check(
            &p,
            &[fx.abs("may-cafe-investor-deck.html"), fx.abs("style.css")],
        );
        assert_eq!(res.validation, V::Valid, "{res:?}");
        assert_eq!(
            res.entry_file.as_deref(),
            Some("may-cafe-investor-deck.html")
        );
        // No kind on the project: still the page it wrote.
        let res = fx.check(&project(None, None), &[fx.abs("draft.html")]);
        assert_eq!(res.entry_file.as_deref(), Some("draft.html"));
        // A run that wrote only CSS names no page: still nothing to pick.
        let res = fx.check(&p, &[fx.abs("style.css")]);
        assert_eq!(res.validation, V::EntryMissing);
    }

    /// `entryFile` names a page renamed or deleted since: the entry is
    /// found again, never "missing" while the run wrote a page.
    #[test]
    fn a_declared_entry_gone_is_found_again() {
        let fx = Fixture::new(&[
            ("deck-v2.html", FileKind::Html, "v2"),
            ("notes.html", FileKind::Html, "notes"),
        ]);
        let p = project(Some(ProjectKind::Deck), Some("deck.html"));
        let res = fx.check(&p, &[fx.abs("deck-v2.html")]);
        assert_eq!(res.validation, V::Valid, "{res:?}");
        assert_eq!(res.entry_file.as_deref(), Some("deck-v2.html"));
        // One page left: inference takes it.
        let one = Fixture::new(&[("renamed.html", FileKind::Html, "x")]);
        let res = one.check(&p, &[one.abs("renamed.html")]);
        assert_eq!(res.entry_file.as_deref(), Some("renamed.html"));
        assert_eq!(res.validation, V::Valid);
    }

    /// Pages only in folders (`site/`, `old/`): the one the run wrote.
    #[test]
    fn a_page_the_run_wrote_in_a_folder_is_the_entry() {
        let fx = Fixture::new(&[
            ("site/about.html", FileKind::Html, "about"),
            ("old/index.html", FileKind::Html, "old"),
            ("site/app.js", FileKind::Code, "1"),
        ]);
        let p = project(Some(ProjectKind::Prototype), None);
        let res = fx.check(&p, &[fx.abs("site/about.html"), fx.abs("site/app.js")]);
        assert_eq!(res.validation, V::Valid, "{res:?}");
        assert_eq!(res.entry_file.as_deref(), Some("site/about.html"));
    }

    /// Several pages written in one run: an `index.html` among them, else
    /// the one written last, else by path (the listing's order is not).
    #[test]
    fn of_several_pages_written_index_then_the_newest() {
        let mut fx = Fixture::new(&[
            ("site/about.html", FileKind::Html, "a"),
            ("site/index.html", FileKind::Html, "i"),
            ("site/contact.html", FileKind::Html, "c"),
        ]);
        let p = project(Some(ProjectKind::Prototype), None);
        let all = ["site/about.html", "site/index.html", "site/contact.html"].map(|f| fx.abs(f));
        let res = fx.check(&p, &all);
        assert_eq!(res.entry_file.as_deref(), Some("site/index.html"));
        let two = [fx.abs("site/about.html"), fx.abs("site/contact.html")];
        assert_eq!(
            fx.check(&p, &two).entry_file.as_deref(),
            Some("site/about.html"),
            "same time: by path"
        );
        fx.files[2].mtime = 5.0;
        assert_eq!(
            fx.check(&p, &two).entry_file.as_deref(),
            Some("site/contact.html"),
            "the newest"
        );
        // A page of the wrong kind is not picked for an image project.
        let img = Fixture::new(&[
            ("a.png", FileKind::Image, "a"),
            ("b.png", FileKind::Image, "b"),
            ("page.html", FileKind::Html, "p"),
            ("other.html", FileKind::Html, "o"),
        ]);
        let image = project(Some(ProjectKind::Image), None);
        let res = img.check(&image, &[img.abs("page.html"), img.abs("b.png")]);
        assert_eq!(res.entry_file.as_deref(), Some("b.png"));
        assert_eq!(res.validation, V::Valid);
    }

    /// The entry is kept over metadata read again: other fields changed
    /// meanwhile stay, an entry set meanwhile (a Motion render) is not
    /// replaced.
    #[test]
    fn keeping_the_entry_changes_nothing_set_meanwhile() {
        let meta = |entry: Option<&str>, kind| ProjectMetadata {
            kind,
            entry_file: entry.map(str::to_owned),
            ..ProjectMetadata::default()
        };
        let kept = with_entry(
            Some(meta(None, Some(ProjectKind::Deck))),
            None,
            "deck.html".into(),
        )
        .unwrap();
        assert_eq!(kept.entry_file.as_deref(), Some("deck.html"));
        assert_eq!(kept.entry_pinned.as_deref(), Some("deck.html"));
        assert_eq!(kept.kind, Some(ProjectKind::Deck));
        let gone = with_entry(
            Some(meta(Some("old.html"), None)),
            Some("old.html"),
            "new.html".into(),
        );
        assert_eq!(gone.unwrap().entry_file.as_deref(), Some("new.html"));
        assert!(with_entry(Some(meta(Some("film.mp4"), None)), None, "a.html".into()).is_none());
        assert_eq!(
            with_entry(None, None, "a.html".into())
                .unwrap()
                .entry_file
                .as_deref(),
            Some("a.html")
        );
    }

    fn verdict_of(v: DeliverableValidation, entry: &str) -> DeliverableResponse {
        DeliverableResponse {
            valid: v == V::Valid,
            validation: v,
            entry_file: Some(entry.to_owned()),
            artifact_kind: Some(FileKind::Html),
        }
    }

    fn meta_of(entry: Option<&str>, pinned: Option<&str>) -> ProjectMetadata {
        ProjectMetadata {
            entry_file: entry.map(str::to_owned),
            entry_pinned: pinned.map(str::to_owned),
            ..ProjectMetadata::default()
        }
    }

    /// A valid run keeps its entry when none is declared or the declared
    /// one is gone; a root `index.html` stays undeclared.
    #[test]
    fn a_valid_run_keeps_its_entry() {
        let valid = verdict_of(V::Valid, "cafe.html");
        assert_eq!(next_entry(&valid, None, None).as_deref(), Some("cafe.html"));
        let gone = meta_of(Some("old.html"), None);
        assert_eq!(
            next_entry(&valid, Some(&gone), None).as_deref(),
            Some("cafe.html")
        );
        let same = meta_of(Some("cafe.html"), None);
        assert_eq!(next_entry(&valid, Some(&same), None), None);
        let index = verdict_of(V::Valid, "index.html");
        assert_eq!(next_entry(&index, None, Some("index.html")), None);
        assert_eq!(
            next_entry(&index, Some(&gone), None).as_deref(),
            Some("index.html"),
            "an entry gone is replaced, index.html too"
        );
    }

    /// A run that did not deliver keeps nothing: no entry of another kind,
    /// none it did not write, none it could not read (the `valid` guard).
    #[test]
    fn a_run_that_did_not_deliver_keeps_no_entry() {
        for v in [
            V::EntryNotTouched,
            V::TypeMismatch,
            V::EntryUnreadable,
            V::NoArtifact,
        ] {
            let res = verdict_of(v, "deck.html");
            assert_eq!(next_entry(&res, None, None), None, "{v:?}");
            assert_eq!(next_entry(&res, None, Some("page.html")), None, "{v:?}");
            // Metadata with no entry and no mark is not an entry we set.
            let blank = meta_of(None, None);
            assert_eq!(
                next_entry(&res, Some(&blank), Some("page.html")),
                None,
                "{v:?}"
            );
            let users = meta_of(Some("deck.html"), None);
            assert_eq!(
                next_entry(&res, Some(&users), Some("page.html")),
                None,
                "{v:?}"
            );
        }
    }

    /// An entry the daemon set follows the one page a later run wrote; an
    /// entry set otherwise (user, import, a Motion render) stays.
    #[test]
    fn an_entry_the_daemon_set_follows_the_newest_page() {
        let untouched = verdict_of(V::EntryNotTouched, "cafe.html");
        let ours = meta_of(Some("cafe.html"), Some("cafe.html"));
        assert_eq!(
            next_entry(&untouched, Some(&ours), Some("cafe-v2.html")).as_deref(),
            Some("cafe-v2.html")
        );
        // Several pages written (no `only_page`) or none: it stays.
        assert_eq!(next_entry(&untouched, Some(&ours), None), None);
        // Set by someone else since the daemon set it: it stays.
        let reset = meta_of(Some("film.mp4"), Some("cafe.html"));
        assert_eq!(
            next_entry(&untouched, Some(&reset), Some("cafe-v2.html")),
            None
        );
        let users = meta_of(Some("cafe.html"), None);
        assert_eq!(
            next_entry(&untouched, Some(&users), Some("cafe-v2.html")),
            None
        );
        // Only after "not touched": a page of another kind does not move it.
        let mismatch = verdict_of(V::TypeMismatch, "cafe.html");
        assert_eq!(
            next_entry(&mismatch, Some(&ours), Some("cafe-v2.html")),
            None
        );
    }

    #[test]
    fn only_one_page_written_is_the_page_to_follow() {
        let fx = Fixture::new(&[
            ("cafe-v2.html", FileKind::Html, "2"),
            ("cafe-v3.html", FileKind::Html, "3"),
            ("a.css", FileKind::Code, "p{}"),
        ]);
        let set = |xs: &[&str]| xs.iter().map(|x| (*x).to_owned()).collect::<HashSet<_>>();
        let html: Option<&[FileKind]> = Some(&[FileKind::Html]);
        assert_eq!(
            only_page(&fx.files, html, &set(&["cafe-v2.html", "a.css"])).as_deref(),
            Some("cafe-v2.html")
        );
        assert_eq!(
            only_page(&fx.files, html, &set(&["cafe-v2.html", "cafe-v3.html"])),
            None
        );
        assert_eq!(only_page(&fx.files, html, &set(&["a.css"])), None);
    }

    #[test]
    fn unreadable_entry() {
        let fx = Fixture::new(&[("index.html", FileKind::Html, "x")]);
        std::fs::remove_file(fx.dir.path().join("index.html")).unwrap();
        std::fs::create_dir(fx.dir.path().join("index.html")).unwrap();
        let p = project(Some(ProjectKind::Prototype), None);
        assert_eq!(
            fx.check(&p, &[fx.abs("index.html")]).validation,
            V::EntryUnreadable
        );
    }
}
