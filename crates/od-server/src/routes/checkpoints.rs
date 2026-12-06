//! "Undo this turn" and Redo (#525): a turn's checkpoint, read and applied
//! through the store (`od_store::checkpoints`). The UI, `od project
//! undo-turn` and the MCP tool `undo_turn` all go through these routes.

use crate::error::{ApiJson, ApiResult};
use crate::slide_follow::follow_slides;
use crate::state::AppState;
use axum::extract::{Path, State};
use od_contracts::TurnCheckpoint;

/// `GET /api/runs/{id}/checkpoint`: what the turn changed and whether it
/// can be undone; `null` for a turn with none (no change, an old turn gone,
/// an unknown run), so the chat asks each turn without a failed request.
/// Only reads.
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<ApiJson<Option<TurnCheckpoint>>> {
    let checkpoint = state
        .blocking(move |s| match s.turn_checkpoint(&id) {
            Ok(c) => Ok(Some(c)),
            Err(od_store::StoreError::CheckpointNotFound) => Ok(None),
            Err(e) => Err(e),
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
