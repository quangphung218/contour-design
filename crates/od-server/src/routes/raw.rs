//! `GET /api/projects/:id/raw/<path>`: streams a project file with
//! `ETag`/`Last-Modified` revalidation (304) and single byte ranges (206).
//! `?still=1` serves an HTML page without its scripts, for covers.
//! Every page the preview frame shows from here carries the project's
//! preview scope in a `<base href>`: a still page, a page too large for
//! the bridge (here) and one the bridge could not go in (`preview.rs`).

use crate::error::{ApiErr, ApiResult};
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use std::io::SeekFrom;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

/// Result of parsing a `Range` header against a file size.
#[derive(Debug, PartialEq, Eq)]
enum ByteRange {
    /// Inclusive `start..=end`.
    Satisfiable(u64, u64),
    Unsatisfiable,
}

/// Single `bytes=` range (RFC 7233). `None` means "serve the whole file":
/// absent, malformed or multi-range headers.
fn parse_byte_range(header: &str, size: u64) -> Option<ByteRange> {
    let spec = header.strip_prefix("bytes=")?.trim();
    if spec.contains(',') {
        return None;
    }
    let (raw_start, raw_end) = spec.split_once('-')?;
    if raw_start.is_empty() {
        let suffix: u64 = raw_end.parse().unwrap_or(0);
        if suffix == 0 || size == 0 {
            return Some(ByteRange::Unsatisfiable);
        }
        return Some(ByteRange::Satisfiable(
            size.saturating_sub(suffix),
            size - 1,
        ));
    }
    let start: u64 = raw_start.parse().ok()?;
    if start >= size {
        return Some(ByteRange::Unsatisfiable);
    }
    let end = if raw_end.is_empty() {
        size - 1
    } else {
        let end: u64 = raw_end.parse().ok()?;
        if end < start {
            return None;
        }
        end.min(size - 1)
    };
    Some(ByteRange::Satisfiable(start, end))
}

/// Weak validator from size and mtime, like Express `send`.
fn etag_for(size: u64, mtime_ms: f64) -> String {
    // Millisecond mtimes fit in u64 for any realistic date.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let ms = mtime_ms.max(0.0) as u64;
    format!("W/\"{size:x}-{ms:x}\"")
}

fn opaque(tag: &str) -> &str {
    tag.trim().trim_start_matches("W/")
}

fn none_match(headers: &HeaderMap, etag: &str) -> Option<bool> {
    let raw = headers.get(header::IF_NONE_MATCH)?.to_str().ok()?;
    Some(
        raw.split(',')
            .any(|t| t.trim() == "*" || opaque(t) == opaque(etag)),
    )
}

fn not_modified_since(headers: &HeaderMap, mtime: SystemTime) -> bool {
    let Some(since) = headers
        .get(header::IF_MODIFIED_SINCE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| httpdate::parse_http_date(v).ok())
    else {
        return false;
    };
    // HTTP dates have second precision.
    let secs = mtime.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    UNIX_EPOCH + Duration::from_secs(secs) <= since
}

/// Types a browser renders as a scriptable document.
pub(crate) fn is_document(mime: &str) -> bool {
    let essence = mime.split(';').next().unwrap_or_default().trim();
    matches!(
        essence,
        "text/html" | "application/xhtml+xml" | "image/svg+xml" | "text/xml" | "application/xml"
    )
}

/// Query of [`raw`].
#[derive(Debug, Default, Deserialize)]
pub struct RawQuery {
    /// `1`: an HTML page without its `<script>` elements (a project cover).
    still: Option<String>,
    /// The query asks for the bridge (`preview::wants_bridge`): set by
    /// [`raw`], never by a route that serves under a scope.
    #[serde(skip)]
    bridge: bool,
}

impl RawQuery {
    fn still(&self) -> bool {
        matches!(self.still.as_deref(), Some("1" | "true"))
    }
}

/// HTML a cover can show still.
fn is_html(mime: &str) -> bool {
    let essence = mime.split(';').next().unwrap_or_default().trim();
    matches!(essence, "text/html" | "application/xhtml+xml")
}

/// How a request reached [`serve`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Via {
    /// `GET /api/projects/:id/raw/<path>`.
    Raw,
    /// `GET /api/projects/:id/preview/<scope>/<path>`, or a Compare frame's
    /// `GET /api/runs/:id/checkpoint/<side>/<scope>/<path>` (a turn's side,
    /// #602) or `…/checkpoint/at/<point>/<scope>/<path>` (a point's), its
    /// scope checked to be one the daemon gave out for this project.
    Scope,
}

