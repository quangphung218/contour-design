//! Same-origin JSON calls to the daemon.

use crate::i18n::{T as Msg, t, tf};
use gloo_net::http::{Request, Response};
use leptos::prelude::*;
use od_contracts::{ApiErrorResponse, ErrorCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::fmt;

/// A failed call: HTTP status (0 for network errors), the daemon's error
/// code when it sent one, and a readable message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpError {
    pub status: u16,
    pub code: Option<ErrorCode>,
    pub message: String,
    /// The daemon's id for the request (`x-od-request-id`): shown as
    /// "ref …" beside an export failure, to look up in its log.
    pub request_id: Option<String>,
    /// The values the daemon sent with `code` (a file name, a limit), for
    /// [`refusal_text`]: empty for most codes.
    pub params: BTreeMap<String, String>,
}

impl HttpError {
    /// The file changed since the form opened on it (412 to an
    /// `If-Match`): nothing was written.
    #[must_use]
    pub fn changed_since(&self) -> bool {
        self.status == 412
    }

    /// The daemon said the project the call was made on does not exist
    /// (deleted in another tab, QA-079); a missing file or version in it
    /// has its own code.
    #[must_use]
    pub fn project_missing(&self) -> bool {
        self.status == 404 && self.code == Some(ErrorCode::ProjectNotFound)
    }

    /// The trash could not take a delete (none on this system or disk):
    /// nothing was deleted; the user is asked before `?permanent=true`
    /// (#449).
    #[must_use]
    pub fn trash_unavailable(&self) -> bool {
        self.status == 409 && self.code == Some(ErrorCode::TrashUnavailable)
    }

    /// The daemon failed on its own side ("database is locked", an I/O
    /// error): its words give the user nothing to act on (QA-081/082), so
    /// they go to the console and the user reads "try again".
    #[must_use]
    pub fn internal(&self) -> bool {
        match self.code {
            Some(code) => code == ErrorCode::InternalError,
            None => self.status >= 500,
        }
    }
}

/// `template` ("Could not save the comment: {0}") filled with what went
/// wrong. An internal failure has no cause worth showing: the sentence
/// stops before it and says to try again ("Could not save the comment.
/// Try again."). Never an HTTP status, never "daemon" (QA-081).
#[must_use]
pub fn failure_text(template: &str, e: &HttpError) -> String {
    if e.internal() {
        try_again_text(template)
    } else {
        template.replace("{0}", &e.to_string())
    }
}

/// `template` with no cause, saying to try again: "Could not save the
/// comment: {0}" reads "Could not save the comment. Try again.", and
/// "Could not add from library ({0})" drops its empty brackets.
#[must_use]
pub fn try_again_text(template: &str) -> String {
    let head = template
        .replace("({0})", "")
        .replace("\u{ff08}{0}\u{ff09}", "")
        .replace("{0}", "");
    let head = head.trim_end_matches([':', '：', ' ', '.']);
    format!("{head}. {}.", t(Msg::TryAgain))
}

/// Header of the daemon's id for a request (`od_server::request_id`).
pub const REQUEST_ID_HEADER: &str = "x-od-request-id";

/// [`failure`], followed by the request's id when the daemon gave one:
/// "Export failed. Try again. (Ref: 1a2b3c4d)". The user copies the id
/// into an issue; Export diagnostics puts its log lines first.
#[must_use]
pub fn failure_with_ref(key: Msg, e: &HttpError) -> String {
    with_ref(failure(key, e), e.request_id.as_deref())
}

/// `text` followed by "(Ref: `id`)", or `text` alone without an id.
#[must_use]
pub fn with_ref(text: String, id: Option<&str>) -> String {
    match id {
        Some(id) => format!("{text} ({})", tf(Msg::ErrorRef, &[id])),
        None => text,
    }
}

