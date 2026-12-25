//! Export routes (spec 1.3, 2.2, 4.2) and the active-project channel used by
//! `od mcp` (spec 2.5). Mounted with one `merge` in [`crate::router`].
//!
//! - `GET  /api/projects/:id/archive[?root=dir]`: streamed ZIP.
//! - `POST /api/projects/:id/export/html`: one-file HTML (413 over limits).
//! - `POST /api/projects/:id/export/{pdf,pdf-image,image,pptx}`: through the
//!   [`Renderer`] (Chrome via `od-render-cdp` by default).
//! - `POST/GET /api/active`.

pub mod active;

use crate::error::{ApiErr, ApiResult};
use crate::state::AppState;
use active::ActiveContext;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};
use od_contracts::late_content;
use od_contracts::left_out::{self, LeftOut};
use od_contracts::missing_files::{self, MissingFiles};
use od_contracts::{ErrorCode, Project};
use od_export::archive::{content_disposition, sanitize_filename, write_zip};
use od_export::standalone::{self, MAX_ASSET_BYTES, MAX_ENTRY_BYTES, Unusable};
use od_export::{
    AssetMeta, AssetSource, CaptureOptions, DeckMode, FilmMiss, ImageFormat, Options, PageFiles,
    RenderError, RenderTarget, Rendered, Renderer, StandaloneError,
};
use od_store::StoreError;
use od_store::files::{LeftPaths, ProjectRoot};
use od_store::paths::{assert_visible_for_import, is_html_name, validate_project_path};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Routes with the Chrome renderer the other export routes share
/// ([`crate::Platform::renderer`]).
pub fn routes(state: &AppState) -> Router<AppState> {
    routes_with(Arc::new(state.platform.renderer.clone()))
}

/// Routes with any renderer (tests use a fake).
pub fn routes_with(renderer: Arc<dyn Renderer>) -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/archive", get(archive))
        .route("/api/projects/{id}/export/html", post(export_html))
        .route("/api/projects/{id}/export/pdf", post(export_pdf))
        .route(
            "/api/projects/{id}/export/pdf-image",
            post(export_pdf_image),
        )
        .route("/api/projects/{id}/export/image", post(export_image))
        .route("/api/projects/{id}/export/pptx", post(export_pptx))
        .route("/api/active", get(active::get).post(active::post))
        .layer(Extension(renderer))
        .layer(Extension(Arc::new(ActiveContext::default())))
}

// ---------------------------------------------------------------------------
// Errors

/// An API error with optional `details` (limit hit, import cycle).
#[derive(Debug)]
pub struct ExportErr {
    status: StatusCode,
    code: ErrorCode,
    message: String,
    details: Option<Value>,
    /// Boxed: mostly empty, and every route returns this type.
    more: Box<More>,
}

/// What only some [`ExportErr`]s have.
#[derive(Debug, Default)]
struct More {
    /// The values the UI words the code with ([`ApiErr::params`]).
    params: BTreeMap<String, String>,
    /// The project file that stopped the bundle although it is there.
    unusable: Option<(String, Unusable)>,
}

impl ExportErr {
    /// The message the response carries.
    pub(crate) fn message(&self) -> &str {
        &self.message
    }

    /// A tool the export needs (Chrome, ffmpeg) is missing or cannot start.
    pub(crate) fn unavailable(&self) -> bool {
        self.status == StatusCode::SERVICE_UNAVAILABLE
    }

    pub(crate) fn new(status: StatusCode, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            details: None,
            more: Box::default(),
        }
    }

    /// The error of a film: a file the page needs and cannot have is named,
    /// as the renderer names one that a script adds
    /// ([`RenderError::film_misses`]).
    pub(crate) fn of_film(self) -> Self {
        match &self.more.unusable {
            Some((path, why)) => RenderError::film_misses(path, *why).into(),
            None => self,
        }
    }

    fn with_params(mut self, params: BTreeMap<String, String>) -> Self {
        self.more.params = params;
        self
    }

    fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
}

impl From<ApiErr> for ExportErr {
    fn from(e: ApiErr) -> Self {
        Self::new(e.status, e.code, e.message).with_params(e.params)
    }
}

impl From<StoreError> for ExportErr {
    fn from(e: StoreError) -> Self {
        ApiErr::from(e).into()
    }
}

impl From<StandaloneError> for ExportErr {
    fn from(e: StandaloneError) -> Self {
        let mut details = json!({ "kind": e.kind() });
        let mut params = BTreeMap::new();
        let mut param = |key: &str, value: String| params.insert(key.to_owned(), value);
        let max_mb = |bytes: u64| (bytes / (1024 * 1024)).to_string();
        let (status, code) = match &e {
            StandaloneError::LimitExceeded {
                limit, max, path, ..
            } => {
                details["limit"] = json!(limit);
                let code = match (*limit, path) {
                    ("graphNodes", _) => {
                        param("max", max.to_string());
                        ErrorCode::ExportTooManyFiles
                    }
                    ("outputBytes", _) => {
                        param("maxMb", max_mb(*max));
                        ErrorCode::ExportTooLarge
                    }
                    // One file: one the page loads, or the page itself.
                    (_, path) => {
                        if let Some(path) = path {
                            param("name", path.clone());
                        }
                        param("maxMb", max_mb(*max));
                        ErrorCode::FileTooLarge
                    }
                };
                (StatusCode::PAYLOAD_TOO_LARGE, code)
            }
            StandaloneError::InvalidSource { path, .. } => {
                param("name", path.clone());
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    ErrorCode::ExportFileNotText,
                )
            }
            StandaloneError::PathOutsideProject { dependency } => {
                details["dependency"] = json!(dependency);
                (StatusCode::BAD_REQUEST, ErrorCode::BadRequest)
            }
            StandaloneError::DependencyCycle { chain } => {
                details["chain"] = json!(chain);
                // From the page to the circle, whose first file is its last.
                let first = chain.iter().position(|p| Some(p) == chain.last());
                param("files", chain[first.unwrap_or(0)..].join(" → "));
                (StatusCode::BAD_REQUEST, ErrorCode::ExportStylesCircular)
            }
            StandaloneError::Unreadable { path, .. } => {
                param("name", path.clone());
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    ErrorCode::ExportFileUnreadable,
                )
            }
            StandaloneError::Io(_) => (StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::InternalError),
        };
        let unusable = e.unusable_file().map(|(path, why)| (path.to_owned(), why));
        let mut error = Self::new(status, code, e.to_string())
            .with_details(details)
            .with_params(params);
        error.more.unusable = unusable;
        error
    }
}

