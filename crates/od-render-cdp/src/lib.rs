//! [`Renderer`] over the Chrome DevTools Protocol.
//!
//! Drives the Chrome, Edge or Chromium already installed (decision 2: never
//! download a browser). Lookup order: `OD_CHROME_PATH`, then the standard
//! install locations for the OS, then `PATH`. Each operation opens a tab in
//! a browser context of its own (storage apart from every other export's)
//! of a headless browser kept running between operations (`warm`, closed
//! after a minute without one), with a throwaway profile and DNS for
//! everything but localhost disabled, loads a file from disk, and closes
//! the context again.
//! The page may load nothing but that file (`data:`/`blob:` aside) and the
//! project files its target allows, whose bytes we read and hand over
//! (`gate`): every other request, `file://` or network, is failed through
//! CDP `Fetch`.
//!
//! On macOS a browser inside an `.app` bundle is started through
//! LaunchServices, not as our child (`launch_services`): macOS would charge
//! what Chrome and its updater do to Contour (App Management prompts).

mod dialogs;
pub mod ffmpeg;
mod film;
mod gate;
pub mod hyperframes_cli;
#[cfg(target_os = "macos")]
mod launch_services;
mod script;
mod warm;

use chromiumoxide::cdp::browser_protocol::browser::BrowserContextId;
use chromiumoxide::cdp::browser_protocol::emulation::SetDeviceMetricsOverrideParams;
use chromiumoxide::cdp::browser_protocol::page::{
    AddScriptToEvaluateOnNewDocumentParams, CaptureScreenshotFormat, CaptureScreenshotParams,
    PrintToPdfParams, Viewport,
};
use chromiumoxide::cdp::browser_protocol::target::CreateTargetParams;
use chromiumoxide::cdp::js_protocol::runtime::EvaluateParams;
use chromiumoxide::error::CdpError;
use chromiumoxide::{Browser, BrowserConfig, Page};
use dialogs::Dialogs;
use film::FilmClock;
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use gate::{Allowed, Gate};
use od_export::hyperframes::{MAX_FPS, frame_count};
use od_export::pptx_editable::SlideLayout;
use od_export::renderer::{MAX_PAGE_HEIGHT, MAX_SHOT_HEIGHT, fit_page, frame_file_name};
use od_export::{
    Capture, CaptureOptions, DeckMode, FilmMiss, FrameOptions, FrameSet, ImageFormat, PageFit,
    Printed, RenderError, RenderResult, RenderTarget, Rendered, Renderer, Slides,
};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

/// Environment variable naming the browser executable.
pub const CHROME_PATH_ENV: &str = "OD_CHROME_PATH";

/// `1` launches Chrome with `--no-sandbox`, the only way that happens.
///
/// Security: this removes Chrome's isolation of the agent-written HTML it
/// renders. It exists for processes that already run inside a sandbox
/// Chrome cannot nest its own in (macOS `sandbox-exec`, some containers),
/// where Chrome cannot render at all. The product never sets it or falls
/// back to it: a browser that cannot start or render is an error
/// (`scripts/tests/chrome_sandbox_test.sh`, `tests/launch_failure.rs`).
pub const NO_SANDBOX_ENV: &str = "OD_CHROME_NO_SANDBOX";

/// Longest wait for a launched browser to show the page. Normally under two
/// seconds; past this the browser is taken as unable to render here.
const OPEN_TIMEOUT: Duration = Duration::from_secs(90);

/// Longest wait for a browser kept running to make an operation's browser
/// context, the first call an operation makes of it. It takes milliseconds;
/// past this the browser is taken as hung, let go of, and the page opened on
/// a new one ([`CdpRenderer::open_for`]).
const CONTEXT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest wait for a browser kept running to open the page (context, tab,
/// viewport, gate, load: well under a second); past it, when the browser
/// no longer answers ([`ANSWER_TIMEOUT`]), the page is opened on a new
/// browser, within what is left of [`OPEN_TIMEOUT`]. Chromiumoxide's own
/// wait for one command.
const REUSED_OPEN_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest wait for a browser kept running to answer a call of its own
/// (`Browser.getVersion`, milliseconds) once opening a page on it failed or
/// took too long: one that does not is hung, not held up by the page.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// Browser launches tried when DevTools does not answer within the launch
/// timeout ([`LAUNCH_TIMEOUT`] each).
const LAUNCH_ATTEMPTS: u32 = 2;
/// Longest wait for one launched browser to open DevTools.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest wait for a start through LaunchServices (`open`, DevTools,
/// connecting) before the browser starts as our child instead. It normally
/// takes 1–7 s. A failed start that took this long counts as one of the
/// [`LAUNCH_ATTEMPTS`] ([`spent_a_launch`]), so the worst case (this,
/// ending it, one child launch) leaves over 30 s of [`OPEN_TIMEOUT`] to
/// open the page.
#[cfg(target_os = "macos")]
const LAUNCH_SERVICES_TIMEOUT: Duration = Duration::from_secs(20);
/// What [`OPEN_TIMEOUT`] keeps, past every launch, for opening the page.
#[cfg(target_os = "macos")]
const PAGE_MARGIN: Duration = Duration::from_secs(15);
/// Longest wait chromiumoxide gives command chains (navigation). A single
/// command (`Page::execute`: print, capture) stops at its own fixed
/// [`COMMAND_TIMEOUT`] whatever this says.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// chromiumoxide 0.9.1's own fixed wait for one command
/// (`handler::REQUEST_TIMEOUT`, `CommandFuture`); its error is
/// `CdpError::Timeout`.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest wait for one step once the page is open: settling, showing a
/// slide, measuring, printing, capturing, one MP4 frame. chromiumoxide
/// waits forever for a page promise that never settles (a page that stops
/// animation frames) and, without [`Session::open`]'s handler loop ending,
/// for every call once the browser is gone; so each step is bounded here.
///
/// Measured (macOS, debug build, a 60-slide 1920×1080 deck with blur):
/// printing 13.9 s, a full-page capture 3.9 s, a slide capture 0.25 s,
/// settling 0.1 s. The longest wait a page script makes on purpose is the
/// film timeline's 15 s (`script::frame_ready`); settling waits images at
/// most 5 s. 60 s is four times that, and twice [`COMMAND_TIMEOUT`], so a
/// slow print or capture still ends with chromiumoxide's error first.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(60);
/// Milliseconds that replace [`STEP_TIMEOUT`], read by [`CdpRenderer::new`].
/// For tests that need a page that never settles to fail fast (the QA
/// e2e); the product never sets it.
pub const STEP_TIMEOUT_ENV: &str = "OD_RENDER_STEP_TIMEOUT_MS";

/// Switches every render passes on top of chromiumoxide's defaults, as
/// (key, value) without `--`: chromiumoxide adds it (`--x` would reach
/// Chrome as `----x`, which it ignores; tests/launch_flags.rs).
const RENDER_SWITCHES: &[(&str, Option<&str>)] = &[
    // No outbound network: only localhost resolves.
    (
        "host-resolver-rules",
        Some("MAP * ~NOTFOUND , EXCLUDE localhost"),
    ),
    // Nor by what the request gate never sees: WebRTC, and the requests of
    // a sandboxed frame or a popup. Everything goes through a proxy that
    // has no address, localhost too (`<-loopback>`), and WebRTC sends no
    // UDP past it. The switch is this one: `force-webrtc-…` does nothing.
    ("proxy-server", Some("http://blocked.invalid:1")),
    ("proxy-bypass-list", Some("<-loopback>")),
    ("webrtc-ip-handling-policy", Some("disable_non_proxied_udp")),
    ("no-first-run", None),
    ("no-default-browser-check", None),
    ("disable-sync", None),
    ("disable-component-update", None),
    ("disable-domain-reliability", None),
    ("metrics-recording-only", None),
    // A screenshot shows the page as it is: Chrome may otherwise draw a
    // frame before every image is decoded, and run transform and opacity
    // animations off the page's own thread. See also [`DRAW_SWITCHES`].
    ("disable-checker-imaging", None),
    ("disable-threaded-animation", None),
];

/// Added to [`RENDER_SWITCHES`] for MP4 frames ([`render_switches`]): no frame is drawn before every tile is
/// rastered. Without it, on a loaded machine (CI) MP4 frames kept tiles of
/// an earlier frame (#505: 40–43 dB from the frame one tab captured). Not
/// on Windows: there Chrome then answered no screenshot within 30 s (CI of
/// #505, every capture test).
#[cfg(not(windows))]
const DRAW_SWITCHES: &[(&str, Option<&str>)] = &[("run-all-compositor-stages-before-draw", None)];
#[cfg(windows)]
const DRAW_SWITCHES: &[(&str, Option<&str>)] = &[];

/// The switches a browser starts with: [`RENDER_SWITCHES`], and for MP4
/// frames (`frames`) [`DRAW_SWITCHES`] too. Only frames get those: on a
/// machine loaded far past its cores (load 98 on 8) they held a page's
/// settle past [`STEP_TIMEOUT`], which still exports need not risk.
fn render_switches(
    frames: bool,
) -> impl Iterator<Item = &'static (&'static str, Option<&'static str>)> {
    let draw: &[_] = if frames { DRAW_SWITCHES } else { &[] };
    RENDER_SWITCHES.iter().chain(draw)
}

/// Why a launch failed: only a timeout is worth one more try.
enum LaunchError {
    Timeout(RenderError),
    Other(RenderError),
}

/// Smallest and largest slide edge we trust from measurement.
const SLIDE_MIN_PX: u32 = 320;
const SLIDE_MAX_PX: u32 = 7_680;
/// Whole frame capture must finish within 5 minutes (original limit).
pub const FRAME_CAPTURE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Longest wait of a still export for the project files a page asked for
/// after one script ([`Session::arrive`]): as long as `script::settle` waits
/// for images. A film waits for [`Session::film_files_timeout`].
const FILES_TIMEOUT: Duration = Duration::from_secs(5);
/// The first wait of [`Session::all_asked`] for an answer: far longer than
/// one takes (some 2 ms), short beside [`FILES_TIMEOUT`].
const FIRST_ASK: Duration = Duration::from_secs(1);
/// What a wait for late content is called in errors.
const LATE_STEP: &str = "waiting for the rest of the page";
/// What a wait for files is called in errors.
const FILES_STEP: &str = "waiting for the page's files";
/// Longest wait in one export for files it already waited for, all its
/// scripts, slides, frames and tabs together; the export then fails
/// ([`Session::charge`]). A film with a picture of its own in each frame
/// waits as long as those take, within [`FRAME_CAPTURE_TIMEOUT`]; a page that
/// asks for one file under a new query in every frame does not.
const FILES_BUDGET: Duration = Duration::from_secs(60);
/// Longest wait of a still export for what its page adds late (timers, what
/// scrolling brings; [`Session::settle_page`]), all rounds together. Long
/// enough for a chain of timers and a pass through the tallest page an image
/// holds (some 75 stops of 40 ms). At most half a [`Session::step`].
const LATE_BUDGET: Duration = Duration::from_secs(10);
/// How many times a page is asked again whether it is whole: a picture that
/// came late may bring more with its `load` event.
const LATE_ROUNDS: usize = 3;
/// What the page may take past its budget to answer, before it counts as
/// still adding content.
const LATE_GRACE: Duration = Duration::from_secs(2);
/// Longest wait for late content with everything it needs: [`LATE_BUDGET`],
/// and measuring the page again, which takes 5 s each time for a font or an
/// image that never comes. Past it the page counts as lost
/// ([`CdpRenderer::still`]).
const LATE_LIMIT: Duration = Duration::from_secs(30);
/// Longest time from the start of that wait to the end of an export that
/// had to start again: the wait, one step that hung ([`COMMAND_TIMEOUT`]),
/// and a second go.
const RESCUE_LIMIT: Duration = Duration::from_secs(90);
/// How many times a page is measured again because files came in meanwhile.
const SETTLE_ROUNDS: usize = 3;

/// How long a closed browser gets to exit before it is killed.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
/// Most frames one capture writes (one hour at 30 fps).
pub const MAX_FRAMES: u64 = 108_000;
/// Most tabs one MP4 or deck capture uses: each is a renderer process
/// holding a full-size page (four at 1080p: Chrome's peak RSS 1.25 GB
/// instead of 0.89 GB with one, Dec 2026).
const MAX_FRAME_TABS: usize = 4;
/// A tab of its own only pays off for this many frames (opening and
/// settling one takes about as long as capturing them).
const FRAMES_PER_TAB: u32 = 30;
/// A tab of its own only pays off for this many slides: a slide takes about
/// 85 ms to show and capture at 1080p, a tab about as long as two to four to
/// open and settle (#524, release, 8 cores: 4 slides 653 → 595 ms in two
/// tabs, 10 slides 1209 → 941 ms in two, 40 slides 4215 → 1997 ms in four).
/// A deck of up to seven slides stays in one tab.
const SLIDES_PER_TAB: u32 = 4;
/// Deck PDF page width (spec 4.2: 13.333 × 7.5 in).
const DECK_PAGE_WIDTH_IN: f64 = 13.333;
const CSS_PX_PER_IN: f64 = 96.0;

/// Finds a Chromium-family browser: `OD_CHROME_PATH`, standard locations,
/// then `PATH`.
///
/// # Errors
/// [`RenderError::Unavailable`] with a message naming what to install or set.
pub fn find_chrome() -> RenderResult<PathBuf> {
    if let Some(path) = std::env::var_os(CHROME_PATH_ENV).filter(|v| !v.is_empty()) {
        let path = PathBuf::from(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(RenderError::Unavailable(format!(
                "{CHROME_PATH_ENV} points to {}, which does not exist",
                path.display()
            )))
        };
    }
    candidates()
        .into_iter()
        .find(|p| p.is_file())
        .or_else(find_on_path)
        .ok_or_else(|| {
            RenderError::Unavailable(format!(
                "this export needs Chrome, Edge or Chromium; install one or set {CHROME_PATH_ENV}"
            ))
        })
}

fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(target_os = "macos") {
        let apps = [
            "Google Chrome.app/Contents/MacOS/Google Chrome",
            "Chromium.app/Contents/MacOS/Chromium",
            "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
        ];
        for app in apps {
            out.push(Path::new("/Applications").join(app));
            if let Some(home) = std::env::var_os("HOME") {
                out.push(Path::new(&home).join("Applications").join(app));
            }
        }
    } else if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
            if let Some(base) = std::env::var_os(var) {
                let base = PathBuf::from(base);
                out.push(base.join(r"Google\Chrome\Application\chrome.exe"));
                out.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
                out.push(base.join(r"Chromium\Application\chrome.exe"));
            }
        }
    } else {
        for p in [
            "/usr/bin/google-chrome",
            "/usr/bin/google-chrome-stable",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/usr/bin/microsoft-edge",
            "/snap/bin/chromium",
        ] {
            out.push(PathBuf::from(p));
        }
    }
    out
}

fn find_on_path() -> Option<PathBuf> {
    let names = [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
        "chrome",
        "msedge",
    ];
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        names.iter().find_map(|n| {
            let candidate = dir.join(if cfg!(windows) {
                format!("{n}.exe")
            } else {
                (*n).to_owned()
            });
            candidate.is_file().then_some(candidate)
        })
    })
}

