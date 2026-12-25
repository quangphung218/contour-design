//! The clock of a film's CSS and Web Animations. The computer's goes on while
//! the page loads and between two frames: an animation was over before the
//! first frame was asked for, and stood still in the whole film (nightly
//! 51685728863). So it stands still from before the page loads, and each
//! frame puts every animation at its time in the film (`script::frame_ready`).
//! What a page draws by a time of its own goes on ([`FRAME_TIME`]).

use crate::Session;
use chromiumoxide::Page;
use chromiumoxide::cdp::browser_protocol::animation::{
    EnableParams, EventAnimationStarted, ResolveAnimationParams, SetPlaybackRateParams,
};
use chromiumoxide::cdp::browser_protocol::page::AddScriptToEvaluateOnNewDocumentParams;
use chromiumoxide::cdp::js_protocol::runtime::CallFunctionOnParams;
use chromiumoxide::error::CdpError;
use chromiumoxide::listeners::EventStream;
use futures_util::{FutureExt, StreamExt};
use od_export::{RenderError, RenderResult};
use tokio::sync::Mutex;

/// Runs before the page's scripts, in each of its frames. The time that
/// `requestAnimationFrame` gives stops with the clock of the animations: a
/// script that draws by it would draw the same for ever. It gets the
/// computer's time instead, one for all callbacks of a frame: the first one
/// asked for each frame is ours, and Chrome calls them in turn. Also keeps the
/// browser's own `setTimeout` for `script::frame_ready`.
const FRAME_TIME: &str = r"(() => {
  Object.defineProperty(window, Symbol.for('od.timers'), { value: { setTimeout: window.setTimeout.bind(window) } });
  const ask = window.requestAnimationFrame.bind(window);
  const now = performance.now.bind(performance);
  let time = 0;
  let isAsked = false;
  const wrapped = { requestAnimationFrame(callback) {
    if (typeof callback !== 'function') return ask(callback);
    if (!isAsked) {
      isAsked = true;
      ask(() => { isAsked = false; time = now(); });
    }
    return ask(() => callback(time));
  } }.requestAnimationFrame;
  window.requestAnimationFrame = window.webkitRequestAnimationFrame = wrapped;
})();";

/// The animations of one tab's page, their clock standing still.
pub(crate) struct FilmClock {
    started: Mutex<EventStream<EventAnimationStarted>>,
}

impl FilmClock {
    /// Stops the clock of `page`: ask before it loads. It stays so when the
    /// page loads itself again, and in its frames.
    pub(crate) async fn stopped(s: &Session, page: &Page) -> RenderResult<Self> {
        let what = "stopping the film's clock";
        let started = s
            .step(what, page.event_listener::<EventAnimationStarted>())
            .await?;
        // Chrome 159 keeps the rate over a navigation without `enable` too,
        // but tells of no animation.
        s.step(what, page.execute(EnableParams::default())).await?;
        s.step(what, page.execute(SetPlaybackRateParams::new(0.0)))
            .await?;
        let time = AddScriptToEvaluateOnNewDocumentParams::new(FRAME_TIME);
        s.step(what, page.execute(time)).await?;
        Ok(Self {
            started: Mutex::new(started),
        })
    }

    /// Hands the animations that started since the last call to the frame
    /// bridge. It finds most of them by itself; no script finds one in a
    /// closed shadow root or in what an SVG `<use>` shows, nor one that runs
    /// backwards with fill `none` before its first frame. With the clock
    /// stopped those would never move.
    pub(crate) async fn hand_over(&self, s: &Session, page: &Page) -> RenderResult<()> {
        let mut ids = Vec::new();
        let mut started = self.started.lock().await;
        while let Some(Some(event)) = started.next().now_or_never() {
            ids.push(event.animation.id.clone());
        }
        drop(started);
        // One after the other: Chrome lets go of an object it has resolved
        // when it resolves the next one.
        for id in ids {
            hand_one_over(s, page, id).await?;
        }
        Ok(())
    }
}

async fn hand_one_over(s: &Session, page: &Page, id: String) -> RenderResult<()> {
    let what = "looking for the film's animations";
    let found = async {
        match page.execute(ResolveAnimationParams::new(id)).await {
            Ok(found) => Ok(found.result.remote_object.object_id),
            // It is gone already.
            Err(CdpError::Chrome(_)) => Ok(None),
            Err(e) => Err(e),
        }
    };
    let Some(object) = s.step(what, found).await? else {
        return Ok(());
    };
    let add = CallFunctionOnParams::builder()
        .function_declaration(crate::script::HAND_OVER)
        .object_id(object)
        .silent(true)
        .build()
        .map_err(RenderError::Failed)?;
    s.step(what, page.execute(add)).await?;
    Ok(())
}
