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
use od_contracts::{
    CheckpointState, KeepAnswer, KeepPointPlan, Message, MessageKeep, MessageRole, PointChangeInfo,
    PointUnavailable, PointsCompare, SideStatus, TurnCheckpoint, TurnDiffResponse, TurnPointInfo,
    TurnPoints, TurnSide, TurnSideFile,
};
use od_preview::{encode_path, encode_segment};
use od_store::{CompareFile, NoPoint, Point, PointSide, SideBytes};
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

/// `…/keep?point=[&conversation=]` and `…/checkpoint/keep?point=` (#602).
#[derive(Debug, Deserialize)]
pub struct KeepQuery {
    point: String,
    /// The chat the keep's row goes in ([`keep`]); the plan reads none.
    conversation: Option<String>,
}

/// The point a keep goes to: 400 for a name that is not a point's.
fn keep_point_of(q: &KeepQuery) -> ApiResult<Point> {
    parse_point(&q.point)
        .ok_or_else(|| ApiErr::bad_request("point must be <run>:before or <run>:after"))
}

/// `POST /api/runs/{id}/keep?point=` (#602): puts the project at `point`
/// of its turns as a new turn, a keep turn (`Store::keep_point`), and
/// answers its record: run id `keep-<uuid>`, undone and redone through
/// `…/undo` and `…/redo` as any turn. `id` is any run of the project. A
/// file changed by hand since Contour last took the project, over 25 MB,
/// or with no saved bytes at the point is left and listed in `skipped`. A
/// keep cut short (the app stopped) is finished first, by the next keep of
/// any point of the project. 404 for a run or point not kept in the
/// project and 409 `TURN_NOT_UNDOABLE` `running` (a run of the project
/// goes) change nothing. Any other 409 (`params.reason`: `same`,
/// `changed_since`, `skipped`, `point`, …) makes no new turn; a keep cut
/// short it finished stays finished. 400 for a name that is not a
/// point's.
///
/// A keep that wrote gets one row in the chat (#602, PR 7a): a message of
/// role `keep` naming the point and what it wrote and left, whose run is
/// the keep's own, so the row undoes it; the answer carries it
/// (`message`). The chat is `conversation`, a conversation of the run's
/// project (404 `CONVERSATION_NOT_FOUND` before anything is written),
/// else the one the run's message is in: none for a run of no message
/// (an old keep), and 400 before anything is written when a fork holds
/// it too (which one is not guessed). A refused keep gets no row. A keep
/// cut short that this one finished gets its own row first, whether this
/// one writes or is refused. A row that cannot be added is logged: the
/// project changed.
pub async fn keep(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<KeepQuery>,
) -> ApiResult<ApiJson<KeepAnswer>> {
    let point = keep_point_of(&q)?;
    let asked = q.conversation;
    let answer = state
        .blocking(move |s| {
            let chat = match asked {
                Some(cid) => {
                    let project = s.project_of_run(&id)?;
                    Some(s.get_conversation(&project, &cid)?.id)
                }
                None => match s.conversations_of_run(&id)?.as_slice() {
                    [] => None,
                    [one] => Some(one.clone()),
                    _ => {
                        return Err(od_store::StoreError::BadRequest(
                            "the run is in more than one chat: give conversation".into(),
                        ));
                    }
                },
            };
            let cut_short = s.keeps_cut_short(&id)?;
            // The comments on a page's slides follow it, as an undo's do.
            let kept = s.keep_point(&id, &point, Some(&follow_slides(None)));
            let Some(cid) = chat else {
                return kept.map(|checkpoint| KeepAnswer {
                    checkpoint,
                    message: None,
                });
            };
            for (run, at) in &cut_short {
                match s.turn_checkpoint(run) {
                    Ok(c) if c.state != CheckpointState::Redoing => {
                        add_keep_row(s, &cid, at, &c);
                    }
                    _ => {}
                }
            }
            let checkpoint = kept?;
            let message = add_keep_row(s, &cid, &point, &checkpoint);
            Ok(KeepAnswer {
                checkpoint,
                message,
            })
        })
        .await?;
    Ok(ApiJson(answer))
}