/// Chrome-backed renderer. Cheap to construct; the browser is found per
/// operation and started by the first, then kept running for the next
/// ones until a minute passes without any ([`Self::close_browsers`] ends it
/// sooner). Clones share the browser.
#[derive(Debug, Clone, Default)]
pub struct CdpRenderer {
    /// Fixed executable; `None` runs [`find_chrome`] on each call.
    executable: Option<PathBuf>,
    /// Launch with `--no-sandbox` ([`NO_SANDBOX_ENV`]).
    no_sandbox: bool,
    /// Replaces [`STEP_TIMEOUT`] ([`STEP_TIMEOUT_ENV`], [`Self::with_step_timeout`]).
    step_timeout: Option<Duration>,
    /// Replaces [`LAUNCH_TIMEOUT`] for a child launch ([`Self::with_launch_timeout`]).
    launch_timeout: Option<Duration>,
    /// Replaces [`frame_tabs`] for MP4 frames and [`slide_tabs`] for deck
    /// slides and layouts ([`Self::with_frame_tabs`]).
    frame_tabs: Option<usize>,
    /// Replaces [`warm::IDLE_TIMEOUT`] ([`Self::with_idle_timeout`]).
    idle_timeout: Option<Duration>,
    /// Replaces [`FILES_BUDGET`] ([`Self::with_files_budget`]).
    files_budget: Option<Duration>,
    /// The browsers kept running, shared by clones.
    pool: Arc<warm::Pool>,
}

impl CdpRenderer {
    /// Finds Chrome on each call; [`NO_SANDBOX_ENV`] is read here.
    #[must_use]
    pub fn new() -> Self {
        Self {
            executable: None,
            no_sandbox: no_sandbox_from_env(),
            step_timeout: step_timeout_from_env(),
            launch_timeout: None,
            frame_tabs: None,
            idle_timeout: None,
            files_budget: None,
            pool: Arc::default(),
        }
    }

    /// A fixed browser executable; [`NO_SANDBOX_ENV`] is read here.
    #[must_use]
    pub fn with_executable(path: impl Into<PathBuf>) -> Self {
        Self {
            executable: Some(path.into()),
            no_sandbox: no_sandbox_from_env(),
            step_timeout: step_timeout_from_env(),
            launch_timeout: None,
            frame_tabs: None,
            idle_timeout: None,
            files_budget: None,
            pool: Arc::default(),
        }
    }

    /// Launches without Chrome's own sandbox, as [`NO_SANDBOX_ENV`] does.
    /// For tests and embedders that already sandbox the process; product
    /// code never calls it (see [`NO_SANDBOX_ENV`] for the risk).
    #[must_use]
    pub fn without_chrome_sandbox(mut self) -> Self {
        self.no_sandbox = true;
        self
    }

    /// Bounds each step after the page opened by `limit` instead of
    /// [`STEP_TIMEOUT`]. For tests.
    #[must_use]
    pub fn with_step_timeout(mut self, limit: Duration) -> Self {
        self.step_timeout = Some(limit);
        self
    }

    /// Waits `limit` instead of [`LAUNCH_TIMEOUT`] for a browser started
    /// as our child to open DevTools, on each of the [`LAUNCH_ATTEMPTS`].
    /// For tests of a browser that never starts; the product keeps 30 s.
    #[must_use]
    pub fn with_launch_timeout(mut self, limit: Duration) -> Self {
        self.launch_timeout = Some(limit);
        self
    }

    /// Waits at most `budget` in one export for files it already waited for,
    /// instead of [`FILES_BUDGET`]. For tests.
    #[must_use]
    pub fn with_files_budget(mut self, budget: Duration) -> Self {
        self.files_budget = Some(budget);
        self
    }

    /// Captures MP4 frames, and a deck's slides and layouts, in `tabs` tabs
    /// (at least one, at most one per frame or slide) instead of the number
    /// [`frame_tabs`] or [`slide_tabs`] picks. For tests: one tab is the
    /// sequential capture the parallel one must match.
    #[must_use]
    pub fn with_frame_tabs(mut self, tabs: usize) -> Self {
        self.frame_tabs = Some(tabs);
        self
    }

    /// How many tabs capture `count` frames or slides: what
    /// [`Self::with_frame_tabs`] asked for, else what `pick` gives for this
    /// machine's cores; at least one, never more than `count`.
    fn tabs_for(&self, count: u32, pick: fn(u32, usize) -> usize) -> usize {
        self.frame_tabs.map_or_else(
            || {
                pick(
                    count,
                    std::thread::available_parallelism().map_or(1, usize::from),
                )
            },
            |n| n.clamp(1, usize::try_from(count.max(1)).unwrap_or(usize::MAX)),
        )
    }

    /// Lets a browser no operation uses run `limit` instead of a minute
    /// before it quits. For tests.
    #[must_use]
    pub fn with_idle_timeout(mut self, limit: Duration) -> Self {
        self.idle_timeout = Some(limit);
        self
    }

    /// Ends the browsers this renderer (and its clones) keeps running, each
    /// asked to quit and killed after 10 s: the daemon shuts down. An
    /// operation after it starts a new one.
    pub async fn close_browsers(&self) {
        self.pool.close_all().await;
    }

    /// The pids of the browsers kept running that are our children. For tests.
    #[doc(hidden)]
    #[must_use]
    pub fn browser_pids(&self) -> Vec<u32> {
        self.pool.pids()
    }

    /// The URLs of every page target of the browsers kept running, and how
    /// many browser contexts of their own they hold. For tests.
    #[doc(hidden)]
    pub async fn open_tabs(&self) -> (Vec<String>, usize) {
        self.pool.open_tabs().await
    }

    fn executable(&self) -> RenderResult<PathBuf> {
        match &self.executable {
            Some(p) => Ok(p.clone()),
            None => find_chrome(),
        }
    }

    async fn open(&self, target: &RenderTarget) -> RenderResult<Session> {
        self.open_for(target, Purpose::Still).await
    }

    /// Runs `export`, a still export of `target`, on its page; it gives the
    /// session back with its answer.
    ///
    /// Waiting for late content ([`Session::settle_page`]) keeps the page
    /// open for longer, and whatever it does by itself meanwhile may lose it:
    /// it goes to `about:blank`, closes, or runs a script without an end. A
    /// page that exports without the wait must export with it. So a failure
    /// after the wait began, whatever it is, does not end the export: the
    /// page is loaded once more and exported at once ([`Purpose::Plain`]),
    /// which says that content may be missing. So is a page that was gone
    /// before the wait began ([`Session::step`]), or before it had loaded: on
    /// a busy computer the same timer comes first. Its timers are held the second time
    /// ([`script::plain_timers`]), or they would take it away again: those that
    /// had run before the wait run once more, or what they show is missing. If
    /// it is lost all the same, it is loaded a last time with fewer. All
    /// together take at most [`RESCUE_LIMIT`] from the start of the wait. A
    /// browser that quit fails the export as ever.
    async fn still<T, F>(
        &self,
        target: &RenderTarget,
        export: impl Fn(Session) -> F,
    ) -> RenderResult<T>
    where
        F: Future<Output = (Session, RenderResult<T>)>,
    {
        let s = self.open(target).await?;
        let (s, mut result) = match s.has_loaded_its_page().await {
            Ok(()) => export(s).await,
            Err(e) => (s, Err(e)),
        };
        if result.is_ok() && !s.is_on_its_page().await {
            s.lost_since.get_or_init(std::time::Instant::now);
            result = Err(RenderError::Failed(
                "the page went away while it was exported; try again".to_owned(),
            ));
        }
        let since = s.waiting_since.get().or(s.lost_since.get()).copied();
        let is_gone = s.lease.warm().gone.load(Ordering::Acquire);
        let ran = s.ran.load(Ordering::Relaxed);
        s.close().await;
        let (Err(error), Some(since), false) = (&result, since, is_gone) else {
            return result;
        };
        tracing::warn!(%error, "a page was lost while its export waited; exporting it without a wait");
        let export = &export;
        let again = |ran| async move {
            let s = self.open_for(target, Purpose::Plain { ran }).await?;
            let (s, mut result) = match s.has_loaded_its_page().await {
                Ok(()) => export(s).await,
                Err(e) => (s, Err(e)),
            };
            if result.is_ok() && !s.is_on_its_page().await {
                result = Err(RenderError::Failed("the page went away again".to_owned()));
            }
            s.close().await;
            result
        };
        let left = RESCUE_LIMIT.saturating_sub(since.elapsed());
        let again = async {
            match again(ran).await {
                Err(error) if ran > script::PLAIN_MOST => {
                    tracing::warn!(%error, ran, "the page was lost again; holding more of its timers");
                    again(0).await
                }
                exported => exported,
            }
        };
        match tokio::time::timeout(left, again).await {
            Ok(Ok(exported)) => Ok(exported),
            // The first failure says more than that the second go failed too.
            _ => result,
        }
    }

    /// [`Self::open`], for MP4 frames with [`DRAW_SWITCHES`].
    /// Waiting for another operation's browser to start does not count
    /// against [`OPEN_TIMEOUT`] the first time; starting one and opening the
    /// page do, and so does every wait of the retry. A browser kept running
    /// that fails to open the page is let go of, and the open tried once
    /// more on a new one, within what is left, only when the failure is the
    /// browser's: it quit, gave no context within [`CONTEXT_TIMEOUT`], failed
    /// to make the context or the tab, or no longer answers a call of its
    /// own within [`ANSWER_TIMEOUT`] after a page step failed or
    /// [`REUSED_OPEN_TIMEOUT`] ran out. Otherwise the page failed, and the
    /// browser stays for the other exports on it.
    async fn open_for(&self, target: &RenderTarget, purpose: Purpose) -> RenderResult<Session> {
        let frames = purpose == Purpose::Film;
        let exe = self.executable()?;
        // Before any browser: a page that is not there is no browser's failure.
        let allowed = Allowed::of(target)?;
        let launch_timeout = self.launch_timeout.unwrap_or(LAUNCH_TIMEOUT);
        let step_timeout = self.step_timeout.unwrap_or(STEP_TIMEOUT);
        let idle = self.idle_timeout.unwrap_or(warm::IDLE_TIMEOUT);
        let key = warm::Key {
            exe: exe.clone(),
            no_sandbox: self.no_sandbox,
            frames,
        };
        let too_slow = || {
            not_shown(
                &exe,
                &format!("did not show the page within {} s", OPEN_TIMEOUT.as_secs()),
            )
        };
        // Set by the first browser leased: every start and open after it
        // fits in one OPEN_TIMEOUT.
        let mut deadline: Option<std::time::Instant> = None;
        let left = |deadline: Option<std::time::Instant>| {
            deadline.map_or(OPEN_TIMEOUT, |d| {
                d.saturating_duration_since(std::time::Instant::now())
            })
        };
        let mut retried = false;
        loop {
            let budget = left(deadline);
            let (lease, launch_took) = self
                .pool
                .lease(&key, idle, || async {
                    let launching = Session::launch(&exe, self.no_sandbox, frames, launch_timeout);
                    tokio::time::timeout(budget, launching)
                        .await
                        .unwrap_or_else(|_| Err(too_slow()))
                })
                .await?;
            let fresh = launch_took.is_some();
            let now = std::time::Instant::now();
            let deadline =
                *deadline.get_or_insert(now - launch_took.unwrap_or_default() + OPEN_TIMEOUT);
            let limit = open_limit(deadline.saturating_duration_since(now), fresh);
            let retire = lease.retirer();
            let opening = Session::open(
                lease,
                &exe,
                fresh,
                &allowed,
                target,
                (step_timeout, purpose),
            );
            // A film does not wait for the page once a file it needs is lost.
            let opened = tokio::select! {
                biased;
                e = allowed.film_loss(), if frames => return Err(e),
                opened = tokio::time::timeout(limit, opening) => opened,
            };
            // Only a browser that says it failed or stops answering is let go
            // of: another export may be using it, and a page holding up its
            // own tab (a script that never ends) is that page's failure.
            let (error, browser_failed) = match opened {
                Ok(Ok(mut session)) => {
                    session.waits = Mutex::new(Waits {
                        files: HashSet::new(),
                        left: self.files_budget.unwrap_or(FILES_BUDGET),
                    });
                    return Ok(session);
                }
                Ok(Err((e, _, _))) if fresh => return Err(e),
                Err(_) if fresh => return Err(too_slow()),
                Ok(Err((e, lease, blame))) => {
                    drop(lease);
                    let failed = blame == Blame::Browser || !retire.answers(ANSWER_TIMEOUT).await;
                    (e, failed)
                }
                Err(_) => {
                    let answers = retire.answers(ANSWER_TIMEOUT).await;
                    let e = if answers {
                        RenderError::Failed(format!(
                            "the page did not finish loading within {} s; try again, and if it fails again, a script on the page may be holding it up",
                            limit.as_secs_f64().ceil()
                        ))
                    } else if retire.gone() {
                        RenderError::Failed(
                            "the browser quit while opening the page; try again".to_owned(),
                        )
                    } else {
                        RenderError::Failed(format!(
                            "the browser did not open the page within {} s; try again",
                            OPEN_TIMEOUT.as_secs()
                        ))
                    };
                    (e, !answers)
                }
            };
            if !browser_failed || retried {
                return Err(error);
            }
            retire.discard();
            retried = true;
        }
    }
}

/// How long opening the page may take, `left` of [`OPEN_TIMEOUT`]: on a
/// browser kept running at most [`REUSED_OPEN_TIMEOUT`], so one that hangs
/// leaves time to open on a new one. Chromiumoxide stops a hung load at its
/// own 30 s, but not a tab (`new_page`: 120 s) or the viewport
/// ([`STEP_TIMEOUT`]).
fn open_limit(left: Duration, fresh: bool) -> Duration {
    if fresh {
        left
    } else {
        left.min(REUSED_OPEN_TIMEOUT)
    }
}

/// A browser at `exe` that started but `why` (did not show the page):
/// inside another sandbox it cannot start its own, and either hangs or
/// quits. The error says where the way out is.
fn not_shown(exe: &Path, why: &str) -> RenderError {
    RenderError::Unavailable(format!(
        "{} started but {why}. Inside another sandbox \
         (sandbox-exec, a container) Chrome cannot start its own; only there, \
         {NO_SANDBOX_ENV}=1 runs it without (this removes Chrome's isolation of the page)",
        exe.display(),
    ))
}

fn no_sandbox_from_env() -> bool {
    std::env::var(NO_SANDBOX_ENV).as_deref() == Ok("1")
}

fn step_timeout_from_env() -> Option<Duration> {
    std::env::var(STEP_TIMEOUT_ENV)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|ms| *ms > 0)
        .map(Duration::from_millis)
}

/// Whether Chrome at `exe` can start its own sandbox in this process's
/// environment. It cannot inside another sandbox (macOS `sandbox-exec`),
/// where it prints "Failed to initialize sandbox" and never renders. Runs
/// one headless `about:blank` (about a second). Only tests call it, to
/// decide on [`CdpRenderer::without_chrome_sandbox`]; the product never
/// probes and never falls back to running without the sandbox.
#[must_use]
pub fn chrome_sandbox_works(exe: &Path) -> bool {
    use std::io::Read;
    // A Profile, not a bare temp dir: Chrome's helpers outlive it briefly
    // and would write the folder back after it was removed.
    let Ok(profile) = Profile::new() else {
        return false;
    };
    let Ok(tmp) = profile.tmp() else {
        return false;
    };
    let mut cmd = std::process::Command::new(exe);
    if let Some(tmp) = tmp {
        cmd.env("TMPDIR", tmp);
    }
    let Ok(mut child) = cmd
        .args([
            "--headless=new",
            "--no-first-run",
            "--disable-gpu",
            "--dump-dom",
            "about:blank",
        ])
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
    else {
        return false;
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let exited = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let mut err = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut err);
    }
    exited && !err.contains("Failed to initialize sandbox")
}

fn failed(context: &str) -> impl Fn(chromiumoxide::error::CdpError) -> RenderError + '_ {
    move |e| RenderError::Failed(format!("{context}: {e}"))
}

/// What a page is loaded for: whether a file that does not come in time is
/// left out or fails the export ([`Session::arrive`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Export {
    /// An image, a PDF or slides.
    Still,
    /// MP4 frames.
    Film,
}

/// What a [`Session`] is opened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    /// An image, a PDF or slides, waiting for what the page adds late.
    Still,
    /// The same without that wait, once it lost the page
    /// ([`CdpRenderer::still`]).
    Plain {
        /// How far its timers may run ([`script::plain_timers`]).
        ran: u64,
    },
    /// MP4 frames.
    Film,
}

