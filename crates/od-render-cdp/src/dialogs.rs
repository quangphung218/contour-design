//! JavaScript dialogs of a page being exported. Nobody is there to answer
//! an `alert`, a `confirm`, a `prompt` or a `beforeunload`, and until one is
//! answered the page's scripts stand still, ours too: each is closed as it
//! opens, with "no" for an answer.

use crate::failed;
use chromiumoxide::Page;
use chromiumoxide::cdp::browser_protocol::page::{
    EventJavascriptDialogOpening, HandleJavaScriptDialogParams,
};
use chromiumoxide::error::CdpError;
use futures_util::StreamExt;
use od_export::RenderResult;
use tokio::task::JoinHandle;

/// Closes the dialogs of one tab until it is dropped.
pub(crate) struct Dialogs {
    task: JoinHandle<()>,
}

impl Drop for Dialogs {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Dialogs {
    /// Closes every dialog `page` opens from now on: ask before it loads.
    pub(crate) async fn closed_in(page: &Page) -> RenderResult<Self> {
        let mut opening = page
            .event_listener::<EventJavascriptDialogOpening>()
            .await
            .map_err(failed("opening the page"))?;
        let page = page.clone();
        let task = tokio::spawn(tracing::Instrument::in_current_span(async move {
            while let Some(dialog) = opening.next().await {
                tracing::debug!(kind = ?dialog.r#type, "closing a dialog of the page");
                let no = HandleJavaScriptDialogParams::new(false);
                match page.execute(no).await {
                    // `Chrome`: it went by itself, with its frame.
                    Ok(_) | Err(CdpError::Chrome(_)) => {}
                    Err(_) => break, // the browser is gone
                }
            }
        }));
        Ok(Self { task })
    }
}
