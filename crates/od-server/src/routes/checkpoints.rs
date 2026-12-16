//! "Undo this turn" and Redo (#525): a turn's checkpoint, read and applied
//! through the store (`od_store::checkpoints`). The UI, `od project
//! undo-turn` and the MCP tool `undo_turn` all go through these routes.

use crate::error::{ApiErr, ApiJson, ApiResult};
use crate::routes::raw;
use crate::slide_follow::follow_slides;
use crate::state::AppState;
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use od_contracts::{SideStatus, TurnCheckpoint, TurnDiffResponse, TurnSide, TurnSideFile};
use od_preview::{encode_path, encode_segment};
use od_store::{CompareFile, SideBytes};
use serde::Deserialize;

/// `GET …/checkpoint?changed=1`: each change marked `changed_since`.
#[derive(Debug, Default, Deserialize)]
pub struct CheckpointQuery {
    changed: Option<String>,
}

/// `GET /api/runs/{id}/checkpoint`: what the turn changed and whether it
/// can be undone; `null` for a turn with none (no change, an old turn gone,
/// an unknown run), so the chat asks each turn without a failed request.
/// Only reads.
/// With `changed=1` each change says whether its file still holds what
/// the turn left (`changed_since`, #599): every such file is read and
/// hashed, so only Compare asks it.
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<CheckpointQuery>,
) -> ApiResult<ApiJson<Option<TurnCheckpoint>>> {
    let changed = q.changed.as_deref() == Some("1");
    let checkpoint = state
        .blocking(move |s| {
            match if changed {
                s.turn_checkpoint_changed(&id)
            } else {
                s.turn_checkpoint(&id)
            } {
                Ok(c) => Ok(Some(c)),
                Err(od_store::StoreError::CheckpointNotFound) => Ok(None),
                Err(e) => Err(e),
            }
        })
        .await?;
    Ok(ApiJson(checkpoint))
}

