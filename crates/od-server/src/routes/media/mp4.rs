//! `POST /api/projects/:id/export/mp4`: a HyperFrames composition → MP4
//! (spec 1.3, 4.2). Body: the shared export fields (`fileName` = the
//! composition's `index.html`), optional `fps`, optional `output` (a
//! project path ending in `.mp4`: the video is saved there and the file
//! is returned as JSON instead of a download). A `fileName` that is an MP4
//! renders the composition it came from, and a download hands over the film
//! already in the project when it is certain to match ([`renders`]).
//! `GET /api/projects/:id/export/mp4-source`: that composition, for the menu.
//! `GET /api/media/motion-projects`: the projects that have a composition.

use crate::error::ApiResult;
use crate::routes::export::{
    Entry, ExportErr, ExportRequest, ExportResult, Scratch, attachment, bundle, internal,
    resolve_entry, scratch,
};
use crate::routes::library::assets::LIBRARY_PROJECT_ID;
use crate::routes::media::renders;
use crate::routes::w3::motion::audio_plan;
use crate::state::AppState;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use od_contracts::{ErrorCode, Project};
use od_export::hyperframes::{self, Composition, CompositionError, MAX_FPS};
use od_export::renderer::frame_file_name;
use od_export::standalone::MAX_ENTRY_BYTES;
use od_export::{FrameOptions, FrameSet, Renderer};
use od_render_cdp::ffmpeg::{AudioTrack, encode_mp4_with_audio, find_ffmpeg};
use od_store::ProjectRoot;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mp4Request {
    #[serde(flatten)]
    base: ExportRequest,
    #[serde(default)]
    fps: Option<u32>,
    #[serde(default)]
    output: Option<String>,
}

fn bad(code: ErrorCode, status: StatusCode, message: impl Into<String>) -> ExportErr {
    ExportErr::new(status, code, message)
}

/// Captures `entry` (a composition read as `comp`) at `fps` and encodes
/// it with `ffmpeg`: the MP4, its frames, and the PNG of the frame at each
/// of `keep` (seconds), clamped to the last frame. `require_timeline`:
/// fail when the page never registered its root timeline. `audio` is
/// mixed into one AAC stream as long as the captured film; none leaves
/// the MP4 picture only. Also the film's [`renders::render_key`]: `None`
/// when an audio track could not be read or changed during the render, so
/// what was mixed is not known for sure, and when the page's scripts asked
/// for project files, which the key does not hold (#661).
///
/// # Errors
/// Renderer and ffmpeg failures, I/O.
#[allow(clippy::too_many_arguments)] // one call per route, all required
pub(crate) async fn render_mp4(
    state: &AppState,
    renderer: &dyn Renderer,
    entry: &Entry,
    base: &mut ExportRequest,
    comp: &Composition,
    fps: u32,
    ffmpeg: &std::path::Path,
    keep: &[f64],
    require_timeline: bool,
    audio: &[AudioTrack],
) -> ExportResult<Rendered> {
    base.width = Some(comp.width);
    base.height = Some(comp.height);
    let sound_before = audio_now(audio).await;
    let scratch = scratch(state, entry, base)
        .await
        .and_then(Scratch::for_film)
        .map_err(ExportErr::of_film)?;
    let frames_dir = scratch.dir.path().join("frames");
    let frames = renderer
        .render_frames(
            &scratch.target,
            FrameOptions {
                fps,
                duration_ms: comp.duration_ms.unwrap_or(0),
                require_timeline,
            },
            &frames_dir,
        )
        .await?;
    let mp4 = scratch.dir.path().join("out.mp4");
    let film_seconds = f64::from(frames.count) / f64::from(frames.fps.max(1));
    encode_mp4_with_audio(ffmpeg, &frames_dir, frames.fps, &mp4, audio, film_seconds).await?;
    let bytes = tokio::fs::read(&mp4).await.map_err(internal)?;
    let mut kept = Vec::with_capacity(keep.len());
    for t in keep {
        let png = frames_dir.join(frame_file_name(frame_at(*t, frames)));
        kept.push(tokio::fs::read(&png).await.map_err(internal)?);
    }
    let sound_after = audio_now(audio).await;
    let key = sound_before
        .filter(|before| sound_after.as_ref() == Some(before) && scratch.is_whole())
        .map(|sound| renders::render_key(&scratch.html_sha, fps, comp, &sound));
    Ok(Rendered {
        bytes,
        frames,
        kept,
        key,
    })
}

/// A film [`render_mp4`] made.
pub(crate) struct Rendered {
    pub(crate) bytes: Vec<u8>,
    pub(crate) frames: FrameSet,
    /// The PNG of each frame asked to be kept.
    pub(crate) kept: Vec<Vec<u8>>,
    /// [`renders::render_key`], when certain.
    pub(crate) key: Option<String>,
}

