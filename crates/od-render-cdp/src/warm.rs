//! One browser kept running between exports ([`Pool`]): starting Chrome
//! was most of a short export (a 10-slide PDF deck 1.1 s, PPTX 2.0 s, with
//! a start each). Each export gets a browser context of its own (cookies,
//! storage, cache and service workers apart from every other export's) and
//! its tabs in it; a tab the export opens beside the first (MP4 frames, deck
//! slides) gets one more of its own ([`Lease::another_context`]), so tabs of
//! one page do not hear each other either. The contexts go when the export
//! ends ([`Lease::close`], or dropped). A browser no export uses for [`IDLE_TIMEOUT`] quits; one
//! whose connection is lost (killed, crashed) is let go of and the next
//! export starts another. A browser let go of is closed by its last holder
//! ([`Warm`]'s `Drop`), never under another export still on it.
//!
//! The pool belongs to a [`crate::CdpRenderer`] and its clones, not to the
//! process: the browser's handler task runs on the runtime that started it,
//! and a renderer outliving that runtime (tests) starts a new one
//! ([`Warm::usable`]). The daemon ends its browsers on shutdown
//! ([`Pool::close_all`]); a daemon killed outright leaves its browser to the
//! next start's sweep (`od-warm` mark, [`crate::sweep_stale_profiles`]).

use crate::{CLOSE_TIMEOUT, Launched, Profile, RenderResult, wait_profile_unused};
use chromiumoxide::Browser;
use chromiumoxide::cdp::browser_protocol::browser::BrowserContextId;
use chromiumoxide::cdp::browser_protocol::target::{
    CreateBrowserContextParams, GetBrowserContextsParams, GetTargetsParams,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

/// How long a browser no export uses keeps running.
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// What a browser starts with: exports that agree on it share one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub exe: PathBuf,
    pub no_sandbox: bool,
    /// MP4 frames: started with [`crate::DRAW_SWITCHES`] too.
    pub frames: bool,
}

/// The browsers of one renderer, one per [`Key`].
#[derive(Default)]
pub(crate) struct Pool {
    slots: Mutex<HashMap<Key, Arc<Slot>>>,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool").finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Slot {
    /// Held while a browser starts: exports that come meanwhile wait for
    /// it and share it instead of starting their own.
    starting: tokio::sync::Mutex<()>,
    state: Mutex<SlotState>,
}

#[derive(Default)]
struct SlotState {
    warm: Option<Arc<Warm>>,
    /// Exports holding the browser now ([`Lease`]).
    users: usize,
    /// Moves at every lease and release: an idle timer lets the browser go
    /// only when nothing happened since it started ([`Slot::retire_idle`]).
    epoch: u64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A running browser and its connection. The last holder to let go of it
/// closes it ([`Drop`]), so letting a browser go while another export still
/// uses it ends nothing under that export.
pub(crate) struct Warm {
    /// Set when the connection to the browser is lost (it quit or was
    /// killed), before the calls waiting fail ([`crate::unless_gone`]).
    pub(crate) gone: Arc<AtomicBool>,
    /// The browser's pid when it is our child.
    pid: Option<u32>,
    /// Taken only by whoever holds the browser alone ([`close`], [`Drop`]).
    running: Option<Running>,
}

/// What closing a browser takes.
struct Running {
    browser: Browser,
    handler: tokio::task::JoinHandle<()>,
    /// Started through LaunchServices: not our child, so closing waits for
    /// its processes by profile rather than by `wait`.
    detached: bool,
    /// Dropped last: after the browser, so its processes are gone first.
    profile: Profile,
}

impl Warm {
    fn start(launched: Launched) -> Self {
        let Launched {
            mut browser,
            mut handler,
            profile,
            detached,
        } = launched;
        let gone = Arc::new(AtomicBool::new(false));
        let lost = Arc::clone(&gone);
        // Outside the export's span: the browser outlives the export that
        // started it, whose request id a lost connection must not carry.
        // Each export says in its own span that the browser quit.
        let handler = tokio::spawn(tracing::Instrument::instrument(
            async move { crate::drive(&mut handler, &lost).await },
            tracing::Span::none(),
        ));
        let pid = browser.get_mut_child().and_then(|c| c.inner.id());
        profile.mark_warm();
        Self {
            gone,
            pid,
            running: Some(Running {
                browser,
                handler,
                detached,
                profile,
            }),
        }
    }