impl From<RenderError> for ExportErr {
    fn from(e: RenderError) -> Self {
        let mut params = BTreeMap::new();
        let mut param = |key: &str, value: String| params.insert(key.to_owned(), value);
        let (status, code) = match &e {
            RenderError::Unavailable(_) => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::UpstreamUnavailable,
            ),
            RenderError::NotADeck => (StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::BadRequest),
            RenderError::Unsupported(_) => {
                (StatusCode::NOT_IMPLEMENTED, ErrorCode::UpstreamUnavailable)
            }
            RenderError::Failed(_) => (StatusCode::BAD_GATEWAY, ErrorCode::UpstreamUnavailable),
            RenderError::FilmMisses(miss) => {
                let code = match miss {
                    FilmMiss::TooLarge { path } => {
                        param("name", path.clone());
                        param("maxMb", (MAX_ASSET_BYTES / (1024 * 1024)).to_string());
                        ErrorCode::FilmFileTooLarge
                    }
                    FilmMiss::Unreadable { path } => {
                        param("name", path.clone());
                        ErrorCode::FilmFileUnreadable
                    }
                    FilmMiss::Late { seconds } => {
                        param("seconds", seconds.to_string());
                        ErrorCode::FilmFileLate
                    }
                };
                (StatusCode::BAD_GATEWAY, code)
            }
        };
        Self::new(status, code, e.to_string()).with_params(params)
    }
}

impl IntoResponse for ExportErr {
    fn into_response(self) -> Response {
        crate::error::log_answer(self.status, self.code, &self.message);
        let mut error = json!({ "code": self.code, "message": self.message });
        if let Some(details) = self.details {
            error["details"] = details;
        }
        if !self.more.params.is_empty() {
            error["params"] = json!(self.more.params);
        }
        (self.status, axum::Json(json!({ "error": error }))).into_response()
    }
}

pub(crate) type ExportResult<T> = Result<T, ExportErr>;

pub(crate) fn internal(e: impl std::fmt::Display) -> ExportErr {
    ExportErr::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        ErrorCode::InternalError,
        e.to_string(),
    )
}

// ---------------------------------------------------------------------------
// Shared pieces

/// `e` as an [`AssetSource`] gives it: its kind tells a file that is there
/// and cannot be read from one that is gone or refused ([`Unusable::of`]).
fn source_error(e: &StoreError) -> std::io::Error {
    use std::io::ErrorKind;
    let kind = match e {
        StoreError::FileNotFound => ErrorKind::NotFound,
        StoreError::NoReadPermission => ErrorKind::PermissionDenied,
        // `tea.png/cup.png`: a file has no files in it.
        StoreError::Io(e) if e.kind() == ErrorKind::NotADirectory => ErrorKind::NotFound,
        StoreError::Io(e) => e.kind(),
        _ => ErrorKind::InvalidInput,
    };
    std::io::Error::new(kind, e.to_string())
}

/// [`source_error`] of looking at `path`. A link that leads nowhere to be
/// seen (a locked folder elsewhere, itself) may lead out of the project: it
/// is refused as one that does, not said to be a file of the project.
fn stat_error(root: &ProjectRoot, path: &str, e: &StoreError) -> std::io::Error {
    let e = source_error(e);
    if Unusable::of(&e).is_some() && od_store::paths::through_link(&root.dir, path) {
        return std::io::Error::new(std::io::ErrorKind::InvalidInput, e.to_string());
    }
    e
}

/// Reads project files for the standalone bundler.
struct StoreSource {
    root: ProjectRoot,
    /// [`Entry::drafts`].
    drafts: HashSet<String>,
}

impl AssetSource for StoreSource {
    fn stat(&self, path: &str) -> std::io::Result<Option<AssetMeta>> {
        match od_store::files::stat_file(&self.root, path) {
            Ok((file, _)) => Ok(Some(AssetMeta {
                mime: file.mime,
                size: file.size,
            })),
            Err(StoreError::FileNotFound) => Ok(None),
            Err(e) => Err(stat_error(&self.root, path, &e)),
        }
    }

    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        od_store::files::read_file(&self.root, path)
            .map(|(_, bytes)| bytes)
            .map_err(|e| source_error(&e))
    }

    fn list(&self) -> Vec<String> {
        // Files the panel hides too: a script may load `vendor/a.png`.
        match od_store::files::files_to_copy(&self.root) {
            Ok(list) => list
                .files
                .into_iter()
                .map(|f| f.name)
                .filter(|name| !self.drafts.contains(name))
                .collect(),
            Err(e) => {
                tracing::warn!(error = %e, "listing the files a page's scripts may load");
                Vec::new()
            }
        }
    }
}

/// The project's files as a page being rendered asks for them (#661),
/// whatever path its scripts come up with: only what the project's file list
/// can show. A hidden file is missing, by its own name or through a link,
/// and so is all that [`read_page_file`] refuses. One that is listed and
/// cannot be read is an error: a film stops at it.
struct LiveSource {
    root: ProjectRoot,
    /// [`Entry::drafts`].
    drafts: HashSet<String>,
    /// Set once the page asked for anything: what it shows is then more than
    /// the bundled page ([`Scratch::is_whole`]).
    asked: Arc<AtomicBool>,
    /// The paths the page asked for that are no file of the project
    /// ([`Scratch::absent`]). A file that is there and is not given (hidden,
    /// a link out, a draft image) is not one of them.
    absent: Absent,
}

type Absent = Arc<Mutex<BTreeSet<String>>>;

impl LiveSource {
    fn find(&self, path: &str) -> Result<od_contracts::ProjectFile, StoreError> {
        assert_visible_for_import(path, true)?;
        let (file, _) = od_store::files::stat_file(&self.root, path)?;
        assert_visible_for_import(&file.name, true)?;
        if self.drafts.contains(&file.name) {
            return Err(StoreError::FileNotFound);
        }
        Ok(file)
    }
}

impl AssetSource for LiveSource {
    fn stat(&self, path: &str) -> std::io::Result<Option<AssetMeta>> {
        self.asked.store(true, Ordering::Release);
        match self.find(path) {
            Ok(file) => Ok(Some(AssetMeta {
                mime: file.mime,
                size: file.size,
            })),
            Err(e) => {
                tracing::debug!(path, error = %e, "the page asked for a file it cannot have");
                let e = stat_error(&self.root, path, &e);
                if e.kind() == std::io::ErrorKind::NotFound && !self.drafts.contains(path) {
                    lock(&self.absent).insert(path.to_owned());
                }
                Unusable::of(&e).map_or(Ok(None), |_| Err(e))
            }
        }
    }

    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        self.find(path)
            .and_then(|file| read_page_file(&self.root, &file.name, MAX_ASSET_BYTES))
            .map_err(|e| source_error(&e))
    }
}