/// Whether a sandboxed frame (`Origin: null`) may read this file of
/// project `id` cross-origin (#430). Only a frame of the app showing that
/// project: its assets come through the preview scope in the `<base href>`
/// the daemon put in its page (the scope is the proof, any engine), or its
/// `Referer` is that page on the app's origin (WebKit sends one; Chromium
/// sends no `Referer` from an opaque origin). Any other page with a null
/// origin (a sandboxed frame elsewhere, `file://`) is not let read.
pub(crate) fn frame_may_read(state: &AppState, headers: &HeaderMap, id: &str, via: Via) -> bool {
    headers.get(header::ORIGIN).map(HeaderValue::as_bytes) == Some(b"null")
        && (via == Via::Scope || crate::guard::is_project_page_referer(headers, id, &state.config))
}

/// The one place an answer lets a page read it cross-origin: the app's
/// preview frame, when `cors` ([`frame_may_read`]) says it is one.
fn frame_cors(builder: axum::http::response::Builder, cors: bool) -> axum::http::response::Builder {
    if cors {
        builder.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
    } else {
        builder
    }
}

/// `bytes` named `name` that are not in the project folder (a side of a
/// turn's checkpoint, #602), as [`send`] answers a file: its type,
/// `nosniff`, the preview frame's CORS. No validators: the caller sets
/// `no-store`.
pub(crate) fn send_bytes(name: &str, bytes: Vec<u8>, cors: bool) -> ApiResult<Response> {
    let mime = od_store::paths::mime_for(name);
    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if is_document(mime) {
        builder = builder.header(header::CONTENT_SECURITY_POLICY, od_preview::RAW_CSP);
    }
    frame_cors(builder.header(header::VARY, "Origin, Referer"), cors)
        .body(Body::from(bytes))
        .map_err(|e| ApiErr::internal(e.to_string()))
}

pub async fn raw(
    State(state): State<AppState>,
    Path((id, rest)): Path<(String, String)>,
    Query(mut query): Query<RawQuery>,
    axum::extract::RawQuery(text): axum::extract::RawQuery,
    headers: HeaderMap,
) -> ApiResult<Response> {
    query.bridge = crate::routes::preview::wants_bridge(text.as_deref());
    serve(state, id, rest, &query, &headers, Via::Raw).await
}

/// [`raw`] for a request that came `via` either route.
pub(crate) async fn serve(
    state: AppState,
    id: String,
    rest: String,
    query: &RawQuery,
    headers: &HeaderMap,
    via: Via,
) -> ApiResult<Response> {
    let cors = frame_may_read(&state, headers, &id, via);
    let project = id.clone();
    let path = rest.clone();
    let (file, full) = state
        .blocking(move |s| s.stat_file(&project, &path))
        .await?;
    // A page under a scope (`Via::Scope`) resolves its relative URLs there
    // already. The scope is taken only once the file is found.
    if via == Via::Raw && is_html(&file.mime) {
        let base = || {
            let dir = rest.rsplit_once('/').map_or("", |(dir, _)| dir);
            crate::routes::preview::scope_base(&state.preview, &id, &od_preview::encode_path(dir))
        };
        if query.still() {
            return still_page(&full, &file.mime, base).await;
        }
        if query.bridge && file.size > od_preview::MAX_INJECT_BYTES as u64 {
            return large_page(file, &full, base).await;
        }
    }
    send(file, &full, headers, cors).await
}