/// The waits of one export for its project's files.
struct Waits {
    /// Every file waited for, as a URL without query.
    files: HashSet<String>,
    /// What is left of [`FILES_BUDGET`].
    left: Duration,
}

/// One page of a browser kept running ([`warm`]), in a browser context of
/// the operation's own, closed with every tab of it on [`Session::close`].
struct Session {
    /// Bound of each [`Session::step`].
    step_timeout: Duration,
    purpose: Purpose,
    /// Since when it waits for late content; empty before.
    waiting_since: OnceLock<std::time::Instant>,
    /// Since when a page of it is lost: Chrome refused a [`Session::step`],
    /// as the page had gone elsewhere under it, or it did not load at all
    /// ([`Session::has_loaded_its_page`]).
    lost_since: OnceLock<std::time::Instant>,
    /// Which timers the page had run before the wait for late content
    /// ([`script::ran`]), as far as it was there; 0 before.
    ran: AtomicU64,
    tab: Tab,
    /// What every tab of it may load.
    allowed: Allowed,
    /// What its tabs waited for, together.
    waits: Mutex<Waits>,
    width: u32,
    height: u32,
    /// The browser and the context the tabs are in; dropped last, after the
    /// gate, it disposes of the context.
    lease: warm::Lease,
}

/// A tab of a [`Session`]'s browser on its page, the first one or one more
/// ([`Session::open_tab`]): MP4 frames are captured in several at once.
/// It goes with the session's browser context on [`Session::close`];
/// dropping it stops its request gate.
struct Tab {
    page: Page,
    /// Answers paused requests; `None` until the page is about to load.
    gate: Option<Gate>,
    /// `None` until the page is about to load.
    watch: Option<Watch>,
}

/// What goes on in a tab from before its page loads ([`Session::watch`]).
enum Watch {
    /// Closes the page's dialogs.
    #[allow(dead_code)] // held for its `Drop`
    Still(Dialogs),
    Film(FilmClock),
}

/// How a start through LaunchServices went ([`Session::launch_detached`]).
#[cfg(target_os = "macos")]
enum Detached {
    Started(Box<Launched>),
    /// Not tried: the browser is no bundle LaunchServices can open now.
    Skipped,
    /// Tried and failed, which took up to [`LAUNCH_SERVICES_TIMEOUT`];
    /// with why, when known (the browser's own last line included).
    Failed(Option<RenderError>),
}

/// A browser just started and connected to.
struct Launched {
    browser: Browser,
    handler: chromiumoxide::Handler,
    profile: Profile,
    detached: bool,
}

/// Prefix of browser profile folders in the temp dir.
const PROFILE_PREFIX: &str = "od-chrome-";
/// A profile folder without a browser lock this old is left over.
#[cfg(unix)]
const STALE_PROFILE: Duration = Duration::from_secs(60 * 60);
/// Marks a profile a start through LaunchServices is under way on, from
/// before `open` until the browser is connected to; it holds the pid of
/// the process starting it. A mark left ([`Profile::abandon`], a cancelled
/// render, a process that quit or was killed meanwhile) means whatever
/// runs on the profile is a browser started for nobody: LaunchServices may
/// start it well after `open` is gone. [`sweep_stale_profiles`] ends it.
#[cfg(unix)]
const OPENING: &str = "od-opening";
/// Marks the profile of a browser kept running between renders
/// ([`warm`]); it holds the pid of the process that keeps it. Once that
/// process is gone (killed outright, so it could not end its browser),
/// [`sweep_stale_profiles`] ends what runs on the profile and removes it.
#[cfg(unix)]
const WARM: &str = "od-warm";
/// The mark #235 left on a profile given up on, without a pid: read as an
/// [`OPENING`] mark whose process is gone.
#[cfg(unix)]
const ABANDONED: &str = "od-abandoned";
/// How long a profile given up on is watched for a browser starting late,
/// and how old its [`OPENING`] mark is before any sweep ends what runs on
/// it and removes it. LaunchServices may still start a browser well after
/// `open` was killed (a Gatekeeper check of a large bundle on a slow Mac).
#[cfg(unix)]
const ABANDONED_WATCH: Duration = Duration::from_secs(120);
/// How often an abandoned profile is checked during [`ABANDONED_WATCH`].
#[cfg(target_os = "macos")]
const ABANDONED_POLL: Duration = Duration::from_secs(1);

/// A throwaway browser profile. Removed only once no process started with
/// it is left: a Chrome helper still exiting would write it back (the
/// browser is killed on drop, not waited for).
struct Profile {
    dir: Option<tempfile::TempDir>,
    /// Marked [`OPENING`]: dropped so, the start was given up on midway.
    #[cfg(target_os = "macos")]
    opening: bool,
}

impl Profile {
    fn new() -> std::io::Result<Self> {
        sweep_stale_profiles(&std::env::temp_dir());
        let dir = tempfile::Builder::new().prefix(PROFILE_PREFIX).tempdir()?;
        Ok(Self {
            dir: Some(dir),
            #[cfg(target_os = "macos")]
            opening: false,
        })
    }

    fn path(&self) -> &Path {
        self.dir
            .as_ref()
            .map_or(Path::new(""), tempfile::TempDir::path)
    }

    /// Chrome's `TMPDIR` on Linux, inside the profile: there Chrome puts
    /// its singleton socket folder (`com.google.Chrome.*`) and shared-memory
    /// files in the temp dir and leaves them when killed; this way they go
    /// with the profile. macOS leaves nothing there, and its temp path is
    /// long enough that a deeper socket could pass the 104-byte limit.
    fn tmp(&self) -> std::io::Result<Option<PathBuf>> {
        if !cfg!(target_os = "linux") {
            return Ok(None);
        }
        let tmp = self.path().join("tmp");
        std::fs::create_dir_all(&tmp)?;
        Ok(Some(tmp))
    }

    /// Marks the profile [`WARM`] with our pid: its browser is kept running
    /// by this process. Not marked, it is only swept once nothing runs on it.
    fn mark_warm(&self) {
        #[cfg(unix)]
        if let Err(e) = std::fs::write(self.path().join(WARM), std::process::id().to_string()) {
            tracing::warn!(error = %e, "cannot mark the browser profile; if this process is killed, its browser keeps running");
        }
    }

    /// Marks the profile [`OPENING`], before `open` runs: from here on it
    /// is given up on unless [`Self::opened`] clears the mark, whether this
    /// drops, the render is cancelled or the process ends.
    #[cfg(target_os = "macos")]
    fn mark_opening(&mut self) -> std::io::Result<()> {
        std::fs::write(self.path().join(OPENING), std::process::id().to_string())?;
        self.opening = true;
        Ok(())
    }

    /// Clears the [`OPENING`] mark: the browser on the profile is ours.
    #[cfg(target_os = "macos")]
    fn opened(&mut self) -> std::io::Result<()> {
        std::fs::remove_file(self.path().join(OPENING))?;
        self.opening = false;
        Ok(())
    }

    /// Ends a profile LaunchServices failed to start a browser on, now
    /// (blocks up to 3 s, as dropping does) and for [`ABANDONED_WATCH`]
    /// after ([`watch_abandoned`]). The folder stays with its [`OPENING`]
    /// mark: removed, it would come back unmarked with a browser starting
    /// late; the first sweep after the watch removes it.
    #[cfg(target_os = "macos")]
    fn abandon(mut self) {
        let Some(dir) = self.dir.take() else {
            return;
        };
        let path = dir.keep();
        end_profile_users(&path);
        watch_abandoned(path);
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let Some(dir) = self.dir.take() else {
            return;
        };
        // A start through LaunchServices dropped midway (a render cancelled
        // while it waits for `open`): kept and watched as if abandoned, from
        // another thread, as this may run on the async runtime.
        #[cfg(target_os = "macos")]
        if self.opening {
            watch_abandoned(dir.keep());
            return;
        }
        end_profile_users(dir.path());
        let path = dir.path().to_path_buf();
        if dir.close().is_err() || path.exists() {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Kills whatever runs on the abandoned profile at `path` every
/// [`ABANDONED_POLL`] for [`ABANDONED_WATCH`], on a thread of its own: a
/// browser LaunchServices starts late. Past that, or once this process is
/// gone, the next sweep (in any process) does it. The first check waits a
/// poll: the child launch that follows a failed start runs meanwhile, and a
/// `ps` beside it slowed it enough to lose what a browser exiting at once
/// printed (chromiumoxide reads its stderr in a race with its exit).
#[cfg(target_os = "macos")]
fn watch_abandoned(path: PathBuf) {
    let watched = path.clone();
    let watch = std::thread::Builder::new()
        .name("od-abandoned-profile".to_owned())
        .spawn(move || {
            let until = std::time::Instant::now() + ABANDONED_WATCH;
            while std::time::Instant::now() < until {
                std::thread::sleep(ABANDONED_POLL);
                end_profile_users(&watched);
            }
        });
    if let Err(e) = watch {
        tracing::warn!(error = %e, "cannot watch an abandoned browser profile; the next render ends what starts on it");
        end_profile_users(&path);
    }
}

/// The [`OPENING`] mark on the profile `dir` (or #235's [`ABANDONED`]),
/// `None` when it has none.
#[cfg(unix)]
struct OpeningMark {
    /// The process that marked it still runs: its start may be under way.
    writer_runs: bool,
    age: Duration,
}

#[cfg(unix)]
impl OpeningMark {
    fn of(dir: &Path) -> Option<Self> {
        let (mark, writer) = match std::fs::read_to_string(dir.join(OPENING)) {
            Ok(pid) => (dir.join(OPENING), pid.trim().parse::<i32>().ok()),
            Err(_) if dir.join(OPENING).exists() => (dir.join(OPENING), None),
            Err(_) if dir.join(ABANDONED).exists() => (dir.join(ABANDONED), None),
            Err(_) => return None,
        };
        let writer_runs = writer.filter(|pid| *pid > 0).is_some_and(|pid| {
            !matches!(
                nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None),
                Err(nix::errno::Errno::ESRCH)
            )
        });
        let age = std::fs::metadata(&mark)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| m.elapsed().ok())
            .unwrap_or(Duration::ZERO);
        Some(Self { writer_runs, age })
    }

    /// Its start was given up on: what runs on the profile is left over.
    fn given_up(&self) -> bool {
        !self.writer_runs || self.age > ABANDONED_WATCH
    }

    /// Old enough that no browser starts on the profile any more.
    fn expired(&self) -> bool {
        self.age > ABANDONED_WATCH
    }
}

/// Whether the process that keeps the browser on the profile `dir` running
/// ([`WARM`]) still runs; `None` for a profile without the mark. A mark
/// without a pid counts as its process gone.
#[cfg(unix)]
fn warm_keeper_runs(dir: &Path) -> Option<bool> {
    let mark = dir.join(WARM);
    let pid = match std::fs::read_to_string(&mark) {
        Ok(pid) => pid.trim().parse::<i32>().ok(),
        Err(_) if mark.exists() => None,
        Err(_) => return None,
    };
    Some(pid.filter(|pid| *pid > 0).is_some_and(|pid| {
        !matches!(
            nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None),
            Err(nix::errno::Errno::ESRCH)
        )
    }))
}

/// Pids of the processes started with `--user-data-dir=<dir>` (Chrome and
/// every helper it spawns); none when `ps` cannot run.
#[cfg(unix)]
fn profile_users(dir: &Path) -> Vec<i32> {
    profile_users_checked(dir).unwrap_or_default()
}

/// [`profile_users`], `None` when `ps` cannot run (it is setuid root on
/// macOS and fails inside `sandbox-exec`).
#[cfg(unix)]
fn profile_users_checked(dir: &Path) -> Option<Vec<i32>> {
    let flag = format!("--user-data-dir={}", dir.display());
    let out = std::process::Command::new("ps")
        .args(["-A", "-ww", "-o", "pid=,args="])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.contains(&flag))
            .filter_map(|l| l.split_whitespace().next()?.parse().ok())
            .collect(),
    )
}