/// A [`StoreSource`] that keeps every file the bundler reads, with the
/// bytes read ([`read_page_file`]). A file it may not read (a hidden
/// segment, a link out of the root, a FIFO) is missing.
struct Recording {
    inner: StoreSource,
    read: std::cell::RefCell<std::collections::BTreeMap<String, Vec<u8>>>,
}

impl AssetSource for Recording {
    fn stat(&self, path: &str) -> std::io::Result<Option<AssetMeta>> {
        Ok(self.inner.stat(path).ok().flatten())
    }

    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        // A template folder is one an agent can write: no FIFO wait.
        let bytes = read_page_file(&self.inner.root, path, MAX_PAGE_FILE_BYTES)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        self.read
            .borrow_mut()
            .insert(path.to_owned(), bytes.clone());
        Ok(bytes)
    }
}

/// The most one file a page loads may hold when it is copied (Remix):
/// past the export limits, as copying is not exporting.
const MAX_PAGE_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// Reads the file `path` under `root` that a page loads, for a copy of the
/// page (Remix) or its render: resolved and checked as the store does
/// (`stat_file`: no hidden segment in an imported folder, no link out of
/// `root`), then read through `od_content::nofollow` at the path that gave
/// (no link swapped in since on the way there, a regular file on the opened
/// descriptor, never waiting on a FIFO, at most `limit` bytes).
///
/// # Errors
/// [`StoreError::FileNotFound`] when it is missing or no regular file, the
/// store's errors for a path it refuses, I/O errors.
pub(crate) fn read_page_file(
    root: &ProjectRoot,
    path: &str,
    limit: u64,
) -> Result<Vec<u8>, StoreError> {
    let (file, _) = od_store::files::stat_file(root, path)?;
    read_checked(root, &file.name, limit)
}

/// The read of [`read_page_file`], at the `path` its check gave: a link
/// put on the way there since then is not followed.
fn read_checked(root: &ProjectRoot, path: &str, limit: u64) -> Result<Vec<u8>, StoreError> {
    match od_content::nofollow::read_file_under(&root.dir, std::path::Path::new(path), limit) {
        Ok(Some(file)) => Ok(file.bytes),
        Ok(None) => Err(StoreError::FileNotFound),
        Err(od_content::nofollow::TreeError::TooLarge) => Err(StoreError::Io(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            format!("{path} is too large"),
        ))),
        Err(od_content::nofollow::TreeError::Io(e)) => Err(StoreError::from_read_io(e)),
    }
}

/// Every local file the page `entry` (content `html`) under `root` loads, at
/// any depth, as the one-file export walks it: stylesheets and their
/// `url()`/`@import`, scripts, modules, images, iframes. Paths are relative
/// to `root`, sorted, without `entry` itself unless the page loads it;
/// each with the bytes the walk read, so the copy is what was walked
/// (no second read).
///
/// What a project made from bundled content copies beside its entry, so it
/// opens and exports as the bundled page does. Copying is not exporting:
/// the export's size limits do not apply, a file the walk cannot follow
/// (missing, out of `root`, hidden) is skipped, and a walk that stops on an
/// error (a stylesheet cycle) gives the files it read until then.
pub(crate) fn page_files(root: &ProjectRoot, entry: &str, html: &str) -> Vec<(String, Vec<u8>)> {
    let source = Recording {
        inner: StoreSource {
            root: root.clone(),
            drafts: HashSet::new(),
        },
        read: std::cell::RefCell::default(),
    };
    let options = Options {
        lenient: true,
        limits: od_export::Limits {
            entry_bytes: u64::MAX,
            graph_nodes: usize::MAX,
            asset_bytes: u64::MAX,
            output_bytes: u64::MAX,
        },
    };
    if let Err(e) = standalone::bundle(entry, html, &source, &options) {
        tracing::warn!(entry, error = %e, "page files: the walk stopped early");
    }
    source.read.into_inner().into_iter().collect()
}

/// Body shared by every `export/*` route (original `ExportRequest` fields).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    #[serde(default)]
    pub(crate) file_name: Option<String>,
    #[serde(default)]
    pub(crate) title: Option<String>,
    /// `true` deck, `false` page, absent: detect slides.
    #[serde(default)]
    deck: Option<bool>,
    /// Image export: one slide instead of the stitched deck.
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    image_format: Option<String>,
    #[serde(default)]
    pub(crate) width: Option<u32>,
    #[serde(default)]
    pub(crate) height: Option<u32>,
}

impl ExportRequest {
    fn mode(&self) -> DeckMode {
        match self.deck {
            Some(true) => DeckMode::Deck,
            Some(false) => DeckMode::Page,
            None => DeckMode::Auto,
        }
    }
}

impl ExportRequest {
    /// The request for project file `path`, everything else as the
    /// renderer's defaults.
    pub(crate) fn for_file(path: String) -> Self {
        Self {
            file_name: Some(path),
            ..Self::default()
        }
    }
}

pub(crate) fn parse_body(body: &Bytes) -> ExportResult<ExportRequest> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(ExportRequest::default());
    }
    serde_json::from_slice(body).map_err(|e| {
        ExportErr::new(
            StatusCode::BAD_REQUEST,
            ErrorCode::BadRequest,
            e.to_string(),
        )
    })
}

/// The project, its root, and the validated HTML entry path.
pub(crate) struct Entry {
    pub(crate) project: Project,
    pub(crate) root: ProjectRoot,
    pub(crate) path: String,
    size: u64,
    /// Images of comments not sent yet: no part of the project, so a script
    /// is not given one, nor is one named as missing.
    drafts: HashSet<String>,
}

impl Entry {
    /// Download name: the title, else the entry's file stem.
    pub(crate) fn filename(&self, title: Option<&str>, ext: &str) -> String {
        let base = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let name = self.path.rsplit('/').next().unwrap_or(&self.path);
                name.rsplit_once('.')
                    .map_or(name, |(stem, _)| stem)
                    .to_owned()
            });
        let base = sanitize_filename(&base);
        format!("{}.{ext}", if base.is_empty() { "artifact" } else { &base })
    }
}

pub(crate) async fn resolve_entry(
    state: &AppState,
    id: String,
    req: &ExportRequest,
) -> ExportResult<Entry> {
    let file_name = req
        .file_name
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(str::to_owned);
    let entry = state
        .blocking(move |s| {
            let project = s.get_project(&id)?;
            let file_name = match file_name {
                Some(f) => f,
                None => project
                    .metadata
                    .as_ref()
                    .and_then(|m| m.entry_file.clone())
                    .ok_or_else(|| StoreError::BadRequest("fileName required".to_owned()))?,
            };
            let root = s.project_root(&project)?;
            let (file, _) = od_store::files::stat_file(&root, &file_name)?;
            let drafts = s.unclaimed_draft_uploads(&project.id)?;
            Ok(Entry {
                project,
                root,
                path: file.name,
                size: file.size,
                drafts,
            })
        })
        .await?;
    if !is_html_name(&entry.path) {
        return Err(ExportErr::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ErrorCode::UnsupportedMediaType,
            "export only supports HTML entry files",
        ));
    }
    if entry.size > MAX_ENTRY_BYTES {
        let mut error = ExportErr::from(StandaloneError::LimitExceeded {
            limit: "entryBytes",
            actual: entry.size,
            max: MAX_ENTRY_BYTES,
            path: None,
        });
        error.more.params.insert("name".to_owned(), entry.path);
        return Err(error);
    }
    Ok(entry)
}