    pub(crate) fn browser(&self) -> &Browser {
        match &self.running {
            Some(running) => &running.browser,
            // Taken only from a browser held alone, so no one else sees it.
            None => unreachable!("a browser held by another was taken out"),
        }
    }

    /// Connected, and its handler still runs (it stops with the runtime
    /// that started it).
    pub(crate) fn usable(&self) -> bool {
        !self.gone.load(Ordering::Acquire)
            && self
                .running
                .as_ref()
                .is_some_and(|r| !r.handler.is_finished())
    }
}

/// The last holder lets go: the browser is closed in the background
/// ([`quit`]), or at once without a runtime (killed as it drops).
impl Drop for Warm {
    fn drop(&mut self) {
        let Some(running) = self.running.take() else {
            return;
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(quit(running));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.handler.abort();
    }
}

/// Asks the browser to quit and waits for it, at most [`CLOSE_TIMEOUT`]:
/// waiting without a bound once held an export until the CLI gave up after
/// 600 s. A browser still running then is killed as it drops
/// (chromiumoxide spawns its child with `kill_on_drop`; the profile ends
/// every process started with it).
async fn quit(mut running: Running) {
    let quitting = async {
        let _ = running.browser.close().await;
        let _ = running.browser.wait().await;
        if running.detached {
            wait_profile_unused(running.profile.path()).await;
        }
    };
    if tokio::time::timeout(CLOSE_TIMEOUT, quitting).await.is_err() {
        tracing::warn!("the browser did not exit after closing; killing it");
    }
    // Ending the profile waits on `ps` (up to 3 s).
    let _ = tokio::task::spawn_blocking(move || drop(running)).await;
}

/// Closes a browser taken out of its slot ([`quit`]), the daemon shutting
/// down or the browser idle. One an export still holds is asked to quit
/// at once (shutdown), and its last holder closes it.
async fn close(warm: Arc<Warm>) {
    match Arc::try_unwrap(warm) {
        Ok(mut warm) => {
            if let Some(running) = warm.running.take() {
                quit(running).await;
            }
        }
        Err(shared) => {
            let quitting = shared
                .browser()
                .execute(chromiumoxide::cdp::browser_protocol::browser::CloseParams::default());
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, quitting).await;
        }
    }
}

impl Slot {
    /// Takes the browser out if no export took it since `epoch`.
    fn retire_idle(&self, epoch: u64) -> Option<Arc<Warm>> {
        let mut st = lock(&self.state);
        (st.users == 0 && st.epoch == epoch)
            .then(|| st.warm.take())
            .flatten()
    }

    /// Takes `warm` out if it is still this slot's browser.
    fn retire(&self, warm: &Arc<Warm>) -> Option<Arc<Warm>> {
        let mut st = lock(&self.state);
        if st.warm.as_ref().is_some_and(|w| Arc::ptr_eq(w, warm)) {
            st.epoch += 1;
            st.warm.take()
        } else {
            None
        }
    }
}

impl Pool {
    fn slot(&self, key: &Key) -> Arc<Slot> {
        Arc::clone(lock(&self.slots).entry(key.clone()).or_default())
    }

    /// The browser for `key`, as a lease released after `idle` with no
    /// other: the running one, or the one `start` starts (one start at a
    /// time; exports that come meanwhile share it). A browser whose
    /// connection is lost is let go of first. With how long starting it
    /// took, when it was started now.
    pub(crate) async fn lease<F, Fut>(
        &self,
        key: &Key,
        idle: Duration,
        start: F,
    ) -> RenderResult<(Lease, Option<Duration>)>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = RenderResult<Launched>>,
    {
        let slot = self.slot(key);
        let _starting = slot.starting.lock().await;
        let stale = {
            let mut st = lock(&slot.state);
            match &st.warm {
                Some(warm) if warm.usable() => {
                    let warm = Arc::clone(warm);
                    st.users += 1;
                    st.epoch += 1;
                    drop(st);
                    return Ok((Lease::new(warm, Arc::clone(&slot), idle), None));
                }
                _ => st.warm.take(),
            }
        };
        // Killed or crashed: its last holder ends what is left.
        drop(stale);
        let started = std::time::Instant::now();
        let warm = Arc::new(Warm::start(start().await?));
        let took = started.elapsed();
        {
            let mut st = lock(&slot.state);
            st.warm = Some(Arc::clone(&warm));
            st.users += 1;
            st.epoch += 1;
        }
        Ok((Lease::new(warm, Arc::clone(&slot), idle), Some(took)))
    }

