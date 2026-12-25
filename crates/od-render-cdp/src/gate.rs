//! The request gate of a rendered page: the page itself loads from disk,
//! a file of the project it asks for is answered with bytes read here
//! ([`PageFiles`]), and every other request fails. The browser opens no
//! file but the page: a link swapped in between, a `file://` URL of the
//! user's own or a network address has nothing to reach (#661).
//!
//! A project file is there to be shown, not to be read by a script: `fetch`
//! and `XMLHttpRequest` get nothing ([`is_shown`]), and the page has the
//! preview's `connect-src 'none'` ([`PAGE_CSP`]). A script can still read a
//! picture's pixels through a canvas and a stylesheet's rules (`cssRules`,
//! a CSS module), so no way out may be left either:
//! what this gate never sees (WebSocket, WebRTC, the requests of a
//! sandboxed frame or a popup) the browser's own switches stop
//! (`RENDER_SWITCHES`).

use crate::{failed, file_url, percent_decode, same_file_url};
use base64::Engine;
use chromiumoxide::Page;
use chromiumoxide::cdp::browser_protocol::fetch::{
    ContinueRequestParams, ContinueResponseParams, EnableParams, EventRequestPaused,
    FailRequestParams, FulfillRequestParams, HeaderEntry, RequestId, RequestPattern, RequestStage,
};
use chromiumoxide::cdp::browser_protocol::network::{ErrorReason, ResourceType};
use chromiumoxide::cdp::browser_protocol::page::EventLoadEventFired;
use chromiumoxide::error::CdpError;
use futures_util::StreamExt;
use od_export::image::is_picture;
use od_export::standalone::{MAX_ASSET_BYTES, Unusable};
use od_export::{AssetSource, RenderError, RenderResult, RenderTarget};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// The policy every rendered page gets, as the preview's has it
/// (`od-preview`, `PREVIEW_CSP`): its scripts connect to nothing. Its frames,
/// popups and workers inherit it.
const PAGE_CSP: &str = "connect-src 'none'";

/// The name under the project's folder a page asks for to learn that every
/// request before it has its answer ([`Gate::marker`]). It never reaches the
/// project's files.
const MARKER: &str = ".od-asked";
/// What the page gets for it: a GIF of one clear pixel. Not a failure: a
/// blocked image once stopped a tab's animation frames (see
/// `tests/no_escape.rs`, the MP4 tabs).
const CLEAR_GIF: &str = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

/// Whether a file asked for as `kind` is one the page shows or runs. A
/// document is not: the export is of this page, wherever its scripts would
/// go, and a frame is embedded by the bundle. Neither is what a script
/// would read (`fetch` comes as `Xhr` too).
fn is_shown(kind: &ResourceType) -> bool {
    !matches!(
        kind,
        ResourceType::Document | ResourceType::Fetch | ResourceType::Xhr
    )
}

/// What a page may load.
#[derive(Clone)]
pub(crate) struct Allowed {
    /// The page itself.
    pub(crate) page: String,
    files: Option<Files>,
    /// The last project file a tab of the page asked for that is there and
    /// of no use. Set before the request gets its answer, so before that of
    /// a later [`Gate::marker`].
    lost: Arc<watch::Sender<Option<(String, Unusable)>>>,
}

#[derive(Clone)]
struct Files {
    /// URL of the folder that stands for the project's, no `/` at its end.
    root: String,
    source: Arc<dyn AssetSource + Send + Sync>,
}

/// A project file read for the page.
struct Read {
    mime: String,
    base64: String,
    picture: bool,
}

/// What became of a project file the page asked for.
enum Found {
    File(Read),
    /// There is none the page may load.
    Missing,
    /// The file at this project path is there, and the page cannot have it.
    Unusable(String, Unusable),
}

impl Allowed {
    pub(crate) fn of(target: &RenderTarget) -> RenderResult<Self> {
        let files = match &target.files {
            Some(files) => Some(Files {
                root: file_url(&files.root)?,
                source: Arc::clone(&files.source),
            }),
            None => None,
        };
        Ok(Self {
            page: file_url(&target.html_path)?,
            files,
            lost: Arc::new(watch::Sender::new(None)),
        })
    }