pub(crate) async fn bundle(
    entry: &Entry,
    lenient: bool,
) -> ExportResult<od_export::StandaloneHtml> {
    let source = StoreSource {
        root: entry.root.clone(),
        drafts: entry.drafts.clone(),
    };
    let path = entry.path.clone();
    crate::spawn::spawn_blocking_in_span(move || {
        let (_, bytes) = od_store::files::read_file(&source.root, &path)?;
        let html = String::from_utf8(bytes).map_err(|_| StandaloneError::InvalidSource {
            path: path.clone(),
            message: "not UTF-8 text".to_owned(),
        })?;
        let options = Options {
            lenient,
            ..Options::default()
        };
        let bundled = standalone::bundle(&path, &html, &source, &options)?;
        // A render and a page saved as a template have no other word on it.
        if !bundled.left_out.is_empty() {
            tracing::warn!(files = ?bundled.left_out, "of no use where the page loads them");
        }
        if let Some(absent) = MissingFiles::of_absent(bundled.absent.iter().cloned()) {
            tracing::warn!(
                files = absent.list(missing_files::NAMED),
                "not in the project"
            );
        }
        Ok::<_, ExportErr>(bundled)
    })
    .await
    .map_err(internal)?
}

/// A bundled copy of the entry in a scratch folder under the data dir,
/// removed when dropped. What its scripts load from the project is read
/// while it renders ([`LiveSource`]).
pub(crate) struct Scratch {
    pub(crate) dir: tempfile::TempDir,
    pub(crate) target: RenderTarget,
    /// sha256 of the page written there, the one the renderer loads.
    pub(crate) html_sha: String,
    asked: Arc<AtomicBool>,
    absent: Absent,
    /// [`od_export::StandaloneHtml::refused`].
    refused: Option<String>,
}

impl Scratch {
    /// Whether the bundled page was all the render used, so `html_sha`
    /// stands for what it shows: its scripts asked for no other file, there
    /// or not.
    pub(crate) fn is_whole(&self) -> bool {
        !self.asked.load(Ordering::Acquire)
    }

    /// What the page uses and the project does not have, as far as it is
    /// rendered: in its HTML and CSS, and what its scripts asked for.
    fn absent(&self) -> BTreeSet<String> {
        lock(&self.absent).clone()
    }

    /// `res`, a still export of the page, with what the page uses and the
    /// project does not have in its [`missing_files::ABSENT_HEADER`] (#693).
    pub(crate) fn naming_absent(&self, res: Response) -> Response {
        with_absent(res, self.absent())
    }

    /// The page for a film: refused when the project refuses a file in its
    /// HTML or CSS (a link out of it).
    ///
    /// # Errors
    /// The project's words for it.
    pub(crate) fn for_film(self) -> ExportResult<Self> {
        match &self.refused {
            Some(why) => Err(internal(why)),
            None => Ok(self),
        }
    }
}

/// The set is whole whatever thread panicked holding it.
fn lock(absent: &Absent) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
    absent.lock().unwrap_or_else(PoisonError::into_inner)
}

fn with_absent(mut res: Response, absent: BTreeSet<String>) -> Response {
    let header = MissingFiles::of_absent(absent).map(|m| HeaderValue::from_str(&m.to_header()));
    if let Some(Ok(v)) = header {
        res.headers_mut().insert(missing_files::ABSENT_HEADER, v);
    }
    res
}

pub(crate) async fn scratch(
    state: &AppState,
    entry: &Entry,
    req: &ExportRequest,
) -> ExportResult<Scratch> {
    let bundled = bundle(entry, true).await?;
    let base = state.store.data_dir().root().join("export-render");
    // Named after the entry: a page without a <title> gets its file's name
    // as the PDF title, not "index.html".
    let name = entry.filename(None, "html");
    // In the folder its URLs start from in the project (its own, or its
    // `<base href>`'s), so `../img/a.png` in a script means the same file;
    // apart from the frames of a film beside it. A `<base>` that is no
    // folder a project can have leaves the page at the root.
    let folder = validate_project_path(&bundled.page_dir).ok();
    crate::spawn::spawn_blocking_in_span(move || {
        std::fs::create_dir_all(&base)?;
        let dir = tempfile::Builder::new()
            .prefix("render-")
            .tempdir_in(&base)?;
        let root = dir.path().join("page");
        let folder = folder.map_or_else(|| root.clone(), |f| root.join(f));
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(name);
        let html_sha = crate::cas::tag_of(bundled.html.as_bytes());
        std::fs::write(&path, bundled.html)?;
        Ok::<_, std::io::Error>((dir, root, path, html_sha))
    })
    .await
    .map_err(internal)?
    .map_err(internal)
    .map(|(dir, root, path, html_sha)| {
        let asked = Arc::new(AtomicBool::new(false));
        let absent = Absent::new(Mutex::new(bundled.absent.into_iter().collect()));
        let mut target = RenderTarget::new(path);
        target.files = Some(PageFiles {
            root,
            source: Arc::new(LiveSource {
                root: entry.root.clone(),
                drafts: entry.drafts.clone(),
                asked: Arc::clone(&asked),
                absent: Arc::clone(&absent),
            }),
        });
        if let Some(w) = req.width.filter(|w| (1..=7_680).contains(w)) {
            target.width = w;
        }
        if let Some(h) = req.height.filter(|h| (1..=7_680).contains(h)) {
            target.height = h;
        }
        Scratch {
            dir,
            target,
            html_sha,
            asked,
            absent,
            refused: bundled.refused,
        }
    })
}

/// The deck's speaker notes, one per slide by place (#440), read from the
/// page the renderer loaded by the rule the UI reads them with
/// (`od_contracts::speaker_notes::extract`). A page that cannot be read
/// again has none: the export goes on without notes.
pub(crate) async fn speaker_notes(scratch: &Scratch, slides: usize) -> Vec<String> {
    match tokio::fs::read_to_string(&scratch.target.html_path).await {
        Ok(html) => od_contracts::speaker_notes::extract(&html, slides),
        Err(e) => {
            tracing::warn!(error = %e, "reading the deck's speaker notes");
            Vec::new()
        }
    }
}