/// The project file `file` at `full`, found by [`serve`] or by a turn's
/// Compare frame (#602); `cors` is [`frame_may_read`]'s answer.
pub(crate) async fn send(
    file: od_contracts::ProjectFile,
    full: &std::path::Path,
    headers: &HeaderMap,
    cors: bool,
) -> ApiResult<Response> {
    let size = file.size;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mtime = UNIX_EPOCH + Duration::from_millis(file.mtime.max(0.0) as u64);
    let etag = etag_for(size, file.mtime);

    let mut builder = Response::builder()
        .header(header::ETAG, &etag)
        .header(header::LAST_MODIFIED, httpdate::fmt_http_date(mtime))
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    // Project HTML renders in the Studio iframe from here: no network.
    // Other types (PDF, images) keep their native viewers.
    if is_document(&file.mime) {
        builder = builder.header(header::CONTENT_SECURITY_POLICY, od_preview::RAW_CSP);
    }
    // The preview frame is sandboxed (`Origin: null`): its fonts and
    // module scripts load in CORS mode. Set before the 304 below, which
    // a revalidation of a CORS load needs too.
    builder = frame_cors(builder.header(header::VARY, "Origin, Referer"), cors);

    let fresh = none_match(headers, &etag).unwrap_or_else(|| not_modified_since(headers, mtime));
    if fresh {
        return builder
            .status(StatusCode::NOT_MODIFIED)
            .body(Body::empty())
            .map_err(|e| ApiErr::internal(e.to_string()));
    }

    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| parse_byte_range(v, size));
    let (status, start, len) = match range {
        Some(ByteRange::Unsatisfiable) => {
            return Ok((
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{size}"))],
            )
                .into_response());
        }
        Some(ByteRange::Satisfiable(start, end)) => {
            builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
            (StatusCode::PARTIAL_CONTENT, start, end - start + 1)
        }
        None => (StatusCode::OK, 0, size),
    };

    let mut handle = tokio::fs::File::open(full)
        .await
        .map_err(|e| ApiErr::from(od_store::StoreError::from_read_io(e)))?;
    if start > 0 {
        handle
            .seek(SeekFrom::Start(start))
            .await
            .map_err(|e| ApiErr::internal(e.to_string()))?;
    }
    let body = Body::from_stream(ReaderStream::new(handle.take(len)));
    builder
        .status(status)
        .header(header::CONTENT_TYPE, file.mime)
        .header(header::CONTENT_LENGTH, len)
        .body(body)
        .map_err(|e| ApiErr::internal(e.to_string()))
}