    /// Lets every browser go, closing each ([`close`]): the daemon shuts
    /// down. An export that comes after starts a new one.
    pub(crate) async fn close_all(&self) {
        let slots: Vec<Arc<Slot>> = lock(&self.slots).values().cloned().collect();
        let warm: Vec<Arc<Warm>> = slots
            .iter()
            .filter_map(|slot| {
                let mut st = lock(&slot.state);
                st.epoch += 1;
                st.warm.take()
            })
            .collect();
        futures_util::future::join_all(warm.into_iter().map(close)).await;
    }

    /// The pids of the running browsers started as our children.
    pub(crate) fn pids(&self) -> Vec<u32> {
        lock(&self.slots)
            .values()
            .filter_map(|slot| lock(&slot.state).warm.as_ref().and_then(|w| w.pid))
            .collect()
    }

    /// The URLs of the page targets of every running browser, and how many
    /// browser contexts besides the default ones they hold.
    pub(crate) async fn open_tabs(&self) -> (Vec<String>, usize) {
        let warm: Vec<Arc<Warm>> = lock(&self.slots)
            .values()
            .filter_map(|slot| lock(&slot.state).warm.clone())
            .collect();
        let (mut pages, mut contexts) = (Vec::new(), 0);
        for warm in warm {
            let targets = warm.browser().execute(GetTargetsParams::default());
            if let Ok(Ok(t)) = tokio::time::timeout(CLOSE_TIMEOUT, targets).await {
                pages.extend(
                    t.result
                        .target_infos
                        .into_iter()
                        .filter(|t| t.r#type == "page")
                        .map(|t| t.url),
                );
            }
            let ids = warm.browser().execute(GetBrowserContextsParams::default());
            if let Ok(Ok(c)) = tokio::time::timeout(CLOSE_TIMEOUT, ids).await {
                contexts += c.result.browser_context_ids.len();
            }
        }
        (pages, contexts)
    }
}

/// One export's hold on a browser, and the browser contexts its tabs live
/// in. Dropped, the contexts are disposed in the background (the export was
/// given up on); the last lease out starts the idle timer.
pub(crate) struct Lease {
    warm: Arc<Warm>,
    slot: Arc<Slot>,
    idle: Duration,
    context: Option<BrowserContextId>,
    /// One per tab opened beside the first ([`Self::another_context`]);
    /// boxed, as a lease travels in `Session::open`'s error.
    more: Box<Mutex<Vec<BrowserContextId>>>,
}

impl Lease {
    fn new(warm: Arc<Warm>, slot: Arc<Slot>, idle: Duration) -> Self {
        Self {
            warm,
            slot,
            idle,
            context: None,
            more: Box::default(),
        }
    }

    pub(crate) fn warm(&self) -> &Warm {
        &self.warm
    }

    /// The export's own browser context, made on the first call.
    pub(crate) async fn context(
        &mut self,
    ) -> Result<BrowserContextId, chromiumoxide::error::CdpError> {
        if let Some(id) = &self.context {
            return Ok(id.clone());
        }
        let id = self
            .warm
            .browser()
            .create_browser_context(CreateBrowserContextParams::default())
            .await?;
        self.context = Some(id.clone());
        Ok(id)
    }

    /// One more browser context of the export's own, for a tab beside the
    /// first: a page in it shares no storage, `BroadcastChannel` or
    /// `storage` event with the first tab's (a deck that keeps its windows
    /// on one slide moved the other tabs, #524). It goes with the lease.
    pub(crate) async fn another_context(
        &self,
    ) -> Result<BrowserContextId, chromiumoxide::error::CdpError> {
        let id = self
            .warm
            .browser()
            .create_browser_context(CreateBrowserContextParams::default())
            .await?;
        lock(&self.more).push(id.clone());
        Ok(id)
    }