/// Kills what still runs with `dir` as its profile and waits (≤ 3 s) for
/// it to be gone.
#[cfg(unix)]
fn end_profile_users(dir: &Path) {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    for _ in 0..60 {
        let users = profile_users(dir);
        if users.is_empty() {
            return;
        }
        for pid in users {
            let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(not(unix))]
fn end_profile_users(_dir: &Path) {}

/// Removes profile folders a render killed with its process left in `tmp`:
/// no process uses them and their lock names a dead browser, or they have
/// no lock and are older than [`STALE_PROFILE`]. On one marked
/// [`OPENING`] whose start was given up on ([`OpeningMark::given_up`]) it
/// ends whatever runs, a browser that started late; the folder goes once
/// the mark is older than [`ABANDONED_WATCH`].
#[cfg(unix)]
fn sweep_stale_profiles(tmp: &Path) {
    let Ok(entries) = std::fs::read_dir(tmp) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let dir = entry.path();
        let is_profile = entry
            .file_name()
            .to_string_lossy()
            .starts_with(PROFILE_PREFIX)
            && entry.file_type().is_ok_and(|t| t.is_dir());
        if !is_profile {
            continue;
        }
        if let Some(runs) = warm_keeper_runs(&dir) {
            if !runs {
                end_profile_users(&dir);
                let _ = std::fs::remove_dir_all(&dir);
            }
            continue;
        }
        if let Some(mark) = OpeningMark::of(&dir) {
            if mark.given_up() {
                end_profile_users(&dir);
            }
            if mark.expired() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            continue;
        }
        if !profile_users(&dir).is_empty() {
            continue;
        }
        // `SingletonLock` → `<host>-<pid>` of the browser using it.
        let stale = match std::fs::read_link(dir.join("SingletonLock")) {
            Ok(target) => target
                .to_string_lossy()
                .rsplit('-')
                .next()
                .and_then(|p| p.parse::<i32>().ok())
                .is_some_and(|pid| {
                    nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_err()
                }),
            Err(_) => entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age > STALE_PROFILE),
        };
        if stale {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(not(unix))]
fn sweep_stale_profiles(_tmp: &Path) {}

/// The child's error, with why LaunchServices failed first when the child's
/// says nothing more: chromiumoxide 0.9 can lose a child's stderr when the
/// child exits at once, and LaunchServices' error carries the browser's own
/// last line (`od-stderr.log`).
fn with_detached_reason(child: RenderError, detached: Option<RenderError>) -> RenderError {
    match (child, detached) {
        (RenderError::Unavailable(m), Some(first)) => {
            RenderError::Unavailable(format!("{m}; through LaunchServices first: {first}"))
        }
        (child, _) => child,
    }
}

/// Whether a failed start through LaunchServices that took `took` counts
/// as one of the [`LAUNCH_ATTEMPTS`]: when what it left of [`OPEN_TIMEOUT`]
/// cannot hold all of them and [`PAGE_MARGIN`]. `open` failing at once
/// leaves the child launch both.
#[cfg(target_os = "macos")]
fn spent_a_launch(took: Duration) -> bool {
    took + LAUNCH_TIMEOUT * LAUNCH_ATTEMPTS + PAGE_MARGIN > OPEN_TIMEOUT
}

/// Where opening a page failed ([`Session::open`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Blame {
    /// The browser's own calls: the context or the tab.
    Browser,
    /// A step on the page's tab (viewport, gate, load): the page's, unless
    /// the browser no longer answers ([`warm::Retirer::answers`]).
    Page,
}

impl Session {
    /// Opens `target` in a tab of a context of its own of the browser
    /// `lease` holds, `fresh` when it was started for this. A failure comes
    /// with the lease and where it happened, for the caller to judge the
    /// browser.
    async fn open(
        mut lease: warm::Lease,
        exe: &Path,
        fresh: bool,
        allowed: &Allowed,
        target: &RenderTarget,
        (step_timeout, purpose): (Duration, Purpose),
    ) -> Result<Self, (RenderError, warm::Lease, Blame)> {
        // Chrome that cannot start its sandbox quits here (#231); one kept
        // running that quit since is the caller's to start again.
        let quit = |lease: &warm::Lease, e: RenderError| {
            if fresh && lease.warm().gone.load(Ordering::Acquire) {
                not_shown(exe, "quit before it showed the page")
            } else {
                e
            }
        };
        let context = match tokio::time::timeout(CONTEXT_TIMEOUT, lease.context()).await {
            Ok(Ok(id)) => id,
            Ok(Err(e)) => {
                let e = quit(&lease, failed("opening a page")(e));
                return Err((e, lease, Blame::Browser));
            }
            Err(_) => {
                let e = RenderError::Failed(format!(
                    "the browser gave no answer within {} s while opening a page; try again",
                    CONTEXT_TIMEOUT.as_secs()
                ));
                return Err((e, lease, Blame::Browser));
            }
        };
        let params = match blank_tab(context) {
            Ok(params) => params,
            Err(e) => return Err((e, lease, Blame::Page)),
        };
        let page = match lease.warm().browser().new_page(params).await {
            Ok(page) => page,
            Err(e) => {
                let e = quit(&lease, failed("opening a page")(e));
                return Err((e, lease, Blame::Browser));
            }
        };
        let mut session = Self {
            tab: Tab {
                page,
                gate: None,
                watch: None,
            },
            allowed: allowed.clone(),
            waits: Mutex::new(Waits {
                files: HashSet::new(),
                left: FILES_BUDGET,
            }),
            step_timeout,
            purpose,
            waiting_since: OnceLock::new(),
            lost_since: OnceLock::new(),
            ran: AtomicU64::new(0),
            width: target.width.max(1),
            height: target.height.max(1),
            lease,
        };
        let opened = async {
            session.resize(session.width, session.height).await?;
            session.tab.gate = Some(Gate::over(&session.tab.page, allowed.clone()).await?);
            session.tab.watch = Some(session.watch(&session.tab.page).await?);
            session
                .tab
                .page
                .goto(allowed.page.as_str())
                .await
                .map_err(failed("loading the page"))?;
            Ok(())
        }
        .await;
        match opened {
            Ok(()) => Ok(session),
            Err(e) => {
                let e = quit(&session.lease, e);
                session.tab.gate = None;
                let Self { lease, .. } = session;
                Err((e, lease, Blame::Page))
            }
        }
    }

    /// Starts the browser at `exe` on a fresh profile and connects to it:
    /// every render's browser starts here. On macOS a browser in an `.app`
    /// bundle goes through LaunchServices first ([`Self::launch_detached`]);
    /// otherwise, or when that fails, it is spawned as our child by
    /// chromiumoxide, waiting `launch_timeout` ([`LAUNCH_TIMEOUT`]) for each.
    async fn launch(
        exe: &Path,
        no_sandbox: bool,
        frames: bool,
        launch_timeout: Duration,
    ) -> RenderResult<Launched> {
        // A cold first start (Windows scanning a fresh profile) can miss the
        // launch timeout once; a second launch with a new profile is warm.
        let mut attempt = 1;
        // Why LaunchServices failed: chromiumoxide can lose a child's stderr
        // when the child exits at once, so the child's error may not say why.
        #[allow(unused_mut)]
        let mut detached_error: Option<RenderError> = None;
        #[cfg(target_os = "macos")]
        {
            let open = Path::new(launch_services::OPEN);
            let started = std::time::Instant::now();
            match Self::launch_detached(open, LAUNCH_SERVICES_TIMEOUT, exe, no_sandbox, frames)
                .await
            {
                Detached::Started(launched) => return Ok(*launched),
                // It took a launch's time: the child launch left gets all of its own.
                Detached::Failed(why) => {
                    if spent_a_launch(started.elapsed()) {
                        attempt += 1;
                    }
                    detached_error = why;
                }
                Detached::Skipped => {}
            }
        }
        loop {
            match Self::launch_child(exe, no_sandbox, frames, launch_timeout).await {
                Err(LaunchError::Timeout(_)) if attempt < LAUNCH_ATTEMPTS => attempt += 1,
                Err(LaunchError::Timeout(e) | LaunchError::Other(e)) => {
                    return Err(with_detached_reason(e, detached_error));
                }
                Ok(launched) => return Ok(launched),
            }
        }
    }

    /// The start through LaunchServices ([`launch_services`], `open` being
    /// the one at `open`), within `timeout`. Neither skipping it nor its failure fails an
    /// export: the caller starts a child instead. Its cost there is that
    /// macOS may charge the child's doings to us (App Management).
    #[cfg(target_os = "macos")]
    async fn launch_detached(
        open: &Path,
        timeout: Duration,
        exe: &Path,
        no_sandbox: bool,
        frames: bool,
    ) -> Detached {
        let Some(app) = launch_services::app_bundle(exe) else {
            return Detached::Skipped;
        };
        if launch_services::awaits_approval(&app) {
            tracing::warn!(
                app = %app.display(),
                "the browser is quarantined and its first launch was never approved (opened from Finder), so LaunchServices would wait for that; it starts as our child instead"
            );
            return Detached::Skipped;
        }
        let Ok(mut profile) = Profile::new() else {
            return Detached::Skipped;
        };
        let Ok(tmp) = profile.tmp() else {
            return Detached::Skipped;
        };
        // Before `open`: a browser it starts for nobody (this future dropped,
        // the process gone) is found by the mark and ended.
        if let Err(e) = profile.mark_opening() {
            tracing::warn!(error = %e, "cannot mark the browser profile, so the browser starts as our child, not through LaunchServices");
            return Detached::Skipped;
        }
        match launch_services::launch(
            open,
            &app,
            exe,
            profile.path(),
            tmp.as_deref(),
            no_sandbox,
            frames,
            timeout,
            REQUEST_TIMEOUT,
        )
        .await
        {
            Ok(Some((browser, handler))) => {
                if let Err(e) = profile.opened() {
                    // Left marked, a sweep would end it in the middle of a render.
                    tracing::warn!(error = %e, "cannot clear the browser profile's mark; the browser starts as our child instead");
                    drop((browser, handler));
                    let _ = tokio::task::spawn_blocking(move || profile.abandon()).await;
                    return Detached::Failed(None);
                }
                Detached::Started(Box::new(Launched {
                    browser,
                    handler,
                    profile,
                    detached: true,
                }))
            }
            Ok(None) => {
                // Nothing was opened; a mark left only keeps the folder a while.
                let _ = profile.opened();
                tracing::warn!(
                    app = %app.display(),
                    "`ps` cannot run (inside another sandbox?), so the browser starts as our child, not through LaunchServices"
                );
                Detached::Skipped
            }
            Err(LaunchError::Timeout(e) | LaunchError::Other(e)) => {
                tracing::warn!(
                    app = %app.display(),
                    error = %e,
                    "starting the browser through LaunchServices failed; it starts as our child instead"
                );
                // Ends what LaunchServices started, or starts late (waits up to 3 s).
                let _ = tokio::task::spawn_blocking(move || profile.abandon()).await;
                Detached::Failed(Some(e))
            }
        }
    }

    /// The browser at `exe` spawned as our child by chromiumoxide, given
    /// `launch_timeout` to open DevTools.
    async fn launch_child(
        exe: &Path,
        no_sandbox: bool,
        frames: bool,
        launch_timeout: Duration,
    ) -> Result<Launched, LaunchError> {
        let profile = Profile::new()
            .map_err(|e| RenderError::Failed(format!("creating a browser profile: {e}")))
            .map_err(LaunchError::Other)?;
        let tmp = profile
            .tmp()
            .map_err(|e| RenderError::Failed(format!("creating a browser profile: {e}")))
            .map_err(LaunchError::Other)?;
        let mut config = BrowserConfig::builder();
        if no_sandbox {
            config = config.no_sandbox();
        }
        if let Some(tmp) = tmp {
            config = config.env("TMPDIR", tmp.to_string_lossy());
        }
        for (key, value) in render_switches(frames) {
            config = match value {
                Some(value) => config.arg((*key, *value)),
                None => config.arg(*key),
            };
        }
        let config = config
            .chrome_executable(exe)
            .new_headless_mode()
            .user_data_dir(profile.path())
            .viewport(None)
            .launch_timeout(launch_timeout)
            .request_timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|e| RenderError::Unavailable(format!("browser config: {e}")))
            .map_err(LaunchError::Other)?;
        match Browser::launch(config).await {
            Ok((browser, handler)) => Ok(Launched {
                browser,
                handler,
                profile,
                detached: false,
            }),
            Err(e) => {
                let err = RenderError::Unavailable(format!("cannot start {}: {e}", exe.display()));
                Err(match e {
                    chromiumoxide::error::CdpError::LaunchTimeout(_) => LaunchError::Timeout(err),
                    _ => LaunchError::Other(err),
                })
            }
        }
    }

    async fn resize(&mut self, width: u32, height: u32) -> RenderResult<()> {
        self.width = width;
        self.height = height;
        let resizing = self.tab.page.execute(SetDeviceMetricsOverrideParams::new(
            i64::from(width),
            i64::from(height),
            1.0,
            false,
        ));
        self.step("setting the viewport", resizing).await?;
        Ok(())
    }

    /// Opens one more tab on the session's page, as [`Self::open`]
    /// opened the first: loaded at `(width, height)`, same request gate,
    /// each call one [`Self::step`]; in a browser context of its own
    /// ([`warm::Lease::another_context`]), so the page hears nothing of its
    /// other tabs.
    async fn open_tab(&self, (width, height): (u32, u32)) -> RenderResult<Tab> {
        let context = self
            .step("opening a tab", self.lease.another_context())
            .await?;
        let params = blank_tab(context)?;
        let page = self
            .step(
                "opening a tab",
                self.lease.warm().browser().new_page(params),
            )
            .await?;
        self.size_tab(&page, width, height).await?;
        let tab = Tab {
            gate: Some(Gate::over(&page, self.allowed.clone()).await?),
            watch: Some(self.watch(&page).await?),
            page,
        };
        self.step(
            "loading the page",
            tab.page.goto(self.allowed.page.as_str()),
        )
        .await?;
        Ok(tab)
    }

    /// Closes the dialogs of the next page of `page`, and watches what it
    /// still has to add ([`script::watch`]), for a still export. A film is
    /// shown frame by frame: it has no moment at which it is whole. Its clock
    /// is stopped instead ([`FilmClock`]).
    async fn watch(&self, page: &Page) -> RenderResult<Watch> {
        if self.purpose == Purpose::Film {
            return Ok(Watch::Film(FilmClock::stopped(self, page).await?));
        }
        let dialogs = Dialogs::closed_in(page).await?;
        let before = match self.purpose {
            Purpose::Plain { ran } => script::plain_timers(ran),
            _ => script::watch(),
        };
        let before = AddScriptToEvaluateOnNewDocumentParams::new(before);
        self.step("opening the page", page.execute(before)).await?;
        Ok(Watch::Still(dialogs))
    }

    /// Shows frame `i` of the film in `tab`, on the way there from the frame
    /// it showed last. Each stop on the way is a step of its own: a tab that
    /// begins late in the film may make hundreds.
    async fn show_frame(&self, tab: &Tab, i: u32, fps: u32) -> RenderResult<()> {
        let what = format!("showing frame {}", i + 1);
        let js = script::seek_frame(i, fps);
        loop {
            if let Some(Watch::Film(clock)) = &tab.watch {
                clock.hand_over(self, &tab.page).await?;
            }
            if self.eval_in(&tab.page, &what, &js).await? == Value::Bool(true) {
                return Ok(());
            }
        }
    }

    /// Fails when the tab has loaded another document than the page: one that
    /// goes elsewhere while it loads is let go (`gate::stay`), as it may load
    /// itself once more. A blank page was exported in its place. Marks the
    /// page in the same step, for [`Self::is_on_its_page`]: between two steps
    /// it may go without an error in either.
    async fn has_loaded_its_page(&self) -> RenderResult<()> {
        let here = self
            .eval("waiting for the page to load", &script::mark_here())
            .await?;
        let url = &here["url"];
        // A page may give itself a query (`history.replaceState`).
        let bare = |url: &str| url.split(['?', '#']).next().unwrap_or_default().to_owned();
        if url
            .as_str()
            .is_none_or(|url| same_file_url(&bare(url), &self.allowed.page))
        {
            self.note_ran(&here["ran"]);
            return Ok(());
        }
        self.lost_since.get_or_init(std::time::Instant::now);
        Err(RenderError::Failed(
            "the page goes to another one while it loads; export that one, or take the change of page out of this one's script".to_owned(),
        ))
    }

    /// Notes how far the page's timers had run, as [`script::ran`] says it.
    fn note_ran(&self, ran: &Value) {
        let ran = ran.as_u64().unwrap_or_default();
        self.ran.fetch_max(ran, Ordering::Relaxed);
    }

    /// Whether the session's tab still has the page it has loaded, as
    /// far as it says so soon: one that is busy is there. A blank page in
    /// its place is captured without an error.
    async fn is_on_its_page(&self) -> bool {
        let what = "looking for the page";
        let here = self.eval_within(&self.tab.page, what, script::IS_HERE, LATE_GRACE);
        !matches!(here.await, Ok(Some(Value::Bool(false))) | Err(_))
    }

    /// Sets `page`'s viewport to `width` × `height`.
    async fn size_tab(&self, page: &Page, width: u32, height: u32) -> RenderResult<()> {
        let resizing = page.execute(SetDeviceMetricsOverrideParams::new(
            i64::from(width),
            i64::from(height),
            1.0,
            false,
        ));
        self.step("setting the viewport", resizing).await?;
        Ok(())
    }

    /// Runs one CDP call, `what` naming it in errors, within
    /// [`Self::step_timeout`]; fails at once when the browser is gone. Once
    /// the export waits for late content, and in the go after that, a step
    /// gets no longer than one command does: there is a way on without it
    /// ([`CdpRenderer::still`]), and the times would add up.
    async fn step<T>(
        &self,
        what: &str,
        call: impl std::future::Future<Output = Result<T, CdpError>>,
    ) -> RenderResult<T> {
        let started = std::time::Instant::now();
        let limit = if self.waiting_since.get().is_some()
            || matches!(self.purpose, Purpose::Plain { .. })
        {
            self.step_timeout.min(COMMAND_TIMEOUT)
        } else {
            self.step_timeout
        };
        let result = unless_gone(&self.lease.warm().gone, what, async {
            match tokio::time::timeout(limit, call).await {
                Ok(answer) => {
                    if matches!(answer, Err(CdpError::Chrome(_))) {
                        self.lost_since.get_or_init(std::time::Instant::now);
                    }
                    answered(what, answer)
                }
                Err(_) => Err(RenderError::Failed(format!(
                    "the page gave no answer within {} s while {what}; try again, and if it fails again, a script on the page may be holding it up",
                    limit.as_secs_f64().ceil()
                ))),
            }
        })
        .await;
        tracing::debug!(
            step = what,
            ms = started.elapsed().as_millis(),
            ok = result.is_ok(),
            "render step"
        );
        result
    }

    /// Runs `js` in the page, awaiting its promise, as one [`Self::step`].
    async fn eval(&self, what: &str, js: &str) -> RenderResult<Value> {
        self.eval_in(&self.tab.page, what, js).await
    }

    /// [`Self::eval`] in `page`, this browser's page or one of its tabs.
    async fn eval_in(&self, page: &Page, what: &str, js: &str) -> RenderResult<Value> {
        let params = EvaluateParams::builder()
            .expression(js)
            .await_promise(true)
            .return_by_value(true)
            .build()
            .map_err(RenderError::Failed)?;
        let result = self.step(what, page.evaluate_expression(params)).await?;
        Ok(result.value().cloned().unwrap_or(Value::Null))
    }

    /// [`Self::eval_in`], given up after `limit`: `None`. The page's own
    /// timers do not count: a page may have replaced them.
    async fn eval_within(
        &self,
        page: &Page,
        what: &str,
        js: &str,
        limit: Duration,
    ) -> RenderResult<Option<Value>> {
        tokio::time::timeout(limit, self.eval_in(page, what, js))
            .await
            .ok()
            .transpose()
    }

    /// Waits for fonts, images and two frames, finishing or leaving
    /// `animations`; reports slides and size.
    async fn settle(&self, animations: script::Animations) -> RenderResult<PageInfo> {
        self.settle_in(&self.tab, animations).await
    }

    /// [`Self::settle`] in `tab`. Measured again when files of the project
    /// new to the page came in meanwhile: a picture gives its box its
    /// height.
    async fn settle_in(&self, tab: &Tab, animations: script::Animations) -> RenderResult<PageInfo> {
        let export = match animations {
            script::Animations::Finish => Export::Still,
            script::Animations::Play => Export::Film,
        };
        let mut known = self.arrive(tab, export).await?;
        let mut info = self.measure(&tab.page, animations).await?;
        for _ in 0..SETTLE_ROUNDS {
            let came = self.arrive(tab, export).await?;
            if came.is_subset(&known) {
                break;
            }
            known.extend(came);
            info = self.measure(&tab.page, animations).await?;
        }
        Ok(info)
    }

    /// The page in `tab` as a still export shows it.
    ///
    /// Settled as by [`Self::settle_in`]. A deck (`mode` allowing) is whole
    /// then: its slides are shown one by one, each settled again. Any other
    /// page is waited for ([`LATE_BUDGET`]) until it adds nothing more by
    /// itself; with `scroll`, one that listens for scrolling is gone through
    /// once ([`script::late`]); and measured again when it changed. So is a
    /// deck that a script builds, which may have more slides to come; and,
    /// in every other tab of a deck, what was in the first (`waited`): a tab
    /// that looks a moment later may find slides there already. Takes at most
    /// [`LATE_LIMIT`] past the first settling. Without the wait
    /// ([`Purpose::Plain`]) the page is as it is, and may miss some.
    async fn settle_page(
        &self,
        tab: &Tab,
        mode: DeckMode,
        mut scroll: bool,
        waited: bool,
    ) -> RenderResult<Settled> {
        let info = self.settle_in(tab, script::Animations::Finish).await?;
        let is_whole = mode != DeckMode::Page && info.slides > 0 && !info.builds;
        let is_plain = matches!(self.purpose, Purpose::Plain { .. });
        if !is_plain {
            // Settling waits for pictures: more timers ran meanwhile.
            let js = script::ran();
            let ran = self.eval_in(&tab.page, "looking at the page's timers", &js);
            self.note_ran(&ran.await?);
        }
        if is_plain || (is_whole && !waited) {
            return Ok(Settled {
                info,
                late: is_plain,
                waited: false,
            });
        }
        // A deck shows its slides itself, whatever listens for scrolling.
        scroll &= mode == DeckMode::Page || info.slides == 0;
        self.waiting_since.get_or_init(std::time::Instant::now);
        let limit = LATE_LIMIT.min(self.step_timeout);
        tokio::time::timeout(limit, self.wait_for_the_rest(tab, info, scroll))
            .await
            .unwrap_or_else(|_| {
                Err(RenderError::Failed(format!(
                    "the page gave no answer within {} s while {LATE_STEP}",
                    limit.as_secs_f64().ceil()
                )))
            })
    }

    /// The wait of [`Self::settle_page`] for the page in `tab`, measured as
    /// `info`.
    async fn wait_for_the_rest(
        &self,
        tab: &Tab,
        mut info: PageInfo,
        mut scroll: bool,
    ) -> RenderResult<Settled> {
        let budget = LATE_BUDGET.min(self.step_timeout / 2);
        let files = || tab.gate.as_ref().map_or(0, Gate::count);
        let mut spent = Duration::ZERO;
        let mut late = false;
        for _ in 0..LATE_ROUNDS {
            let before = files();
            let left = budget.saturating_sub(spent);
            let started = std::time::Instant::now();
            let js = script::late(left, scroll);
            let answer = self
                .eval_within(&tab.page, LATE_STEP, &js, left + LATE_GRACE)
                .await?;
            spent += started.elapsed();
            let is = |key: &str| {
                let answer = answer.as_ref().and_then(|a| a.get(key));
                answer.and_then(Value::as_bool).unwrap_or(true)
            };
            late = is("late");
            if late {
                tracing::warn!("exporting a page that may miss content");
            }
            if !is("moved") {
                break;
            }
            info = self.settle_in(tab, script::Animations::Finish).await?;
            // More on the page, or a file it had not asked for before, may
            // bring more yet (`onload`).
            if late || !(is("added") || files() > before) {
                break;
            }
            scroll = false;
        }
        Ok(Settled {
            info,
            late,
            waited: true,
        })
    }

    /// Waits until the project files `tab` has asked for are there and
    /// drawn; which files, as URLs without query. What is not there after
    /// [`FILES_TIMEOUT`] is left out of a still export. A film goes on
    /// waiting while files come in, and fails once none did for
    /// [`Self::film_files_timeout`]: an MP4 does not show which of its frames
    /// missed a picture. Fails too when the export waited too long for the
    /// same files ([`Self::charge`]).
    ///
    /// A CSS background is in no list the page could wait on: the gate says
    /// what it handed over, once every request the page made has its answer
    /// ([`gate::Gate::marker`]), and the page decodes the same picture (one
    /// load, from its memory). What one file brings with it (a stylesheet's
    /// background) is waited for in turn; the same file under one more query
    /// brings nothing new, so a page that asks for `a.png?1`, `a.png?2`… in
    /// every frame ends the wait. After every script that may show something
    /// new.
    async fn arrive(&self, tab: &Tab, export: Export) -> RenderResult<HashSet<String>> {
        let mut files = HashSet::new();
        let Some(gate) = tab.gate.as_ref().filter(|g| g.serves) else {
            return Ok(files);
        };
        let started = std::time::Instant::now();
        let limit = match export {
            Export::Still => FILES_TIMEOUT,
            Export::Film => self.film_files_timeout(),
        };
        let left = || match export {
            Export::Still => limit.saturating_sub(started.elapsed()),
            Export::Film => limit,
        };
        let mut waited = HashSet::new();
        let all_came = loop {
            if !self.all_asked(tab, gate, export, left()).await? {
                break false;
            }
            let mut more = false;
            let mut images = Vec::new();
            for file in gate.served() {
                more |= files.insert(file.bare().to_owned());
                if waited.insert(file.url.clone()) && file.image {
                    images.push(file.url);
                }
            }
            if !more && images.is_empty() {
                break true;
            }
            let js = script::files_shown(&images);
            let shown = self.eval_within(&tab.page, FILES_STEP, &js, left()).await?;
            if shown.is_none() {
                break false;
            }
            if !more {
                break true;
            }
        };
        if !all_came {
            let seconds = limit.as_secs() + u64::from(limit.subsec_nanos() > 0);
            if export == Export::Film {
                return Err(RenderError::FilmMisses(FilmMiss::Late { seconds }));
            }
            tracing::warn!(seconds, "exporting without files that did not load in time");
        }
        if !files.is_empty() {
            self.charge(&files, started.elapsed())?;
        }
        Ok(files)
    }

    /// Waits until every request `tab`'s page has made so far has its answer
    /// ([`gate::Gate::marker`]); `false` after `limit`, for a film counted
    /// from the last file that was new to the page. Asks again after a while,
    /// each time a longer one: a frame that went away meanwhile never
    /// answers.
    async fn all_asked(
        &self,
        tab: &Tab,
        gate: &gate::Gate,
        export: Export,
        limit: Duration,
    ) -> RenderResult<bool> {
        let mut since = std::time::Instant::now();
        let mut came = gate.count();
        let mut turn = FIRST_ASK;
        loop {
            let left = limit.saturating_sub(since.elapsed());
            let Some(marker) = gate.marker().filter(|_| !left.is_zero()) else {
                return Ok(false);
            };
            let js = script::files_asked(&marker);
            let turn_ends = turn.min(left);
            let answer = self.eval_within(&tab.page, FILES_STEP, &js, turn_ends);
            if answer.await?.is_some() {
                return Ok(true);
            }
            turn *= 2;
            if export == Export::Film && gate.count() > came {
                came = gate.count();
                since = std::time::Instant::now();
            }
        }
    }

    /// Longest wait of a film for its page's next file: most of a
    /// [`Self::step`], so that the reason is told before that ends.
    fn film_files_timeout(&self) -> Duration {
        self.step_timeout * 3 / 4
    }

    /// Takes a wait of `spent` for `files` out of [`FILES_BUDGET`], unless
    /// it brought a file new to the export: those run out by themselves.
    /// Fails once nothing is left: going on without the wait would capture
    /// a film with pictures of earlier frames in it.
    fn charge(&self, files: &HashSet<String>, spent: Duration) -> RenderResult<()> {
        let mut waits = self.waits.lock().unwrap_or_else(PoisonError::into_inner);
        let before = waits.files.len();
        waits.files.extend(files.iter().cloned());
        if waits.files.len() > before {
            return Ok(());
        }
        waits.left = waits.left.saturating_sub(spent);
        if waits.left.is_zero() {
            return Err(RenderError::Failed(
                "the page loads the same files again and again, and the export cannot wait for them any longer; load each file once in the page's script, or export a shorter film"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    /// Gives the layout script the bytes of the project pictures `page` shows
    /// (`window.__odFiles`, by URL): it takes a slide's pictures out through
    /// a canvas, which cannot be read once a `file://` one is drawn on it.
    async fn hand_over_pictures(&self, page: &Page) -> RenderResult<()> {
        let what = "reading the slide's pictures";
        let shown = self.eval_in(page, what, script::SHOWN_FILES).await?;
        self.eval_in(page, what, "void (window.__odFiles = {})")
            .await?;
        for url in shown.as_array().into_iter().flatten() {
            if let Some(name) = url.as_str()
                && let Some(data) = self.allowed.data_url(name).await
            {
                // One call each: Chrome drops the connection on a call of
                // some 120 MB, three pictures of 30 MiB.
                let js = format!("void (window.__odFiles[{url}] = {})", Value::String(data));
                self.eval_in(page, what, &js).await?;
            }
        }
        Ok(())
    }

    /// One round of [`Self::settle_in`].
    async fn measure(&self, page: &Page, animations: script::Animations) -> RenderResult<PageInfo> {
        let v = self
            .eval_in(
                page,
                "waiting for the page to load",
                &script::settle(animations),
            )
            .await?;
        let num = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        let clamp = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
        Ok(PageInfo {
            slides: usize::try_from(num("slides")).unwrap_or(0),
            slide_width: clamp(num("w")),
            slide_height: clamp(num("h")),
            scroll_height: clamp(num("scrollHeight")),
            builds: v.get("builds").and_then(Value::as_bool) == Some(true),
        })
    }

    async fn screenshot(
        &self,
        clip: Viewport,
        format: ImageFormat,
        beyond: bool,
    ) -> RenderResult<Vec<u8>> {
        let params = CaptureScreenshotParams::builder()
            .clip(clip)
            .from_surface(true)
            .capture_beyond_viewport(beyond);
        self.shoot(&self.tab.page, params, format).await
    }

    /// One MP4 frame of `page`, the viewport as a PNG compressed for speed:
    /// as lossless as any, larger, and quick to make (an 8 s 1080p film
    /// captured in 6.3 s instead of 8.0 s in four tabs, measured on the
    /// PR that added it). The frames only live until ffmpeg reads them.
    async fn frame_shot(&self, page: &Page) -> RenderResult<Vec<u8>> {
        let params = CaptureScreenshotParams::builder()
            .clip(self.viewport_clip(0, self.height))
            .from_surface(true)
            .capture_beyond_viewport(false)
            .optimize_for_speed(true);
        self.shoot(page, params, ImageFormat::Png).await
    }

    /// Takes the screenshot `params` describe of `page`, as `format`.
    async fn shoot(
        &self,
        page: &Page,
        mut params: chromiumoxide::cdp::browser_protocol::page::CaptureScreenshotParamsBuilder,
        format: ImageFormat,
    ) -> RenderResult<Vec<u8>> {
        params = match format {
            ImageFormat::Png => params.format(CaptureScreenshotFormat::Png),
            ImageFormat::Jpeg => params.format(CaptureScreenshotFormat::Jpeg).quality(92),
            ImageFormat::Webp => params.format(CaptureScreenshotFormat::Webp).quality(92),
        };
        let shot = self.step("capturing", page.execute(params.build())).await?;
        let data: &str = shot.result.data.as_ref();
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| RenderError::Failed(format!("decoding the screenshot: {e}")))
    }

    /// The image of the ordinary page `page`, at `options`.
    async fn page_image(&self, page: &Settled, options: CaptureOptions) -> RenderResult<Capture> {
        // A page taller than the image limit is scaled down to fit
        // whole (#450), down to a floor; past it, cut and said so.
        let max_image = options.format.max_page_image();
        let fit = if options.full_page {
            fit_page(page.info.scroll_height, max_image)
        } else {
            fit_page(self.height, max_image)
        };
        let bytes = if scaled_px(fit.height, fit.scale) <= MAX_SHOT_HEIGHT {
            let mut clip = self.viewport_clip(0, fit.height);
            clip.scale = fit.scale;
            self.screenshot(clip, options.format, options.full_page)
                .await?
        } else {
            // Only a PNG gets here (`max_page_image`): taken in strips
            // one screenshot gets right, stitched here.
            let strip = strip_height(fit.scale);
            let mut strips = Vec::new();
            let mut y = 0;
            while y < fit.height {
                let h = strip.min(fit.height - y);
                let mut clip = self.viewport_clip(y, h);
                clip.scale = fit.scale;
                strips.push(self.screenshot(clip, ImageFormat::Png, true).await?);
                y += h;
            }
            tokio::task::spawn_blocking(move || od_export::image::stitch_vertical(&strips))
                .await
                .map_err(|e| RenderError::Failed(format!("stitching the page: {e}")))?
                .map_err(|e| RenderError::Failed(format!("stitching the page: {e}")))?
        };
        Ok(Capture {
            bytes,
            fit,
            late: page.late,
        })
    }

    fn viewport_clip(&self, y: u32, height: u32) -> Viewport {
        Viewport {
            x: 0.0,
            y: f64::from(y),
            width: f64::from(self.width),
            height: f64::from(height),
            scale: 1.0,
        }
    }

    /// Adopts the deck's authored slide size when it is plausible.
    async fn fit_to_slides(&mut self, info: &PageInfo) -> RenderResult<()> {
        let plausible = |n: u32| (SLIDE_MIN_PX..=SLIDE_MAX_PX).contains(&n);
        if plausible(info.slide_width)
            && plausible(info.slide_height)
            && (info.slide_width, info.slide_height) != (self.width, self.height)
        {
            self.resize(info.slide_width, info.slide_height).await?;
        }
        Ok(())
    }

    /// Closes the session's tabs with their browser context, at most
    /// [`CLOSE_TIMEOUT`] ([`warm::Lease::close`]); the browser keeps running
    /// for the next operation.
    async fn close(mut self) {
        self.tab.gate = None;
        self.lease.close().await;
    }
}

/// A blank tab in `context`, in a window of its own: in a window's
/// background tab Chrome runs no animation frames, so the page never
/// settles (probed on #505).
fn blank_tab(context: BrowserContextId) -> RenderResult<CreateTargetParams> {
    CreateTargetParams::builder()
        .url("about:blank")
        .browser_context_id(context)
        .new_window(true)
        .background(false)
        .build()
        .map_err(RenderError::Failed)
}

/// Drives chromiumoxide's handler `events` until the connection to the
/// browser is lost or its stream ends, then sets `lost`. chromiumoxide
/// reports a lost connection once and then goes quiet, leaving every call
/// in flight or after it waiting forever; the caller then drops the
/// handler, which fails them all. A stream that ends (`None`) leaves the
/// same calls with no answer, so it counts as lost too. chromiumoxide
/// 0.9.1 does not end it on a WebSocket Close frame (its handler stays
/// pending): that case still ends at [`STEP_TIMEOUT`].
async fn drive(
    events: &mut (impl futures_util::Stream<Item = Result<(), CdpError>> + Unpin),
    lost: &AtomicBool,
) {
    while let Some(event) = events.next().await {
        if let Err(e @ (CdpError::Ws(_) | CdpError::Io(_))) = event {
            tracing::warn!(error = %e, "lost the connection to the browser");
            break;
        }
    }
    lost.store(true, Ordering::Release);
}

/// The answer to the CDP call `what`, chromiumoxide's own timeout (a
/// print or capture past [`COMMAND_TIMEOUT`]) said in the user's words.
fn answered<T>(what: &str, answer: Result<T, CdpError>) -> RenderResult<T> {
    match answer {
        Err(CdpError::Timeout) => Err(RenderError::Failed(format!(
            "the browser gave no answer within {} s while {what}; try again",
            COMMAND_TIMEOUT.as_secs()
        ))),
        answer => answer.map_err(failed(what)),
    }
}

/// `call`, its error saying the browser quit when the connection to it
/// was lost (`gone`). The handler task ends then, and dropping the handler
/// fails every call in flight or after at once ("oneshot canceled").
async fn unless_gone<T>(
    gone: &AtomicBool,
    what: &str,
    call: impl std::future::Future<Output = RenderResult<T>>,
) -> RenderResult<T> {
    call.await.map_err(|e| {
        if gone.load(Ordering::Acquire) {
            RenderError::Failed(format!("the browser quit while {what}; try again"))
        } else {
            e
        }
    })
}

/// Waits until no process runs with `dir` as its profile (or `ps` cannot
/// tell): `wait` for a browser that is not our child.
#[cfg(unix)]
async fn wait_profile_unused(dir: &Path) {
    loop {
        let d = dir.to_path_buf();
        let users = tokio::task::spawn_blocking(move || profile_users(&d))
            .await
            .unwrap_or_default();
        if users.is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(not(unix))]
async fn wait_profile_unused(_dir: &Path) {}

/// A page as [`Session::settle_page`] leaves it.
struct Settled {
    info: PageInfo,
    /// It was still adding content when the export stopped waiting.
    late: bool,
    /// It was waited for past its load: every tab of it then is.
    waited: bool,
}

#[derive(Debug, Clone, Copy)]
struct PageInfo {
    slides: usize,
    slide_width: u32,
    slide_height: u32,
    scroll_height: u32,
    /// A script put slides in after the page was parsed.
    builds: bool,
}

fn file_url(path: &Path) -> RenderResult<String> {
    let abs = std::fs::canonicalize(path)
        .map_err(|e| RenderError::Failed(format!("{}: {e}", path.display())))?;
    Ok(file_url_of(&abs.to_string_lossy()))
}

/// The `file://` URL of an absolute path. On Windows `canonicalize` gives a
/// verbatim path (`\\?\C:\…`, `\\?\UNC\server\share\…`), which no browser
/// opens as a URL (`file:////%3F/C:/…`): the prefix goes first.
fn file_url_of(abs: &str) -> String {
    let unverbatim = if let Some(unc) = abs.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        abs.strip_prefix(r"\\?\").unwrap_or(abs).to_owned()
    };
    let mut url = String::from("file://");
    let s = unverbatim.replace('\\', "/");
    if !s.starts_with('/') {
        url.push('/');
    }
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
            url.push(char::from(b));
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}

/// `url` names the same file as `allowed` (fragment and percent-encoding
/// differences aside).
fn same_file_url(url: &str, allowed: &str) -> bool {
    let strip = |u: &str| percent_decode(u.split('#').next().unwrap_or_default());
    strip(url) == strip(allowed)
}

fn percent_decode(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

/// Image px of `css` CSS px at `scale`, rounded up.
fn scaled_px(css: u32, scale: f64) -> u32 {
    let px = (f64::from(css) * scale).ceil();
    if px >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        // In range, checked just above; never negative.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let px = px as u32;
        px
    }
}

/// CSS px of one strip of a stitched capture at `scale`: as many as fit in
/// one [`MAX_SHOT_HEIGHT`] screenshot.
fn strip_height(scale: f64) -> u32 {
    let css = (f64::from(MAX_SHOT_HEIGHT) / scale).floor().max(1.0);
    // In 1..=MAX_SHOT_HEIGHT / MIN_PAGE_SCALE.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let css = css as u32;
    css
}

fn is_deck(mode: DeckMode, info: &PageInfo) -> RenderResult<bool> {
    match mode {
        DeckMode::Deck if info.slides == 0 => Err(RenderError::NotADeck),
        DeckMode::Deck => Ok(true),
        DeckMode::Page => Ok(false),
        DeckMode::Auto => Ok(info.slides > 0),
    }
}

impl CdpRenderer {
    async fn slides(&self, target: &RenderTarget, mode: DeckMode) -> RenderResult<Slides> {
        self.still(target, |mut s| async move {
            let result = async {
                let page = s.settle_page(&s.tab, mode, true, false).await?;
                if is_deck(mode, &page.info)? {
                    self.deck_slides(&mut s, target, &page).await
                } else {
                    // Slices have no image limit; the page stops where a
                    // full-page PNG would, and says so.
                    let fit = fit_page(page.info.scroll_height, MAX_PAGE_HEIGHT);
                    let total = fit.height;
                    let mut images = Vec::new();
                    let mut y = 0;
                    while y < total {
                        let h = s.height.min(total - y);
                        images.push(
                            s.screenshot(s.viewport_clip(y, h), ImageFormat::Png, true)
                                .await?,
                        );
                        y += h;
                    }
                    Ok(Slides {
                        deck: false,
                        width: s.width,
                        height: s.height,
                        images,
                        cut: fit
                            .cut_at
                            .is_some()
                            .then_some(PageFit { scale: 1.0, ..fit }),
                        late: page.late,
                    })
                }
            }
            .await;
            (s, result)
        })
        .await
    }

    /// Every slide of the deck `page` in `s`, as a PNG.
    async fn deck_slides(
        &self,
        s: &mut Session,
        target: &RenderTarget,
        page: &Settled,
    ) -> RenderResult<Slides> {
        s.fit_to_slides(&page.info).await?;
        let images = self.across_tabs(s, target, page, slide_image).await?;
        Ok(Slides {
            deck: true,
            width: s.width,
            height: s.height,
            images,
            cut: None,
            late: page.late,
        })
    }

    /// A deck's slides or the image of an ordinary page, whichever `target`
    /// is, from one load: which it is shows only once the page is whole, and
    /// a page may take seconds for that.
    async fn image(
        &self,
        target: &RenderTarget,
        mode: DeckMode,
        options: CaptureOptions,
    ) -> RenderResult<Rendered> {
        self.still(target, |mut s| async move {
            let result = async {
                // An image of the first screen shows nothing a scroll brings.
                let scroll = options.full_page;
                let page = s.settle_page(&s.tab, mode, scroll, false).await?;
                if is_deck(mode, &page.info)? {
                    let slides = self.deck_slides(&mut s, target, &page).await?;
                    Ok(Rendered::Deck(slides))
                } else {
                    Ok(Rendered::Page(s.page_image(&page, options).await?))
                }
            }
            .await;
            (s, result)
        })
        .await
    }

    async fn pdf(&self, target: &RenderTarget, mode: DeckMode) -> RenderResult<Printed> {
        self.still(target, |mut s| async move {
            let result = async {
                let page = s.settle_page(&s.tab, mode, true, false).await?;
                let params = if is_deck(mode, &page.info)? {
                    s.fit_to_slides(&page.info).await?;
                    let paper_height =
                        DECK_PAGE_WIDTH_IN * f64::from(s.height) / f64::from(s.width);
                    s.eval(
                        "laying out the slides for print",
                        &script::print_slides(
                            s.width,
                            s.height,
                            (DECK_PAGE_WIDTH_IN, paper_height),
                        ),
                    )
                    .await?;
                    s.arrive(&s.tab, Export::Still).await?;
                    let css_width = DECK_PAGE_WIDTH_IN * CSS_PX_PER_IN;
                    let scale = (css_width / f64::from(s.width)).clamp(0.1, 2.0);
                    PrintToPdfParams::builder()
                        .paper_width(DECK_PAGE_WIDTH_IN)
                        .paper_height(paper_height)
                        .scale(scale)
                        .margin_top(0.0)
                        .margin_bottom(0.0)
                        .margin_left(0.0)
                        .margin_right(0.0)
                        .print_background(true)
                        .prefer_css_page_size(false)
                        .build()
                } else {
                    PrintToPdfParams::builder().print_background(true).build()
                };
                let bytes = s.step("printing", s.tab.page.pdf(params)).await?;
                Ok(Printed {
                    bytes,
                    late: page.late,
                })
            }
            .await;
            (s, result)
        })
        .await
    }
}

impl CdpRenderer {
    async fn frames(
        &self,
        target: &RenderTarget,
        options: FrameOptions,
        out_dir: &Path,
    ) -> RenderResult<FrameSet> {
        if options.fps == 0 || options.fps > MAX_FPS {
            return Err(RenderError::Failed(format!(
                "frame rate must be 1–{MAX_FPS}, got {}",
                options.fps
            )));
        }
        tokio::fs::create_dir_all(out_dir)
            .await
            .map_err(|e| RenderError::Failed(format!("{}: {e}", out_dir.display())))?;
        let s = self.open_for(target, Purpose::Film).await?;
        let capture = tokio::time::timeout(FRAME_CAPTURE_TIMEOUT, async {
            let meta = film_ready(&s, &s.tab, &options).await?;
            let duration_ms = if options.duration_ms > 0 {
                options.duration_ms
            } else {
                let secs = meta.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
                if !(secs.is_finite() && secs > 0.0) {
                    return Err(RenderError::Failed(
                        "the composition declares no data-duration and registers no timeline in window.__timelines"
                            .to_owned(),
                    ));
                }
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                // positive, finite
                let ms = (secs * 1000.0).round() as u64;
                ms
            };
            let count = frame_count(duration_ms, options.fps);
            if count > MAX_FRAMES {
                return Err(RenderError::Failed(format!(
                    "{count} frames exceed the {MAX_FRAMES} frame limit"
                )));
            }
            let count = u32::try_from(count).unwrap_or(u32::MAX);
            let tabs = self.tabs_for(count, frame_tabs);
            // The other tabs open and settle together; each checks the
            // film's timeline as the first did. Dropped (a failure, the
            // timeout), they stop their gates; the browser closes them.
            let more = futures_util::future::try_join_all((1..tabs).map(|_| async {
                let tab = s.open_tab((s.width, s.height)).await?;
                film_ready(&s, &tab, &options).await?;
                Ok::<_, RenderError>(tab)
            }))
            .await?;
            let (s, fps) = (&s, options.fps);
            let all = std::iter::once(&s.tab).chain(&more);
            // Each tab captures its own run of frames, named by their place
            // in the film; the first failure ends the capture.
            futures_util::future::try_join_all(all.zip(segments(count, tabs)).map(
                |(tab, run)| async move {
                    for i in run {
                        s.show_frame(tab, i, fps).await?;
                        s.arrive(tab, Export::Film).await?;
                        let png = s.frame_shot(&tab.page).await?;
                        let path = out_dir.join(frame_file_name(i));
                        tokio::fs::write(&path, png)
                            .await
                            .map_err(|e| RenderError::Failed(format!("{}: {e}", path.display())))?;
                    }
                    Ok::<_, RenderError>(())
                },
            ))
            .await?;
            drop(more);
            Ok(FrameSet {
                count,
                fps: options.fps,
                width: s.width,
                height: s.height,
            })
        });
        // A file that is there and cannot be had ends the film at once: no
        // frame shows that it misses a picture. Looked at first on every
        // turn, so before the frame whose `arrive` learned of it is taken.
        let result = tokio::select! {
            biased;
            e = s.allowed.film_loss() => Err(e),
            captured = capture => captured.unwrap_or_else(|_| {
                Err(RenderError::Failed(format!(
                    "frame capture timed out after {} minutes",
                    FRAME_CAPTURE_TIMEOUT.as_secs() / 60
                )))
            }),
        };
        s.close().await;
        result
    }

    async fn layouts(&self, target: &RenderTarget) -> RenderResult<Vec<SlideLayout>> {
        self.still(target, |mut s| async move {
            let result = async {
                let page = s.settle_page(&s.tab, DeckMode::Deck, true, false).await?;
                is_deck(DeckMode::Deck, &page.info)?;
                s.fit_to_slides(&page.info).await?;
                self.across_tabs(&s, target, &page, slide_layout).await
            }
            .await;
            (s, result)
        })
        .await
    }

    /// `each` slide of the deck `page`, in slide order, captured in up to
    /// [`slide_tabs`] tabs of `s` at once: `s`'s own, settled and fitted to
    /// the slides, and more loaded on `target` at its size and fitted alike
    /// ([`Session::open_tab`]: same request gate, a window of its own), each
    /// settled as the first and showing as many slides. Each tab takes a
    /// consecutive run of the slides ([`segments`]); the first failure fails
    /// them all, and the tabs go with `s`'s browser context.
    async fn across_tabs<T>(
        &self,
        s: &Session,
        target: &RenderTarget,
        page: &Settled,
        each: for<'p> fn(&'p Session, &'p Tab, usize) -> BoxFuture<'p, RenderResult<T>>,
    ) -> RenderResult<Vec<T>> {
        let (slides, waited) = (page.info.slides, page.waited);
        let count = u32::try_from(slides)
            .map_err(|_| RenderError::Failed(format!("{slides} slides are too many")))?;
        let tabs = self.tabs_for(count, slide_tabs);
        let loaded_at = (target.width.max(1), target.height.max(1));
        let more = futures_util::future::try_join_all((1..tabs).map(|_| async {
            // Loaded at the target's size and then fitted to the slides, as
            // the first tab was: a deck that measures the viewport on load
            // lays out the same in every tab.
            let tab = s.open_tab(loaded_at).await?;
            let mode = DeckMode::Deck;
            let info = s.settle_page(&tab, mode, true, waited).await?.info;
            if (s.width, s.height) != loaded_at {
                s.size_tab(&tab.page, s.width, s.height).await?;
            }
            if info.slides != slides {
                return Err(RenderError::Failed(format!(
                    "the deck showed {} slides in another tab, {slides} in the first",
                    info.slides
                )));
            }
            Ok::<_, RenderError>(tab)
        }))
        .await?;
        let all = std::iter::once(&s.tab).chain(&more);
        let runs = futures_util::future::try_join_all(all.zip(segments(count, tabs)).map(
            |(tab, run)| async move {
                let mut out = Vec::with_capacity(run.len());
                for i in run {
                    // In range: `i` < `count`, which came from a usize.
                    out.push(each(s, tab, i as usize).await?);
                }
                Ok::<_, RenderError>(out)
            },
        ))
        .await?;
        drop(more);
        Ok(runs.into_iter().flatten().collect())
    }

    /// Loads `target`, waits for it to settle, and returns the value of `js`
    /// (awaited if it is a promise). For diagnostics and tests.
    ///
    /// # Errors
    /// Browser or script errors.
    pub async fn evaluate(&self, target: &RenderTarget, js: &str) -> RenderResult<Value> {
        let s = self.open(target).await?;
        let result = async {
            s.settle(script::Animations::Finish).await?;
            s.eval("running page script", js).await
        }
        .await;
        s.close().await;
        result
    }

    /// [`Renderer::evaluate_slides`]: the page settled as for a still
    /// export; a deck fitted to its slides as [`Self::slides`] does, then
    /// each slide shown alone ([`script::show_slide`]) before `js` runs.
    async fn evaluate_each_slide(
        &self,
        target: &RenderTarget,
        js: &str,
    ) -> RenderResult<Vec<Value>> {
        let mut s = self.open(target).await?;
        let result = async {
            let info = s.settle(script::Animations::Finish).await?;
            if !is_deck(DeckMode::Auto, &info)? {
                return Ok(vec![s.eval("running page script", js).await?]);
            }
            s.fit_to_slides(&info).await?;
            let mut out = Vec::with_capacity(info.slides);
            for i in 0..info.slides {
                s.eval(
                    &format!("showing slide {}", i + 1),
                    &script::show_slide(i, s.width, s.height),
                )
                .await?;
                s.arrive(&s.tab, Export::Still).await?;
                out.push(
                    s.eval(&format!("running page script on slide {}", i + 1), js)
                        .await?,
                );
            }
            Ok(out)
        }
        .await;
        s.close().await;
        result
    }
}

impl Renderer for CdpRenderer {
    fn evaluate_slides<'a>(
        &'a self,
        target: &'a RenderTarget,
        js: &'a str,
    ) -> BoxFuture<'a, RenderResult<Vec<Value>>> {
        Box::pin(self.evaluate_each_slide(target, js))
    }

    fn render_slides<'a>(
        &'a self,
        target: &'a RenderTarget,
        mode: DeckMode,
    ) -> BoxFuture<'a, RenderResult<Slides>> {
        Box::pin(self.slides(target, mode))
    }

    fn render_frames<'a>(
        &'a self,
        target: &'a RenderTarget,
        options: FrameOptions,
        out_dir: &'a Path,
    ) -> BoxFuture<'a, RenderResult<FrameSet>> {
        Box::pin(self.frames(target, options, out_dir))
    }

    fn print_pdf<'a>(
        &'a self,
        target: &'a RenderTarget,
        mode: DeckMode,
    ) -> BoxFuture<'a, RenderResult<Printed>> {
        Box::pin(self.pdf(target, mode))
    }

    fn capture_page<'a>(
        &'a self,
        target: &'a RenderTarget,
        options: CaptureOptions,
    ) -> BoxFuture<'a, RenderResult<Capture>> {
        Box::pin(async move {
            match self.image(target, DeckMode::Page, options).await? {
                Rendered::Page(capture) => Ok(capture),
                // `DeckMode::Page` finds no deck.
                Rendered::Deck(_) => Err(RenderError::Unsupported("an image of a whole deck")),
            }
        })
    }

    fn render_image<'a>(
        &'a self,
        target: &'a RenderTarget,
        mode: DeckMode,
        options: CaptureOptions,
    ) -> BoxFuture<'a, RenderResult<Rendered>> {
        Box::pin(self.image(target, mode, options))
    }

    fn extract_layouts<'a>(
        &'a self,
        target: &'a RenderTarget,
    ) -> BoxFuture<'a, RenderResult<Vec<SlideLayout>>> {
        Box::pin(self.layouts(target))
    }
}