pub(crate) fn attachment(mime: &str, filename: &str, body: impl Into<Body>) -> Response {
    let mut res = Response::new(body.into());
    let headers = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(mime) {
        headers.insert(header::CONTENT_TYPE, v);
    }
    if let Ok(v) = HeaderValue::from_str(&content_disposition(filename)) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

// ---------------------------------------------------------------------------
// Handlers

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveQuery {
    #[serde(default)]
    root: Option<String>,
    /// The most bytes of files the client can take ([`ZipPack::fits`]).
    #[serde(default)]
    max_bytes: Option<u64>,
}

/// Forwards ZIP bytes to the response body in 64 KiB chunks.
struct ChannelWriter {
    tx: tokio::sync::mpsc::Sender<std::io::Result<Bytes>>,
    buf: Vec<u8>,
}

const CHUNK: usize = 64 * 1024;

impl ChannelWriter {
    fn send(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = Bytes::from(std::mem::replace(&mut self.buf, Vec::with_capacity(CHUNK)));
        self.tx
            .blocking_send(Ok(chunk))
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))
    }
}

impl Write for ChannelWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= CHUNK {
            self.send()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.send()
    }
}

pub async fn archive(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<ArchiveQuery>,
) -> ApiResult<Response> {
    let root_arg = q
        .root
        .as_deref()
        .map(str::trim)
        .map(|r| r.trim_matches('/'))
        .filter(|r| !r.is_empty())
        .map(validate_project_path)
        .transpose()?;
    let folders: Vec<String> = root_arg.iter().cloned().collect();
    let (project, pack) = state
        .blocking(move |s| {
            let project = s.get_project(&id)?;
            let pack = ZipPack::of(s, &project, &folders)?;
            Ok((project, pack))
        })
        .await?;
    let Some(pack) = pack else {
        return Err(ApiErr::new(
            StatusCode::NOT_FOUND,
            ErrorCode::FileNotFound,
            format!("no folder {} in this project", root_arg.unwrap_or_default()),
        ));
    };
    pack.fits(q.max_bytes)?;
    let base = root_arg
        .as_deref()
        .and_then(|p| p.rsplit('/').next())
        .unwrap_or(&project.name);
    let base = sanitize_filename(base);
    let filename = format!("{}.zip", if base.is_empty() { "project" } else { &base });
    let strip = root_arg.map_or(0, |p| p.len() + 1);
    Ok(zip_response(&filename, pack, strip))
}

/// What a ZIP of a project, or of some of it, holds.
#[derive(Debug)]
pub(crate) struct ZipPack {
    root: ProjectRoot,
    /// Project path to its size.
    files: BTreeMap<String, u64>,
    /// What it leaves out, for the user.
    left_out: LeftPaths,
}

impl ZipPack {
    /// Nothing yet of the project in `root`.
    pub(crate) fn new(root: ProjectRoot) -> Self {
        Self {
            root,
            files: BTreeMap::new(),
            left_out: LeftPaths::default(),
        }
    }

