use crate::error::{ApiErr, ApiJson, ApiResult};
use crate::state::AppState;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use od_contracts::{
    CreateProjectRequest, CreateProjectResponse, DuplicateProjectRequest, DuplicateProjectResponse,
    OkResponse, ProjectResponse, ProjectsResponse, UpdateProjectRequest,
};
use std::time::Duration;

/// Every project but the media library's, which holds uploads and is not
/// a design the user made.
pub async fn list(State(state): State<AppState>) -> ApiResult<ApiJson<ProjectsResponse>> {
    let mut projects = state.blocking(|s| s.list_projects_with_entry()).await?;
    projects.retain(|p| p.id != crate::routes::library::assets::LIBRARY_PROJECT_ID);
    Ok(ApiJson(ProjectsResponse { projects }))
}

pub async fn create(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<CreateProjectRequest>,
) -> ApiResult<ApiJson<CreateProjectResponse>> {
    // baseDir points a project at the user's own folder; only folder import
    // (which validates the folder) may set it.
    if req.metadata.as_ref().is_some_and(|m| m.base_dir.is_some()) {
        return Err(ApiErr::bad_request(
            "baseDir can only be set by folder import",
        ));
    }
    let mut req = req;
    let (project, conversation_id) = state
        .blocking(move |s| {
            // Settings ▸ Project locations: a custom default base.
            crate::routes::manage::locations::place_in_default(s, &mut req)?;
            let placed = req.metadata.as_ref().and_then(|m| m.base_dir.clone());
            s.create_project(req).inspect_err(|_| {
                // The folder was made for this project only: drop it again.
                if let Some(dir) = placed {
                    let _ = std::fs::remove_dir(dir);
                }
            })
        })
        .await?;
    Ok(ApiJson(CreateProjectResponse {
        project,
        conversation_id,
    }))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<ApiJson<ProjectResponse>> {
    let wanted = id.clone();
    let project = state
        .blocking(move |s| {
            let project = s.get_project(&id)?;
            // Opening a project: images of drafts no page released for a
            // day (a crash) go.
            if let Err(e) = s.sweep_draft_uploads(od_store::drafts::DRAFT_MAX_AGE_MS) {
                tracing::warn!(error = %e, "cannot sweep old draft images");
            }
            Ok(project)
        })
        .await
        .inspect_err(|e| {
            // A link to a project that is gone (Recent, Messages, a bookmark).
            if e.status == axum::http::StatusCode::NOT_FOUND {
                tracing::info!(project = %wanted, "project not found");
            }
        })?;
    Ok(ApiJson(ProjectResponse { project }))
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(patch): ApiJson<UpdateProjectRequest>,
) -> ApiResult<ApiJson<ProjectResponse>> {
    let project = state
        .blocking(move |s| s.update_project(&id, patch))
        .await?;
    Ok(ApiJson(ProjectResponse { project }))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<crate::routes::file_ops::DeleteQuery>,
) -> ApiResult<ApiJson<OkResponse>> {
    // A task of its own: stopping the runs can end the client itself (an
    // agent deleting its own project through `od mcp`, a process of its
    // group), and axum drops the handler when the client goes. The delete
    // asked for still happens.
    crate::spawn::spawn_in_span(delete_stopping_runs(state, id, q.permanent))
        .await
        .map_err(|e| ApiErr::internal(e.to_string()))??;
    Ok(ApiJson(OkResponse { ok: true }))
}

/// How long a delete waits for the project's runs to end: the engine's
/// SIGTERM grace, SIGKILL, then a little (as `STOP_ALL_LIMIT`).
const STOP_RUNS_LIMIT: Duration = Duration::from_secs(8);

async fn delete_stopping_runs(state: AppState, id: String, permanent: bool) -> ApiResult<()> {
    // An agent still running there would write on into the folder moved to
    // the Trash (its cwd follows the rename), or into one that is gone.
    let left = state.runs.stop_project(&id, STOP_RUNS_LIMIT).await;
    if left > 0 {
        tracing::warn!(project = %id, left, "runs still going as the project is deleted");
    }
    // Its shells too: a command still running there would write on into the
    // moved folder until the terminal's kill grace ends.
    state.platform.terminals.close_project(&id).await;
    let pid = id.clone();
    state
        .blocking(move |s| {
            if permanent {
                s.delete_project_permanently(&pid)?;
            } else {
                s.delete_project(&pid)?;
            }
            // The films it rendered are gone with it.
            if let Err(e) = crate::routes::media::renders::forget(s.data_dir().root(), &pid) {
                tracing::warn!(error = %e, "could not drop the project's film records");
            }
            Ok(())
        })
        .await?;
    Ok(())
}

/// Body is optional: an empty body duplicates with the default name.
pub async fn duplicate(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<ApiJson<DuplicateProjectResponse>> {
    let req: DuplicateProjectRequest = if body.iter().all(u8::is_ascii_whitespace) {
        DuplicateProjectRequest::default()
    } else {
        serde_json::from_slice(&body).map_err(|e| ApiErr::bad_request(e.to_string()))?
    };
    let res = state
        .blocking(move |s| s.duplicate_project(&id, req.name.as_deref()))
        .await?;
    Ok(ApiJson(res))
}