/// Slide `i` of the deck in `page` of `s`, shown alone and captured as a PNG.
fn slide_image<'p>(s: &'p Session, tab: &'p Tab, i: usize) -> BoxFuture<'p, RenderResult<Vec<u8>>> {
    Box::pin(async move {
        s.eval_in(
            &tab.page,
            &format!("showing slide {}", i + 1),
            &script::show_slide(i, s.width, s.height),
        )
        .await?;
        s.arrive(tab, Export::Still).await?;
        let params = CaptureScreenshotParams::builder()
            .clip(s.viewport_clip(0, s.height))
            .from_surface(true)
            .capture_beyond_viewport(false);
        s.shoot(&tab.page, params, ImageFormat::Png).await
    })
}

/// Slide `i` of the deck in `page` of `s`, shown alone and measured for the
/// editable PPTX ([`od_export::pptx_editable::LAYOUT_SCRIPT`]).
fn slide_layout<'p>(
    s: &'p Session,
    tab: &'p Tab,
    i: usize,
) -> BoxFuture<'p, RenderResult<SlideLayout>> {
    Box::pin(async move {
        let page = &tab.page;
        s.eval_in(
            page,
            &format!("showing slide {}", i + 1),
            &script::show_slide(i, s.width, s.height),
        )
        .await?;
        s.arrive(tab, Export::Still).await?;
        if tab.gate.as_ref().is_some_and(|g| g.serves) {
            s.hand_over_pictures(page).await?;
        }
        let raw = s
            .eval_in(
                page,
                &format!("measuring slide {}", i + 1),
                od_export::pptx_editable::LAYOUT_SCRIPT,
            )
            .await?;
        serde_json::from_value(raw)
            .map_err(|e| RenderError::Failed(format!("measuring slide {}: {e}", i + 1)))
    })
}