/// What a keep's row records: the point, the files it wrote and those it
/// left ([`keep`]).
fn keep_summary(point: &Point, checkpoint: &TurnCheckpoint) -> MessageKeep {
    let left = |path: &str| checkpoint.skipped.iter().any(|s| s.path == path);
    MessageKeep {
        run_id: point.run_id.clone(),
        side: turn_side(point.side),
        written: checkpoint.changes.iter().filter(|c| !left(&c.path)).count(),
        left: checkpoint.skipped.len(),
    }
}

/// The row's text where no UI words it (a transcript export, an older
/// app): the point by its turn's number in the chat, every agent or keep
/// turn counted in chat order, as the chat counts them.
fn keep_text(messages: &[Message], keep: &MessageKeep) -> String {
    let side = match keep.side {
        TurnSide::Before => "before",
        TurnSide::After => "after",
    };
    let turn = messages
        .iter()
        .filter(|m| m.role != MessageRole::User)
        .position(|m| m.run_id.as_deref() == Some(keep.run_id.as_str()))
        .map_or_else(
            || "a turn of another chat".to_owned(),
            |i| format!("turn {}", i + 1),
        );
    format!(
        "Kept the project as it was {side} {turn}. Files written: {}. Left as they were: {}.",
        keep.written, keep.left
    )
}

/// Adds the keep's row to chat `cid` ([`keep`]), or finds the one it
/// has; logged when it cannot.
fn add_keep_row(
    s: &od_store::Store,
    cid: &str,
    point: &Point,
    checkpoint: &TurnCheckpoint,
) -> Option<Message> {
    let keep = keep_summary(point, checkpoint);
    let added = s
        .list_messages(cid)
        .map(|messages| keep_text(&messages, &keep))
        .and_then(|text| s.add_keep_message(cid, &checkpoint.run_id, &text, &keep));
    match added {
        Ok(message) => Some(message),
        Err(e) => {
            tracing::warn!(run = %checkpoint.run_id, error = %e, "a keep's row was not added to its chat");
            None
        }
    }
}

/// `GET /api/runs/{id}/checkpoint/keep?point=` (#602): what [`keep`]
/// would write and leave now (`Store::keep_point_plan`), for Keep to list
/// the files it leaves before it writes. A plan that writes nothing is a
/// plan too (the project is the point already, or every file is left).
/// An image of a comment not sent yet is in neither list (invariant 6):
/// the keep never touches it.
/// It reads the project as it is: a keep cut short is not finished first,
/// as [`keep`] finishes it. Errors as [`keep`]'s, but `running` (a plan is
/// not refused while a run goes). Only reads: the project is hashed, never
/// saved.
pub async fn keep_plan(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<KeepQuery>,
) -> ApiResult<Response> {
    let point = keep_point_of(&q)?;
    let name = point_name(&point);
    let plan = state
        .blocking(move |s| s.keep_point_plan(&id, &point))
        .await?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        ApiJson(KeepPointPlan {
            point: name,
            writes: plan
                .writes
                .into_iter()
                .map(|c| PointChangeInfo {
                    path: c.path,
                    kind: c.kind,
                    too_large: c.too_large,
                })
                .collect(),
            left: plan.left,
        }),
    )
        .into_response())
}

/// `GET …/checkpoint/file?path=&side=before|after[&compare=1][&raw=1]`,
/// or `?path=&point=<run>:before|after[…]` (#602): one of `side` and
/// `point`.
#[derive(Debug, Deserialize)]
pub struct SideQuery {
    path: String,
    side: Option<TurnSide>,
    point: Option<String>,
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
///
/// With `point=` instead of `side=` (#602): the file at that point of the
/// project's turns ([`point_file`]). 400 for both or neither.
pub async fn side_file(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<SideQuery>,
) -> ApiResult<Response> {
    let side = match (q.side, q.point.as_deref()) {
        (Some(side), None) => side,
        (None, Some(point)) => {
            let point = parse_point(point)
                .ok_or_else(|| ApiErr::bad_request("point must be <run>:before or <run>:after"))?;
            return point_file(state, id, point, q).await;
        }
        _ => return Err(ApiErr::bad_request("give one of side and point")),
    };
    let path = q.path.clone();
    let after = side == TurnSide::After;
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
            return Err(no_bytes());
        };
        return Ok(raw_side(&q.path, bytes));
    }
    // A page's frame loads it from the compare route, its own files
    // beside it (#602), under a scope of its own: a scope's full hour.
    let frame_url = project.map(|project| {
        let scope = state.preview.scopes.mint(&project);
        format!(
            "/api/runs/{}/checkpoint/{}/{}/{}?compare=1",
            encode_segment(&run),
            side_name(side),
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
            side,
            status,
            content,
            bridged,
            frame_url,
            point: None,
        }),
    )
        .into_response())
}