/// [`failure_text`] for an i18n template.
#[must_use]
pub fn failure(key: Msg, e: &HttpError) -> String {
    failure_text(t(key), e)
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Not a motion film: the whole answer is in the user's words
        // (the daemon's English one names the HTML root they never see).
        if self.code == Some(ErrorCode::NotAComposition) {
            return write!(f, "{}", t(Msg::ErrNotMotion));
        }
        // A refusal with a code of its own: the whole reason in the user's
        // language, never the daemon's English after a translated prefix
        // (#441).
        if let Some(text) = self.code.and_then(|code| refusal_text(code, &self.params)) {
            return write!(f, "{text}");
        }
        // A cause the user can act on: their words, no status, no "daemon".
        if let Some(hint) = self.code.and_then(code_hint) {
            // The message may already say it ("Contour has no permission
            // to write…"): once is enough (QA-087).
            let hint = t(hint);
            if self.message.to_lowercase().contains(&hint.to_lowercase()) {
                return write!(f, "{}", self.message);
            }
            return write!(f, "{hint}: {}", self.message);
        }
        // The status and the daemon's own words for an internal failure
        // are in the console (`error_of`), not in front of the user.
        if self.status == 0 {
            return write!(f, "{}", self.message);
        }
        if self.internal() {
            return write!(f, "{}", t(Msg::ErrServer));
        }
        match status_hint(self.status) {
            Some(hint) => write!(f, "{}: {}", t(hint), self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

/// A non-JSON error body worth showing: one short line of words, not a
/// proxy's HTML page or a stack trace (those go to the console only).
fn plain_reason(body: &str) -> bool {
    let b = body.trim();
    !b.is_empty()
        && b.len() <= 200
        && !b.contains('\n')
        && !b.starts_with('<')
        && !b.starts_with('{')
}

/// What a failed status means, in the user's words; the daemon's own
/// message (English, precise) follows it.
fn status_hint(status: u16) -> Option<Msg> {
    Some(match status {
        400 | 422 => Msg::ErrBadRequest,
        401 | 403 => Msg::ErrForbidden,
        404 => Msg::ErrNotFound,
        409 => Msg::ErrConflict,
        413 => Msg::ErrTooLarge,
        _ => return None,
    })
}

/// The reason for `code` in the user's language, filled with `params`;
/// `None` for a code without words of its own, or one whose values did
/// not come (the daemon's message is shown then, as before).
fn refusal_text(code: ErrorCode, params: &BTreeMap<String, String>) -> Option<String> {
    let p = |key: &str| {
        params
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    };
    Some(match code {
        ErrorCode::InvalidFileName => match p("name") {
            Some(name) => tf(Msg::ErrInvalidFileNameNamed, &[name]),
            None => t(Msg::ErrInvalidFileName).to_owned(),
        },
        ErrorCode::ReservedFileName => t(Msg::ErrReservedFileName).to_owned(),
        ErrorCode::FileNameTooLong => match p("name") {
            Some(name) => tf(Msg::ErrFileNameTooLongNamed, &[name]),
            None => t(Msg::ErrFileNameTooLong).to_owned(),
        },
        ErrorCode::NotAnArchive => t(Msg::ErrNotAnArchive).to_owned(),
        ErrorCode::ArchiveEncrypted => t(Msg::ErrArchiveEncrypted).to_owned(),
        ErrorCode::ArchiveEntryRefused => tf(Msg::ErrArchiveEntryRefused, &[p("name")?]),
        ErrorCode::ArchiveTooManyFiles => tf(Msg::ErrArchiveTooManyFiles, &[p("max")?]),
        // A ZIP to export names what takes the room; one to import cannot.
        ErrorCode::ArchiveTooLarge => match p("largest") {
            Some(largest) => tf(Msg::ErrZipTooLarge, &[p("maxMb")?, largest]),
            None => tf(Msg::ErrArchiveTooLarge, &[p("maxMb")?]),
        },
        ErrorCode::FileTooLarge => match p("name") {
            Some(name) => tf(Msg::ErrFileTooLarge, &[name, p("maxMb")?]),
            None => tf(Msg::ErrOverLimit, &[p("maxMb")?]),
        },
        ErrorCode::NamesCollide => tf(Msg::ErrNamesCollide, &[p("a")?, p("b")?]),
        ErrorCode::NoHtmlEntry => t(Msg::ErrNoHtmlEntry).to_owned(),
        ErrorCode::OfficeUnreadable => t(Msg::ErrOfficeUnreadable).to_owned(),
        ErrorCode::FileTypeRefused => tf(Msg::ErrFileTypeRefused, &[p("name")?]),
        ErrorCode::TrashUnavailable => t(Msg::ErrTrashUnavailable).to_owned(),
        ErrorCode::TurnNotUndoable => t(turn_refusal(p("reason"))).to_owned(),
        ErrorCode::ElementNotInSource => t(Msg::NotByHandElement).to_owned(),
        ErrorCode::NoTokens => t(Msg::ErrNoTokens).to_owned(),
        ErrorCode::TokensUnreadable => match p("name") {
            Some(name) => tf(Msg::ErrTokensUnreadableNamed, &[name]),
            None => t(Msg::ErrTokensUnreadable).to_owned(),
        },
        ErrorCode::TooManyTokens => tf(Msg::ErrTooManyTokens, &[p("max")?]),
        ErrorCode::TokensMissingColours => t(Msg::ErrTokensMissingColours).to_owned(),
        ErrorCode::InvalidSearchPattern => t(Msg::ErrInvalidSearchPattern).to_owned(),
        ErrorCode::FileUnreadable => tf(Msg::ErrFileUnreadable, &[p("name")?]),
        ErrorCode::FilmFileTooLarge => tf(Msg::ErrFilmFileTooLarge, &[p("name")?, p("maxMb")?]),
        ErrorCode::FilmFileUnreadable => tf(Msg::ErrFilmFileUnreadable, &[p("name")?]),
        ErrorCode::FilmFileLate => tf(Msg::ErrFilmFileLate, &[p("seconds")?]),
        ErrorCode::ExportFileUnreadable => tf(Msg::ErrExportFileUnreadable, &[p("name")?]),
        ErrorCode::ExportFileNotText => tf(Msg::ErrExportFileNotText, &[p("name")?]),
        ErrorCode::ExportTooManyFiles => tf(Msg::ErrExportTooManyFiles, &[p("max")?]),
        ErrorCode::ExportTooLarge => tf(Msg::ErrExportTooLarge, &[p("maxMb")?]),
        ErrorCode::ExportStylesCircular => tf(Msg::ErrExportStylesCircular, &[p("files")?]),
        _ => return None,
    })
}

/// The words for a refused undo or redo of a turn (`TurnNotUndoable`),
/// by the daemon's `reason`; any other reason is the general one, which
/// names an undo (a redo says its own, #596).
#[must_use]
pub fn turn_refusal(reason: Option<&str>) -> Msg {
    match reason {
        Some("running") => Msg::ErrTurnRunning,
        Some("overlapped") => Msg::ErrTurnOverlapped,
        Some("changed_since") => Msg::ErrTurnChangedSince,
        _ => Msg::ErrTurnNotUndoable,
    }
}

/// Codes whose message already says what to do (QA-029).
fn code_hint(code: ErrorCode) -> Option<Msg> {
    match code {
        ErrorCode::NoWritePermission => Some(Msg::ErrNoWritePermission),
        ErrorCode::NoReadPermission => Some(Msg::ErrNoReadPermission),
        ErrorCode::StorageFull => Some(Msg::ErrStorageFull),
        _ => None,
    }
}

impl std::error::Error for HttpError {}

pub type ApiResult<T> = Result<T, HttpError>;

fn network(e: gloo_net::Error) -> HttpError {
    unreachable_daemon(&e)
}

/// A request that got no answer. The browser's own words ("TypeError:
/// Failed to fetch") help nobody in the chat: they go to the console
/// (UI-008).
fn unreachable_daemon(why: &dyn fmt::Display) -> HttpError {
    leptos::logging::warn!("request failed: {why}");
    HttpError {
        status: 0,
        code: None,
        message: t(Msg::DaemonUnreachable).to_owned(),
        request_id: None,
        params: Default::default(),
    }
}

/// A JS exception of a request made with `fetch` itself.
fn fetch_failed(e: &wasm_bindgen::JsValue) -> HttpError {
    let why = js_sys::JSON::stringify(e)
        .ok()
        .and_then(|s| s.as_string())
        .or_else(|| e.as_string())
        .unwrap_or_else(|| format!("{e:?}"));
    unreachable_daemon(&why)
}

/// The failed answer `res` of a call on `path`; a project the daemon says
/// does not exist goes into the gone set (see [`watch_gone`]).
pub(crate) async fn error_of(path: &str, res: Response) -> HttpError {
    let status = res.status();
    let request_id = res
        .headers()
        .get(REQUEST_ID_HEADER)
        .filter(|id| !id.is_empty() && id.len() <= 64);
    let body = res.text().await.unwrap_or_default();
    let (code, message, params) = serde_json::from_str::<ApiErrorResponse>(&body)
        .map(|e| (Some(e.error.code), e.error.message, e.error.params))
        .unwrap_or_else(|_| {
            let text = if plain_reason(&body) {
                body.trim().to_owned()
            } else {
                res.status_text()
            };
            (None, text, BTreeMap::new())
        });
    // The status and the daemon's own words, for whoever debugs it; the
    // user reads `Display` (QA-081). The raw body too, when a proxy's page
    // was kept out of `message`.
    leptos::logging::warn!(
        "request failed: HTTP {status} {code:?}: {message} (ref {})",
        request_id.as_deref().unwrap_or("-")
    );
    if code.is_none() && message != body.trim() && !body.trim().is_empty() {
        leptos::logging::warn!("response body: {body}");
    }
    let e = HttpError {
        status,
        code,
        message,
        request_id,
        params,
    };
    note_gone(path, &e);
    e
}

thread_local! {
    /// The app's [`Shell::gone`](super::Shell), once [`watch_gone`] set it.
    static GONE: Cell<Option<RwSignal<HashSet<String>>>> = const { Cell::new(None) };
}

/// Makes every call that the daemon answers "no such project" (404 with
/// `ProjectNotFound`) on `/api/projects/<id>/…` add `<id>` to `gone`: one
/// fact for every screen, whichever call found it.
pub fn watch_gone(gone: RwSignal<HashSet<String>>) {
    GONE.set(Some(gone));
}

/// Adds `id` to the gone set, for a call on the project made outside its
/// own path (`POST /api/runs`) that the daemon answered "no such project".
pub fn mark_gone(id: &str) {
    if let Some(gone) = GONE.get()
        && gone.try_with_untracked(|g| !g.contains(id)) == Some(true)
    {
        gone.update(|g| {
            g.insert(id.to_owned());
        });
    }
}

/// Takes `id` off the gone set: the daemon just answered a call on it, so
/// it exists again (made anew with the same id, as Media's library is).
fn mark_back(id: &str) {
    if let Some(gone) = GONE.get()
        && gone.try_with_untracked(|g| g.contains(id)) == Some(true)
    {
        gone.update(|g| {
            g.remove(id);
        });
    }
}

/// A call on `path` the daemon answered: a project it was made on exists.
fn note_ok(path: &str) {
    if let Some((seg, _)) = project_segment(path) {
        mark_back(&percent_decode(seg));
    }
}

/// For a call on project `id` made outside its path (`POST /api/runs`)
/// that failed with `e`: the project gone, it is marked; another 404 (its
/// conversation not found, deleted with it) asks about the project.
pub fn note_project(id: &str, e: &HttpError) {
    if e.project_missing() {
        mark_gone(id);
    } else if e.status == 404 {
        check_project(&seg(id));
    }
}

/// [`mark_gone`] for the project of `path` if `e` says it does not exist.
/// A 404 for something in it (a conversation, a comment, a file) may be
/// the project gone too: deleted, it takes its conversations and comments
/// with it, and the daemon then names what it looked up first. The
/// project is asked once, and its own answer marks it.
fn note_gone(path: &str, e: &HttpError) {
    if let Some(id) = gone_project(path, e) {
        mark_gone(&id);
    } else if let Some(seg) = project_to_check(path, e) {
        check_project(seg);
    }
}

thread_local! {
    /// Projects being asked by [`check_project`], so a burst of 404s asks
    /// once.
    static CHECKING: std::cell::RefCell<HashSet<String>> = std::cell::RefCell::new(HashSet::new());
}

/// Asks the daemon for the project whose path segment is `seg`; its
/// answer goes through [`error_of`], which marks it gone if it is.
fn check_project(seg: &str) {
    let id = percent_decode(seg);
    let known = GONE
        .get()
        .and_then(|g| g.try_with_untracked(|g| g.contains(&id)))
        .unwrap_or(true);
    if known || !CHECKING.with_borrow_mut(|c| c.insert(id.clone())) {
        return;
    }
    let path = format!("/api/projects/{seg}");
    super::tasks::detached(async move {
        let _ = get::<serde_json::Value>(&path).await;
        CHECKING.with_borrow_mut(|c| c.remove(&id));
    });
}

/// The project segment of `path` (`/api/projects/<seg>/…`), and whether
/// the path goes on under it.
fn project_segment(path: &str) -> Option<(&str, bool)> {
    let rest = path.strip_prefix("/api/projects/")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let seg = &rest[..end];
    (!seg.is_empty()).then(|| (seg, rest[end..].starts_with('/')))
}

/// The project a call on `path` was made on, when the daemon answered `e`
/// that it does not exist; a missing file, version or conversation in it
/// is not the project gone (see [`project_to_check`]).
fn gone_project(path: &str, e: &HttpError) -> Option<String> {
    if !e.project_missing() {
        return None;
    }
    project_segment(path).map(|(seg, _)| percent_decode(seg))
}

/// The project segment to ask about when a call under it (not the project
/// itself, which would ask again) answered 404 for something else.
fn project_to_check<'a>(path: &'a str, e: &HttpError) -> Option<&'a str> {
    if e.status != 404 || e.project_missing() {
        return None;
    }
    project_segment(path).and_then(|(seg, nested)| nested.then_some(seg))
}

/// `s` with its `%XX` escapes decoded (the inverse of [`seg`], without JS).
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| s.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `POST` returning raw bytes (exports).
pub async fn post_bytes<B: Serialize>(path: &str, body: &B) -> ApiResult<Vec<u8>> {
    let req = Request::post(path).json(body).map_err(network)?;
    let res = req.send().await.map_err(network)?;
    if !res.ok() {
        return Err(error_of(path, res).await);
    }
    res.binary().await.map_err(network)
}

/// [`post_bytes`] plus the value of response header `header`.
pub async fn post_bytes_with_header<B: Serialize>(
    path: &str,
    body: &B,
    header: &str,
) -> ApiResult<(Vec<u8>, Option<String>)> {
    post_bytes_with_headers(path, body, [header])
        .await
        .map(|(bytes, [value])| (bytes, value))
}

/// [`post_bytes_with_header`] for several `headers`, their values in order.
pub async fn post_bytes_with_headers<B: Serialize, const N: usize>(
    path: &str,
    body: &B,
    headers: [&str; N],
) -> ApiResult<(Vec<u8>, [Option<String>; N])> {
    let req = Request::post(path).json(body).map_err(network)?;
    let res = req.send().await.map_err(network)?;
    if !res.ok() {
        return Err(error_of(path, res).await);
    }
    let values = headers.map(|h| res.headers().get(h));
    Ok((res.binary().await.map_err(network)?, values))
}

/// `GET` returning raw bytes (archive download).
pub async fn get_bytes(path: &str) -> ApiResult<Vec<u8>> {
    get_bytes_with_header(path, "")
        .await
        .map(|(bytes, _)| bytes)
}

/// [`get_bytes`] plus the value of response header `header` (`""`: none).
pub async fn get_bytes_with_header(
    path: &str,
    header: &str,
) -> ApiResult<(Vec<u8>, Option<String>)> {
    let res = Request::get(path).send().await.map_err(network)?;
    if !res.ok() {
        return Err(error_of(path, res).await);
    }
    let value = (!header.is_empty())
        .then(|| res.headers().get(header))
        .flatten();
    Ok((res.binary().await.map_err(network)?, value))
}

/// `GET` returning the body as text (deck source for speaker notes).
pub async fn get_text(path: &str) -> ApiResult<String> {
    let res = Request::get(path).send().await.map_err(network)?;
    if !res.ok() {
        return Err(error_of(path, res).await);
    }
    res.text().await.map_err(network)
}

async fn decode<T: DeserializeOwned>(path: &str, res: Response) -> ApiResult<T> {
    let status = res.status();
    if !res.ok() {
        return Err(error_of(path, res).await);
    }
    note_ok(path);
    res.json::<T>().await.map_err(|e| HttpError {
        status,
        code: None,
        message: tf(Msg::UnexpectedResponse, &[&e.to_string()]),
        request_id: None,
        params: Default::default(),
    })
}

/// `PUT` of a text body (file content) over the copy tagged `if_match`
/// (`If-Match`): one changed since is refused, [`HttpError::changed_since`].
pub async fn put_text<T: DeserializeOwned>(path: &str, body: &str, if_match: &str) -> ApiResult<T> {
    let req = Request::put(path)
        .header("content-type", "text/plain; charset=utf-8")
        .header("if-match", if_match)
        .body(body)
        .map_err(network)?;
    decode(path, req.send().await.map_err(network)?).await
}

/// The most a `keepalive` request may carry: the browser allows 64 KiB for
/// all of them in flight together.
const KEEPALIVE_MAX: usize = 60 * 1024;

/// A save of a file's content the daemon refused, and where it kept the
/// text instead (`x-od-kept-as`: a 412 to a save sent with
/// `onConflict=copy`), as a project path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub error: HttpError,
    pub kept_as: Option<String>,
}