/// [`renders::audio_digest`] of `tracks` now; `None` when one cannot be read.
async fn audio_now(tracks: &[AudioTrack]) -> Option<String> {
    let tracks = tracks.to_vec();
    crate::spawn::spawn_blocking_in_span(move || renders::audio_digest(&tracks).ok())
        .await
        .ok()
        .flatten()
}

/// The key the film of `entry` would be rendered with now, without
/// rendering it: the page bundled as [`scratch`] bundles it.
async fn key_now(
    entry: &Entry,
    comp: &Composition,
    fps: u32,
    audio: &[AudioTrack],
) -> Option<String> {
    let sound = audio_now(audio).await?;
    let page = bundle(entry, true).await.ok()?;
    if page.refused.is_some() {
        return None; // such a film is never rendered (`Scratch::for_film`)
    }
    Some(renders::render_key(
        &crate::cas::tag_of(page.html.as_bytes()),
        fps,
        comp,
        &sound,
    ))
}

/// 0-based index of the frame shown at `seconds`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped
fn frame_at(seconds: f64, frames: FrameSet) -> u32 {
    let last = frames.count.saturating_sub(1);
    let i = (seconds.max(0.0) * f64::from(frames.fps)).floor();
    if i.is_finite() && i < f64::from(last) {
        i as u32
    } else {
        last
    }
}

/// Response header of a downloaded MP4: how many audio tracks it mixes, for
/// the Export toast and `od export` (the JSON form says `audioTracks`).
pub const AUDIO_TRACKS_HEADER: &str = "x-od-audio-tracks";

/// Response header of a downloaded MP4 that is not a new render: `1` for
/// the film already in the project ([`renders::reusable`]), `cache` for the
/// one downloaded before from the same source ([`renders::cached_film`]).
pub const REUSED_HEADER: &str = "x-od-mp4-reused";

/// The composition to render when the export names an MP4 (the film open
/// in the Studio, or a Motion project's entry file when no `fileName` is
/// given): see [`source_in`]. `None` when an HTML page is named; a video
/// no composition renders is a 422.
async fn film_source(
    state: &AppState,
    id: &str,
    req: &ExportRequest,
) -> ExportResult<Option<String>> {
    let named = req
        .file_name
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(str::to_owned);
    let id = id.to_owned();
    let found = state
        .blocking(move |s| {
            let project = s.get_project(&id)?;
            let Some(film) =
                named.or_else(|| project.metadata.as_ref().and_then(|m| m.entry_file.clone()))
            else {
                return Ok(None);
            };
            if !film.to_ascii_lowercase().ends_with(".mp4") {
                return Ok(None);
            }
            let root = s.project_root(&project)?;
            Ok(Some((
                film.clone(),
                source_in(s.data_dir().root(), &root, &project, &film),
            )))
        })
        .await?;
    match found {
        None => Ok(None),
        Some((_, Some(source))) => Ok(Some(source)),
        Some((film, None)) => Err(bad(
            ErrorCode::NotAComposition,
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "{film} is a video, and no HyperFrames composition in this project renders it."
            ),
        )),
    }
}

/// The composition `film` comes from, only when it is a film rendered
/// here: a render recorded for it (its recorded page while still there,
/// else the project's composition), or the project's entry file (a Motion
/// film from before the records). Any other video in the project (a clip
/// the user uploaded, a reference video the agent saved) gets `None`:
/// "MP4 video" there would hand over another video under the clip's name.
fn source_in(
    data: &std::path::Path,
    root: &ProjectRoot,
    project: &Project,
    film: &str,
) -> Option<String> {
    if let Some(source) = renders::rendered_from(data, root, &project.id, film) {
        return Some(source)
            .filter(|src| od_store::files::stat_file(root, src).is_ok())
            .or_else(|| composition_file(root));
    }
    let entry = project
        .metadata
        .as_ref()
        .and_then(|m| m.entry_file.as_deref());
    (entry == Some(film))
        .then(|| composition_file(root))
        .flatten()
}

/// `GET /api/projects/:id/export/mp4-source?file=<film.mp4>`: the
/// composition an MP4 export of that film renders (`{ "fileName": … }`,
/// `null` when none does). The Export menu offers "MP4 video" on a film's
/// tab only when there is one.
///
/// # Errors
/// Store failures (an unknown project is a 404).
pub async fn film_source_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    axum::extract::Query(q): axum::extract::Query<FilmQuery>,
) -> ApiResult<Json<Value>> {
    let source = state
        .blocking(move |s| {
            let project = s.get_project(&id)?;
            let root = s.project_root(&project)?;
            Ok(source_in(s.data_dir().root(), &root, &project, &q.file))
        })
        .await?;
    Ok(Json(json!({ "fileName": source })))
}

#[derive(Debug, Deserialize)]
pub struct FilmQuery {
    file: String,
}

