//! Preview tools (spec 1.2). Mounted with one `merge` in [`crate::router`].
//!
//! - `POST /api/artifacts/lint`: anti-slop lint of posted HTML.
//! - `GET /api/projects/:id/lint/<path>`: the same for a project file.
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
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use od_contracts::speaker_notes::move_json_note;
use od_contracts::{
    DeliverableResponse, DeliverableValidation, ErrorCode, FileKind, LintRequest, LintResponse,
    MoveSlideRequest, MoveSlideResponse, Project, ProjectFile, ProjectKind, RunStatus,
    SlidesResponse, SourceEditRequest, SourceEditResponse,
};
use od_preview::lint::{lint_artifact, render_for_agent};
use od_preview::slide_order::{move_slide, moved_place, moved_selector, slide_count};
use od_preview::source_patch::{PatchError, apply_edits};
use od_store::Store;
use std::collections::HashSet;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

/// Label of the version an edit in the preview creates.
const DEFAULT_EDIT_LABEL: &str = "Edited in preview";
/// Edits accepted in one request.
const MAX_EDITS: usize = 200;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/artifacts/lint", post(lint_posted))
        .route("/api/projects/{id}/lint/{*path}", get(lint_file))
        .route("/api/projects/{id}/source-edits", post(source_edits))
        .route("/api/projects/{id}/slides/move", post(move_slide_route))
        .route("/api/projects/{id}/slides/{*path}", get(slides))
        .route("/api/runs/{id}/deliverable", get(deliverable))
}

fn lint_response(html: &str) -> LintResponse {
    let findings = lint_artifact(html);
    let agent_message = render_for_agent(&findings);
    LintResponse {
        findings,
        agent_message,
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
    let res = blocking(&state, move |s| {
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
    .await?;
    Ok(ApiJson(res))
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
        | PatchError::TagMismatch { .. }
        | PatchError::NoEndTag => {
            ApiErr::new(StatusCode::CONFLICT, ErrorCode::Conflict, err.to_string())
        }
    }
}

async fn source_edits(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<SourceEditRequest>,
) -> ApiResult<ApiJson<SourceEditResponse>> {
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
    let (file, version, previous) = blocking(&state, move |s| {
        // The drafts' images it puts in the page are the page's before it
        // is written: a release after this deletes none of them.
        let taken = s.take_draft_uploads(&id, &req.claim)?;
        // Once the new text is made, the page may be written even if a
        // later step fails (its version: the page is put back then, but
        // putting back can fail too): the images stay the page's, kept
        // rather than released. Only a write that failed before that gives
        // them back.
        let made = std::cell::Cell::new(false);
        let res = s.edit_html_tracked(&id, &req.file, &label, |html| {
            let out = apply_edits(html, &req.edits).map_err(patch_err)?;
            made.set(true);
            Ok(out)
        });
        if res.is_err() && !made.get() {
            s.give_back_draft_uploads(&id, taken);
        }
        res
    })
    .await?;
    Ok(ApiJson(SourceEditResponse {
        file,
        version,
        previous_version_id: Some(previous.id),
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
    let (file, version, previous, stale, tag) = blocking(&state, move |s| {
        let stale = std::cell::Cell::new(false);
        let tag = std::cell::RefCell::new(String::new());
        let pages = std::cell::RefCell::new((String::new(), String::new()));
        let (file, version, previous) = s.edit_html_tracked(&id, &req.file, &label, |html| {
            // Under the history's lock: nothing lands between this compare
            // and the write.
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
        // The comments on its slides follow (place, and the selector's step
        // through the slide): after the page is written, as od-store does,
        // so one that cannot follow is logged, not a failed move.
        let (before, after) = pages.into_inner();
        let (from, to) = (req.from as usize, req.to as usize);
        let followed = s.move_comment_slides(&id, &file.path, |slide, selector| {
            let old = slide as usize;
            let new = moved_place(old, from, to);
            (new != old).then(|| {
                let selector = moved_selector(&before, &after, selector, old, new)
                    .unwrap_or_else(|| selector.to_owned());
                (u32::try_from(new).unwrap_or(slide), selector)
            })
        });
        if let Err(err) = followed {
            tracing::warn!(file = %file.path, error = %err, "the comments of a moved slide cannot follow it");
        }
        Ok((file, version, previous, stale.get(), tag.into_inner()))
    })
    .await?;
    Ok(ApiJson(MoveSlideResponse {
        file,
        version,
        previous_version_id: Some(previous.id),
        numbering_stale: stale,
        tag,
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
    Checked {
        res,
        project,
        dir: listing.map(|(d, _)| d),
        touched,
    }
}

/// When a run ends: a project with no `entryFile` (or one naming a file
/// gone since) takes the entry this run delivered, so the next turns, the
/// cover, export and handoff all open that page, not a guess among several.
/// Here, not in `GET …/deliverable`: a GET only reads.
pub(crate) fn pin_entry(
    s: &Store,
    run_id: &str,
    project_id: &str,
    end: Option<od_contracts::RunEndPayload>,
) {
    let Checked { res, project, .. } = check_run(s, run_id, Some(project_id), end);
    let (Some(entry), Some(project)) = (res.entry_file.filter(|_| res.valid), project) else {
        return;
    };
    let seen = project.metadata.and_then(|m| m.entry_file);
    if seen.as_deref() == Some(entry.as_str()) {
        return;
    }
    // A declared entry still there is the one `validate` picked: only a
    // missing or gone one gets here. Read again so that metadata changed
    // during the check is kept, and an entry set meanwhile is not replaced.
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

/// `fresh` (the project's metadata read again) with `entry` as its entry
/// file; `None` when its entry file is no longer `seen` (what the check
/// read): set meanwhile, it is kept.
fn with_entry(
    fresh: Option<od_contracts::ProjectMetadata>,
    seen: Option<&str>,
    entry: String,
) -> Option<od_contracts::ProjectMetadata> {
    let mut meta = fresh.unwrap_or_default();
    if meta.entry_file.as_deref() != seen {
        return None;
    }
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
    let fits = |f: &ProjectFile| accepted.map_or(f.kind == FileKind::Html, |k| k.contains(&f.kind));
    let is_index = |f: &ProjectFile| f.path == "index.html" || f.path.ends_with("/index.html");
    files
        .iter()
        .filter(|f| fits(f) && touched.contains(&f.path))
        .max_by(|a, b| {
            is_index(a)
                .cmp(&is_index(b))
                .then(a.mtime.total_cmp(&b.mtime))
                .then_with(|| b.path.cmp(&a.path))
        })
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
