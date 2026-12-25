//! Manual edit (spec 1.2, track C1-preview). Mounted with one `merge` in
//! [`crate::router`]. Writes go through `POST source-edits` (attributes,
//! element HTML, removal) and undo/redo through a guarded version restore.
//!
//! - `POST /api/projects/:id/source-element`: one element as the source has
//!   it (attributes in order, its exact HTML, its text), for the panel.

use super::preview_tools::{blocking, element_err};
use crate::error::{ApiErr, ApiJson, ApiResult};
use crate::state::AppState;
use axum::Router;
use axum::extract::{Path, State};
use axum::routing::post;
use od_contracts::{SourceElementRequest, SourceElementResponse};
use od_preview::source_patch::read_element;
use od_store::paths::is_html_name;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/projects/{id}/source-element", post(source_element))
}

async fn source_element(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<SourceElementRequest>,
) -> ApiResult<ApiJson<SourceElementResponse>> {
    if !is_html_name(&req.file) {
        return Err(ApiErr::bad_request("only HTML files have elements"));
    }
    let element = blocking(&state, move |s| {
        let (_, bytes) = s.read_file(&id, &req.file)?;
        let html = std::str::from_utf8(&bytes)
            .map_err(|_| ApiErr::bad_request("HTML file is not valid UTF-8"))?;
        // A path of another page than this file: nothing says the element
        // was not in the source that page shows.
        let page = req.page.map(|page| page == crate::cas::tag_of(&bytes));
        let other_page = page == Some(false);
        let mut element = read_element(
            html,
            &req.selector,
            req.expect_tag.as_deref(),
            req.expect_text.as_deref(),
            page == Some(true),
        )
        .map_err(|e| element_err(e, other_page, page == Some(true)))?;
        if other_page {
            element.place = None;
        }
        Ok(element)
    })
    .await?;
    Ok(ApiJson(element))
}