/// One line per MP4 export about its sound, with the fields of the
/// `media generate` log, so both ways out of a film are counted.
fn log_audio(project: &str, started: Instant, policy: &str, tracks: usize, mux: &str) {
    tracing::info!(
        project,
        render_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        audio_policy = policy,
        audio_tracks = tracks,
        audio_mux = mux,
        "export mp4 audio"
    );
}

/// `GET /api/media/motion-projects`: the projects Media ▸ MP4 can render
/// (`{ projects: [{ id, name, fileName }] }`, newest project first), each
/// with the composition it renders. A plain page project is not listed:
/// its render could only fail.
///
/// # Errors
/// Store failures.
pub async fn motion_projects(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let projects = state
        .blocking(|s| {
            let mut out = Vec::new();
            for p in s.list_projects()? {
                if p.id == LIBRARY_PROJECT_ID {
                    continue;
                }
                let Some(file) = s.project_root(&p).ok().and_then(|r| composition_file(&r)) else {
                    continue;
                };
                out.push(json!({ "id": p.id, "name": p.name, "fileName": file }));
            }
            Ok(out)
        })
        .await?;
    Ok(Json(json!({ "projects": projects })))
}

/// The composition a project renders to MP4: an `index.html` with a
/// `[data-composition-id]` root. The top-level one first (a HyperFrames
/// project keeps it there), else the newest (Motion keeps each film in
/// `motion-source/<film>/`). Other HTML files are pages, or a film's
/// sub-compositions, which do not render alone. `None`: not a motion
/// project.
pub(crate) fn composition_file(root: &ProjectRoot) -> Option<String> {
    let is_index = |name: &str| {
        name.rsplit('/')
            .next()
            .is_some_and(|base| base.eq_ignore_ascii_case("index.html"))
    };
    let mut found: Vec<_> = od_store::files::list_files(root)
        .ok()?
        .into_iter()
        .filter(|f| is_index(&f.name) && f.size <= MAX_ENTRY_BYTES)
        .collect();
    // Newest first already; a stable sort brings the top-level one up.
    found.sort_by_key(|f| f.name.contains('/'));
    found.into_iter().map(|f| f.name).find(|name| {
        od_store::files::read_file(root, name)
            .is_ok_and(|(_, html)| hyperframes::has_root(&String::from_utf8_lossy(&html)))
    })
}