/// 404 for a side or point with no bytes to send (`raw=1`).
fn no_bytes() -> ApiErr {
    ApiErr::new(
        axum::http::StatusCode::NOT_FOUND,
        od_contracts::ErrorCode::FileNotFound,
        "no bytes on this side",
    )
}

/// The bytes of a side or point (`raw=1`): shown as an image only, a page
/// or an SVG never runs as the app.
fn raw_side(path: &str, bytes: Vec<u8>) -> Response {
    let mime = od_store::paths::mime_for(path);
    let mut res = ([(header::CONTENT_TYPE, mime)], bytes).into_response();
    let headers = res.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(od_preview::RAW_CSP),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// The point a query names ([`od_contracts::parse_point_id`]).
fn parse_point(name: &str) -> Option<Point> {
    let (run, side) = od_contracts::parse_point_id(name)?;
    Some(Point {
        run_id: run.to_owned(),
        side: match side {
            TurnSide::Before => PointSide::Before,
            TurnSide::After => PointSide::After,
        },
    })
}

fn turn_side(side: PointSide) -> TurnSide {
    match side {
        PointSide::Before => TurnSide::Before,
        PointSide::After => TurnSide::After,
    }
}

/// The name of `point` on the wire ([`od_contracts::point_id`]).
fn point_name(point: &Point) -> String {
    od_contracts::point_id(&point.run_id, turn_side(point.side))
}

fn unavailable(why: NoPoint) -> PointUnavailable {
    match why {
        NoPoint::Running => PointUnavailable::Running,
        NoPoint::Slow => PointUnavailable::Slow,
        NoPoint::TooLarge => PointUnavailable::TooLarge,
        NoPoint::TooMany => PointUnavailable::TooMany,
        NoPoint::Interrupted => PointUnavailable::Interrupted,
        NoPoint::Error => PointUnavailable::Error,
        NoPoint::NoManifest => PointUnavailable::NoManifest,
        NoPoint::Gone => PointUnavailable::Gone,
    }
}

/// `path` when it is a plain project path, else the 404 a path the turn
/// never had gets: none that leaves the project (`..`, absolute) or names
/// a reserved folder is looked up.
fn project_path(path: &str) -> ApiResult<()> {
    od_store::paths::validate_project_path(path)
        .map(drop)
        .map_err(|_| ApiErr::from(od_store::StoreError::FileNotFound))
}

/// `GET /api/runs/{id}/checkpoint/file?point=&path=` (#602): `path` at a
/// point of the turns kept in the run's project, from the bytes its saved
/// list names, read with no link followed and hashed again
/// (`Store::point_side_file`): `unavailable` when the point cannot be
/// shown, the file was over 25 MB there or its bytes are not what was
/// saved; `absent` when the point has no file of that name, spelled as
/// there. `compare=1` and `raw=1` as for a side; a page's `frameUrl` is
/// [`point_frame_file`]'s, and a page absent at the point has none. 404
/// for a path that is not a plain project path, a point of a turn not kept
/// in the run's project, or an unknown run. Only reads.
async fn point_file(
    state: AppState,
    id: String,
    point: Point,
    q: SideQuery,
) -> ApiResult<Response> {
    project_path(&q.path)?;
    let framed = q.compare.as_deref() == Some("1") && od_store::paths::is_html_name(&q.path);
    let run = id.clone();
    let (path, at) = (q.path.clone(), point.clone());
    let (bytes, project) = state
        .blocking(move |s| {
            let bytes = s.point_side_file(&id, &at, &path)?;
            let project = match &bytes {
                SideBytes::Present(_) if framed => Some(s.project_of_run(&id)?),
                _ => None,
            };
            Ok((bytes, project))
        })
        .await?;
    if q.raw.as_deref() == Some("1") {
        let SideBytes::Present(bytes) = bytes else {
            return Err(no_bytes());
        };
        return Ok(raw_side(&q.path, bytes));
    }
    let name = point_name(&point);
    let frame_url = project.map(|project| {
        let scope = state.preview.scopes.mint(&project);
        format!(
            "/api/runs/{}/checkpoint/at/{}/{}/{}?compare=1",
            encode_segment(&run),
            encode_segment(&name),
            scope.token,
            encode_path(&q.path)
        )
    });
    let (status, content, bridged) = match bytes {
        SideBytes::Absent => (SideStatus::Absent, None, false),
        SideBytes::Unavailable => (SideStatus::Unavailable, None, false),
        SideBytes::Present(bytes) => {
            let (bytes, bridged) = if framed {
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
            side: turn_side(point.side),
            status,
            content,
            bridged,
            frame_url,
            point: Some(name),
        }),
    )
        .into_response())
}