/// `PUT` of a text body (file content) over the copy tagged `if_match`
/// (`If-Match`; [`ANY`]: whatever is there), sent at once rather than when
/// the future is first polled. With `keepalive` (a save as the page
/// unloads) it outlives the page, while the body fits the browser's quota;
/// a larger one goes as a plain request, which the unload may cut. The
/// answer comes with the `ETag` of what was written.
pub fn put_text_now<T: DeserializeOwned + 'static>(
    path: &str,
    body: &str,
    if_match: &str,
    keepalive: bool,
) -> impl Future<Output = Result<Tagged<T>, Refused>> + use<T> {
    let sent = fetch_text(
        path,
        "PUT",
        body,
        Some(if_match),
        keepalive && body.len() <= KEEPALIVE_MAX,
    );
    let path = path.to_owned();
    async move {
        use wasm_bindgen::JsCast;
        let refused = |error| Refused {
            error,
            kept_as: None,
        };
        let res = wasm_bindgen_futures::JsFuture::from(sent.map_err(refused)?)
            .await
            .map_err(|e| refused(fetch_failed(&e)))?;
        let res: web_sys::Response = res.dyn_into().map_err(|e| refused(fetch_failed(&e)))?;
        let res = Response::from(res);
        let tag = res.headers().get("etag");
        let kept_as = res
            .headers()
            .get("x-od-kept-as")
            .and_then(|k| js_sys::decode_uri_component(&k).ok())
            .map(String::from);
        match decode(&path, res).await {
            Ok(value) => Ok(Tagged { value, tag }),
            Err(error) => Err(Refused { error, kept_as }),
        }
    }
}