    /// The URL of [`MARKER`], without the number of the question.
    fn marker(&self) -> Option<String> {
        Some(format!("{}/{MARKER}", self.files.as_ref()?.root))
    }

    fn is_marker(&self, url: &str) -> bool {
        let files = self.files.as_ref();
        files.is_some_and(|f| path_under(url, &f.root).as_deref() == Some(MARKER))
    }

    /// The project file `url` names.
    async fn read(&self, url: &str) -> Found {
        let Some(files) = self.files.clone() else {
            return Found::Missing;
        };
        let Some(path) = path_under(url, &files.root) else {
            return Found::Missing;
        };
        let asked = path.clone();
        // Reading may block (a network drive): not on the runtime's threads.
        let read = tokio::task::spawn_blocking(move || -> std::io::Result<Option<Read>> {
            let Some(meta) = files.source.stat(&path)? else {
                return Ok(None);
            };
            if meta.size > MAX_ASSET_BYTES {
                return Err(std::io::ErrorKind::FileTooLarge.into());
            }
            let bytes = files.source.read(&path)?;
            Ok(Some(Read {
                picture: is_picture(&meta.mime, &bytes),
                mime: meta.mime,
                base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            }))
        })
        .await
        .unwrap_or_else(|e| Err(std::io::Error::other(e)));
        match read {
            Ok(Some(file)) => Found::File(file),
            Ok(None) => Found::Missing,
            Err(e) => match Unusable::of(&e) {
                Some(why) => {
                    tracing::warn!(path = asked, error = %e, "an export cannot have a file");
                    Found::Unusable(asked, why)
                }
                None => Found::Missing,
            },
        }
    }

    /// The failure of a film whose page asked for a project file that is
    /// there and cannot be had; waits for one.
    pub(crate) async fn film_loss(&self) -> RenderError {
        let mut lost = self.lost.subscribe();
        loop {
            if let Some((path, why)) = &*lost.borrow_and_update() {
                return RenderError::film_misses(path, *why);
            }
            // The sender lives as long as `self`: there is no error to see.
            let _ = lost.changed().await;
        }
    }

    /// [`Self::read`] as a `data:` URL, for a script that needs the bytes: a
    /// canvas a `file://` picture was drawn on cannot be read back. `None`
    /// for a file that is no picture: the page's scripts see these bytes too.
    pub(crate) async fn data_url(&self, url: &str) -> Option<String> {
        let Found::File(Read {
            mime,
            base64,
            picture,
        }) = self.read(url).await
        else {
            return None;
        };
        if !picture {
            tracing::warn!(url, "shown as a picture, and is none");
            return None;
        }
        let mime = mime.split(';').next().unwrap_or_default();
        Some(format!("data:{mime};base64,{base64}"))
    }
}

/// The path `url` names under the folder at the URL `root`, decoded and
/// without query and fragment; not checked in any other way.
fn path_under(url: &str, root: &str) -> Option<String> {
    let bare = percent_decode(url.split(['?', '#']).next().unwrap_or_default());
    let rest = bare
        .strip_prefix(percent_decode(root).as_slice())?
        .strip_prefix(b"/")?;
    String::from_utf8(rest.to_vec()).ok()
}

/// A file the gate gave the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Served {
    pub(crate) url: String,
    pub(crate) image: bool,
}

impl Served {
    /// The URL without query and fragment: one file, however often asked for.
    pub(crate) fn bare(&self) -> &str {
        self.url.split(['?', '#']).next().unwrap_or_default()
    }
}

/// What a gate gave its page.
#[derive(Default)]
struct Given {
    /// Since the last [`Gate::served`].
    since: Vec<Served>,
    /// Every file, as a URL without query.
    all: HashSet<String>,
}