/// `GET /api/runs/{id}/checkpoint/points` (#602): every point of the turns
/// kept in the run's project (`Store::turn_points`), the newest turn
/// first, each with why it cannot be shown. 404 for an unknown run; 409
/// `TURN_NOT_UNDOABLE` (`linked`) for a store whose `turns` is a link.
/// Only reads.
pub async fn points(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let points = state.blocking(move |s| s.turn_points(&id)).await?;
    let points = points
        .into_iter()
        .map(|p| TurnPointInfo {
            id: point_name(&p.point),
            run_id: p.point.run_id,
            side: turn_side(p.point.side),
            started_at: p.started_at,
            overlapped: p.overlapped,
            unavailable: p.unavailable.map(unavailable),
            same_as_older: p.same_as_older,
        })
        .collect();
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        ApiJson(TurnPoints { points }),
    )
        .into_response())
}

/// `GET …/checkpoint/compare?from=&to=`.
#[derive(Debug, Deserialize)]
pub struct PointsQuery {
    from: String,
    to: String,
}

/// `GET /api/runs/{id}/checkpoint/compare?from=&to=` (#602): the files two
/// points of the run's project differ by, from their saved lists
/// (`Store::points_diff`): no project file and no blob is read. A point
/// that cannot be shown answers its reason, with no change listed. An image
/// of a comment not sent yet is not listed. 400 for
/// a name that is not a point's, 404 for a point of a turn not kept in the
/// run's project or an unknown run. Only reads.
pub async fn points_compare(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<PointsQuery>,
) -> ApiResult<Response> {
    let bad = || ApiErr::bad_request("a point is <run>:before or <run>:after");
    let from = parse_point(&q.from).ok_or_else(bad)?;
    let to = parse_point(&q.to).ok_or_else(bad)?;
    let (from_name, to_name) = (point_name(&from), point_name(&to));
    let diff = state
        .blocking(move |s| {
            let mut diff = s.points_diff(&id, &from, &to)?;
            // Images of comments not sent yet are no part of the project,
            // as in its file list (invariant 6).
            if let Ok(changes) = &mut diff {
                let drafts = s.unclaimed_draft_uploads(&s.project_of_run(&id)?)?;
                changes.retain(|c| !drafts.contains(&c.path));
            }
            Ok(diff)
        })
        .await?;
    let (changes, unavailable) = match diff {
        Ok(changes) => (
            changes
                .into_iter()
                .map(|c| PointChangeInfo {
                    path: c.path,
                    kind: c.kind,
                    too_large: c.too_large,
                })
                .collect(),
            None,
        ),
        Err(why) => (Vec::new(), Some(unavailable(why))),
    };
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        ApiJson(PointsCompare {
            from: from_name,
            to: to_name,
            changes,
            unavailable,
        }),
    )
        .into_response())
}

/// `GET …/checkpoint/diff?path=`, or `?path=&from=&to=` (#602): the
/// diff between two points.
#[derive(Debug, Deserialize)]
pub struct DiffQuery {
    path: String,
    from: Option<String>,
    to: Option<String>,
}