/// `GET` of `path` as text with its `ETag`: what an editor opens on, and
/// the tag its saves send back ([`put_text_now`]).
pub async fn get_text_tagged(path: &str) -> ApiResult<Tagged<String>> {
    let res = Request::get(path).send().await.map_err(network)?;
    if !res.ok() {
        return Err(error_of(path, res).await);
    }
    let tag = res.headers().get("etag");
    let value = res.text().await.map_err(network)?;
    Ok(Tagged { value, tag })
}

/// `POST` with no body as the page unloads (`keepalive`): sent at once,
/// it outlives the page; its answer is not read.
pub fn post_unloading(path: &str) {
    if let Err(e) = fetch_text(path, "POST", "", None, true) {
        leptos::logging::warn!("{path}: {e:?}");
    }
}

/// Starts a `fetch` of `body` as text to `path`.
fn fetch_text(
    path: &str,
    method: &str,
    body: &str,
    if_match: Option<&str>,
    keepalive: bool,
) -> ApiResult<js_sys::Promise> {
    use wasm_bindgen::JsValue;
    let init = web_sys::RequestInit::new();
    init.set_method(method);
    init.set_body(&JsValue::from_str(body));
    let headers = web_sys::Headers::new().map_err(|e| fetch_failed(&e))?;
    headers
        .set("content-type", "text/plain; charset=utf-8")
        .map_err(|e| fetch_failed(&e))?;
    if let Some(tag) = if_match {
        headers.set("if-match", tag).map_err(|e| fetch_failed(&e))?;
    }
    init.set_headers_headers(&headers);
    if keepalive {
        // No setter in web-sys for it.
        js_sys::Reflect::set(&init, &JsValue::from_str("keepalive"), &JsValue::TRUE)
            .map_err(|e| fetch_failed(&e))?;
    }
    let window = web_sys::window().ok_or_else(|| unreachable_daemon(&"no window"))?;
    Ok(window.fetch_with_str_and_init(path, &init))
}

/// `POST` of a multipart form (uploads).
pub async fn post_form<T: DeserializeOwned>(path: &str, form: web_sys::FormData) -> ApiResult<T> {
    let req = Request::post(path).body(form).map_err(network)?;
    decode(path, req.send().await.map_err(network)?).await
}

pub async fn get<T: DeserializeOwned>(path: &str) -> ApiResult<T> {
    decode(path, Request::get(path).send().await.map_err(network)?).await
}

/// A body read with the `ETag` it came with: what a form opens on, and the
/// tag its Save sends back ([`put_if_match`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tagged<T> {
    pub value: T,
    pub tag: Option<String>,
}

/// `GET` of `path` with its `ETag`.
pub async fn get_tagged<T: DeserializeOwned>(path: &str) -> ApiResult<Tagged<T>> {
    let res = Request::get(path).send().await.map_err(network)?;
    let tag = res.headers().get("etag");
    let value = decode(path, res).await?;
    Ok(Tagged { value, tag })
}