/// The gate of one tab; dropping it stops it, and the tab's requests then
/// get no answer.
pub(crate) struct Gate {
    task: JoinHandle<()>,
    given: Arc<Mutex<Given>>,
    /// Whether the page may load any file at all.
    pub(crate) serves: bool,
    marker: Option<String>,
    markers: AtomicU64,
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Gate {
    /// Pauses every request of `page` and answers it as `allowed` says.
    pub(crate) async fn over(page: &Page, allowed: Allowed) -> RenderResult<Self> {
        let mut paused = page
            .event_listener::<EventRequestPaused>()
            .await
            .map_err(failed("intercepting requests"))?;
        let mut loads = page
            .event_listener::<EventLoadEventFired>()
            .await
            .map_err(failed("intercepting requests"))?;
        page.execute(
            EnableParams::builder()
                .pattern(RequestPattern::builder().url_pattern("*").build())
                // The page once more, when it is read: for its policy.
                .pattern(
                    RequestPattern::builder()
                        .url_pattern("*")
                        .resource_type(ResourceType::Document)
                        .request_stage(RequestStage::Response)
                        .build(),
                )
                .build(),
        )
        .await
        .map_err(failed("intercepting requests"))?;
        let page = page.clone();
        let serves = allowed.files.is_some();
        let marker = allowed.marker();
        let given = Arc::new(Mutex::new(Given::default()));
        let give = Arc::clone(&given);
        let task = tokio::spawn(tracing::Instrument::in_current_span(async move {
            // Of the page itself, not of the blank one before it.
            let (mut asked, mut has_loaded) = (false, false);
            loop {
                let event = tokio::select! {
                    // A page that goes elsewhere in its `onload` says first
                    // that it has loaded.
                    biased;
                    Some(_) = loads.next() => {
                        has_loaded = asked;
                        continue;
                    }
                    event = paused.next() => event,
                };
                let Some(event) = event else { break };
                let goes = goes(&page, &event);
                asked |= goes;
                let answered = if goes && has_loaded {
                    stay(&page, &event).await
                } else {
                    answer(&page, &allowed, &event).await
                };
                match answered {
                    Ok(Some(file)) => {
                        let mut given = give.lock().unwrap_or_else(PoisonError::into_inner);
                        given.all.insert(file.bare().to_owned());
                        given.since.push(file);
                    }
                    Ok(None) => {}
                    // The page dropped this one request meanwhile (a
                    // script gave the image another `src`): the ones
                    // after it still wait for an answer.
                    Err(CdpError::Chrome(e)) => {
                        tracing::debug!(error = %e, "a paused request was gone");
                    }
                    Err(_) => break, // the browser is gone
                }
            }
        }));
        Ok(Self {
            task,
            given,
            serves,
            marker,
            markers: AtomicU64::new(0),
        })
    }

    /// A URL to load as an image in the page before [`Self::served`]. A
    /// request goes from the page through the browser to this gate on its
    /// own, and what a script returned can be here first: `served` then
    /// knew nothing of a picture on its way, and the frame was captured
    /// without it. The requests of a page come in the order it made them and
    /// are answered one by one, so once this one has its answer, so has
    /// every one before it. The order holds within one document, so a frame's
    /// needs its own (`script::files_asked`). A new URL each time: the page
    /// has no other in its memory. `None` when the page may load no file.
    pub(crate) fn marker(&self) -> Option<String> {
        let n = self.markers.fetch_add(1, Ordering::Relaxed);
        Some(format!("{}?{n}", self.marker.as_ref()?))
    }

    fn given(&self) -> MutexGuard<'_, Given> {
        self.given.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The files given to the page since the last call: all it had asked for
    /// before a [`Self::marker`] that has its answer.
    pub(crate) fn served(&self) -> Vec<Served> {
        std::mem::take(&mut self.given().since)
    }

    /// How many files the page got so far, each counted once.
    pub(crate) fn count(&self) -> usize {
        self.given().all.len()
    }
}

/// Whether the tab itself would load a document with this request: the page
/// at first, and then wherever it goes by itself, to itself again too.
fn goes(page: &Page, event: &EventRequestPaused) -> bool {
    event.resource_type == ResourceType::Document
        && event.response_status_code.is_none()
        && event.frame_id.inner() == page.target_id().inner()
}

/// Refuses to leave a page that has loaded. `Aborted`, as if the user had
/// stopped the load: the page stays as it is. After any other failure Chrome
/// shows an error page in its place, and an export that still waits has lost
/// it. Not for a page still loading: that would stop its own load too, and
/// one that loads itself once more (`?v=2`) is whole only after that.
async fn stay(page: &Page, event: &EventRequestPaused) -> Result<Option<Served>, CdpError> {
    tracing::warn!(
        url = event.request.url,
        "the page would go elsewhere: it stays"
    );
    let id = event.request_id.clone();
    page.execute(FailRequestParams::new(id, ErrorReason::Aborted))
        .await?;
    Ok(None)
}

/// Answers one paused request; the project file given, if any.
async fn answer(
    page: &Page,
    allowed: &Allowed,
    event: &EventRequestPaused,
) -> Result<Option<Served>, CdpError> {
    let id: RequestId = event.request_id.clone();
    let url = &event.request.url;
    // The page was read (only a document pauses here): it gets its policy.
    if let Some(status) = event.response_status_code {
        let mut response = ContinueResponseParams::new(id);
        response.response_code = Some(status);
        let mut headers = event.response_headers.clone().unwrap_or_default();
        headers.push(HeaderEntry::new("Content-Security-Policy", PAGE_CSP));
        response.response_headers = Some(headers);
        page.execute(response).await?;
        return Ok(None);
    }
    if same_file_url(url, &allowed.page) {
        page.execute(ContinueRequestParams::new(id)).await?;
        return Ok(None);
    }
    if allowed.is_marker(url) {
        let mut response = FulfillRequestParams::new(id, 200);
        response.response_headers = Some(vec![HeaderEntry::new("Content-Type", "image/gif")]);
        response.body = Some(CLEAR_GIF.to_owned().into());
        page.execute(response).await?;
        return Ok(None);
    }
    if is_shown(&event.resource_type) {
        match allowed.read(url).await {
            Found::File(Read { mime, base64, .. }) => {
                let mut response = FulfillRequestParams::new(id, 200);
                response.response_headers = Some(vec![HeaderEntry::new("Content-Type", mime)]);
                response.body = Some(base64.into());
                page.execute(response).await?;
                return Ok(Some(Served {
                    url: url.clone(),
                    image: event.resource_type == ResourceType::Image,
                }));
            }
            Found::Unusable(path, why) => {
                allowed.lost.send_replace(Some((path, why)));
            }
            Found::Missing => {}
        }
    }
    tracing::warn!(url, "render blocked a request");
    page.execute(FailRequestParams::new(id, ErrorReason::BlockedByClient))
        .await?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::{ResourceType, is_shown, path_under};

    /// The page's policy stops `fetch` before the gate does, so a page
    /// cannot show that the gate refuses it too.
    #[test]
    fn a_script_gets_no_bytes_to_read() {
        use ResourceType::{Document, Fetch, Font, Image, Script, Stylesheet, Xhr};
        for kind in [Document, Fetch, Xhr] {
            assert!(!is_shown(&kind), "{kind:?}");
        }
        for kind in [Font, Image, Script, Stylesheet] {
            assert!(is_shown(&kind), "{kind:?}");
        }
    }

    #[test]
    fn a_url_under_the_root_gives_its_project_path() {
        let root = "file:///tmp/a%20b/page";
        for (url, path) in [
            ("file:///tmp/a%20b/page/img/tea.png", Some("img/tea.png")),
            (
                "file:///tmp/a b/page/img/tea.png?v=1#x",
                Some("img/tea.png"),
            ),
            ("file:///tmp/a%20b/page/m%E1%BA%ABu.png", Some("mẫu.png")),
            // Left as asked: the source refuses it.
            ("file:///tmp/a%20b/page/..%2F..%2Fx", Some("../../x")),
            ("file:///tmp/a%20b/pages/tea.png", None),
            ("file:///tmp/a%20b/page", None),
            ("file:///etc/passwd", None),
            ("http://localhost/tmp/a%20b/page/tea.png", None),
        ] {
            assert_eq!(path_under(url, root).as_deref(), path, "{url}");
        }
    }
}
