//! "Undo this turn" and Redo (#525): a turn's checkpoint, read and applied
//! through the store (`od_store::checkpoints`). The UI, `od project
//! undo-turn` and the MCP tool `undo_turn` all go through these routes.

use crate::error::{ApiJson, ApiResult};
use crate::slide_follow::follow_slides;
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use od_contracts::{SideStatus, TurnCheckpoint, TurnSide, TurnSideFile};
use od_store::SideBytes;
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
/// ([`TurnSideFile`]; a page with `compare=1` holds the compare script);
/// `raw=1` sends the bytes (an image's thumbnail), 404 for a side with
/// none to send. 404 for a path the turn did not change.
pub async fn side_file(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<SideQuery>,
) -> ApiResult<Response> {
    let path = q.path.clone();
    let after = q.side == TurnSide::After;
    let bytes = state
        .blocking(move |s| s.turn_side_file(&id, &path, after))
        .await?;
    if q.raw.as_deref() == Some("1") {
        let SideBytes::Present(bytes) = bytes else {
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
    let (status, content, bridged) = match bytes {
        SideBytes::Absent => (SideStatus::Absent, None, false),
        SideBytes::Unavailable => (SideStatus::Unavailable, None, false),
        SideBytes::Present(bytes) => {
            let page = od_store::paths::is_html_name(&q.path);
            let (bytes, bridged) = if page && q.compare.as_deref() == Some("1") {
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
        }),
    )
        .into_response())
}