/// `POST /api/runs/{id}/undo`: takes back every file the turn changed that
/// still holds what it left; the others are listed in `skipped`. 409
/// `TURN_NOT_UNDOABLE` (`params.reason`) with nothing changed.
pub async fn undo(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<ApiJson<TurnCheckpoint>> {
    // The comments on a page's slides follow it, as a Restore's do.
    let checkpoint = state
        .blocking(move |s| s.undo_turn(&id, Some(&follow_slides(None))))
        .await?;
    Ok(ApiJson(checkpoint))
}

/// `POST /api/runs/{id}/redo`: puts again what the last undo took back.
pub async fn redo(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<ApiJson<TurnCheckpoint>> {
    let checkpoint = state
        .blocking(move |s| s.redo_turn(&id, Some(&follow_slides(None))))
        .await?;
    Ok(ApiJson(checkpoint))
}

/// `GET …/checkpoint/file?path=&side=before|after[&compare=1][&raw=1]`.
#[derive(Debug, Deserialize)]
pub struct SideQuery {
    path: String,
    side: TurnSide,
    compare: Option<String>,
    raw: Option<String>,
}

/// `GET /api/runs/{id}/checkpoint/file`: one side of a file the turn
/// changed (#599: Compare), from the bytes its checkpoint saved, read with
/// no link followed and hashed again. Only reads. JSON by default
/// ([`TurnSideFile`]; a page with `compare=1` holds the compare script
/// and its `frameUrl`, #602); `raw=1` sends the bytes (an image's
/// thumbnail), 404 for a side with none to send. 404 for a path the turn
/// did not change, but a page with `compare=1`: the project's page now, on
/// both sides (a turn that changed only what the page loads), with no
/// `content` (its frame reads it).
pub async fn side_file(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<SideQuery>,
) -> ApiResult<Response> {
    let path = q.path.clone();
    let after = q.side == TurnSide::After;
    let run = id.clone();
    let compare = q.compare.as_deref() == Some("1");
    let page = od_store::paths::is_html_name(&q.path);
    let framed = compare && page;
    let (shown, project) = state
        .blocking(move |s| {
            if framed {
                // A page the turn did not change is the project's on both
                // sides (#602): a turn that changed only its stylesheet.
                let (project, file) = s.turn_compare_file(&id, &path, after)?;
                return Ok(match file {
                    CompareFile::Side(bytes) => {
                        let project = matches!(bytes, SideBytes::Present(_)).then_some(project);
                        (Shown::Side(bytes), project)
                    }
                    CompareFile::Current(file, _) => (Shown::Unchanged(file.size), Some(project)),
                });
            }
            Ok((Shown::Side(s.turn_side_file(&id, &path, after)?), None))
        })
        .await?;
    if q.raw.as_deref() == Some("1") {
        let Shown::Side(SideBytes::Present(bytes)) = shown else {
            return Err(crate::error::ApiErr::new(
                axum::http::StatusCode::NOT_FOUND,
                od_contracts::ErrorCode::FileNotFound,
                "no bytes on this side",
            ));
        };
        let mime = od_store::paths::mime_for(&q.path);
        let mut res = ([(header::CONTENT_TYPE, mime)], bytes).into_response();
        let headers = res.headers_mut();
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            header::HeaderValue::from_static("nosniff"),
        );
        // Shown as an image only; a page or an SVG never runs as the app.
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            header::HeaderValue::from_static(od_preview::RAW_CSP),
        );
        headers.insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
        return Ok(res);
    }
    // A page's frame loads it from the compare route, its own files
    // beside it (#602), under a scope of its own: a scope's full hour.
    let frame_url = project.map(|project| {
        let scope = state.preview.scopes.mint(&project);
        format!(
            "/api/runs/{}/checkpoint/{}/{}/{}?compare=1",
            encode_segment(&run),
            side_name(q.side),
            scope.token,
            encode_path(&q.path)
        )
    });
    let (status, content, bridged) = match shown {
        // The frame reads it; the compare script goes in as in any page.
        Shown::Unchanged(size) => (SideStatus::Present, None, fits_compare(size)),
        Shown::Side(SideBytes::Absent) => (SideStatus::Absent, None, false),
        Shown::Side(SideBytes::Unavailable) => (SideStatus::Unavailable, None, false),
        Shown::Side(SideBytes::Present(bytes)) => {
            let (bytes, bridged) = if page && compare {
                match od_preview::inject_compare(&bytes) {
                    Ok(injected) => (injected, true),
                    Err(_) => (bytes, false),
                }
            } else {
                (bytes, false)
            };
            (SideStatus::Present, String::from_utf8(bytes).ok(), bridged)
        }
    };
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        ApiJson(TurnSideFile {
            path: q.path,
            side: q.side,
            status,
            content,
            bridged,
            frame_url,
        }),
    )
        .into_response())
}

/// `GET …/checkpoint/diff?path=`.
#[derive(Debug, Deserialize)]
pub struct DiffQuery {
    path: String,
}

/// `GET /api/runs/{id}/checkpoint/diff?path=`: the line diff of a page
/// from before to after the turn (Compare's Source tab), as the version
/// diff makes it (`crate::version_diff`). Reads both sides as
/// [`side_file`] reads them for a frame: a side with no file is empty, a
/// page the turn left is the same on both sides (no row changed). 404 for
/// a side whose bytes are not there to read. Only reads.
pub async fn side_diff(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<DiffQuery>,
) -> ApiResult<Response> {
    let body = state
        .blocking(move |s| {
            let mut text = [String::new(), String::new()];
            for (i, after) in [false, true].into_iter().enumerate() {
                let (_, file) = s.turn_compare_file(&id, &q.path, after)?;
                match file {
                    CompareFile::Side(SideBytes::Present(bytes)) => {
                        text[i] = String::from_utf8_lossy(&bytes).into_owned();
                    }
                    CompareFile::Side(SideBytes::Absent) => {}
                    CompareFile::Side(SideBytes::Unavailable) => {
                        return Err(od_store::StoreError::FileNotFound);
                    }
                    // The turn left it: no line to compare.
                    CompareFile::Current(..) => {}
                }
            }
            let (d, changed_slides) =
                crate::version_diff::compare(&text[0], &text[1], crate::version_diff::DIFF_BUDGET);
            Ok(TurnDiffResponse {
                rows: d.rows,
                added: d.added,
                removed: d.removed,
                changed_slides,
                approximate: d.approximate,
                truncated: d.truncated,
            })
        })
        .await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], ApiJson(body)).into_response())
}