/// Settles `page` of `s` for MP4 frames (animations playing) and waits for
/// the film's timeline: its `{duration, rootId, …}` ([`script::frame_ready`]).
/// A required root timeline that never registers fails.
async fn film_ready(s: &Session, tab: &Tab, options: &FrameOptions) -> RenderResult<Value> {
    s.settle_in(tab, script::Animations::Play).await?;
    let meta = s
        .eval_in(
            &tab.page,
            "waiting for the film's timeline",
            &script::frame_ready(options.require_timeline, options.duration_ms > 0),
        )
        .await?;
    if options.require_timeline && meta.get("rootTimeline") != Some(&Value::Bool(true)) {
        let id = meta.get("rootId").and_then(Value::as_str).unwrap_or("main");
        return Err(RenderError::Failed(format!(
            "window.__timelines.{id} was never registered: a script failed, was blocked or never ran, so the film would not move. Check the page's scripts (local files only; nothing is downloaded)"
        )));
    }
    Ok(meta)
}

/// How many tabs capture `count` frames on a machine with `cores` cores:
/// one per [`FRAMES_PER_TAB`] frames, one per two cores (Chrome's GPU and
/// browser processes share the rest), at most [`MAX_FRAME_TABS`], at least one.
fn frame_tabs(count: u32, cores: usize) -> usize {
    tabs_per(count, FRAMES_PER_TAB, cores)
}