/// `PUT` of `body`, only over the content tagged `tag` (`If-Match`): one
/// changed since is refused, [`HttpError::changed_since`]. `"*"` writes
/// over whatever is there ("Save anyway"). There is no form of this call
/// without a tag: a form whose read has not landed has nothing to send,
/// and must not write (the daemon refuses a `PUT` without one, 428).
/// The answer comes with the `ETag` of what was written, when sent.
pub async fn put_if_match<B: Serialize, T: DeserializeOwned>(
    path: &str,
    body: &B,
    tag: &str,
) -> ApiResult<Tagged<T>> {
    let req = Request::put(path)
        .header("if-match", tag)
        .json(body)
        .map_err(network)?;
    let res = req.send().await.map_err(network)?;
    let tag = res.headers().get("etag");
    let value = decode(path, res).await?;
    Ok(Tagged { value, tag })
}

/// `POST` of `body`, only over the content tagged `tag` (`If-Match`), as
/// [`put_if_match`]: a change of a user's file that is not a whole PUT
/// (a slide moved).
pub async fn post_if_match<B: Serialize, T: DeserializeOwned>(
    path: &str,
    body: &B,
    tag: &str,
) -> ApiResult<T> {
    let req = Request::post(path)
        .header("if-match", tag)
        .json(body)
        .map_err(network)?;
    decode(path, req.send().await.map_err(network)?).await
}

/// The `If-Match` of "Save anyway": whatever is there.
pub const ANY: &str = "*";

pub async fn post<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> ApiResult<T> {
    let req = Request::post(path).json(body).map_err(network)?;
    decode(path, req.send().await.map_err(network)?).await
}

pub async fn put<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> ApiResult<T> {
    let req = Request::put(path).json(body).map_err(network)?;
    decode(path, req.send().await.map_err(network)?).await
}

pub async fn patch<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> ApiResult<T> {
    let req = Request::patch(path).json(body).map_err(network)?;
    decode(path, req.send().await.map_err(network)?).await
}

pub async fn delete<T: DeserializeOwned>(path: &str) -> ApiResult<T> {
    decode(path, Request::delete(path).send().await.map_err(network)?).await
}

/// Percent-encodes one path segment.
#[must_use]
pub fn seg(s: &str) -> String {
    js_sys::encode_uri_component(s).into()
}

/// Encodes a project-relative file path, keeping `/` separators.
#[must_use]
pub fn file_path(path: &str) -> String {
    path.split('/').map(seg).collect::<Vec<_>>().join("/")
}