    /// Every context the lease made, taken from it.
    fn take_contexts(&mut self) -> Vec<BrowserContextId> {
        let mut ids: Vec<_> = self.context.take().into_iter().collect();
        ids.append(&mut lock(&self.more));
        ids
    }

    /// A handle that lets this lease's browser go, kept by the caller while
    /// the lease is handed on ([`Retirer::discard`]).
    pub(crate) fn retirer(&self) -> Retirer {
        Retirer {
            warm: Arc::clone(&self.warm),
            slot: Arc::clone(&self.slot),
        }
    }

    /// Disposes of the export's contexts, which closes every tab in them,
    /// all at once within [`CLOSE_TIMEOUT`]. A browser that cannot is let go
    /// of: the next export must not find this one's tabs or storage.
    pub(crate) async fn close(mut self) {
        let ids = self.take_contexts();
        let (warm, slot) = (&self.warm, &self.slot);
        futures_util::future::join_all(ids.into_iter().map(|id| dispose(warm, slot, id))).await;
    }
}

/// Lets a lease's browser go ([`Lease::retirer`]).
pub(crate) struct Retirer {
    warm: Arc<Warm>,
    slot: Arc<Slot>,
}

impl Retirer {
    /// Whether the browser itself answers a call of its own (not a page's)
    /// within `within`: a page that holds up its own tab leaves it
    /// answering; a browser stopped or quit does not.
    pub(crate) async fn answers(&self, within: Duration) -> bool {
        if self.warm.gone.load(Ordering::Acquire) {
            return false;
        }
        let asking = self.warm.browser().version();
        matches!(tokio::time::timeout(within, asking).await, Ok(Ok(_)))
    }

    /// Whether the connection to the browser is lost.
    pub(crate) fn gone(&self) -> bool {
        self.warm.gone.load(Ordering::Acquire)
    }

    /// Lets the browser go for the next operation to start another (it
    /// quit or hangs under this one). Its last holder closes it: one
    /// another export still uses goes when that export is done.
    pub(crate) fn discard(self) {
        drop(self.slot.retire(&self.warm));
    }
}

async fn dispose(warm: &Arc<Warm>, slot: &Slot, id: BrowserContextId) {
    if !warm.usable() {
        return;
    }
    let disposing = warm.browser().dispose_browser_context(id);
    match tokio::time::timeout(CLOSE_TIMEOUT, disposing).await {
        Ok(Ok(())) => {}
        failed => {
            tracing::warn!(?failed, "cannot close the export's tabs; the browser goes");
            // Its last holder closes it; the export does not wait on that.
            drop(slot.retire(warm));
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let rt = tokio::runtime::Handle::try_current().ok();
        let ids = self.take_contexts();
        if !ids.is_empty() {
            match &rt {
                Some(rt) => {
                    let (warm, slot) = (Arc::clone(&self.warm), Arc::clone(&self.slot));
                    rt.spawn(async move {
                        let disposing = ids.into_iter().map(|id| dispose(&warm, &slot, id));
                        futures_util::future::join_all(disposing).await;
                    });
                }
                // No runtime to dispose of it on: the browser goes instead.
                None => drop(self.slot.retire(&self.warm)),
            }
        }
        let epoch = {
            let mut st = lock(&self.slot.state);
            st.users = st.users.saturating_sub(1);
            st.epoch += 1;
            if st.users > 0 {
                return;
            }
            st.epoch
        };
        let Some(rt) = rt else {
            drop(self.slot.retire_idle(epoch));
            return;
        };
        let slot: Weak<Slot> = Arc::downgrade(&self.slot);
        let idle = self.idle;
        rt.spawn(async move {
            tokio::time::sleep(idle).await;
            let warm = slot.upgrade().and_then(|slot| slot.retire_idle(epoch));
            if let Some(warm) = warm {
                close(warm).await;
            }
        });
    }
}
