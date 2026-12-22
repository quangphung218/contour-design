//! The request gate of a rendered page: the page itself loads from disk,
//! a file of the project it asks for is answered with bytes read here
//! ([`PageFiles`]), and every other request fails. The browser opens no
//! file but the page: a link swapped in between, a `file://` URL of the
//! user's own or a network address has nothing to reach (#661).

use crate::{failed, file_url, percent_decode, same_file_url};
use base64::Engine;
use chromiumoxide::Page;
use chromiumoxide::cdp::browser_protocol::fetch::{
    ContinueRequestParams, EnableParams, EventRequestPaused, FailRequestParams,
    FulfillRequestParams, HeaderEntry, RequestId, RequestPattern,
};
use chromiumoxide::cdp::browser_protocol::network::{ErrorReason, ResourceType};
use chromiumoxide::error::CdpError;
use futures_util::StreamExt;
use od_export::standalone::MAX_ASSET_BYTES;
use od_export::{AssetSource, RenderResult, RenderTarget};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

/// What a page may load.
#[derive(Clone)]
pub(crate) struct Allowed {
    /// The page itself.
    pub(crate) page: String,
    files: Option<Files>,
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
        })
    }

    /// The project file `url` names; `None` when it names none the page may
    /// load, or it cannot be read.
    async fn read(&self, url: &str) -> Option<Read> {
        let files = self.files.clone()?;
        let path = path_under(url, &files.root)?;
        // Reading may block (a network drive): not on the runtime's threads.
        tokio::task::spawn_blocking(move || {
            let meta = files.source.stat(&path).ok().flatten()?;
            if meta.size > MAX_ASSET_BYTES {
                tracing::warn!(path, size = meta.size, "too large for an export");
                return None;
            }
            let bytes = files.source.read(&path).ok()?;
            Some(Read {
                mime: meta.mime,
                base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            })
        })
        .await
        .ok()
        .flatten()
    }

    /// [`Self::read`] as a `data:` URL, for a script that needs the bytes: a
    /// canvas a `file://` picture was drawn on cannot be read back.
    pub(crate) async fn data_url(&self, url: &str) -> Option<String> {
        let Read { mime, base64 } = self.read(url).await?;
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

/// The gate of one tab; dropping it stops it, and the tab's requests then
/// get no answer.
pub(crate) struct Gate {
    task: JoinHandle<()>,
    asks: mpsc::UnboundedSender<oneshot::Sender<Vec<Served>>>,
    /// Whether the page may load any file at all.
    pub(crate) serves: bool,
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
        page.execute(
            EnableParams::builder()
                .pattern(RequestPattern::builder().url_pattern("*").build())
                .build(),
        )
        .await
        .map_err(failed("intercepting requests"))?;
        let page = page.clone();
        let serves = allowed.files.is_some();
        let (asks, mut asked) = mpsc::unbounded_channel::<oneshot::Sender<Vec<Served>>>();
        let task = tokio::spawn(tracing::Instrument::in_current_span(async move {
            let mut served = Vec::new();
            loop {
                tokio::select! {
                    // Requests first: an answer to `served` then covers every
                    // request that came before the question.
                    biased;
                    event = paused.next() => {
                        let Some(event) = event else { break };
                        match answer(&page, &allowed, &event).await {
                            Ok(Some(file)) => served.push(file),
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
                    ask = asked.recv() => {
                        let Some(ask) = ask else { break };
                        let _ = ask.send(std::mem::take(&mut served));
                    }
                }
            }
        }));
        Ok(Self { task, asks, serves })
    }

    /// The files given to the page since the last call, once every request
    /// already here has its answer. `None` when the gate has stopped.
    pub(crate) async fn served(&self) -> Option<Vec<Served>> {
        let (tx, rx) = oneshot::channel();
        self.asks.send(tx).ok()?;
        rx.await.ok()
    }
}

/// Answers one paused request; the project file given, if any.
async fn answer(
    page: &Page,
    allowed: &Allowed,
    event: &EventRequestPaused,
) -> Result<Option<Served>, CdpError> {
    let id: RequestId = event.request_id.clone();
    let url = &event.request.url;
    if same_file_url(url, &allowed.page) {
        page.execute(ContinueRequestParams::new(id)).await?;
        return Ok(None);
    }
    // No other document: the export is of this page, wherever its scripts
    // would go, and a frame is embedded by the bundle.
    if event.resource_type != ResourceType::Document
        && let Some(Read { mime, base64 }) = allowed.read(url).await
    {
        let mut response = FulfillRequestParams::new(id, 200);
        response.response_headers = Some(vec![HeaderEntry::new("Content-Type", mime)]);
        response.body = Some(base64.into());
        page.execute(response).await?;
        return Ok(Some(Served {
            url: url.clone(),
            image: event.resource_type == ResourceType::Image,
        }));
    }
    tracing::warn!(url, "render blocked a request");
    page.execute(FailRequestParams::new(id, ErrorReason::BlockedByClient))
        .await?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::path_under;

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