/// How many tabs capture a deck of `count` slides on a machine with `cores`
/// cores: as [`frame_tabs`], one per [`SLIDES_PER_TAB`] slides.
fn slide_tabs(count: u32, cores: usize) -> usize {
    tabs_per(count, SLIDES_PER_TAB, cores)
}

/// One tab per `per_tab` items and per two cores, at most
/// [`MAX_FRAME_TABS`], at least one.
fn tabs_per(count: u32, per_tab: u32, cores: usize) -> usize {
    let by_count = usize::try_from(count / per_tab.max(1)).unwrap_or(usize::MAX);
    (cores / 2).min(MAX_FRAME_TABS).min(by_count).max(1)
}

/// `[0, count)` cut into `tabs` consecutive runs, the first ones a frame
/// longer when it does not divide evenly; never more runs than frames
/// (one empty run for no frames).
fn segments(count: u32, tabs: usize) -> Vec<std::ops::Range<u32>> {
    let tabs = u32::try_from(tabs)
        .unwrap_or(u32::MAX)
        .clamp(1, count.max(1));
    let (each, extra) = (count / tabs, count % tabs);
    let mut start = 0;
    (0..tabs)
        .map(|k| {
            let end = start + each + u32::from(k < extra);
            let run = start..end;
            start = end;
            run
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_draws_only_rastered_mp4_frames_except_on_windows() {
        let waits = |frames| {
            render_switches(frames).any(|(k, _)| *k == "run-all-compositor-stages-before-draw")
        };
        assert_eq!(waits(true), !cfg!(windows));
        assert!(!waits(false), "still exports keep Chrome's own drawing");
        for s in ["disable-checker-imaging", "disable-threaded-animation"] {
            assert!(render_switches(false).any(|(k, _)| *k == s), "{s}");
        }
    }

    /// A kept browser that hangs in a step chromiumoxide does not stop at
    /// 30 s (a tab, the viewport) is given up on in time to open on a new
    /// one; a browser started for the open gets all that is left.
    #[test]
    fn a_kept_browser_gets_at_most_30_s_to_open_the_page() {
        let s = Duration::from_secs;
        assert_eq!(open_limit(s(90), false), s(30));
        assert_eq!(open_limit(s(12), false), s(12));
        assert_eq!(open_limit(s(90), true), s(90));
    }

    #[test]
    fn frames_get_a_tab_per_30_frames_and_two_cores_up_to_four() {
        // 8 s at 30 fps on 8 cores: four tabs.
        assert_eq!(frame_tabs(240, 8), 4);
        assert_eq!(frame_tabs(240, 16), MAX_FRAME_TABS);
        // A 4-vCPU runner: two.
        assert_eq!(frame_tabs(240, 4), 2);
        assert_eq!(frame_tabs(240, 3), 1);
        assert_eq!(frame_tabs(240, 1), 1);
        // Short films: a tab only for each 30 frames.
        assert_eq!(frame_tabs(89, 8), 2);
        assert_eq!(frame_tabs(90, 8), 3);
        assert_eq!(frame_tabs(59, 8), 1);
        assert_eq!(frame_tabs(29, 8), 1);
        assert_eq!(frame_tabs(0, 8), 1);
        assert_eq!(frame_tabs(u32::MAX, usize::MAX), MAX_FRAME_TABS);
    }

    #[test]
    fn slides_get_a_tab_per_4_slides_and_two_cores_up_to_four() {
        // Up to seven slides: one tab, where another costs more than it saves.
        assert_eq!(slide_tabs(0, 8), 1);
        assert_eq!(slide_tabs(1, 8), 1);
        assert_eq!(slide_tabs(7, 8), 1);
        assert_eq!(slide_tabs(8, 8), 2);
        assert_eq!(slide_tabs(10, 8), 2);
        assert_eq!(slide_tabs(12, 8), 3);
        assert_eq!(slide_tabs(16, 8), 4);
        assert_eq!(slide_tabs(40, 8), 4);
        assert_eq!(slide_tabs(40, 16), MAX_FRAME_TABS);
        // A 4-vCPU runner: two; one or two cores: one.
        assert_eq!(slide_tabs(40, 4), 2);
        assert_eq!(slide_tabs(40, 3), 1);
        assert_eq!(slide_tabs(40, 1), 1);
        assert_eq!(slide_tabs(u32::MAX, usize::MAX), MAX_FRAME_TABS);
    }

    /// The tab count a test asks for is held to the slides (or frames)
    /// there are: a 2-slide deck asked to use four opens two, not two more
    /// that would only load and settle.
    #[test]
    fn asked_for_tabs_are_at_least_one_and_at_most_one_per_slide() {
        let tabs = |n, count| {
            CdpRenderer::with_executable("chrome")
                .with_frame_tabs(n)
                .tabs_for(count, slide_tabs)
        };
        assert_eq!(tabs(4, 2), 2);
        assert_eq!(tabs(4, 9), 4);
        assert_eq!(tabs(0, 9), 1);
        assert_eq!(tabs(4, 0), 1);
        assert_eq!(tabs(1, 40), 1);
        let picked = CdpRenderer::with_executable("chrome").tabs_for(40, slide_tabs);
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        assert_eq!(picked, slide_tabs(40, cores));
    }

    #[test]
    fn segments_cover_every_frame_once_in_order() {
        for count in [0, 1, 2, 3, 29, 30, 239, 240, 241, 1000] {
            for tabs in [0, 1, 2, 3, 4, 7, 300] {
                let runs = segments(count, tabs);
                assert!(!runs.is_empty(), "{count} frames, {tabs} tabs");
                assert!(
                    runs.len() <= tabs.max(1),
                    "{count} frames, {tabs} tabs: {runs:?}"
                );
                assert!(
                    runs.len() <= usize::try_from(count.max(1)).unwrap(),
                    "{count} frames, {tabs} tabs: {runs:?}"
                );
                let all: Vec<u32> = runs.iter().flat_map(Clone::clone).collect();
                assert_eq!(all, (0..count).collect::<Vec<_>>(), "{runs:?}");
                // As even as can be: lengths differ by at most one.
                let lens: Vec<_> = runs.iter().map(ExactSizeIterator::len).collect();
                let (min, max) = (lens.iter().min().unwrap(), lens.iter().max().unwrap());
                assert!(max - min <= 1, "{count} frames, {tabs} tabs: {runs:?}");
            }
        }
        assert_eq!(segments(240, 4), vec![0..60, 60..120, 120..180, 180..240]);
        assert_eq!(segments(10, 4), vec![0..3, 3..6, 6..8, 8..10]);
        assert_eq!(segments(0, 4), vec![0..0]);
    }

    #[test]
    fn a_child_that_says_nothing_keeps_why_launch_services_failed() {
        let child = RenderError::Unavailable("cannot start x: stderr: BrowserStderr(\"\")".into());
        let first = RenderError::Unavailable(
            "cannot start x: it exited before opening DevTools (boom: no display)".into(),
        );
        let e = with_detached_reason(child, Some(first)).to_string();
        assert!(e.starts_with("cannot start x"), "{e}");
        assert!(e.contains("boom: no display"), "{e}");
        let plain = with_detached_reason(RenderError::Unavailable("cannot start x".into()), None);
        assert_eq!(plain.to_string(), "cannot start x");
        let other = with_detached_reason(
            RenderError::NotADeck,
            Some(RenderError::Unavailable("y".into())),
        );
        assert!(matches!(other, RenderError::NotADeck));
    }

    #[tokio::test]
    async fn the_browser_counts_as_gone_once_its_connection_is_lost_or_ends() {
        let invalid = || {
            CdpError::InvalidMessage("x".into(), serde_json::from_str::<Value>("{").unwrap_err())
        };
        // Other errors keep the connection.
        let lost = AtomicBool::new(false);
        let mut events = futures_util::stream::iter(vec![Ok(()), Err(invalid()), Ok(())])
            .chain(futures_util::stream::pending());
        let waited = tokio::time::timeout(Duration::from_millis(50), drive(&mut events, &lost));
        assert!(waited.await.is_err(), "stopped on a message error");
        assert!(!lost.load(Ordering::Acquire));
        // A connection error stops at once, before what follows.
        let lost = AtomicBool::new(false);
        let mut events = futures_util::stream::iter(vec![
            Ok(()),
            Err(CdpError::Io(std::io::ErrorKind::ConnectionReset.into())),
        ])
        .chain(futures_util::stream::pending());
        tokio::time::timeout(Duration::from_secs(5), drive(&mut events, &lost))
            .await
            .expect("went on after the connection was lost");
        assert!(lost.load(Ordering::Acquire));
        // The stream ending is lost too.
        let lost = AtomicBool::new(false);
        let mut events = futures_util::stream::iter(vec![Ok(())]);
        drive(&mut events, &lost).await;
        assert!(lost.load(Ordering::Acquire));
    }

    #[test]
    fn a_command_past_chromiumoxides_wait_says_so_in_words() {
        let e = answered::<()>("printing", Err(CdpError::Timeout)).unwrap_err();
        assert_eq!(
            e.to_string(),
            "render failed: the browser gave no answer within 30 s while printing; try again"
        );
        let other = answered::<()>("capturing", Err(CdpError::NotFound)).unwrap_err();
        assert_eq!(
            other.to_string(),
            "render failed: capturing: Requested value not found."
        );
    }

    #[test]
    fn file_urls_are_percent_encoded() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a b#.html");
        std::fs::write(&file, "").unwrap();
        let url = file_url(&file).unwrap();
        assert!(url.starts_with("file:///"), "{url}");
        assert!(url.ends_with("/a%20b%23.html"), "{url}");
    }

    #[test]
    fn windows_verbatim_paths_become_plain_file_urls() {
        assert_eq!(
            file_url_of(r"\\?\C:\Users\u\AppData\Roaming\contour\projects\p 1\index.html"),
            "file:///C:/Users/u/AppData/Roaming/contour/projects/p%201/index.html"
        );
        assert_eq!(
            file_url_of(r"\\?\UNC\server\share\index.html"),
            "file:////server/share/index.html"
        );
        assert_eq!(
            file_url_of(r"C:\work\index.html"),
            "file:///C:/work/index.html"
        );
        assert_eq!(file_url_of("/tmp/index.html"), "file:///tmp/index.html");
    }

    #[test]
    fn deck_mode_decision() {
        let page = PageInfo {
            slides: 0,
            slide_width: 0,
            slide_height: 0,
            scroll_height: 10,
            builds: false,
        };
        let deck = PageInfo { slides: 3, ..page };
        assert!(matches!(
            is_deck(DeckMode::Deck, &page),
            Err(RenderError::NotADeck)
        ));
        assert!(!is_deck(DeckMode::Auto, &page).unwrap());
        assert!(is_deck(DeckMode::Auto, &deck).unwrap());
        assert!(!is_deck(DeckMode::Page, &deck).unwrap());
    }

    /// A start through LaunchServices that failed at once (`open` erred)
    /// leaves the child launch both attempts; one that ran to its deadline
    /// takes one, so the child's 30 s still fit the 90 s an export waits.
    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_slow_launch_services_failure_costs_a_child_attempt() {
        assert!(!spent_a_launch(Duration::from_millis(300)));
        assert!(!spent_a_launch(Duration::from_secs(15)));
        assert!(spent_a_launch(LAUNCH_SERVICES_TIMEOUT));
        // What the worst case still leaves the page, either way.
        for took in [
            Duration::from_secs(15),
            LAUNCH_SERVICES_TIMEOUT + Duration::from_secs(3),
        ] {
            let children = if spent_a_launch(took) {
                LAUNCH_ATTEMPTS - 1
            } else {
                LAUNCH_ATTEMPTS
            };
            assert!(
                took + LAUNCH_TIMEOUT * children + PAGE_MARGIN <= OPEN_TIMEOUT,
                "{took:?}"
            );
        }
    }

    /// A quarantined bundle never approved is not handed to LaunchServices,
    /// which would wait for that approval (`open` hung 90 s on the GitHub
    /// macOS runners, where Homebrew Cask leaves Chrome so). Nothing runs:
    /// an unsigned bundle there would wait for Gatekeeper too, either way.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_quarantined_bundle_skips_launch_services() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Quarantined Browser.app");
        let exe = app.join("Contents/MacOS/Quarantined Browser");
        let ran = dir.path().join("ran");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        xattr::set(
            &app,
            "com.apple.quarantine",
            b"0181;6af5c21a;Homebrew Cask;",
        )
        .unwrap();

        let started = std::time::Instant::now();
        let open = Path::new(launch_services::OPEN);
        assert!(matches!(
            Session::launch_detached(open, LAUNCH_SERVICES_TIMEOUT, &exe, false, false).await,
            Detached::Skipped
        ));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(!ran.exists(), "it was started");
    }

    /// The installed Chrome starts through LaunchServices: its browser
    /// process is launchd's child, not ours. Skipped where that cannot be
    /// (no Chrome, no `ps`, a Chrome never approved); `OD_EXPECT_LAUNCH_SERVICES=1`
    /// turns a skip into a failure (ci.yml `chrome-macos`, after approving
    /// the runner's Chrome).
    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_installed_chrome_starts_through_launch_services() {
        let expected = std::env::var("OD_EXPECT_LAUNCH_SERVICES").as_deref() == Ok("1");
        let skip = |why: &str| {
            assert!(!expected, "OD_EXPECT_LAUNCH_SERVICES=1 but {why}");
            eprintln!("skipping: {why}");
        };
        if std::env::var("OD_SKIP_CHROME_TESTS").as_deref() == Ok("1") {
            return skip("OD_SKIP_CHROME_TESTS=1");
        }
        let Ok(exe) = find_chrome() else {
            return skip("no Chrome");
        };
        let Some(app) = launch_services::app_bundle(&exe) else {
            return skip("Chrome is not in an .app bundle");
        };
        if launch_services::awaits_approval(&app) {
            return skip("Chrome is quarantined and was never approved");
        }
        if profile_users_checked(Path::new("/nowhere")).is_none() {
            return skip("`ps` cannot run here");
        }

        let Detached::Started(launched) = Session::launch_detached(
            Path::new(launch_services::OPEN),
            LAUNCH_SERVICES_TIMEOUT,
            &exe,
            no_sandbox_from_env(),
            false,
        )
        .await
        else {
            panic!("LaunchServices did not start Chrome within the deadline");
        };
        assert!(launched.detached);
        assert!(
            !launched.profile.path().join(OPENING).exists(),
            "a started browser's profile is still marked: a sweep would end it mid-render"
        );
        let users = profile_users(launched.profile.path());
        let ppids: Vec<String> = users
            .iter()
            .filter_map(|pid| {
                let out = std::process::Command::new("ps")
                    .args(["-o", "ppid=", "-p", &pid.to_string()])
                    .output()
                    .ok()?;
                Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
            })
            .collect();
        assert!(
            ppids.contains(&"1".to_owned()),
            "no process of launchd: {ppids:?}"
        );
        let ours = std::process::id().to_string();
        assert!(!ppids.contains(&ours), "Chrome is our child: {ppids:?}");
        drop(launched.browser);
        let profile = launched.profile;
        tokio::task::spawn_blocking(move || drop(profile))
            .await
            .unwrap();
    }

    /// A process standing in for a browser on `profile` (only its arguments
    /// matter), killed and reaped when dropped.
    #[cfg(unix)]
    struct Stand(std::process::Child);

    #[cfg(unix)]
    impl Stand {
        fn on(profile: &Path) -> Self {
            Self(
                std::process::Command::new("perl")
                    .args(["-e", "sleep 60", "--"])
                    .arg(format!("--user-data-dir={}", profile.display()))
                    .spawn()
                    .unwrap(),
            )
        }

        /// Whether it was killed within 5 s.
        fn killed(&mut self) -> bool {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < until {
                if self.0.try_wait().unwrap().is_some() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        }
    }

    #[cfg(unix)]
    impl Drop for Stand {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// A profile marked [`OPENING`] by `writer`, the mark `age` old.
    #[cfg(unix)]
    fn marked(tmp: &Path, name: &str, writer: u32, age: Duration) -> PathBuf {
        let dir = tmp.join(format!("{PROFILE_PREFIX}{name}"));
        std::fs::create_dir(&dir).unwrap();
        let mark = dir.join(OPENING);
        std::fs::write(&mark, writer.to_string()).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&mark)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - age)
            .unwrap();
        dir
    }

    /// A pid no process has now.
    #[cfg(unix)]
    fn exited_pid() -> u32 {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    /// What runs on a profile marked [`OPENING`] is a browser LaunchServices
    /// started for a launch given up on, once the process that marked it is
    /// gone (it quit, or was killed, while waiting for `open`) or the mark
    /// is older than [`ABANDONED_WATCH`]: the next render's sweep ends it.
    /// The folder goes only with an old mark: removed earlier, a browser
    /// starting later would write it back unmarked. A launch still going
    /// (its process alive, the mark new) and a profile in use are left alone.
    #[cfg(unix)]
    #[test]
    fn the_sweep_ends_what_runs_on_a_profile_given_up_on() {
        if profile_users_checked(Path::new("/nowhere")).is_none() {
            return eprintln!("skipping: `ps` cannot run here");
        }
        let tmp = tempfile::tempdir().unwrap();
        let (ours, new, old) = (
            std::process::id(),
            Duration::ZERO,
            ABANDONED_WATCH + Duration::from_secs(60),
        );
        let quit = marked(tmp.path(), "quit", exited_pid(), new);
        let opening = marked(tmp.path(), "opening", ours, new);
        let watched_out = marked(tmp.path(), "watched-out", ours, old);
        let quit_long_ago = marked(tmp.path(), "quit-long-ago", exited_pid(), old);
        // As #235 marked a profile given up on: no pid, so no process left.
        let legacy = tmp.path().join(format!("{PROFILE_PREFIX}legacy"));
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(legacy.join("od-abandoned"), "").unwrap();
        let in_use = tmp.path().join(format!("{PROFILE_PREFIX}in-use"));
        std::fs::create_dir(&in_use).unwrap();
        let all = [
            &quit,
            &opening,
            &watched_out,
            &quit_long_ago,
            &legacy,
            &in_use,
        ];
        let mut stands: Vec<Stand> = all.iter().map(|d| Stand::on(d)).collect();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while all.iter().any(|d| profile_users(d).is_empty()) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }

        sweep_stale_profiles(tmp.path());

        let [quit_s, opening_s, watched_s, long_ago_s, legacy_s, in_use_s] = &mut stands[..] else {
            unreachable!()
        };
        assert!(quit_s.killed(), "the browser of a launch that quit ran on");
        assert!(quit.join(OPENING).exists(), "a new mark was removed");
        assert!(watched_s.killed(), "the browser past the watch ran on");
        assert!(!watched_out.exists(), "an old marked profile was kept");
        assert!(long_ago_s.killed() && !quit_long_ago.exists());
        assert!(legacy_s.killed(), "the browser on a #235 profile ran on");
        assert!(legacy.exists(), "a new #235 mark was removed");
        for (stand, dir) in [(opening_s, &opening), (in_use_s, &in_use)] {
            assert!(
                stand.0.try_wait().unwrap().is_none(),
                "{} was killed",
                dir.display()
            );
            assert!(dir.exists(), "{} was removed", dir.display());
        }
    }

    /// A browser kept running between renders by a process killed outright
    /// (no shutdown ended it) is ended by the next sweep, its profile
    /// removed; one whose process still runs is left alone, in use.
    #[cfg(unix)]
    #[test]
    fn the_sweep_ends_a_kept_browser_whose_process_is_gone() {
        if profile_users_checked(Path::new("/nowhere")).is_none() {
            return eprintln!("skipping: `ps` cannot run here");
        }
        let tmp = tempfile::tempdir().unwrap();
        let kept = |name: &str, keeper: u32| {
            let dir = tmp.path().join(format!("{PROFILE_PREFIX}{name}"));
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join(WARM), keeper.to_string()).unwrap();
            dir
        };
        let killed = kept("keeper-killed", exited_pid());
        let ours = kept("keeper-runs", std::process::id());
        let mut stands = [Stand::on(&killed), Stand::on(&ours)];
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while [&killed, &ours].iter().any(|d| profile_users(d).is_empty())
            && std::time::Instant::now() < until
        {
            std::thread::sleep(Duration::from_millis(50));
        }

        sweep_stale_profiles(tmp.path());

        let [killed_s, ours_s] = &mut stands;
        assert!(killed_s.killed(), "the browser of a killed process ran on");
        assert!(!killed.exists(), "its profile was kept");
        assert!(
            ours_s.0.try_wait().unwrap().is_none(),
            "a kept browser in use was killed"
        );
        assert!(ours.exists(), "a kept browser's profile in use was removed");
    }

    /// A stand-in `open` that hangs and queues a start on the profile it is
    /// given 3 s later, as LaunchServices may after `open` is gone: as
    /// (`open`, the file it writes the profile to, the file the late start
    /// touches). The queued start carries the profile in no argument until
    /// it `exec`s, so ending the profile before then cannot find it.
    #[cfg(target_os = "macos")]
    fn late_open(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let (profile_file, late) = (dir.join("profile"), dir.join("late"));
        let open = dir.join("open");
        std::fs::write(
            &open,
            format!(
                r#"#!/bin/sh
for a in "$@"; do case "$a" in --user-data-dir=*) udd="$a";; esac; done
printf '%s' "${{udd#--user-data-dir=}}" > '{profile}'
UDD="$udd" LATE='{late}' /bin/sh -c 'sleep 3; touch "$LATE"; exec /usr/bin/perl -e "sleep 120" -- "$UDD"' >/dev/null 2>&1 &
exec sleep 60
"#,
                profile = profile_file.display(),
                late = late.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        (open, profile_file, late)
    }

    /// An empty bundle `X.app` in `dir`, out of quarantine: its executable.
    #[cfg(target_os = "macos")]
    fn bundle(dir: &Path) -> PathBuf {
        let exe = dir.join("X.app/Contents/MacOS/X");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "").unwrap();
        launch_services::unquarantine(&dir.join("X.app"));
        exe
    }

    /// After the late start [`late_open`] queued came: whether a process
    /// still runs on `profile` 5 s later. Kills it either way.
    #[cfg(target_os = "macos")]
    async fn late_start_left_running(late: &Path, profile: &Path) -> bool {
        let needle = format!("--user-data-dir={}", profile.display());
        let running = |needle: &str| {
            !std::process::Command::new("pgrep")
                .args(["-f", "--", needle])
                .output()
                .unwrap()
                .stdout
                .is_empty()
        };
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while !late.exists() && std::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(late.exists(), "the late start never came");
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while running(&needle) && std::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let left = running(&needle);
        let _ = std::process::Command::new("pkill")
            .args(["-9", "-f", "--", &needle])
            .status();
        left
    }

    /// LaunchServices may start the browser after `open` was killed at the
    /// deadline (its request stays queued): one that comes up then, on the
    /// profile given up on, is ended too. The stand-in `open` hangs past
    /// the 1 s deadline.
    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_browser_that_launch_services_starts_late_is_ended() {
        // Under a loaded `make check` the stand-in `open` can be killed at
        // the 1 s deadline before its shell ran at all: no profile named,
        // nothing started late, so that attempt tests nothing. Try again.
        let mut attempt = 0;
        let (dir, late, profile) = loop {
            attempt += 1;
            let dir = tempfile::tempdir().unwrap();
            let exe = bundle(dir.path());
            let (open, profile_file, late) = late_open(dir.path());

            let started = std::time::Instant::now();
            match Session::launch_detached(&open, Duration::from_secs(1), &exe, false, false).await
            {
                Detached::Failed(_) => {}
                Detached::Skipped => return eprintln!("skipping: `ps` cannot run here"),
                Detached::Started(_) => panic!("a hung `open` connected"),
            }
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "{:?}",
                started.elapsed()
            );
            match std::fs::read_to_string(&profile_file) {
                Ok(profile) => break (dir, late, PathBuf::from(profile)),
                Err(e) if attempt < 3 => eprintln!("the stand-in `open` never ran ({e}); again"),
                Err(e) => panic!("the stand-in `open` never ran in {attempt} attempts: {e}"),
            }
        };
        let _dir = dir;
        assert!(
            !late_start_left_running(&late, &profile).await,
            "the browser that started late was left running"
        );
        assert!(
            profile.join(OPENING).exists(),
            "the profile was not kept, marked, for the next sweep"
        );
        let _ = std::fs::remove_dir_all(&profile);
    }

    /// A render cancelled while it waits for `open` (a media task's Cancel,
    /// an export whose client went away) drops the launch midway: what
    /// LaunchServices starts on its profile afterwards is ended as well,
    /// and the profile stays marked for the next sweep.
    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_render_cancelled_while_launch_services_opens_ends_the_late_browser() {
        if profile_users_checked(Path::new("/nowhere")).is_none() {
            return eprintln!("skipping: `ps` cannot run here");
        }
        let dir = tempfile::tempdir().unwrap();
        let exe = bundle(dir.path());
        let (open, profile_file, late) = late_open(dir.path());

        let mut launch = Box::pin(Session::launch_detached(
            &open,
            Duration::from_secs(20),
            &exe,
            false,
            false,
        ));
        // Cancelled once `open` runs, as a user would while it waits.
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while !std::fs::read_to_string(&profile_file).is_ok_and(|p| !p.is_empty()) {
            assert!(std::time::Instant::now() < until, "`open` never ran");
            let step = tokio::time::timeout(Duration::from_millis(50), &mut launch).await;
            assert!(step.is_err(), "the launch ended before it was cancelled");
        }
        drop(launch);
        let profile = PathBuf::from(std::fs::read_to_string(&profile_file).unwrap());
        assert!(
            !late_start_left_running(&late, &profile).await,
            "the browser that started after the cancel was left running"
        );
        assert!(
            profile.join(OPENING).exists(),
            "the profile was not kept, marked, for the next sweep"
        );
        let _ = std::fs::remove_dir_all(&profile);
    }
}