/// What [`side_file`] read: a side of a file the turn changed, or (a page
/// for Compare) the project's page now, of this size, which it left.
enum Shown {
    Side(SideBytes),
    Unchanged(u64),
}

/// Whether a page of `size` bytes takes the compare script
/// ([`od_preview::inject_compare`] refuses only a larger one).
fn fits_compare(size: u64) -> bool {
    usize::try_from(size).is_ok_and(|size| size <= od_preview::MAX_INJECT_BYTES)
}

fn side_name(side: TurnSide) -> &'static str {
    match side {
        TurnSide::Before => "before",
        TurnSide::After => "after",
    }
}

/// `GET /api/runs/{id}/checkpoint/{side}/{scope}/{*path}` (#602): a file
/// the page in a turn's Compare frame loads, as that side of the turn
/// shows it: the side its checkpoint saved for a file the turn changed
/// (404 for a side with no bytes), else the project's file now. The page
/// itself with `?compare=1` holds the compare script.
///
/// As the preview scope's route: `scope` must be a live one of the run's
/// project, the answer has the preview CSP, `nosniff` and `no-store`, and
/// a sandboxed frame (`Origin: null`) may read it cross-origin through
/// the scope (decision #11). Every path that is not a plain project path
/// or leaves the project (`..`, absolute, a link out) is a 404. A frame's
/// load that fails gets an error page. Only reads.
pub async fn compare_file(
    State(state): State<AppState>,
    Path((id, side, scope, path)): Path<(String, String, String, String)>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let navigation = crate::routes::preview::is_navigation(&headers);
    let res = serve_compare(state, (id, side, scope, path), query.as_deref(), &headers)
        .await
        .unwrap_or_else(IntoResponse::into_response);
    if navigation {
        crate::routes::preview::as_error_page(res).await
    } else {
        res
    }
}

async fn serve_compare(
    state: AppState,
    (id, side, scope, path): (String, String, String, String),
    query: Option<&str>,
    headers: &HeaderMap,
) -> ApiResult<Response> {
    let not_found = || ApiErr::not_found("no such file in this compare");
    let after = match side.as_str() {
        "before" => false,
        "after" => true,
        _ => return Err(not_found()),
    };
    // The scope first, as the preview's route: a request without one reads
    // no checkpoint, and learns nothing of it.
    let run = id.clone();
    let project = state.blocking(move |s| s.project_of_run(&run)).await?;
    if !state.preview.scopes.resolve(&project, &scope) {
        return Err(not_found());
    }
    let name = path.clone();
    let (_, file) = state
        .blocking(move |s| s.turn_compare_file(&id, &name, after))
        .await?;
    let cors = raw::frame_may_read(&state, headers, &project, raw::Via::Scope);
    let compare = query.is_some_and(|q| q.split('&').any(|kv| kv == "compare=1"))
        && od_store::paths::is_html_name(&path);
    let mut res = match file {
        CompareFile::Side(SideBytes::Present(bytes)) => {
            let bytes = if compare {
                od_preview::inject_compare(&bytes).unwrap_or(bytes)
            } else {
                bytes
            };
            raw::send_bytes(&path, bytes, cors)?
        }
        CompareFile::Side(_) => return Err(not_found()),
        // The page itself, which the turn did not change (#602).
        CompareFile::Current(file, full) if compare && fits_compare(file.size) => {
            let bytes = tokio::fs::read(&full)
                .await
                .map_err(|e| ApiErr::from(od_store::StoreError::from_read_io(e)))?;
            raw::send_bytes(
                &path,
                od_preview::inject_compare(&bytes).unwrap_or(bytes),
                cors,
            )?
        }
        CompareFile::Current(file, full) => {
            // Validators and ranges are the file's; the frame reads it whole.
            let mut plain = headers.clone();
            for name in [
                header::IF_NONE_MATCH,
                header::IF_MODIFIED_SINCE,
                header::RANGE,
                header::IF_RANGE,
            ] {
                plain.remove(name);
            }
            raw::send(*file, &full, &raw::RawQuery::default(), &plain, cors).await?
        }
    };
    let headers = res.headers_mut();
    for name in [header::ETAG, header::LAST_MODIFIED, header::ACCEPT_RANGES] {
        headers.remove(name);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(od_preview::PREVIEW_CSP),
    );
    Ok(res)
}