/// A random id for client-chosen ids (`clientRequestId`).
#[must_use]
pub fn random_id() -> String {
    web_sys::window()
        .and_then(|w| w.crypto().ok())
        .map(|c| c.random_uuid())
        .unwrap_or_else(|| format!("{:x}", (js_sys::Math::random() * 1e16) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_lead_with_what_went_wrong() {
        let e = |status| HttpError {
            status,
            code: None,
            message: "project p1 not found".to_owned(),
            request_id: None,
            params: Default::default(),
        };
        assert_eq!(e(404).to_string(), "Not found: project p1 not found");
        assert_eq!(e(418).to_string(), "project p1 not found");
        assert_eq!(e(0).to_string(), "project p1 not found");
    }

    #[test]
    fn only_a_short_plain_body_is_shown() {
        assert!(plain_reason("project p1 not found"));
        assert!(plain_reason("  Bad Gateway \n"));
        for raw in [
            "",
            "<html><head><title>502 Bad Gateway</title></head></html>",
            "<!DOCTYPE html>",
            "line one\nline two",
            "{\"broken\": ",
            &"x".repeat(201),
        ] {
            assert!(!plain_reason(raw), "{raw:?} would be shown");
        }
    }

    #[test]
    fn an_export_failure_ends_with_the_requests_ref() {
        let mut e = HttpError {
            status: 502,
            code: Some(ErrorCode::UpstreamUnavailable),
            message: "render failed: the browser quit".to_owned(),
            request_id: Some("1a2b3c4d".to_owned()),
            params: Default::default(),
        };
        assert_eq!(
            failure_with_ref(Msg::ExportFailed, &e),
            "Export failed: render failed: the browser quit (Ref: 1a2b3c4d)"
        );
        // An internal failure hides the daemon's words, not the ref.
        e.code = Some(ErrorCode::InternalError);
        let shown = failure_with_ref(Msg::ExportFailed, &e);
        assert!(shown.ends_with(". (Ref: 1a2b3c4d)"), "{shown}");
        assert!(!shown.contains("browser"), "{shown}");
        // No id from the daemon (an older one, no answer): no ref.
        e.request_id = None;
        assert!(!failure_with_ref(Msg::ExportFailed, &e).contains("Ref"));
    }

    fn refused(code: ErrorCode, message: &str, params: &[(&str, &str)]) -> HttpError {
        HttpError {
            status: 400,
            code: Some(code),
            message: message.to_owned(),
            request_id: None,
            params: params
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        }
    }

    /// #441: each refusal with a code of its own reads whole in the UI's
    /// language, values kept, and none of the daemon's English (nor the
    /// zip library's words) after a translated prefix.
    #[test]
    fn a_coded_refusal_is_said_whole_in_the_users_language() {
        use crate::i18n::{Locale, set_locale};
        use ErrorCode as C;
        /// Code, the daemon's message, its params, the English and the
        /// Vietnamese reason.
        type Case<'a> = (
            ErrorCode,
            &'a str,
            &'a [(&'a str, &'a str)],
            &'a str,
            &'a str,
        );
        let cases: &[Case] = &[
            (
                C::ArchiveTooManyFiles,
                "more than 5000 files",
                &[("max", "5000")],
                "The ZIP has more than 5000 files.",
                "File ZIP có hơn 5000 file.",
            ),
            (
                C::FileTooLarge,
                "big.png is larger than 25 MB",
                &[("name", "big.png"), ("maxMb", "25")],
                "big.png is larger than 25 MB.",
                "big.png lớn hơn 25 MB.",
            ),
            (
                C::FileTooLarge,
                "length limit exceeded",
                &[("maxMb", "200")],
                "Too large: the limit is 200 MB.",
                "Quá lớn: giới hạn là 200 MB.",
            ),
            (
                C::ArchiveTooLarge,
                "the archive is larger than 100 MB",
                &[("maxMb", "100")],
                "The ZIP is larger than 100 MB.",
                "File ZIP lớn hơn 100 MB.",
            ),
            (
                C::ArchiveTooLarge,
                "the files are larger than 1024 MB together",
                &[("maxMb", "1024"), ("largest", "target")],
                "The files are larger than 1024 MB together. The largest part is target.",
                "Tổng dung lượng file lớn hơn 1024 MB. Phần lớn nhất là target.",
            ),
            (
                C::NamesCollide,
                "A.html and a.html name the same file",
                &[("a", "A.html"), ("b", "a.html")],
                "A.html and a.html name the same file.",
                "A.html và a.html trùng tên nhau.",
            ),
            // #692: neither the cause nor the selector of the daemon.
            (
                C::ElementNotInSource,
                "no element in the source matches \"html > h3\" (it may be created by a script)",
                &[],
                "This element cannot be edited by hand.",
                "Phần tử này không sửa tay được.",
            ),
            (
                C::NoHtmlEntry,
                "the archive has no HTML file to open",
                &[],
                "The ZIP has no HTML page to open.",
                "File ZIP không có trang HTML nào để mở.",
            ),
            (
                C::NotAnArchive,
                "not a zip archive: invalid Zip archive: Could not find EOCD",
                &[],
                "The file is not a ZIP archive, or it is damaged.",
                "File không phải ZIP hoặc đã hỏng.",
            ),
            (
                C::ArchiveEncrypted,
                "encrypted archives are not supported",
                &[],
                "The ZIP is password-protected.",
                "File ZIP có đặt mật khẩu.",
            ),
            (
                C::ArchiveEntryRefused,
                "x.html: unsupported compression",
                &[("name", "x.html")],
                "x.html in the ZIP cannot be imported.",
                "Không nhập được x.html trong file ZIP.",
            ),
            (
                C::InvalidFileName,
                "invalid file name",
                &[],
                "The file name is not allowed.",
                "Tên file không hợp lệ.",
            ),
            (
                C::InvalidFileName,
                "invalid file name",
                &[("name", "../a.html")],
                "../a.html: the file name is not allowed.",
                "../a.html: tên file không hợp lệ.",
            ),
            (
                C::ReservedFileName,
                "reserved project path",
                &[],
                "Hidden folders and Contour’s own folders (.open-design) cannot be used here.",
                "Không dùng được thư mục ẩn hay thư mục riêng của Contour (.open-design) ở đây.",
            ),
            (
                C::ReservedFileName,
                "hidden path segments are not accessible in imported folders",
                &[("name", ".git/config")],
                "Hidden folders and Contour’s own folders (.open-design) cannot be used here.",
                "Không dùng được thư mục ẩn hay thư mục riêng của Contour (.open-design) ở đây.",
            ),
            (
                C::FileNameTooLong,
                "The file name is too long, or not allowed on this disk. Use a shorter name, then try again.",
                &[],
                "The file name is too long, or not allowed on this disk. Use a shorter name.",
                "Tên file quá dài hoặc ổ đĩa này không cho phép. Hãy đặt tên ngắn hơn.",
            ),
            (
                C::FileNameTooLong,
                "The file name is too long, or not allowed on this disk. Use a shorter name, then try again.",
                &[("name", "a.html")],
                "a.html: the file name is too long, or not allowed on this disk. Use a shorter name.",
                "a.html: tên file quá dài hoặc ổ đĩa này không cho phép. Hãy đặt tên ngắn hơn.",
            ),
            (
                C::OfficeUnreadable,
                "the file is not a readable Office package: invalid Zip archive",
                &[],
                "The file is damaged, or not a Word, PowerPoint or Excel file.",
                "File bị hỏng hoặc không phải file Word, PowerPoint, Excel.",
            ),
            (
                C::FileTypeRefused,
                "a.exe: only images (PNG, JPG, SVG…) and fonts",
                &[("name", "a.exe")],
                "a.exe: only images (PNG, JPG, SVG…) and fonts.",
                "a.exe: chỉ nhận ảnh (PNG, JPG, SVG…) và font.",
            ),
            (
                C::NoTokens,
                "the design system has no tokens.css with tokens",
                &[],
                "This design system has no tokens to export.",
                "Design system này không có token để xuất.",
            ),
            (
                C::TokensUnreadable,
                "the JSON holds no design tokens in this format",
                &[],
                "The file holds no design tokens Contour can read (DTCG or Figma variables JSON).",
                "File không có design token mà Contour đọc được (JSON DTCG hoặc biến Figma).",
            ),
            (
                C::TokensUnreadable,
                "the value of token --accent cannot be used",
                &[("name", "--accent")],
                "--accent: this token's name or value cannot be used in CSS.",
                "--accent: tên hoặc giá trị token này không dùng được trong CSS.",
            ),
            (
                C::TooManyTokens,
                "more than 2000 tokens",
                &[("max", "2000")],
                "The file has more than 2000 tokens.",
                "File có hơn 2000 token.",
            ),
            (
                C::TokensMissingColours,
                "the tokens define no background, foreground and primary colours",
                &[],
                "The tokens define no background, foreground and primary colours.",
                "Bộ token không có màu nền, màu chữ và màu chính.",
            ),
            (
                C::InvalidSearchPattern,
                "regex parse error: unclosed group",
                &[],
                "Not a valid regular expression. Check the brackets and escapes.",
                "Biểu thức chính quy không hợp lệ. Hãy kiểm tra dấu ngoặc và ký tự thoát.",
            ),
            (
                C::FileUnreadable,
                "metadata.json cannot be read; fix or remove it",
                &[("name", "metadata.json")],
                "metadata.json cannot be read, so it was left as it is. Fix the file or remove it.",
                "Không đọc được metadata.json nên Contour giữ nguyên file. Hãy sửa hoặc xoá file đó.",
            ),
            (
                C::FilmFileTooLarge,
                "render failed: img/big.png is over the 50 MiB limit for one file, and the film would miss it; make the file smaller, then export again",
                &[("name", "img/big.png"), ("maxMb", "50")],
                "img/big.png is larger than 50 MB, and the film would miss it. Make the file smaller, then export again.",
                "img/big.png lớn hơn 50 MB nên video sẽ thiếu file này. Hãy giảm dung lượng file rồi xuất lại.",
            ),
            (
                C::FilmFileUnreadable,
                "render failed: img/tea.png could not be read, and the film would miss it; check that the file opens and that you may read it, then export again",
                &[("name", "img/tea.png")],
                "img/tea.png cannot be read, and the film would miss it. Check that the file opens and that you may read it, then export again.",
                "Không đọc được img/tea.png nên video sẽ thiếu file này. Hãy kiểm tra file có mở được và có quyền đọc không, rồi xuất lại.",
            ),
            (
                C::FilmFileLate,
                "render failed: the page waited 45 s for a file that did not load, and the film would miss it; try again, and if it fails again, make the page's pictures smaller",
                &[("seconds", "45")],
                "The page waited 45 s for a file that did not load, and the film would miss it. Export again. If it fails again, make the page’s pictures smaller.",
                "Trang chờ 45 giây mà một file vẫn chưa tải xong nên video sẽ thiếu file đó. Hãy xuất lại. Nếu vẫn lỗi, hãy giảm dung lượng ảnh trong trang.",
            ),
            (
                C::ExportFileUnreadable,
                "could not read the file",
                &[("name", "img/tea.png")],
                "img/tea.png cannot be read. Check that the file opens and that you may read it, then export again.",
                "Không đọc được img/tea.png. Hãy kiểm tra file có mở được và có quyền đọc không, rồi xuất lại.",
            ),
            (
                C::ExportFileNotText,
                "invalid source css/tea.css: not UTF-8 text",
                &[("name", "css/tea.css")],
                "css/tea.css is not UTF-8 text. Save it as UTF-8, then export again.",
                "css/tea.css không phải văn bản UTF-8. Hãy lưu file ở dạng UTF-8 rồi xuất lại.",
            ),
            (
                C::ExportTooManyFiles,
                "graphNodes 2501 exceeds the limit of 2500",
                &[("max", "2500")],
                "The page uses more than 2500 files.",
                "Trang dùng hơn 2500 file.",
            ),
            (
                C::ExportTooLarge,
                "outputBytes 104857601 exceeds the limit of 104857600",
                &[("maxMb", "100")],
                "The page and its files are larger than 100 MB together. Make its pictures and videos smaller, then export again.",
                "Tổng dung lượng trang và các file đi kèm lớn hơn 100 MB. Hãy giảm dung lượng ảnh và video rồi xuất lại.",
            ),
            (
                C::ExportStylesCircular,
                "dependency cycle: index.html -> a.css -> b.css -> a.css",
                &[("files", "a.css → b.css → a.css")],
                "These stylesheets import each other in a circle: a.css → b.css → a.css. Remove one of the imports, then export again.",
                "Các file CSS này import vòng qua nhau: a.css → b.css → a.css. Hãy bỏ một lệnh import rồi xuất lại.",
            ),
        ];
        for (code, message, params, en, vi) in cases {
            let refusal = refused(*code, message, params);
            set_locale(Locale::En);
            assert_eq!(refusal.to_string(), *en, "{code:?}");
            assert_eq!(
                failure(Msg::ImportZipFailed, &refusal),
                format!("Import failed: {en}")
            );
            set_locale(Locale::Vi);
            let shown = failure(Msg::ImportZipFailed, &refusal);
            set_locale(Locale::En);
            assert_eq!(shown, format!("Import lỗi: {vi}"), "{code:?}");
            for english in [
                "more than",
                "larger than",
                "archive",
                "Zip",
                "invalid",
                "Could not",
                "reserved",
                "hidden path",
                "too long",
                "render failed",
                "the film",
                "exceeds",
                "cycle",
            ] {
                assert!(!shown.contains(english), "{english} in {shown}");
            }
        }
    }

    /// A coded refusal without its values (an older daemon) says what it
    /// said before: the prefix and the daemon's message.
    #[test]
    fn a_coded_refusal_without_its_values_keeps_the_daemons_words() {
        let refusal = refused(ErrorCode::ArchiveTooManyFiles, "more than 5000 files", &[]);
        assert_eq!(
            refusal.to_string(),
            "The request was not accepted: more than 5000 files"
        );
    }

    #[test]
    fn a_page_sent_to_mp4_says_it_is_no_motion_video() {
        let e = HttpError {
            status: 422,
            code: Some(ErrorCode::NotAComposition),
            message: "This project is not a motion video: index.html has no HyperFrames composition ([data-composition-id] root). Make one with a Motion project.".to_owned(),
            request_id: None,
            params: Default::default(),
        };
        let shown = failure(Msg::ExportFailed, &e);
        assert!(shown.contains(t(Msg::ErrNotMotion)), "{shown}");
        for raw in ["data-composition-id", "HyperFrames", "not accepted", "422"] {
            assert!(!shown.contains(raw), "{raw} in {shown}");
        }
    }

    /// The daemon's 500 as the e2e plays it (`failures.qa.mjs`).
    fn locked() -> HttpError {
        HttpError {
            status: 500,
            code: Some(ErrorCode::InternalError),
            message: "database is locked".to_owned(),
            request_id: None,
            params: Default::default(),
        }
    }

    #[test]
    fn an_internal_failure_hides_the_status_and_the_daemons_words() {
        let shown = locked().to_string();
        assert_eq!(shown, t(Msg::ErrServer));
        for raw in ["HTTP", "500", "daemon", "database is locked"] {
            assert!(!shown.contains(raw), "{raw} in {shown}");
        }
        // A 5xx with no JSON body (a proxy, a crash) reads the same.
        let bare = HttpError {
            status: 502,
            code: None,
            message: "<html>Bad Gateway</html>".to_owned(),
            request_id: None,
            params: Default::default(),
        };
        assert!(bare.internal());
        assert_eq!(bare.to_string(), shown);
        // A 5xx whose code says what to do keeps its message, no status.
        let chrome = HttpError {
            status: 503,
            code: Some(ErrorCode::UpstreamUnavailable),
            message: "Chrome is not installed.".to_owned(),
            request_id: None,
            params: Default::default(),
        };
        assert!(!chrome.internal());
        assert_eq!(chrome.to_string(), "Chrome is not installed.");
    }

    #[test]
    fn a_failure_says_what_was_not_done_then_why_or_try_again() {
        let template = "Could not save the comment: {0}";
        assert_eq!(
            failure_text(template, &locked()),
            "Could not save the comment. Try again."
        );
        let missing = HttpError {
            status: 404,
            code: Some(ErrorCode::FileNotFound),
            message: "index.html".to_owned(),
            request_id: None,
            params: Default::default(),
        };
        assert_eq!(
            failure_text(template, &missing),
            "Could not save the comment: Not found: index.html"
        );
        let offline = HttpError {
            status: 0,
            code: None,
            message: t(Msg::DaemonUnreachable).to_owned(),
            request_id: None,
            params: Default::default(),
        };
        assert_eq!(
            failure_text(template, &offline),
            format!("Could not save the comment: {}", t(Msg::DaemonUnreachable))
        );
        // A template whose reason is mid-sentence or ends with a stop.
        assert_eq!(
            failure_text("The edit was not applied: {0}.", &locked()),
            "The edit was not applied. Try again."
        );
        assert_eq!(
            failure(Msg::CommentFailed, &locked()),
            "Could not save the comment. Try again."
        );
        // A reason in brackets leaves none behind (QA-088).
        assert_eq!(
            failure_text("Could not add from library ({0})", &locked()),
            "Could not add from library. Try again."
        );
        assert_eq!(
            failure_text(
                "\u{65e0}\u{6cd5}\u{6dfb}\u{52a0}\u{ff08}{0}\u{ff09}",
                &locked()
            ),
            format!("\u{65e0}\u{6cd5}\u{6dfb}\u{52a0}. {}.", t(Msg::TryAgain))
        );
    }

    #[test]
    fn write_refusals_and_full_disks_read_as_plain_words() {
        let e = |status, code, message: &str| HttpError {
            status,
            code: Some(code),
            message: message.to_owned(),
            request_id: None,
            params: Default::default(),
        };
        let denied = e(
            403,
            ErrorCode::NoWritePermission,
            "Contour has no permission to write to the folder /a.",
        )
        .to_string();
        // Said once, not "No permission to write: Contour has no
        // permission to write…" (QA-087).
        assert_eq!(
            denied,
            "Contour has no permission to write to the folder /a."
        );
        assert_eq!(
            e(403, ErrorCode::NoWritePermission, "read-only volume").to_string(),
            "No permission to write: read-only volume"
        );
        // QA-085: a refused read says "read", not "write"; once (QA-087).
        let unreadable = e(
            403,
            ErrorCode::NoReadPermission,
            "Contour has no permission to read this file. Check its permissions, then try again.",
        )
        .to_string();
        assert_eq!(
            unreadable,
            "Contour has no permission to read this file. Check its permissions, then try again."
        );
        assert_eq!(
            e(403, ErrorCode::NoReadPermission, "locked").to_string(),
            "No permission to read: locked"
        );
        let full = e(
            507,
            ErrorCode::StorageFull,
            "The disk is full. Free some space, then try again.",
        )
        .to_string();
        assert!(!full.contains("HTTP") && !full.contains("daemon"), "{full}");
        // Other codes keep the status hint, without the status.
        assert_eq!(
            e(404, ErrorCode::NotFound, "gone").to_string(),
            "Not found: gone"
        );
    }

    #[test]
    fn only_the_project_code_says_the_project_is_missing() {
        let e = |code| HttpError {
            status: 404,
            code,
            message: "x".to_owned(),
            request_id: None,
            params: Default::default(),
        };
        assert!(e(Some(ErrorCode::ProjectNotFound)).project_missing());
        for other in [
            Some(ErrorCode::FileNotFound),
            Some(ErrorCode::VersionNotFound),
            Some(ErrorCode::ConversationNotFound),
            Some(ErrorCode::NotFound),
            None,
        ] {
            assert!(!e(other).project_missing(), "{other:?}");
        }
    }

    fn not_found(code: Option<ErrorCode>) -> HttpError {
        HttpError {
            status: 404,
            code,
            message: "x".to_owned(),
            request_id: None,
            params: Default::default(),
        }
    }

    #[test]
    fn a_project_not_found_on_its_path_names_it() {
        let gone = not_found(Some(ErrorCode::ProjectNotFound));
        assert_eq!(
            gone_project("/api/projects/p1", &gone).as_deref(),
            Some("p1")
        );
        assert_eq!(
            gone_project("/api/projects/p1/files/a.html?x=1", &gone).as_deref(),
            Some("p1")
        );
        assert_eq!(
            gone_project("/api/projects/my%20p%C3%A9/events", &gone).as_deref(),
            Some("my p\u{e9}")
        );
        // Not a project's path: the caller says which project it was.
        assert_eq!(gone_project("/api/runs", &gone), None);
        assert_eq!(gone_project("/api/projects", &gone), None);
        assert_eq!(gone_project("/api/projects/", &gone), None);
    }

    #[test]
    fn a_missing_file_in_a_project_is_not_the_project_gone() {
        for code in [
            Some(ErrorCode::FileNotFound),
            Some(ErrorCode::VersionNotFound),
            Some(ErrorCode::ConversationNotFound),
            Some(ErrorCode::NotFound),
            None,
        ] {
            assert_eq!(
                gone_project("/api/projects/p1/raw/a.html", &not_found(code)),
                None,
                "{code:?}"
            );
        }
    }

    #[test]
    fn a_404_for_something_in_a_project_asks_about_the_project() {
        for code in [
            Some(ErrorCode::ConversationNotFound),
            Some(ErrorCode::NotFound),
            Some(ErrorCode::FileNotFound),
            None,
        ] {
            assert_eq!(
                project_to_check(
                    "/api/projects/p%201/conversations/c1/comments",
                    &not_found(code)
                ),
                Some("p%201"),
                "{code:?}"
            );
        }
        // The project itself: its own answer is the fact, no asking again.
        assert_eq!(project_to_check("/api/projects/p1", &not_found(None)), None);
        assert_eq!(
            project_to_check("/api/projects/p1?x=1", &not_found(None)),
            None
        );
        // Already said, or not a 404, or not a project's call.
        let missing = not_found(Some(ErrorCode::ProjectNotFound));
        assert_eq!(project_to_check("/api/projects/p1/files", &missing), None);
        let locked = HttpError {
            status: 500,
            code: None,
            message: "x".to_owned(),
            request_id: None,
            params: Default::default(),
        };
        assert_eq!(project_to_check("/api/projects/p1/files", &locked), None);
        assert_eq!(
            project_to_check("/api/runs/r1/events", &not_found(None)),
            None
        );
    }

    #[test]
    fn a_failed_call_marks_its_project_gone_once() {
        let owner = Owner::new();
        owner.with(|| {
            let gone = RwSignal::new(HashSet::new());
            watch_gone(gone);
            note_gone(
                "/api/projects/p2/raw/a.html",
                &not_found(Some(ErrorCode::ProjectNotFound)),
            );
            assert!(gone.with_untracked(|g| g.contains("p2")));
            mark_gone("p3");
            assert_eq!(gone.with_untracked(HashSet::len), 2);
        });
    }

    #[test]
    fn a_project_made_again_with_the_same_id_is_not_gone() {
        // Media checks for its library project, finds none (gone), then
        // makes it: the next answered call on it takes it off the set.
        let owner = Owner::new();
        owner.with(|| {
            let gone = RwSignal::new(HashSet::new());
            watch_gone(gone);
            note_gone(
                "/api/projects/media-library",
                &not_found(Some(ErrorCode::ProjectNotFound)),
            );
            assert!(gone.with_untracked(|g| g.contains("media-library")));
            note_ok("/api/runs");
            assert!(gone.with_untracked(|g| g.contains("media-library")));
            note_ok("/api/projects/media-library");
            assert!(!gone.with_untracked(|g| g.contains("media-library")));
        });
    }
}