pub async fn export_mp4(
    State(state): State<AppState>,
    Extension(renderer): Extension<Arc<dyn Renderer>>,
    Path(id): Path<String>,
    body: Bytes,
) -> ExportResult<Response> {
    let started = Instant::now();
    let mut req: Mp4Request = if body.iter().all(u8::is_ascii_whitespace) {
        Mp4Request::default()
    } else {
        serde_json::from_slice(&body).map_err(|e| {
            bad(
                ErrorCode::BadRequest,
                StatusCode::BAD_REQUEST,
                e.to_string(),
            )
        })?
    };
    let output = req
        .output
        .as_deref()
        .map(str::trim)
        .filter(|o| !o.is_empty())
        .map(str::to_owned);
    if output
        .as_deref()
        .is_some_and(|o| !o.to_ascii_lowercase().ends_with(".mp4"))
    {
        return Err(bad(
            ErrorCode::BadRequest,
            StatusCode::BAD_REQUEST,
            "output must be a project path ending in .mp4",
        ));
    }
    if let Some(source) = film_source(&state, &id, &req.base).await? {
        req.base.file_name = Some(source);
    }
    let entry = resolve_entry(&state, id, &req.base).await?;
    let (root, path) = (entry.root.clone(), entry.path.clone());
    let html =
        crate::spawn::spawn_blocking_in_span(move || od_store::files::read_file(&root, &path))
            .await
            .map_err(internal)??
            .1;
    let comp = hyperframes::composition(&String::from_utf8_lossy(&html)).map_err(|e| match e {
        // Not a motion project at all: say so in the user's words.
        CompositionError::NoRoot => bad(
            ErrorCode::NotAComposition,
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "This project is not a motion video: {} has no HyperFrames composition ([data-composition-id] root). Make one with a Motion project.",
                entry.path
            ),
        ),
        _ => bad(
            ErrorCode::ValidationFailed,
            StatusCode::UNPROCESSABLE_ENTITY,
            e.to_string(),
        ),
    })?;
    let fps = req
        .fps
        .filter(|f| (1..=MAX_FPS).contains(f))
        .unwrap_or(comp.fps);
    // Fail fast, before minutes of capture, when ffmpeg is missing.
    let ffmpeg = find_ffmpeg()?;
    // The composition's sound, as `od media generate` mixes it: checked
    // before capture, so a required track that is missing writes nothing.
    let html = String::from_utf8_lossy(&html).into_owned();
    let policy = hyperframes::audio_policy(&html).as_str();
    let comp_dir = match entry.path.rsplit_once('/') {
        Some((dir, _)) => entry.root.dir.join(dir),
        None => entry.root.dir.clone(),
    };
    #[allow(clippy::cast_precision_loss)] // film lengths are far below 2^52 ms
    let film_seconds = comp
        .duration_ms
        .map_or(f64::INFINITY, |ms| ms as f64 / 1000.0);
    let plan = crate::spawn::spawn_blocking_in_span(move || audio_plan(&comp_dir, &html, film_seconds))
        .await
        .map_err(internal)?
        .map_err(|e| {
            log_audio(&entry.project.id, started, policy, 0, "refused");
            // Export keeps refusing (a film that names a track must not
            // leave silently), but says how to get the picture alone.
            bad(
                ErrorCode::ValidationFailed,
                StatusCode::UNPROCESSABLE_ENTITY,
                format!(
                    "{e} Or declare <meta name=\"od-motion-audio\" content=\"silent\"> to export without sound."
                ),
            )
        })?;
    let tracks = plan.tracks.len();
    // The film already in the project, rendered from this very source and
    // unchanged since, else the one downloaded before from it: handed over
    // as it is (a download only; `output` asks for a file written).
    if output.is_none()
        && let Some(key) = key_now(&entry, &comp, fps, &plan.tracks).await
    {
        let data = state.store.data_dir().root().to_path_buf();
        let (root, pid) = (entry.root.clone(), entry.project.id.clone());
        let found = crate::spawn::spawn_blocking_in_span(move || {
            renders::reusable(&data, &root, &pid, &key)
                .map(|(film, bytes)| (Some(film), bytes))
                .or_else(|| renders::cached_film(&data, &key).map(|bytes| (None, bytes)))
        })
        .await
        .map_err(internal)?;
        if let Some((film, bytes)) = found {
            let reused = if let Some(film) = film {
                tracing::info!(project = %entry.project.id, film, "export mp4 reused the film in the project");
                "1"
            } else {
                tracing::info!(project = %entry.project.id, "export mp4 reused the film downloaded before");
                "cache"
            };
            log_audio(&entry.project.id, started, policy, tracks, "reused");
            let mut res = attachment(
                "video/mp4",
                &entry.filename(req.base.title.as_deref(), "mp4"),
                bytes,
            );
            res.headers_mut()
                .insert(AUDIO_TRACKS_HEADER, axum::http::HeaderValue::from(tracks));
            res.headers_mut()
                .insert(REUSED_HEADER, axum::http::HeaderValue::from_static(reused));
            return Ok(res);
        }
    }
    let Rendered {
        bytes, frames, key, ..
    } = render_mp4(
        &state,
        renderer.as_ref(),
        &entry,
        &mut req.base,
        &comp,
        fps,
        &ffmpeg,
        &[],
        false,
        &plan.tracks,
    )
    .await
    .inspect_err(|_| log_audio(&entry.project.id, started, policy, tracks, "failed"))?;
    log_audio(
        &entry.project.id,
        started,
        policy,
        tracks,
        if tracks == 0 { "none" } else { "mixed" },
    );
    let Some(output) = output else {
        // Kept for the next download of the same source, when what was
        // rendered is certain (no key: a track changed during the render).
        if let Some(key) = key {
            let data = state.store.data_dir().root().to_path_buf();
            let film = bytes.clone();
            let kept = crate::spawn::spawn_blocking_in_span(move || {
                renders::keep_film(&data, &key, &film, renders::FILM_CACHE_BYTES)
            })
            .await;
            if let Err(e) = kept.map_err(internal).and_then(|r| r.map_err(internal)) {
                tracing::warn!(error = %e.message(), "could not keep the film downloaded");
            }
        }
        let mut res = attachment(
            "video/mp4",
            &entry.filename(req.base.title.as_deref(), "mp4"),
            bytes,
        );
        res.headers_mut()
            .insert(AUDIO_TRACKS_HEADER, axum::http::HeaderValue::from(tracks));
        return Ok(res);
    };
    let project_id = entry.project.id.clone();
    let source = entry.path.clone();
    let file = state
        .blocking(move |s| {
            let mp4 = crate::cas::tag_of(&bytes);
            let file = s.write_file(&project_id, &output, &bytes, true, None)?;
            let record = Some(renders::Record { key, mp4, source });
            if let Err(e) = renders::note(s.data_dir().root(), &project_id, &file.name, record) {
                tracing::warn!(error = %e, "could not record the film rendered");
            }
            Ok(file)
        })
        .await?;
    Ok(Json(json!({
        "file": file,
        "frames": frames.count,
        "fps": frames.fps,
        "width": frames.width,
        "height": frames.height,
        "audioTracks": tracks,
    }))
    .into_response())
}