/// `GET /api/runs/{id}/checkpoint/diff?path=`: the line diff of a page
/// from before to after the turn (Compare's Source tab), as the version
/// diff makes it (`crate::version_diff`). Reads both sides as
/// [`side_file`] reads them for a frame: a side with no file is empty, a
/// page the turn left is the same on both sides (no row changed). 404 for
/// a side whose bytes are not there to read. With `from=&to=` (#602): from
/// one point of the project's turns to another, each read as
/// [`point_file`] reads it (404 for a point not kept in the run's project
/// or not shown, 400 for one of the two only). Only reads.
pub async fn side_diff(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<DiffQuery>,
) -> ApiResult<Response> {
    let points = match (q.from.as_deref(), q.to.as_deref()) {
        (None, None) => None,
        (Some(from), Some(to)) => {
            let bad = || ApiErr::bad_request("a point is <run>:before or <run>:after");
            Some([
                parse_point(from).ok_or_else(bad)?,
                parse_point(to).ok_or_else(bad)?,
            ])
        }
        _ => return Err(ApiErr::bad_request("give both from and to, or neither")),
    };
    if points.is_some() {
        project_path(&q.path)?;
    }
    let body = state
        .blocking(move |s| {
            let mut text = [String::new(), String::new()];
            for (i, after) in [false, true].into_iter().enumerate() {
                // Two points (#602): each read as `point_file` reads it.
                let bytes = match &points {
                    Some(points) => s.point_side_file(&id, &points[i], &q.path)?,
                    None => match s.turn_compare_file(&id, &q.path, after)?.1 {
                        CompareFile::Side(bytes) => bytes,
                        // The turn left it: no line to compare.
                        CompareFile::Current(..) => SideBytes::Absent,
                    },
                };
                match bytes {
                    SideBytes::Present(bytes) => {
                        text[i] = String::from_utf8_lossy(&bytes).into_owned();
                    }
                    SideBytes::Absent => {}
                    SideBytes::Unavailable => return Err(od_store::StoreError::FileNotFound),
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
    let res = match file {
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
    Ok(as_frame_file(res))
}

/// A Compare frame's file as the preview's: no validators, `no-store`,
/// `nosniff` and the preview CSP.
fn as_frame_file(mut res: Response) -> Response {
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
    res
}

/// `GET /api/runs/{id}/checkpoint/at/{point}/{scope}/{*path}` (#602): a
/// file the page in Compare's frame of a point loads, as the project had
/// it at that point (`Store::point_frame_file`: a name found as the disk
/// finds it, `Logo.png` for `logo.png`): its page and every file
/// beside it (CSS, images, fonts, scripts) from the bytes the point's
/// list names, hashed again. A file the point has no bytes of (none
/// there, over 25 MB, not what was saved) is a 404, never the project's
/// file now. The page with `?compare=1` holds the compare script.
///
/// As [`compare_file`]: `scope` must be a live one of the run's project
/// and is checked first; preview CSP, `nosniff`, `no-store`; a sandboxed
/// frame reads it cross-origin only through the scope; every path that is
/// not a plain project path is a 404; a frame's load that fails gets an
/// error page. A point's own segment `at` keeps it apart from a turn's
/// `before|after`, and a page's relative URLs stay under the same point
/// and scope. Only reads.
pub async fn point_frame_file(
    State(state): State<AppState>,
    Path((id, point, scope, path)): Path<(String, String, String, String)>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let navigation = crate::routes::preview::is_navigation(&headers);
    let res = serve_point_frame(state, (id, point, scope, path), query.as_deref(), &headers)
        .await
        .unwrap_or_else(IntoResponse::into_response);
    if navigation {
        crate::routes::preview::as_error_page(res).await
    } else {
        res
    }
}

async fn serve_point_frame(
    state: AppState,
    (id, point, scope, path): (String, String, String, String),
    query: Option<&str>,
    headers: &HeaderMap,
) -> ApiResult<Response> {
    let not_found = || ApiErr::not_found("no such file in this compare");
    let point = parse_point(&point).ok_or_else(not_found)?;
    // The scope first: a request without one reads no checkpoint.
    let run = id.clone();
    let project = state.blocking(move |s| s.project_of_run(&run)).await?;
    if !state.preview.scopes.resolve(&project, &scope) {
        return Err(not_found());
    }
    // A point's list holds project paths only, looked up as spelled: a
    // path that is no plain project path (`..`, absolute, reserved, a link
    // the list does not name) is none of them, a 404.
    let name = path.clone();
    let bytes = state
        .blocking(move |s| s.point_frame_file(&id, &point, &name))
        .await?;
    let SideBytes::Present(bytes) = bytes else {
        return Err(not_found());
    };
    let cors = raw::frame_may_read(&state, headers, &project, raw::Via::Scope);
    let compare = query.is_some_and(|q| q.split('&').any(|kv| kv == "compare=1"))
        && od_store::paths::is_html_name(&path);
    let bytes = if compare {
        od_preview::inject_compare(&bytes).unwrap_or(bytes)
    } else {
        bytes
    };
    Ok(as_frame_file(raw::send_bytes(&path, bytes, cors)?))
}