    /// All of `folders` (validated), or of the project when none is given;
    /// `None` when one of them is not there. Images of comments not sent
    /// yet are no part of it.
    pub(crate) fn of(
        s: &od_store::Store,
        project: &od_contracts::Project,
        folders: &[String],
    ) -> Result<Option<Self>, StoreError> {
        let root = s.project_root(project)?;
        if folders.iter().any(|f| !root.dir.join(f).is_dir()) {
            return Ok(None);
        }
        let mut list = od_store::files::files_to_copy(&root)?;
        let drafts = s.unclaimed_draft_uploads(&project.id)?;
        let asked: HashSet<&str> = folders.iter().map(String::as_str).collect();
        // One walk for all of them: a path is in when a folder over it is.
        let inside = |path: &str| {
            asked.is_empty()
                || path
                    .match_indices('/')
                    .any(|(at, _)| asked.contains(&path[..at]))
        };
        // Told too: a folder asked for that is left out, or is in one.
        let around = |left: &str| {
            asked.iter().any(|f| {
                f.strip_prefix(left)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
        };
        let mut pack = Self::new(root);
        for left in [&mut list.left_out.files, &mut list.left_out.folders] {
            left.retain(|l| inside(l) || around(l));
        }
        pack.left_out = list.left_out;
        for f in list.files {
            if inside(&f.name) && !drafts.contains(&f.name) {
                pack.add(f.name, f.size)?;
            }
        }
        Ok(Some(pack))
    }

    /// Adds one file by its project path. It is opened once now: nothing can
    /// be told in a header once the ZIP is on its way, so one that cannot be
    /// read, or is not there now, is left out and named here.
    pub(crate) fn add(&mut self, name: String, size: u64) -> Result<(), StoreError> {
        match od_store::files::open_to_copy(&self.root, &name) {
            Ok(Some(_)) => {
                self.files.insert(name, size);
            }
            // Gone since it was listed (its folder may only have a new
            // name), or a link now.
            Ok(None) => self.leave(name),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => self.leave(name),
            Err(e) => return Err(StoreError::from_read_io(e)),
        }
        Ok(())
    }

    /// Names `name` as left out.
    pub(crate) fn leave(&mut self, name: String) {
        self.left_out.files.push(name);
    }

    /// Refuses, before the first byte, files of more than `max` bytes
    /// together (the UI holds a ZIP in memory), naming the largest part.
    pub(crate) fn fits(&self, max: Option<u64>) -> Result<(), ApiErr> {
        let total: u64 = self.files.values().sum();
        let Some(max) = max.filter(|max| total > *max) else {
            return Ok(());
        };
        let mut parts: BTreeMap<&str, u64> = BTreeMap::new();
        for (name, size) in &self.files {
            *parts
                .entry(name.split('/').next().unwrap_or(name))
                .or_default() += size;
        }
        let largest = parts
            .into_iter()
            .max_by_key(|(_, size)| *size)
            .map_or("", |(name, _)| name);
        let max_mb = max / (1024 * 1024);
        Err(ApiErr::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::ArchiveTooLarge,
            format!(
                "the files are larger than {max_mb} MB together; the largest part is {largest}"
            ),
        )
        .with("maxMb", max_mb)
        .with("largest", largest))
    }
}

/// `pack` as a ZIP streamed to the client, the first `strip` bytes of each
/// name cut (the folder it is a ZIP of), with what it leaves out in
/// [`od_contracts::left_out::HEADER`].
pub(crate) fn zip_response(filename: &str, pack: ZipPack, strip: usize) -> Response {
    let ZipPack {
        root,
        files,
        left_out,
    } = pack;
    let entries: Vec<(String, String)> = files
        .into_keys()
        .map(|name| (name[strip..].to_owned(), name))
        .collect();
    let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(8);
    crate::spawn::spawn_blocking_in_span(move || {
        let writer = ChannelWriter {
            tx: tx.clone(),
            buf: Vec::with_capacity(CHUNK),
        };
        // Opened as the client reads, so with no link followed: one put there
        // since the pack was made would send a file from outside the project.
        let open = |name: &String| od_store::files::open_to_copy(&root, name);
        match write_zip(writer, &entries, open) {
            Ok(mut w) => {
                let _ = w.flush();
            }
            Err(e) => {
                tracing::warn!(error = %e, "archive aborted");
                let _ = tx.blocking_send(Err(e));
            }
        }
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let mut res = attachment("application/zip", filename, Body::from_stream(stream));
    let left_out =
        LeftOut::of(left_out.into_names()).map(|l| HeaderValue::from_str(&l.to_header()));
    if let Some(Ok(v)) = left_out {
        res.headers_mut().insert(left_out::HEADER, v);
    }
    res
}

pub async fn export_html(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> ExportResult<Response> {
    let req = parse_body(&body)?;
    let entry = resolve_entry(&state, id, &req).await?;
    let bundled = bundle(&entry, false).await?;
    let filename = entry.filename(req.title.as_deref(), "html");
    let count = bundled.external_dependencies.len().to_string();
    let missing: BTreeSet<String> = bundled
        .script_files
        .into_iter()
        .chain(bundled.left_out)
        .collect();
    let missing = MissingFiles::of(missing.into_iter().collect());
    let mut res = attachment("text/html; charset=utf-8", &filename, bundled.html);
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox allow-scripts"),
    );
    if let Ok(v) = HeaderValue::from_str(&count) {
        headers.insert("x-open-design-external-dependencies", v);
    }
    // What the page's scripts load is beside the project, not beside the
    // file, and what the page has no use for is left out: said, never passed
    // over (#661).
    if let Some(Ok(v)) = missing.map(|m| HeaderValue::from_str(&m.to_header())) {
        headers.insert(missing_files::HEADER, v);
    }
    Ok(with_absent(res, bundled.absent.into_iter().collect()))
}

/// Vector PDF through the print pipeline.
pub async fn export_pdf(
    State(state): State<AppState>,
    Extension(renderer): Extension<Arc<dyn Renderer>>,
    Path(id): Path<String>,
    body: Bytes,
) -> ExportResult<Response> {
    let req = parse_body(&body)?;
    let entry = resolve_entry(&state, id, &req).await?;
    let scratch = scratch(&state, &entry, &req).await?;
    let pdf = renderer.print_pdf(&scratch.target, req.mode()).await?;
    let res = attachment(
        "application/pdf",
        &entry.filename(req.title.as_deref(), "pdf"),
        pdf.bytes,
    );
    Ok(scratch.naming_absent(with_late(res, pdf.late)))
}

/// Raster PDF: one page per slide (or per viewport-high page slice). The
/// default PDF of the CLI, as in the original app.
pub async fn export_pdf_image(
    State(state): State<AppState>,
    Extension(renderer): Extension<Arc<dyn Renderer>>,
    Path(id): Path<String>,
    body: Bytes,
) -> ExportResult<Response> {
    let req = parse_body(&body)?;
    let entry = resolve_entry(&state, id, &req).await?;
    let scratch = scratch(&state, &entry, &req).await?;
    let slides = renderer.render_slides(&scratch.target, req.mode()).await?;
    let (cut, late) = (slides.cut, slides.late);
    let pdf =
        crate::spawn::spawn_blocking_in_span(move || od_export::pdf::pngs_to_pdf(&slides.images))
            .await
            .map_err(internal)?
            .map_err(|e| {
                ExportErr::new(
                    StatusCode::BAD_GATEWAY,
                    ErrorCode::UpstreamUnavailable,
                    e.to_string(),
                )
            })?;
    let res = attachment(
        "application/pdf",
        &entry.filename(req.title.as_deref(), "pdf"),
        pdf,
    );
    Ok(scratch.naming_absent(with_late(with_page_fit(res, cut), late)))
}

/// `res` with the [`late_content::HEADER`] when the page was still adding
/// content (`late`, #691).
fn with_late(mut res: Response, late: bool) -> Response {
    if late {
        let value = HeaderValue::from_static(late_content::VALUE);
        res.headers_mut().insert(late_content::HEADER, value);
    }
    res
}

/// `res` with the [`od_contracts::page_fit::HEADER`] when the page did not
/// go in as is (#450): scaled down to fit, or cut.
fn with_page_fit(mut res: Response, fit: Option<od_export::PageFit>) -> Response {
    if let Some(fit) = fit.filter(|f| !f.is_whole())
        && let Ok(v) = HeaderValue::from_str(&page_fit(fit).to_header())
    {
        res.headers_mut().insert(od_contracts::page_fit::HEADER, v);
    }
    res
}

fn page_fit(fit: od_export::PageFit) -> od_contracts::page_fit::PageFit {
    let percent = (fit.scale * 100.0).round().clamp(1.0, 100.0);
    od_contracts::page_fit::PageFit {
        page_height: fit.page_height,
        // In 1..=100, clamped just above.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        scale_percent: percent as u32,
        cut_at: fit.cut_at,
    }
}

/// One image: the requested slide, the whole deck stitched top to bottom,
/// or a full-page capture of an ordinary page.
pub async fn export_image(
    State(state): State<AppState>,
    Extension(renderer): Extension<Arc<dyn Renderer>>,
    Path(id): Path<String>,
    body: Bytes,
) -> ExportResult<Response> {
    let req = parse_body(&body)?;
    let format = match req.image_format.as_deref() {
        None | Some("png") => ImageFormat::Png,
        Some("jpeg" | "jpg") => ImageFormat::Jpeg,
        Some("webp") => ImageFormat::Webp,
        Some(other) => {
            return Err(ExportErr::new(
                StatusCode::BAD_REQUEST,
                ErrorCode::BadRequest,
                format!("imageFormat must be png, jpeg or webp, got {other:?}"),
            ));
        }
    };
    let entry = resolve_entry(&state, id, &req).await?;
    let scratch = scratch(&state, &entry, &req).await?;
    let options = CaptureOptions {
        format,
        full_page: true,
    };
    let rendered = renderer
        .render_image(&scratch.target, req.mode(), options)
        .await?;
    // How a page went into its image; a deck's slides always go in as is.
    let (image, fit, late) = match rendered {
        Rendered::Page(shot) => (shot.bytes, Some(shot.fit), shot.late),
        Rendered::Deck(slides) => {
            let late = slides.late;
            let image = if let Some(i) = req.index {
                let count = slides.images.len();
                slides.images.into_iter().nth(i).ok_or_else(|| {
                    ExportErr::new(
                        StatusCode::BAD_REQUEST,
                        ErrorCode::BadRequest,
                        format!("slide index {i} out of range (deck has {count})"),
                    )
                })?
            } else {
                crate::spawn::spawn_blocking_in_span(move || {
                    od_export::image::stitch_vertical(&slides.images)
                })
                .await
                .map_err(internal)?
                .map_err(|e| {
                    ExportErr::new(
                        StatusCode::BAD_GATEWAY,
                        ErrorCode::UpstreamUnavailable,
                        e.to_string(),
                    )
                })?
            };
            (image, None, late)
        }
    };
    // Slides are always PNG; JPEG and WebP apply to page captures.
    let (mime, ext) = if image.starts_with(b"\x89PNG") {
        ("image/png", "png")
    } else {
        (format.mime(), format.extension())
    };
    let res = attachment(mime, &entry.filename(req.title.as_deref(), ext), image);
    Ok(scratch.naming_absent(with_late(with_page_fit(res, fit), late)))
}

/// Image PPTX: one full-bleed screenshot per slide. Deck only.
pub async fn export_pptx(
    State(state): State<AppState>,
    Extension(renderer): Extension<Arc<dyn Renderer>>,
    Path(id): Path<String>,
    body: Bytes,
) -> ExportResult<Response> {
    let req = parse_body(&body)?;
    let entry = resolve_entry(&state, id, &req).await?;
    let scratch = scratch(&state, &entry, &req).await?;
    let slides = renderer
        .render_slides(&scratch.target, DeckMode::Deck)
        .await?;
    let title = req
        .title
        .clone()
        .unwrap_or_else(|| entry.project.name.clone());
    let late = slides.late;
    let notes = speaker_notes(&scratch, slides.images.len()).await;
    let pptx = crate::spawn::spawn_blocking_in_span(move || {
        od_export::pptx::pngs_to_pptx_with_notes(&slides.images, &title, &notes)
    })
    .await
    .map_err(internal)?
    .map_err(|e| {
        ExportErr::new(
            StatusCode::BAD_GATEWAY,
            ErrorCode::UpstreamUnavailable,
            e.to_string(),
        )
    })?;
    let res = attachment(
        od_export::pptx::PPTX_MIME,
        &entry.filename(req.title.as_deref(), "pptx"),
        pptx,
    );
    Ok(scratch.naming_absent(with_late(res, late)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // test helpers fail loudly by design
mod tests {
    use super::{
        Absent, ApiErr, AssetSource, ErrorCode, ExportErr, FilmMiss, HashSet, LiveSource,
        ProjectRoot, RenderError, StatusCode, ZipPack,
    };
    #[cfg(unix)]
    use super::{StoreSource, Unusable, read_checked, source_error};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Only a film that would miss a file has a code of its own, with the
    /// values the UI words it with; every other failure of the renderer
    /// keeps its code, and each keeps its status and its English message.
    #[test]
    fn a_renderer_failure_has_its_status_code_and_values() {
        use ErrorCode as C;
        use StatusCode as S;
        /// The error, its status, code and `params`, and its message.
        type Case = (
            RenderError,
            S,
            C,
            &'static [(&'static str, &'static str)],
            &'static str,
        );
        let path = || "img/tea.png".to_owned();
        let cases: [Case; 7] = [
            (
                RenderError::Unavailable("no Chrome".to_owned()),
                S::SERVICE_UNAVAILABLE,
                C::UpstreamUnavailable,
                &[],
                "no Chrome",
            ),
            (
                RenderError::NotADeck,
                S::UNPROCESSABLE_ENTITY,
                C::BadRequest,
                &[],
                "this artifact is not a slide deck; export it as PDF or an image instead",
            ),
            (
                RenderError::Unsupported("editable PPTX"),
                S::NOT_IMPLEMENTED,
                C::UpstreamUnavailable,
                &[],
                "editable PPTX is not supported by this renderer",
            ),
            (
                RenderError::Failed("the browser quit".to_owned()),
                S::BAD_GATEWAY,
                C::UpstreamUnavailable,
                &[],
                "render failed: the browser quit",
            ),
            (
                RenderError::FilmMisses(FilmMiss::TooLarge { path: path() }),
                S::BAD_GATEWAY,
                C::FilmFileTooLarge,
                &[("maxMb", "50"), ("name", "img/tea.png")],
                "render failed: img/tea.png is over the 50 MiB limit for one file, and the film would miss it; make the file smaller, then export again",
            ),
            (
                RenderError::FilmMisses(FilmMiss::Unreadable { path: path() }),
                S::BAD_GATEWAY,
                C::FilmFileUnreadable,
                &[("name", "img/tea.png")],
                "render failed: img/tea.png could not be read, and the film would miss it; check that the file opens and that you may read it, then export again",
            ),
            (
                RenderError::FilmMisses(FilmMiss::Late { seconds: 45 }),
                S::BAD_GATEWAY,
                C::FilmFileLate,
                &[("seconds", "45")],
                "render failed: the page waited 45 s for a file that did not load, and the film would miss it; try again, and if it fails again, make the page's pictures smaller",
            ),
        ];
        for (error, status, code, params, message) in cases {
            let e = ExportErr::from(error);
            let got: Vec<_> = e
                .more
                .params
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            assert_eq!((e.status, e.code), (status, code), "{message}");
            assert_eq!(got, params, "{message}");
            assert_eq!(e.message, message);
        }
    }

    /// The values of a refusal are not lost on its way through an export.
    #[test]
    fn a_coded_refusal_keeps_its_values_in_an_export() {
        let e = ApiErr::bad_request("no").with("name", "a.html");
        assert_eq!(ExportErr::from(e).more.params["name"], "a.html");
    }

    /// A listed file not there when it is added (deleted, or its folder
    /// renamed), or a link by then, itself or its folder: out of the ZIP and
    /// named in its header.
    #[test]
    fn a_zip_names_each_listed_file_it_cannot_open() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p");
        std::fs::create_dir_all(dir.join("styles")).unwrap();
        std::fs::write(dir.join("index.html"), "i").unwrap();
        std::fs::write(dir.join("styles/z.css"), "z").unwrap();
        let mut left = vec!["css/z.css", "gone.html"];
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("index.html", dir.join("link.html")).unwrap();
            std::os::unix::fs::symlink("styles", dir.join("linked")).unwrap();
            left.extend(["link.html", "linked/z.css"]);
        }
        let mut pack = ZipPack::new(ProjectRoot {
            dir,
            imported: false,
        });
        for name in left.iter().chain(&["index.html"]) {
            pack.add((*name).to_owned(), 1).unwrap();
        }
        assert_eq!(pack.files.keys().collect::<Vec<_>>(), ["index.html"]);
        assert_eq!(pack.left_out.into_names(), left);
    }

    /// A folder made a link out of the project between the check of a file in
    /// it and its read: the read does not go there.
    #[cfg(unix)]
    #[test]
    fn a_folder_made_a_link_after_the_check_is_not_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = ProjectRoot {
            dir: tmp.path().join("p"),
            imported: false,
        };
        for folder in ["p/img", "other"] {
            std::fs::create_dir_all(tmp.path().join(folder)).unwrap();
            std::fs::write(tmp.path().join(folder).join("tea.png"), folder).unwrap();
        }
        let (checked, _) = od_store::files::stat_file(&root, "img/tea.png").unwrap();
        assert_eq!(read_checked(&root, &checked.name, 100).unwrap(), b"p/img");

        std::fs::rename(root.dir.join("img"), root.dir.join("was")).unwrap();
        std::os::unix::fs::symlink("../other", root.dir.join("img")).unwrap();
        let read = read_checked(&root, &checked.name, 100);
        assert!(read.is_err(), "{:?}", read.map(String::from_utf8));
    }

    /// What a script may be given (#661): the project's own files, as its
    /// file list shows them. `imported: false` is a project made in the app,
    /// whose hidden files the store itself does not refuse.
    #[test]
    fn a_script_is_given_only_what_the_file_list_shows() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p");
        for (file, folder) in [
            ("p/img/tea.png", "p/img"),
            ("p/.env", "p"),
            ("p/.git/tea.png", "p/.git"),
            ("p/comments/draft.png", "p/comments"),
            ("other/tea.png", "other"),
        ] {
            std::fs::create_dir_all(tmp.path().join(folder)).unwrap();
            std::fs::write(tmp.path().join(file), file).unwrap();
        }
        #[cfg(unix)]
        for (to, link) in [
            ("img/tea.png", "in.png"),
            ("../other/tea.png", "out.png"),
            ("../other", "folder"),
            (".env", "env.png"),
        ] {
            std::os::unix::fs::symlink(to, dir.join(link)).unwrap();
        }
        for imported in [false, true] {
            let source = LiveSource {
                root: ProjectRoot {
                    dir: dir.clone(),
                    imported,
                },
                drafts: HashSet::from(["comments/draft.png".to_owned()]),
                asked: Arc::new(AtomicBool::new(false)),
                absent: Absent::default(),
            };
            let given: &[&str] = if cfg!(unix) {
                &["img/tea.png", "in.png"]
            } else {
                &["img/tea.png"]
            };
            for path in given {
                assert_eq!(source.stat(path).unwrap().unwrap().size, 13, "{path}");
                assert_eq!(source.read(path).unwrap(), b"p/img/tea.png", "{path}");
            }
            let outside = tmp.path().join("other/tea.png");
            for path in [
                "",
                ".",
                "img",
                "gone.png",
                ".env",
                ".git/tea.png",
                "img/../.env",
                "comments/draft.png",
                "../other/tea.png",
                "..\\other\\tea.png",
                "img/../../other/tea.png",
                outside.to_str().unwrap(),
                "out.png",
                "folder/tea.png",
                "env.png",
                "a\0b.png",
            ] {
                assert_eq!(source.stat(path).unwrap(), None, "{path}");
                assert!(source.read(path).is_err(), "{path}");
            }
            assert!(source.asked.load(Ordering::Acquire));
            // Only what is nowhere is said to be missing (#693).
            assert_eq!(source.stat("img/gone.png").unwrap(), None);
            assert_eq!(source.stat("img/tea.png/cup.png").unwrap(), None);
            let absent: Vec<_> = super::lock(&source.absent).iter().cloned().collect();
            let mut nowhere = vec!["gone.png", "img", "img/gone.png", "img/tea.png/cup.png"];
            if cfg!(not(unix)) {
                // The links are made on Unix only, so here nothing has these names.
                nowhere.extend(["env.png", "folder/tea.png", "out.png"]);
                nowhere.sort_unstable();
            }
            assert_eq!(absent, nowhere);
        }
    }

    /// A listed file that the disk does not let be read is not a missing
    /// one: a film stops at it. A path through a file names nothing.
    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_not_a_missing_one() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        for file in ["shut/tea.png", "locked.png", "tea.png"] {
            std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
            std::fs::write(dir.join(file), "tea").unwrap();
        }
        let mode = |name: &str, mode| {
            let to = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(dir.join(name), to).unwrap();
        };
        mode("locked.png", 0o000);
        if std::fs::read(dir.join("locked.png")).is_ok() {
            eprintln!("root reads every file: skipping");
            return;
        }
        // A link out to a folder that is shut, and one to itself.
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path().join("in/tea.png"), dir.join("out.png"))
            .unwrap();
        std::os::unix::fs::symlink("loop.png", dir.join("loop.png")).unwrap();
        std::fs::create_dir(elsewhere.path().join("in")).unwrap();
        let shut = |mode| {
            let to = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(elsewhere.path().join("in"), to).unwrap();
        };
        let root = ProjectRoot {
            dir: dir.clone(),
            imported: false,
        };
        let bundled = StoreSource {
            root: root.clone(),
            drafts: HashSet::new(),
        };
        let source = LiveSource {
            root: root.clone(),
            drafts: HashSet::new(),
            asked: Arc::new(AtomicBool::new(false)),
            absent: Absent::default(),
        };
        assert!(source.stat("locked.png").unwrap().is_some());
        let read = source.read("locked.png").unwrap_err();
        assert_eq!(Unusable::of(&read), Some(Unusable::Unreadable));
        mode("shut", 0o000);
        let stat = source.stat("shut/tea.png");
        mode("shut", 0o755);
        assert_eq!(Unusable::of(&stat.unwrap_err()), Some(Unusable::Unreadable));

        shut(0o000);
        let (out, bundled_out) = (source.stat("out.png"), bundled.stat("out.png"));
        shut(0o755);
        assert_eq!(out.unwrap(), None);
        assert_eq!(Unusable::of(&bundled_out.unwrap_err()), None);
        assert_eq!(source.stat("loop.png").unwrap(), None);
        assert_eq!(source.stat(&"a".repeat(300)).unwrap(), None);
        assert_eq!(source.stat("tea.png/cup.png").unwrap(), None);
        // Grown over the limit since it was looked at.
        let grown = source_error(&read_checked(&root, "tea.png", 2).unwrap_err());
        assert_eq!(Unusable::of(&grown), Some(Unusable::TooLarge));
        // Gone since.
        let gone = source_error(&read_checked(&root, "gone.png", 2).unwrap_err());
        assert_eq!(Unusable::of(&gone), None);
    }
}