/// The page at `full` without its scripts, under the same no-network CSP
/// as the page itself: a cover loads the page's own assets and nothing
/// from outside. Its relative URLs resolve under the project's preview
/// scope (`base_href`, as a bridged page's do): the cover frame is
/// sandboxed (`Origin: null`), and Chromium loads its fonts in CORS mode
/// with no `Referer`, so only the scope lets them in ([`frame_may_read`]).
/// A page over [`od_preview::still::MAX_STILL_BYTES`] is a blank cover:
/// the page is never read whole for it.
async fn still_page(
    full: &std::path::Path,
    mime: &str,
    base_href: impl FnOnce() -> String,
) -> ApiResult<Response> {
    use od_preview::still::{BLANK, MAX_STILL_BYTES, without_scripts};
    use tokio::io::AsyncReadExt as _;
    let io = |e| ApiErr::from(od_store::StoreError::from_read_io(e));
    let mut bytes = Vec::new();
    tokio::fs::File::open(full)
        .await
        .map_err(io)?
        .take(MAX_STILL_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(io)?;
    let html = if bytes.len() as u64 > MAX_STILL_BYTES {
        BLANK.as_bytes().to_vec()
    } else {
        let still = without_scripts(&String::from_utf8_lossy(&bytes));
        od_preview::inject_base(still.as_bytes(), &base_href())
    };
    Ok((
        [
            (header::CONTENT_TYPE, mime.to_owned()),
            (
                header::CONTENT_SECURITY_POLICY,
                od_preview::RAW_CSP.to_owned(),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (header::CACHE_CONTROL, "no-cache".to_owned()),
        ],
        html,
    )
        .into_response())
}

/// A bridged load of the page at `full`, too large for the bridge
/// ([`od_preview::MAX_INJECT_BYTES`]): the file as it is, streamed, with only
/// the `<base href>` into the project's preview scope (`base_href`) spliced
/// into its first bytes, so its fonts and module scripts load in the
/// sandboxed frame as a bridged page's do. A page with a `<base href>` of
/// its own keeps it. The bytes are not the file's: no validators, no
/// ranges, not stored. No `Content-Length` either: one from the size read
/// before would cut the answer short if an agent wrote the file meanwhile.
/// The scope (`base_href`) is taken only once the file opened: a page that
/// cannot be read keeps none.
async fn large_page(
    file: od_contracts::ProjectFile,
    full: &std::path::Path,
    base_href: impl FnOnce() -> String,
) -> ApiResult<Response> {
    let io = |e| ApiErr::from(od_store::StoreError::from_read_io(e));
    let mut handle = tokio::fs::File::open(full)
        .await
        .map_err(io)?
        .into_std()
        .await;
    let size = file.size;
    let href = base_href();
    // The whole file is read once for an authored `<base>`, a piece at a
    // time; the head goes first, then the rest of the same handle.
    let (head, handle, rest) = crate::spawn::spawn_blocking_in_span(move || {
        use std::io::{Read as _, Seek as _};
        let mut scan = od_preview::BaseScan::new();
        let mut piece = vec![0; 64 * 1024];
        let mut left = size;
        while left > 0 {
            let want = usize::try_from(left).map_or(piece.len(), |l| l.min(piece.len()));
            let n = handle.read(&mut piece[..want])?;
            if n == 0 {
                break;
            }
            scan.write(&piece[..n]);
            left -= n as u64;
        }
        let head_len = scan.head_len() as u64;
        handle.seek(SeekFrom::Start(head_len))?;
        Ok::<_, std::io::Error>((scan.splice(&href), handle, size.saturating_sub(head_len)))
    })
    .await
    .map_err(|e| ApiErr::internal(format!("worker failed: {e}")))?
    .map_err(io)?;
    let first = futures_util::stream::once(async move {
        Ok::<_, std::io::Error>(axum::body::Bytes::from(head))
    });
    let tail = ReaderStream::new(tokio::fs::File::from_std(handle).take(rest));
    Response::builder()
        .header(header::CONTENT_TYPE, file.mime)
        .header(header::CONTENT_SECURITY_POLICY, od_preview::RAW_CSP)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(futures_util::StreamExt::chain(
            first, tail,
        )))
        .map_err(|e| ApiErr::internal(e.to_string()))
}

/// `GET /api/projects/:id/react/<path>`: a `.jsx`/`.tsx` file as a page
/// that renders the component (Studio preview, "Export React component as
/// HTML"). Everything it runs is inlined; it fetches nothing. The first
/// one the Studio frame shows is the project's first preview.
///
/// # Errors
/// Not a component file, unknown project or file, or a read error.
pub async fn react(
    State(state): State<AppState>,
    Path((id, rest)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    if !od_preview::react_component::is_component(&rest) {
        return Err(ApiErr::bad_request("not a .jsx or .tsx file"));
    }
    let project = id.clone();
    let (_, full) = state
        .blocking(move |s| s.stat_file(&project, &rest))
        .await?;
    let source = tokio::fs::read_to_string(&full)
        .await
        .map_err(|e| ApiErr::from(od_store::StoreError::from_read_io(e)))?;
    let name = full
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let typescript = name.to_ascii_lowercase().ends_with(".tsx");
    let title = name
        .rsplit_once('.')
        .map_or(name.as_str(), |(stem, _)| stem);
    let html = od_preview::react_component::page(&source, title, typescript);
    if crate::routes::preview::host_frame_load(&headers) {
        crate::routes::preview::record_first_preview(&state, &id).await;
    }
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CONTENT_SECURITY_POLICY, od_preview::RAW_CSP),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        html,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_parsing() {
        use ByteRange::{Satisfiable as S, Unsatisfiable as U};
        assert_eq!(parse_byte_range("bytes=0-3", 10), Some(S(0, 3)));
        assert_eq!(parse_byte_range("bytes=5-", 10), Some(S(5, 9)));
        assert_eq!(parse_byte_range("bytes=-4", 10), Some(S(6, 9)));
        assert_eq!(parse_byte_range("bytes=8-100", 10), Some(S(8, 9)));
        assert_eq!(parse_byte_range("bytes=10-", 10), Some(U));
        assert_eq!(parse_byte_range("bytes=-0", 10), Some(U));
        assert_eq!(parse_byte_range("bytes=0-1,3-4", 10), None);
        assert_eq!(parse_byte_range("bytes=5-2", 10), None);
        assert_eq!(parse_byte_range("items=0-1", 10), None);
    }

    #[test]
    fn etag_matching_is_weak() {
        let tag = etag_for(10, 1000.0);
        let mut h = HeaderMap::new();
        h.insert(
            header::IF_NONE_MATCH,
            tag.trim_start_matches("W/").parse().unwrap(),
        );
        assert_eq!(none_match(&h, &tag), Some(true));
        h.insert(header::IF_NONE_MATCH, "\"other\"".parse().unwrap());
        assert_eq!(none_match(&h, &tag), Some(false));
    }
}
