//! The bridge in a real browser (spec 5.7 M4): headless Chrome from this
//! machine drives a bundled deck through `od:slide`, real keys and the
//! redirect guard. The host page embeds the injected document as a sandboxed
//! srcDoc iframe, like the app does. All network is blackholed.
//!
//! Needs Chrome/Edge/Chromium (standard paths or `OD_CHROME_PATH`). Without
//! one the test fails; set `OD_SKIP_BROWSER_TESTS=1` to skip it explicitly.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use chromiumoxide::cdp::browser_protocol::input::{
    DispatchKeyEventParams, DispatchKeyEventType, DispatchMouseEventParams, DispatchMouseEventType,
    MouseButton,
};
use chromiumoxide::layout::Point;
use chromiumoxide::{Browser, BrowserConfig, Page};
use futures_util::StreamExt;
use od_preview::inject_bridge_keyed;
use serde_json::{Value, json};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const FRAME_W: u32 = 1280;
const FRAME_H: u32 = 720;

/// The longest one CDP call may take; the page waits in it last at most
/// 10 s. chromiumoxide 0.9.1 never gives up on a page promise that does not
/// settle (its 30 s request limit does not cover one), nor on a call after
/// Chrome went away: without this a stalled page hangs the test until CI
/// cancels the job (macos-15, 2026-11-19). Under that 30 s, so a page that
/// blocks its main thread ends here, with the diagnosis and the retry,
/// not with chromiumoxide's bare "Request timed out".
const STEP_LIMIT: Duration = Duration::from_secs(25);
/// Marks a step that ran past its limit (see [`Harness::stalled`]).
const STALLED: &str = "stalled:";

/// The browser the app's own export finds (`OD_CHROME_PATH`, the usual
/// places on macOS, Linux and Windows, then `PATH`).
fn chrome_path() -> Option<PathBuf> {
    od_render_cdp::find_chrome().ok()
}

/// Host page: one sandboxed iframe plus helpers that record every message
/// the bridge posts. The frame is taller than the window shows, so the host
/// must not scroll by input: a wheel the frame missed moved the host 47 px,
/// and each press after it landed 47 px lower in the frame (run 51496085334:
/// a double-click under the heading). `scrollTo` still moves it.
const HOST: &str = r#"<!doctype html><html><head><style>html{overflow:hidden}body{margin:0}</style></head><body>
<iframe id="f" sandbox="allow-scripts allow-forms" style="border:0;width:__W__px;height:__H__px"></iframe>
<script>
  window.__msgs = [];
  const frame = document.getElementById('f');
  // Mouse presses and keys the host page itself received (a press meant
  // for the frame that lands here names `f` or `BODY`).
  window.__hostDowns = [];
  document.addEventListener('mousedown', (e) => window.__hostDowns.push(e.target.id || e.target.tagName), true);
  window.__hostKeys = [];
  document.addEventListener('keydown', (e) => window.__hostKeys.push(e.key), true);
  document.addEventListener('beforeinput', (e) => window.__hostKeys.push('input:' + e.data), true);
  // Test hook: the next message of a type named here is recorded that many
  // ms late, as when a CDP call runs ahead of a message still queued.
  window.__late = {};
  window.addEventListener('message', (e) => {
    if (e.source !== frame.contentWindow) return;
    const late = e.data && window.__late[e.data.type];
    if (!late) return window.__msgs.push(e.data);
    delete window.__late[e.data.type];
    setTimeout(() => window.__msgs.push(e.data), late);
  });
  // The frame's `load` events since the last `__load`: a wait that times
  // out says whether the document loaded at all.
  window.__frameLoads = 0;
  frame.addEventListener('load', () => window.__frameLoads++);
  window.__load = (html) => { window.__msgs = []; window.__frameLoads = 0; frame.srcdoc = html; return true; };
  // As bytes from a URL, like the daemon serves it (BOM, quirks mode).
  window.__loadUrl = (html) => {
    window.__msgs = [];
    window.__frameLoads = 0;
    frame.removeAttribute('srcdoc');
    frame.src = 'data:text/html;charset=utf-8,' + encodeURIComponent(html);
    return true;
  };
  window.__send = (msg) => { frame.contentWindow.postMessage(msg, '*'); return true; };
  // The messages from index `since` on, as `type` or `type=active`.
  window.__seen = (since) => window.__msgs.slice(since).map((m) =>
    m && m.active !== undefined ? m.type + '=' + m.active : m && m.type);
  // First message of `type` at index >= since that passes `pred`.
  // Every poll of `__after` counts: a stalled step shows whether the
  // page's timers still run. A timeout says what came instead and the
  // longest gap between two polls (the page itself held up, or the frame
  // sent nothing).
  window.__ticks = 0;
  window.__after = (type, since, pred, ms) => new Promise((resolve, reject) => {
    const t0 = Date.now();
    let last = t0;
    let gap = 0;
    (function tick() {
      window.__ticks++;
      const now = Date.now();
      gap = Math.max(gap, now - last);
      last = now;
      for (let i = since; i < window.__msgs.length; i++) {
        const m = window.__msgs[i];
        if (m && m.type === type && (!pred || pred(m))) return resolve(m);
      }
      if (now - t0 > ms) {
        return reject(new Error('timeout waiting for ' + type + ' in ' + ms + ' ms; seen: ' +
          JSON.stringify(window.__seen(since).slice(-20)) + '; longest gap between polls ' +
          gap + ' ms; frame loads since the last load call: ' + window.__frameLoads));
      }
      setTimeout(tick, 10);
    })();
  });
  // Once the frame has the focus, as this page sees it.
  window.__frameFocused = (ms) => new Promise((resolve, reject) => {
    const t0 = Date.now();
    (function tick() {
      if (document.activeElement === frame) return resolve(true);
      if (Date.now() - t0 > ms) return reject(new Error('the frame got no focus in ' + ms + ' ms'));
      setTimeout(tick, 5);
    })();
  });
  // The deck's state after `msg`, with what came since (`seen`).
  window.__nav = async (msg) => {
    const since = window.__msgs.length;
    window.__send(Object.assign({ type: 'od:slide', protocolVersion: 1 }, msg));
    const active = (await window.__after('od:slide-state', since, null, 8000)).active;
    return { active, seen: window.__seen(since) };
  };
</script></body></html>"#;

/// `cargo test` (CI on Windows) runs the tests of this file in one process,
/// one per core, and each has a Chrome: five at once held each other up past
/// [`STEP_LIMIT`] on a 4-core runner. nextest gives each test a process.
static CHROMES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);

struct Harness {
    browser: Browser,
    page: Page,
    /// Chrome's own process, for the diagnosis of a stalled step.
    chrome_pid: Option<u32>,
    /// Bound of each step: [`STEP_LIMIT`], less in a test of the bound.
    step_limit: Duration,
    /// The document in the frame takes input ([`Self::frame_takes_input`]).
    takes_input: AtomicBool,
    _profile: tempfile::TempDir,
    /// Holds the host page file.
    _host: tempfile::TempDir,
    /// One of [`CHROMES`], dropped after the browser.
    _turn: tokio::sync::SemaphorePermit<'static>,
}

/// The `file://` URL of `path` (absolute; on Windows `C:\…` gives `file:///C:/…`).
fn file_url(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    let mut url = String::from("file://");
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

#[test]
fn file_urls_have_three_slashes_and_escape_the_rest() {
    assert_eq!(
        file_url(Path::new("/tmp/a b/h.html")),
        "file:///tmp/a%20b/h.html"
    );
    assert_eq!(
        file_url(Path::new(r"C:\Users\RUNNER~1\h.html")),
        "file:///C:/Users/RUNNER~1/h.html"
    );
}

impl Harness {
    async fn start() -> Option<Self> {
        let Some(chrome) = chrome_path() else {
            assert!(
                std::env::var("OD_SKIP_BROWSER_TESTS").is_ok_and(|v| v == "1"),
                "no Chrome/Edge/Chromium found: set OD_CHROME_PATH, or OD_SKIP_BROWSER_TESTS=1 to skip"
            );
            eprintln!("skipping: no Chrome and OD_SKIP_BROWSER_TESTS=1");
            return None;
        };
        let turn = CHROMES.acquire().await.unwrap();
        let profile = tempfile::tempdir().unwrap();
        let mut config = BrowserConfig::builder();
        // Inside another sandbox (sandbox-exec) Chrome cannot start its own.
        if !od_render_cdp::chrome_sandbox_works(&chrome) {
            config = config.no_sandbox();
        }
        let config = config
            .chrome_executable(chrome)
            .user_data_dir(profile.path())
            .new_headless_mode()
            .window_size(FRAME_W + 100, FRAME_H + 100)
            .viewport(None)
            // No network: every hostname resolves to nothing.
            .arg(("host-resolver-rules", "MAP * ~NOTFOUND"))
            .build()
            .unwrap();
        let (mut browser, mut handler) = within("launching Chrome", Browser::launch(config))
            .await
            .unwrap();
        // A lost connection is the lead when a step stalls next.
        tokio::spawn(async move {
            while let Some(event) = handler.next().await {
                if let Err(e) = event {
                    eprintln!("CDP connection: {e}");
                }
            }
        });
        let chrome_pid = browser.get_mut_child().and_then(|c| c.as_mut_inner().id());
        let page = within("opening a page", browser.new_page("about:blank"))
            .await
            .unwrap();
        let host = HOST
            .replace("__W__", &FRAME_W.to_string())
            .replace("__H__", &FRAME_H.to_string());
        // From a file, not `set_content` on `about:blank`: there Chrome 158
        // on macOS stops once the sandboxed frame is created
        // (`a_sandboxed_frame_leaves_chrome_running`).
        let host_dir = tempfile::tempdir().unwrap();
        let host_file = host_dir.path().join("host.html");
        std::fs::write(&host_file, host).unwrap();
        within("loading the host page", page.goto(file_url(&host_file)))
            .await
            .unwrap();
        Some(Self {
            _turn: turn,
            browser,
            page,
            chrome_pid,
            step_limit: STEP_LIMIT,
            takes_input: AtomicBool::new(false),
            _profile: profile,
            _host: host_dir,
        })
    }

    async fn eval(&self, js: &str) -> Value {
        let what = js.chars().take(120).collect::<String>();
        self.step(&what, self.page.evaluate(js))
            .await
            .unwrap_or_else(|e| panic!("{what}: {e}"))
            .into_value()
            .unwrap_or(Value::Null)
    }

    /// Runs one CDP call within [`Self::step_limit`].
    async fn step<T>(&self, what: &str, call: impl Future<Output = T>) -> T {
        match tokio::time::timeout(self.step_limit, call).await {
            Ok(v) => v,
            Err(_) => self.stalled(what, self.step_limit).await,
        }
    }

    /// Waits until Chrome gives the frame the input over it. For a while
    /// after a load it gives it to the host page: a wheel scrolled the host,
    /// a press and the key after it never reached the deck. Moves the mouse
    /// until the bridge reports it (`od:hover`), then turns that mode off.
    async fn frame_takes_input(&self) {
        let since = self.msg_count().await;
        self.eval("window.__send({ type: 'od:select-mode', enabled: true })")
            .await;
        let started = Instant::now();
        for x in [5.0, 6.0].into_iter().cycle() {
            self.step("move_mouse", self.page.move_mouse(Point { x, y: 5.0 }))
                .await
                .unwrap();
            let hover = format!(
                "window.__after('od:hover', {since}, null, 100).then(() => true, () => false)"
            );
            if self.eval(&hover).await == json!(true) {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_millis(LOAD_MS),
                "the frame took no input"
            );
        }
        // Answered after the mode is off.
        self.eval(&format!(
            "window.__send({{ type: 'od:select-mode', enabled: false }}); \
             window.__send({{ type: 'od:inspect', selector: 'html' }}); \
             window.__after('od:inspect-result', {since}, null, 5000).then(() => true)"
        ))
        .await;
        self.takes_input.store(true, Ordering::Relaxed);
    }

    /// Before [`Self::frame_takes_input`], a press over the frame can go to
    /// the host page.
    fn assert_takes_input(&self) {
        assert!(
            self.takes_input.load(Ordering::Relaxed),
            "call frame_takes_input after the load"
        );
    }

    async fn click(&self, at: Point) {
        self.assert_takes_input();
        self.step("click", self.page.click(at)).await.unwrap();
    }

    async fn double_click(&self, at: Point) {
        self.assert_takes_input();
        for count in [1, 2] {
            for ty in [
                DispatchMouseEventType::MousePressed,
                DispatchMouseEventType::MouseReleased,
            ] {
                let cmd = DispatchMouseEventParams::builder()
                    .r#type(ty)
                    .x(at.x)
                    .y(at.y)
                    .button(MouseButton::Left)
                    .click_count(count)
                    .build()
                    .unwrap();
                self.execute(cmd).await;
            }
        }
    }

    /// Scrolls by `down` px at `at`, a point of the host page: not only over
    /// the frame, so no [`Self::assert_takes_input`].
    async fn wheel(&self, at: Point, down: f64) {
        let cmd = DispatchMouseEventParams::builder()
            .r#type(DispatchMouseEventType::MouseWheel)
            .x(at.x)
            .y(at.y)
            .delta_x(0.0)
            .delta_y(down)
            .build()
            .unwrap();
        self.execute(cmd).await;
    }

    async fn execute<C: chromiumoxide::types::Command>(&self, cmd: C) {
        let method = cmd.identifier();
        self.step(&method, self.page.execute(cmd)).await.unwrap();
    }

    /// Fails a step that ran past `waited`, with what the page and Chrome
    /// were doing: whether the page still answers, its timers run (the
    /// `__after` polls, read 1 s apart) and Chrome's process is there.
    async fn stalled(&self, what: &str, waited: Duration) -> ! {
        const PROBE: &str = "JSON.stringify({ visibility: document.visibilityState, \
            ticks: window.__ticks, msgs: window.__msgs.length })";
        let mut page = Vec::new();
        for _ in 0..2 {
            let seen = match tokio::time::timeout(Duration::from_secs(5), self.page.evaluate(PROBE))
                .await
            {
                Ok(Ok(v)) => v.into_value::<String>().unwrap_or_default(),
                Ok(Err(e)) => format!("error: {e}"),
                Err(_) => "no answer in 5 s".to_owned(),
            };
            page.push(seen);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        panic!(
            "{STALLED} {what} gave no answer in {waited:?}; page (1 s apart): {page:?}; Chrome: {}",
            process_state(self.chrome_pid)
        );
    }

    async fn load(&self, html: &str) {
        self.load_keyed(html, None).await;
    }

    async fn load_keyed(&self, html: &str, key: Option<&str>) {
        let doc =
            String::from_utf8(inject_bridge_keyed(html.as_bytes(), None, key).unwrap()).unwrap();
        self.takes_input.store(false, Ordering::Relaxed);
        self.eval(&format!(
            "window.__load({})",
            serde_json::to_string(&doc).unwrap()
        ))
        .await;
    }

    async fn wait(&self, ty: &str, pred: &str, ms: u64) -> Value {
        self.eval(&format!("window.__after({ty:?}, 0, {pred}, {ms})"))
            .await
    }

    async fn msg_count(&self) -> u64 {
        self.eval("window.__msgs.length").await.as_u64().unwrap()
    }

    /// Sends `od:slide` with `msg` and returns the first state after it.
    /// What came since goes to stderr, shown when the test fails.
    async fn nav(&self, msg: Value) -> i64 {
        let got = self.eval(&format!("window.__nav({msg})")).await;
        eprintln!("nav {msg}: seen {}", got["seen"]);
        got["active"]
            .as_i64()
            .unwrap_or_else(|| panic!("no state after {msg}: {got}"))
    }

    /// Waits for `od:deck-ready` and the slide state the bridge posts right
    /// after it. The two are separate messages: one waits for both before
    /// [`Self::nav`], or that state (slide 0), arriving after `nav` took
    /// its start, is taken for the answer (ubuntu CI, runs 46916123557 and
    /// 46623858224: `go 2` gave 0).
    async fn deck_ready(&self, ms: u64) -> Value {
        let ready = self.wait("od:deck-ready", "null", ms).await;
        self.wait("od:slide-state", "null", ms).await;
        ready
    }

    /// Presses a real key inside the frame and waits for the deck to report
    /// `expect`.
    async fn key(&self, key: &str, expect: i64) {
        let since = self.msg_count().await;
        self.press(key).await;
        let pred = format!("(m) => m.active === {expect}");
        let got = self
            .eval(&format!(
                "window.__after('od:slide-state', {since}, {pred}, 8000).then((m) => m.active, String)"
            ))
            .await;
        if got != json!(expect) {
            panic!("after {key}: {got}; host: {}", self.host_input().await);
        }
    }

    /// The presses, keys and focus the host page got, and where it shows the
    /// frame: for a step whose input the frame did not get.
    async fn host_input(&self) -> Value {
        self.eval(
            "JSON.stringify({ downs: window.__hostDowns, keys: window.__hostKeys, \
             active: document.activeElement.id || document.activeElement.tagName, \
             focused: document.hasFocus(), \
             frameTop: document.getElementById('f').getBoundingClientRect().top })",
        )
        .await
    }

    /// Raw CDP key press into the focused frame. chromiumoxide's
    /// `press_key` also sends a native key code, which macOS Chrome reads
    /// as a different key (Escape opened chrome://settings/help).
    async fn press(&self, key: &str) {
        let vk = match key {
            "Escape" => 27,
            "End" => 35,
            "Home" => 36,
            "ArrowLeft" => 37,
            "ArrowRight" => 39,
            "Shift" => 16,
            "Meta+c" => 67,
            _ => panic!("unmapped key {key}"),
        };
        let (key, modifiers) = match key.strip_prefix("Meta+") {
            Some(key) => (key, 4),
            None => (key, 0),
        };
        // Focus the frame's document first. The click is answered before
        // Chrome has moved the focus: a key sent then goes to the host page.
        self.click(Point { x: 5.0, y: 5.0 }).await;
        self.eval("window.__frameFocused(5000)").await;
        for ty in [
            DispatchKeyEventType::RawKeyDown,
            DispatchKeyEventType::KeyUp,
        ] {
            let cmd = DispatchKeyEventParams::builder()
                .r#type(ty)
                .key(key)
                .code(key)
                .modifiers(modifiers)
                .windows_virtual_key_code(vk)
                .build()
                .unwrap();
            self.execute(cmd).await;
        }
    }

    async fn close(mut self) {
        let _ = within("closing Chrome", self.browser.close()).await;
        let _ = within("waiting for Chrome to exit", self.browser.wait()).await;
    }
}

/// A call outside a [`Harness`] (start, close) within [`STEP_LIMIT`].
async fn within<T>(what: &str, call: impl Future<Output = T>) -> T {
    tokio::time::timeout(STEP_LIMIT, call)
        .await
        .unwrap_or_else(|_| panic!("{STALLED} {what} took over {STEP_LIMIT:?}"))
}

/// `ps` on Chrome's process: its state and age, `gone`, or why unknown.
/// Unix only: Windows has no such `ps` (Git's answers "gone" for a running
/// Chrome, CI 2026-11-20).
fn process_state(pid: Option<u32>) -> String {
    let Some(pid) = pid else {
        return "pid unknown".to_owned();
    };
    if cfg!(not(unix)) {
        return format!("pid {pid}, state not checked on this OS");
    }
    match std::process::Command::new("ps")
        .args(["-o", "stat=,etime=", "-p", &pid.to_string()])
        .output()
    {
        Ok(out) if out.status.success() => {
            format!("pid {pid} {}", String::from_utf8_lossy(&out.stdout).trim())
        }
        Ok(_) => format!("pid {pid} gone"),
        Err(e) => format!("pid {pid}, no ps: {e}"),
    }
}

fn template(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../content/design-templates")
        .join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// One pass takes about 35 s. Chrome very rarely stalls with no error (one
/// of 67 pre-merge `make check` runs on 2026-11-01 hung here until the
/// 15 minute limit; two macos-15 CI runs on 2026-11-19 stalled from the
/// start): a pass that stalls, a step past [`STEP_LIMIT`] or the whole pass
/// past this long, is dropped (which kills its Chrome) and run once more on
/// a fresh browser.
const PASS_LIMIT: Duration = Duration::from_secs(150);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bridge_in_headless_chrome() {
    for attempt in 1..=2 {
        let mut pass = tokio::spawn(bridge_pass());
        let why = match tokio::time::timeout(PASS_LIMIT, &mut pass).await {
            Ok(Ok(())) => return,
            Ok(Err(e)) if e.is_panic() => {
                let payload = e.into_panic();
                let msg = panic_message(&*payload);
                if !msg.starts_with(STALLED) {
                    std::panic::resume_unwind(payload);
                }
                msg
            }
            Ok(Err(e)) => panic!("bridge pass: {e}"),
            Err(_) => {
                pass.abort();
                format!("{STALLED} the pass took over {PASS_LIMIT:?}")
            }
        };
        if attempt == 1 {
            eprintln!("{why}\nretrying on a fresh Chrome");
        } else {
            panic!("bridge pass stalled twice; the second time: {why}");
        }
    }
}

/// What `msg` says after `Chrome: pid <n>`, when it names a pid.
fn after_chrome_pid(msg: &str) -> Option<&str> {
    let (_, rest) = msg.split_once("Chrome: pid ")?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    (digits > 0).then(|| &rest[digits..])
}

/// `msg` holds `Chrome: pid <n> <state>` as `ps` prints it (`S`, `R`…),
/// not `pid unknown`, `pid <n> gone` or `pid <n>, no ps: …`.
fn ps_saw_chrome(msg: &str) -> bool {
    after_chrome_pid(msg).is_some_and(|after| {
        let mut after = after.chars();
        after.next() == Some(' ') && after.next().is_some_and(|c| c.is_ascii_uppercase())
    })
}

/// `msg` names Chrome's pid and does not say it is gone: `ps` saw it
/// running, or could not run (inside `sandbox-exec`, as the maintainer's
/// check runs) or is not used on this OS.
fn chrome_not_gone(msg: &str) -> bool {
    ps_saw_chrome(msg)
        || after_chrome_pid(msg).is_some_and(|after| {
            after.starts_with(", no ps: ") || after.starts_with(", state not checked on this OS")
        })
}

#[test]
fn only_a_running_chrome_counts_as_seen_by_ps() {
    assert!(ps_saw_chrome("x; Chrome: pid 29183 S 00:05"));
    assert!(ps_saw_chrome("Chrome: pid 7 Rs+ 01:00"));
    for no in [
        "Chrome: pid unknown",
        "Chrome: pid 29183 gone",
        "Chrome: pid 29183, no ps: denied",
        "Chrome: pid 7, no ps: Operation not permitted",
        "Chrome: pid 7, state not checked on this OS",
        "Chrome: pid  S",
        "no Chrome here",
    ] {
        assert!(!ps_saw_chrome(no), "{no}");
    }
    // Where `ps` cannot run or is not used, the pid is all there is.
    for yes in [
        "Chrome: pid 29183 S 00:05",
        "Chrome: pid 7, no ps: Operation not permitted",
        "Chrome: pid 7, state not checked on this OS",
    ] {
        assert!(chrome_not_gone(yes), "{yes}");
    }
    for no in [
        "Chrome: pid unknown",
        "Chrome: pid 29183 gone",
        "Chrome: pid , no ps: x",
        "no Chrome here",
    ] {
        assert!(!chrome_not_gone(no), "{no}");
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

/// A page promise that never settles fails its step within the limit and
/// says what stalled and whether the page and Chrome still answer:
/// chromiumoxide would wait for it forever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_promise_that_never_settles_fails_in_time() {
    let Some(mut h) = Harness::start().await else {
        return;
    };
    h.step_limit = Duration::from_secs(2);
    let h = std::sync::Arc::new(h);
    let step = tokio::spawn({
        let h = h.clone();
        async move {
            h.eval("new Promise(() => {})").await;
        }
    });
    let done = tokio::time::timeout(Duration::from_secs(20), step)
        .await
        .expect("a step whose page promise never settles hung");
    let msg = panic_message(&*done.expect_err("the step passed").into_panic());
    assert!(msg.starts_with(STALLED), "{msg}");
    assert!(
        msg.contains("new Promise(() => {})"),
        "names the step: {msg}"
    );
    // The page itself still answers, and Chrome is not gone: `ps` saw it
    // running where `ps` runs (not inside `sandbox-exec`, not on Windows).
    assert!(msg.contains("visible"), "{msg}");
    assert!(chrome_not_gone(&msg), "{msg}");
    if cfg!(unix) && !msg.contains(", no ps: ") {
        assert!(ps_saw_chrome(&msg), "{msg}");
    }
    if let Ok(h) = std::sync::Arc::try_unwrap(h) {
        h.close().await;
    }
}

/// The host page is on a real origin (`file://`), as the app's UI is on
/// `http://127.0.0.1`, never on `about:blank`: Chrome 158 on macOS stops
/// its browser process (a CHECK on the main thread) as soon as a page on
/// `about:blank` creates a sandboxed frame, so every step after the first
/// `__load` stalled (macos-15 image 20261118, nightly 2026-11-21). A frame
/// loads there and Chrome still answers afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sandboxed_frame_leaves_chrome_running() {
    let Some(h) = Harness::start().await else {
        return;
    };
    assert_eq!(h.eval("location.protocol").await, json!("file:"));
    let loaded = h
        .eval(
            "new Promise((resolve) => { \
               document.getElementById('f').onload = () => resolve(true); \
               window.__load('<!doctype html><p>hi</p>'); })",
        )
        .await;
    assert_eq!(loaded, json!(true));
    // Chrome 158 stopped within a second of the frame; a stopped Chrome
    // fails the step as `stalled:`, with its process state.
    for _ in 0..4 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(h.eval("1 + 1").await, json!(2));
    }
    h.close().await;
}

/// A wheel over the host page, as when the frame does not take it yet,
/// leaves the frame where it is: a press at a point of the frame lands there
/// (run 51496085334: the double-click fell 47 px under the heading).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wheel_on_the_host_page_moves_no_press() {
    let Some(h) = Harness::start().await else {
        return;
    };
    let beside = f64::from(FRAME_W) + 20.0;
    h.wheel(
        Point {
            x: beside,
            y: 100.0,
        },
        400.0,
    )
    .await;
    edit_key_stays_with_the_bridge(&h).await;
    h.close().await;
}

/// Input waits for a frame that does not take it yet: here the host page
/// gets what is over the frame for 600 ms, as Chrome does for a while after
/// a load. The key after the click then reaches the deck, not the host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn input_waits_until_the_frame_takes_it() {
    let Some(h) = Harness::start().await else {
        return;
    };
    // Before the load: turned off under a frame on screen, Chrome gives a
    // while one event to the host and the next to the frame.
    h.eval("document.getElementById('f').style.pointerEvents = 'none'; true")
        .await;
    h.load(&template("simple-deck/example.html")).await;
    h.deck_ready(10_000).await;
    h.step("click", h.page.click(Point { x: 5.0, y: 5.0 }))
        .await
        .unwrap();
    assert_ne!(h.eval("window.__hostDowns").await, json!([]));
    h.eval(
        "window.__hostDowns = []; \
         setTimeout(() => { document.getElementById('f').style.pointerEvents = ''; }, 600); true",
    )
    .await;
    h.frame_takes_input().await;
    h.key("End", 5).await;
    assert_eq!(h.eval("window.__hostDowns").await, json!([]));
    h.close().await;
}

async fn bridge_pass() {
    let Some(h) = Harness::start().await else {
        return;
    };
    deck_navigation(&h).await;
    keyless_deck_and_foreign_messages(&h).await;
    a_late_first_state_is_no_answer(&h).await;
    late_decks_are_announced(&h).await;
    carousels_are_not_decks(&h).await;
    selection_snapshot_and_size(&h).await;
    pins_follow_their_elements(&h).await;
    storage_shim(&h).await;
    inspect_prints_survive_scripts(&h).await;
    find_names_the_element_that_holds_the_match(&h).await;
    edit_key_stays_with_the_bridge(&h).await;
    bridge_runs_before_any_author_markup(&h).await;
    host_reloads_are_not_a_loop(&h).await;
    reload_loops_are_stopped(&h).await;
    h.close().await;
}

async fn deck_navigation(h: &Harness) {
    h.load(&template("simple-deck/example.html")).await;
    let ready = h.deck_ready(10_000).await;
    assert_eq!(ready["count"], 6, "{ready}");
    assert_eq!(ready["protocolVersion"], 1);
    let first = h.wait("od:slide-state", "null", 5_000).await;
    assert_eq!(
        (first["active"].as_i64(), first["count"].as_i64()),
        (Some(0), Some(6))
    );

    let steps: [(Value, i64); 10] = [
        (json!({ "action": "next" }), 1),
        (json!({ "action": "next" }), 2),
        (json!({ "action": "prev" }), 1),
        (json!({ "action": "go", "index": 4 }), 4),
        (json!({ "action": "go", "index": 99 }), 5),
        (json!({ "action": "next" }), 5),
        (json!({ "action": "first" }), 0),
        (json!({ "action": "prev" }), 0),
        (json!({ "action": "last" }), 5),
        (json!({ "action": "go", "index": 2 }), 2),
    ];
    for (msg, want) in steps {
        assert_eq!(h.nav(msg.clone()).await, want, "{msg}");
    }

    // Real keyboard inside the frame: Home and End reach both ends.
    h.frame_takes_input().await;
    h.key("Home", 0).await;
    h.key("End", 5).await;
    h.key("ArrowLeft", 4).await;

    let since = h.msg_count().await;
    h.press("Escape").await;
    h.eval(&format!(
        "window.__after('od:esc', {since}, null, 3000).then(() => true)"
    ))
    .await;
}

/// A deck with no keyboard handling falls back to scrolling; `od:slide`
/// posted by the page itself (not the host) is ignored.
async fn keyless_deck_and_foreign_messages(h: &Harness) {
    let html = r"<!doctype html><html><head><style>
      body{margin:0} .slide{height:100vh;box-sizing:border-box;border:1px solid #ccc}
    </style></head><body>
      <section class='slide'>one</section><section class='slide'>two</section>
      <section class='slide'>three</section><section class='slide'>four</section>
      <script>window.postMessage({ type: 'od:slide', action: 'last' }, '*');</script>
    </body></html>";
    h.load(html).await;
    let ready = h.deck_ready(5_000).await;
    assert_eq!(ready["count"], 4);
    // Had the page's own `od:slide` moved the deck, its state would come
    // within 2.2 s: the bridge presses a key, waits 700 ms for the deck
    // (`STEP_TIMEOUT_MS`), scrolls itself and waits at most 1.5 s for the
    // slide to hold (`waitStable`).
    let moved = h
        .eval(
            "window.__after('od:slide-state', 0, (m) => m.active !== 0, 3000)\
             .then((m) => m.active, () => null)",
        )
        .await;
    assert_eq!(moved, Value::Null, "self-posted od:slide navigated");
    let since = h.msg_count().await;
    h.eval("window.__send({ type: 'od:slide-state-request' })")
        .await;
    let state = h
        .eval(&format!(
            "window.__after('od:slide-state', {since}, null, 3000).then(m => m.active)"
        ))
        .await;
    assert_eq!(state, json!(0), "self-posted od:slide must not navigate");

    // The host page scrolled away from the frame stays where it is: the
    // deck scrolls itself, not the page around it (the thumbnail rail).
    h.eval("document.body.style.height = '4000px'; window.scrollTo(0, 1500); true")
        .await;
    assert_eq!(h.nav(json!({ "action": "go", "index": 2 })).await, 2);
    assert_eq!(h.nav(json!({ "action": "prev" })).await, 1);
    assert_eq!(h.nav(json!({ "action": "last" })).await, 3);
    assert_eq!(
        h.eval("window.scrollY").await,
        json!(1500),
        "navigating the deck scrolled the host page"
    );

    // `body` as the deck's own scroll box (`html` not overflow-visible),
    // with smooth scrolling: the jump still lands on the slide at once.
    let body_box = r"<!doctype html><html><head><style>
      html{height:100%;overflow:hidden} body{margin:0;height:100%;overflow-y:auto;scroll-behavior:smooth}
      .slide{height:100vh;box-sizing:border-box;border:1px solid #ccc}
    </style></head><body>
      <section class='slide'>one</section><section class='slide'>two</section>
      <section class='slide'>three</section><section class='slide'>four</section>
    </body></html>";
    h.load_keyed(body_box, Some("body-box")).await;
    let ready = h.deck_ready(5_000).await;
    assert_eq!(ready["count"], 4);
    assert_eq!(h.nav(json!({ "action": "go", "index": 2 })).await, 2);
    assert_eq!(h.nav(json!({ "action": "next" })).await, 3);
    assert_eq!(h.nav(json!({ "action": "first" })).await, 0);
    assert_eq!(
        h.eval("window.scrollY").await,
        json!(1500),
        "navigating a body-scrolled deck scrolled the host page"
    );
    h.eval("document.body.style.height = ''; window.scrollTo(0, 0); true")
        .await;
}

/// A deck that shows one slide at a time, as many templates do: `keys` is
/// the body of its `keydown` handler, with `next()`, `prev()`, `show(i)`,
/// `at` (the slide showing), `last` and `e` at hand. It posts each slide
/// it shows (`test:shown`) and each key it hears (`test:key`).
fn one_at_a_time(slides: usize, body: &str, keys: &str) -> String {
    let sections: String = (0..slides)
        .map(|i| format!("<section class='slide'>slide {i} {body}</section>"))
        .collect();
    format!(
        "<!doctype html><html><head><style>
          body{{margin:0}} .slide{{display:none;height:100vh}} .slide.active{{display:block}}
          .bullet{{opacity:0}} .bullet.in{{opacity:1}}
        </style></head><body>{sections}<script>
          const all = [...document.querySelectorAll('.slide')];
          const last = all.length - 1;
          let at = 0;
          const show = (i) => {{
            at = Math.max(0, Math.min(last, i));
            all.forEach((s, k) => s.classList.toggle('active', k === at));
            parent.postMessage({{ type: 'test:shown', at }}, '*');
          }};
          const next = () => show(at + 1);
          const prev = () => show(at - 1);
          show(0);
          document.addEventListener('keydown', (e) => {{
            parent.postMessage({{ type: 'test:key', key: e.key }}, '*');
            {keys}
          }});
        </script></body></html>"
    )
}

impl Harness {
    /// Loads a deck of [`one_at_a_time`] (or any other) and waits for it.
    async fn load_deck(&self, name: &str, html: &str, count: usize) {
        eprintln!("deck: {name}");
        self.load_keyed(html, Some(name)).await;
        let ready = self.deck_ready(10_000).await;
        assert_eq!(ready["count"], count, "{name}: {ready}");
    }

    /// A command, its answer, and the deck still there a second later.
    async fn nav_and_stay(&self, name: &str, msg: Value, want: i64) {
        assert_eq!(self.nav(msg.clone()).await, want, "{name}: {msg}");
        self.eval("new Promise((r) => setTimeout(r, 1000))").await;
        assert_eq!(self.shown().await, want, "{name}: a second after {msg}");
    }

    /// The slide that shows now.
    async fn shown(&self) -> i64 {
        let since = self.msg_count().await;
        self.eval("window.__send({ type: 'od:slide-state-request' })")
            .await;
        let state = self
            .eval(&format!(
                "window.__after('od:slide-state', {since}, null, 3000)"
            ))
            .await;
        state["active"].as_i64().unwrap()
    }

    /// The `field` of each `test:…` message of type `ty` from `since` on.
    async fn told(&self, ty: &str, field: &str, since: u64) -> Vec<Value> {
        self.eval(&format!(
            "window.__msgs.slice({since}).filter((m) => m && m.type === {ty:?}).map((m) => m.{field})"
        ))
        .await
        .as_array()
        .cloned()
        .unwrap()
    }

    async fn nav_all(&self, name: &str, steps: &[(Value, i64)]) {
        for (msg, want) in steps {
            assert_eq!(self.nav(msg.clone()).await, *want, "{name}: {msg}");
        }
    }
}

const ARROWS: &str = "if (e.key === 'ArrowRight') next(); else if (e.key === 'ArrowLeft') prev();";

fn go(index: usize) -> Value {
    json!({ "action": "go", "index": index })
}

fn act(action: &str) -> Value {
    json!({ "action": action })
}

/// Every control reaches the first and the last slide of a deck that has
/// no Home and End keys (#694).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deck_controls_reach_both_ends_with_arrows_alone() {
    let Some(h) = Harness::start().await else {
        return;
    };
    let both_ends = [
        (act("last"), 9),
        (act("first"), 0),
        // A thumbnail, and the one of the last slide.
        (go(9), 9),
        (act("prev"), 8),
        (act("next"), 9),
        (act("next"), 9),
        (go(1), 1),
        (act("prev"), 0),
        (act("prev"), 0),
    ];
    h.load_deck("arrows", &one_at_a_time(10, "", ARROWS), 10)
        .await;
    h.nav_all("arrows", &both_ends).await;

    // Past the ends it goes round, as `html-ppt-zhangzara-block-frame`.
    let round = "if (e.key === 'ArrowRight') show((at + 1) % 10); \
                 else if (e.key === 'ArrowLeft') show((at + 9) % 10);";
    h.load_deck("round", &one_at_a_time(10, "", round), 10)
        .await;
    h.nav_all("round", &both_ends).await;

    // Its slides come in from the side, in a page that can scroll: the look
    // for a page to scroll leaves it where it was.
    let aside = one_at_a_time(4, "", ARROWS).replace(
        "</style>",
        "body{height:150vh} .slide{display:block;position:absolute;inset:0;opacity:0;transform:translate(0,30px)} \
         .slide.active{opacity:1;transform:none}</style>",
    );
    let aside = aside.replace(
        "show(0);",
        "show(0); addEventListener('message', (e) => e.data === 'where' && \
           parent.postMessage({ type: 'test:where', y: scrollY }, '*'));",
    );
    h.load_deck("aside", &aside, 4).await;
    h.nav_all("aside", &[(act("last"), 3)]).await;
    h.eval("window.__send('where')").await;
    let at = h.wait("test:where", "null", 3_000).await;
    assert_eq!(at["y"], 0, "aside: the page stays scrolled");

    // A strip the deck moves itself, clipped by the page or by a box: the
    // bridge does not scroll it, or the deck would lose its place.
    for (name, clip) in [
        ("page strip", "body"),
        ("body strip", "html,body"),
        ("box strip", "main"),
    ] {
        let strip = format!(
            "<!doctype html><html><head><style>
              html,body{{margin:0;height:100%}} {clip}{{overflow:hidden}} main{{width:100vw}}
              #deck{{display:flex;width:400vw}} .slide{{width:100vw;height:100vh}}
            </style></head><body><main><div id='deck'>
              <section class='slide'>0</section><section class='slide'>1</section>
              <section class='slide'>2</section><section class='slide'>3</section>
            </div></main><script>
              let at = 0;
              document.addEventListener('keydown', (e) => {{
                at = Math.max(0, Math.min(3, at + ({{ ArrowRight: 1, ArrowLeft: -1 }}[e.key] || 0)));
                document.getElementById('deck').style.transform = `translateX(${{-100 * at}}vw)`;
                parent.postMessage({{ type: 'test:shown', at }}, '*');
              }});
            </script></body></html>"
        );
        h.load_deck(name, &strip, 4).await;
        for (msg, want) in [(act("last"), 3), (act("prev"), 2), (act("first"), 0)] {
            let since = h.msg_count().await;
            assert_eq!(h.nav(msg.clone()).await, want, "{name}: {msg}");
            let own = h.told("test:shown", "at", since).await;
            assert_eq!(
                own.last(),
                Some(&json!(want)),
                "{name}: its own place after {msg}"
            );
        }
    }

    // It hears no key for a while after any key, Home and End too, which it
    // has no use for: they must not keep the arrows out (at some of these
    // times they did, each being the first key after every wait).
    for ms in [200, 250, 300] {
        let busy = format!(
            "if (window.busy) return; window.busy = true; \
             setTimeout(() => {{ window.busy = false; }}, {ms}); {ARROWS}"
        );
        let name = format!("busy for {ms} ms");
        h.load_deck(&name, &one_at_a_time(4, "", &busy), 4).await;
        h.nav_all(&name, &[(act("last"), 3), (act("first"), 0), (go(2), 2)])
            .await;
    }

    // The slide changes some time after the key.
    let slow = "if (e.key === 'ArrowRight') setTimeout(next, 150); \
                else if (e.key === 'ArrowLeft') setTimeout(prev, 150);";
    h.load_deck("slow", &one_at_a_time(4, "", slow), 4).await;
    h.nav_all("slow", &[(act("last"), 3), (act("first"), 0), (go(2), 2)])
        .await;
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deck_controls_use_home_and_end() {
    let Some(h) = Harness::start().await else {
        return;
    };
    let ends = "if (e.key === 'End') show(last); else if (e.key === 'Home') show(0);";
    h.load_deck("ends only", &one_at_a_time(5, "", ends), 5)
        .await;
    h.nav_all(
        "ends only",
        &[(act("last"), 4), (act("first"), 0), (go(4), 4), (go(0), 0)],
    )
    .await;
    // Next to the last slide and Previous to the first, from one slide away.
    h.load_deck("two slides", &one_at_a_time(2, "", ends), 2)
        .await;
    h.nav_all("two slides", &[(act("next"), 1), (act("prev"), 0)])
        .await;

    // A deck with End gets there in one step, past no other slide.
    let all_keys = format!("{ends} {ARROWS}");
    h.load_deck("forty", &one_at_a_time(40, "", &all_keys), 40)
        .await;
    for (msg, want) in [(act("last"), 39), (act("first"), 0), (go(39), 39)] {
        let since = h.msg_count().await;
        assert_eq!(h.nav(msg.clone()).await, want, "forty: {msg}");
        let shown = h.told("test:shown", "at", since).await;
        assert_eq!(shown, [json!(want)], "forty: slides shown on {msg}");
    }

    // Deaf while a slide comes in (as `html-ppt-zhangzara-studio`), from the
    // start on: Home and End get there still, past no other slide.
    let busy = format!(
        "if (window.busy || performance.now() < 900) return; window.busy = true; \
         setTimeout(() => {{ window.busy = false; }}, 900); {all_keys}"
    );
    let taken = busy.replacen("if", "e.preventDefault(); if", 1);
    for (name, keys) in [("deaf at times", &busy), ("busy at times", &taken)] {
        h.load_deck(name, &one_at_a_time(9, "", keys), 9).await;
        // Without `preventDefault` the first wait shows a deck with no keys.
        if name == "deaf at times" {
            h.eval("new Promise((r) => setTimeout(r, 900))").await;
        }
        h.nav_all(name, &[(act("last"), 8)]).await;
        // Home, while the slide of End still comes in: pressed again until
        // heard, not walked back slide by slide.
        let since = h.msg_count().await;
        assert_eq!(h.nav(act("first")).await, 0, "{name}: first");
        let shown = h.told("test:shown", "at", since).await;
        assert_eq!(shown, [json!(0)], "{name}: slides shown on first");
        // A slide in the middle is reached from the end that is nearer.
        h.nav_all(name, &[(act("last"), 8)]).await;
        let since = h.msg_count().await;
        assert_eq!(h.nav(go(1)).await, 1, "{name}: go 1");
        let shown = h.told("test:shown", "at", since).await;
        assert!(shown.len() <= 4, "{name}: slides shown on go 1: {shown:?}");
    }

    // Its own smooth scroll passes slides on the way: no arrow comes in
    // between, which would send it elsewhere.
    let smooth = "<!doctype html><html><head><style>
      body{margin:0} .slide{height:100vh}
    </style></head><body>
      <section class='slide'>0</section><section class='slide'>1</section>
      <section class='slide'>2</section><section class='slide'>3</section>
      <script>document.addEventListener('keydown', (e) => {
        parent.postMessage({ type: 'test:key', key: e.key }, '*');
        const to = { End: 3, Home: 0 }[e.key];
        if (to !== undefined) document.querySelectorAll('.slide')[to].scrollIntoView({ behavior: 'smooth' });
      });</script></body></html>";
    h.load_deck("smooth", smooth, 4).await;
    for (msg, want) in [(act("last"), 3), (act("first"), 0)] {
        let since = h.msg_count().await;
        assert_eq!(h.nav(msg.clone()).await, want, "smooth: {msg}");
        let keys = h.told("test:key", "key", since).await;
        assert!(
            keys.iter().all(|k| k == "End" || k == "Home"),
            "smooth: keys on {msg}: {keys:?}"
        );
    }
    h.close().await;
}

/// A deck with no script shows the slide it marks (as the example of
/// `html-ppt-graphify-dark-graph`): the bridge moves the mark. The copies
/// of slides in a deck's own overview are no slides (`html-ppt`'s runtime).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decks_with_no_keys_reach_both_ends() {
    let Some(h) = Harness::start().await else {
        return;
    };
    let marks = "<!doctype html><html><head><style>
      body{margin:0} .slide{position:absolute;inset:0;opacity:0;transform:translate(30px,30px)}
      .slide.is-active{opacity:1;transform:none}
      .overview{display:none}
    </style></head><body>
      <section class='slide is-active'>0</section><section class='slide'>1</section>
      <section class='slide'>2</section>
      <div class='overview'><div class='slide is-active'>0</div><div class='slide is-active'>1</div></div>
    </body></html>";
    h.load_deck("marks", marks, 3).await;
    h.nav_all(
        "marks",
        &[
            (act("last"), 2),
            (act("first"), 0),
            (act("next"), 1),
            (go(2), 2),
            (act("prev"), 1),
            (act("prev"), 0),
        ],
    )
    .await;
    h.close().await;
}

/// An arrow that brings in the next bullet is a step of the deck: Next
/// stops there, the ways to a slide by number go on through the bullets.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deck_steps_in_a_slide_are_no_deaf_deck() {
    let Some(h) = Harness::start().await else {
        return;
    };
    let bullets = "<p class='bullet'>a</p><p class='bullet'>b</p>";
    let keys = "const hidden = all[at].querySelector('.bullet:not(.in)');
         const seen = [...all[at].querySelectorAll('.bullet.in')].pop();
         if (e.key === 'ArrowRight') { if (hidden) hidden.classList.add('in'); else next(); }
         else if (e.key === 'ArrowLeft') { if (seen) seen.classList.remove('in'); else prev(); }";
    h.load_deck("bullets", &one_at_a_time(4, bullets, keys), 4)
        .await;
    for want in [0, 0, 1] {
        let since = h.msg_count().await;
        assert_eq!(h.nav(act("next")).await, want, "bullets: next");
        let pressed = h.told("test:key", "key", since).await;
        assert_eq!(pressed, [json!("ArrowRight")], "bullets: one step a press");
    }
    h.nav_all(
        "bullets",
        &[(act("last"), 3), (act("first"), 0), (go(2), 2), (go(3), 3)],
    )
    .await;
    // The same on a page that scrolls, once an arrow moved it: the bullet is
    // the step, the page is not scrolled past it.
    let page = "<!doctype html><html><head><style>body{margin:0} .slide{height:100vh}</style></head><body>
      <section class='slide'>0</section><section class='slide'>1 <b></b></section><section class='slide'>2</section>
      <script>
        const all = [...document.querySelectorAll('.slide')];
        document.addEventListener('keydown', (e) => {
          const at = Math.round(scrollY / innerHeight);
          const bullet = all[at].querySelector('b:not(.in)');
          if (e.key === 'ArrowRight' && bullet) bullet.classList.add('in');
          else if (e.key === 'ArrowRight' && all[at + 1]) all[at + 1].scrollIntoView({ behavior: 'instant' });
        });
      </script></body></html>";
    h.load_deck("bullets on a page", page, 3).await;
    h.nav_all(
        "bullets on a page",
        &[(act("next"), 1), (act("next"), 1), (act("next"), 2)],
    )
    .await;
    h.close().await;
}

/// Says each key the page hears, before the page's own handlers.
fn with_keys_told(html: &str) -> String {
    html.replacen(
        "<head>",
        "<head><script>addEventListener('keydown', (e) => \
           parent.postMessage({ type: 'test:key', key: e.key }, '*'), true);</script>",
        1,
    )
}

/// A deck that takes the keys and counts, but whose own scroll goes nowhere
/// (`replit-deck`: it scrolls `body`, the viewport is what scrolls), is
/// scrolled as soon as that shows, by each control.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deck_that_counts_but_does_not_scroll_is_scrolled() {
    let Some(h) = Harness::start().await else {
        return;
    };
    let html = with_keys_told(&template("replit-deck/examples/example-atlas.html"));
    h.load_deck("atlas", &html, 3).await;
    for (msg, want) in [
        (act("last"), 2),
        (act("first"), 0),
        (act("next"), 1),
        (act("next"), 2),
        (act("prev"), 1),
        (go(2), 2),
    ] {
        let since = h.msg_count().await;
        assert_eq!(h.nav(msg.clone()).await, want, "atlas: {msg}");
        // One wait of 700 ms, not one for each key left to try.
        let keys = h.told("test:key", "key", since).await;
        assert_eq!(keys.len(), 1, "atlas: keys on {msg}: {keys:?}");
    }
    h.close().await;
}

/// A page that scrolls, with smooth arrows and no Home and End keys
/// (`weekly-update`), jumps to its ends as fast as one with no keys at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deck_that_scrolls_jumps_to_its_ends() {
    let Some(h) = Harness::start().await else {
        return;
    };
    for (name, count) in [
        ("design-templates/weekly-update/example.html", 8),
        ("skills/ppt-keynote/example.html", 7),
    ] {
        let html = with_keys_told(&template(&format!("../{name}")));
        h.load_deck(name, &html, count).await;
        for (msg, want, key) in [(act("last"), count - 1, "End"), (act("first"), 0, "Home")] {
            let since = h.msg_count().await;
            assert_eq!(h.nav(msg.clone()).await, want as i64, "{name}: {msg}");
            let keys = h.told("test:key", "key", since).await;
            assert_eq!(keys, [json!(key)], "{name}: keys on {msg}");
        }
    }

    // A page that only scrolls, with a handler that hears every key: it
    // marks the page, or takes the key. No key moves it, so one is enough.
    for (name, on_key) in [
        ("marks every key", "document.body.classList.add('keys')"),
        ("takes every key", "e.preventDefault()"),
        (
            "changes a slide",
            "document.querySelector('b').textContent = e.key",
        ),
        (
            "changes a slide's own element",
            "document.querySelector('.slide').title = e.key",
        ),
        (
            "counts every key",
            "e.preventDefault(); document.body.dataset.n = e.timeStamp",
        ),
    ] {
        let html = with_keys_told(&format!(
            "<!doctype html><html><head><style>body{{margin:0;overflow-x:hidden}} .slide{{height:100vh}}</style></head><body>
              <section class='slide'>0 <b></b></section><section class='slide'>1</section>
              <section class='slide'>2</section><section class='slide'>3</section>
              <script>document.addEventListener('keydown', (e) => {{ {on_key}; }});</script></body></html>"
        ));
        h.load_deck(name, &html, 4).await;
        for (msg, want) in [
            (act("next"), 1),
            (act("last"), 3),
            (act("prev"), 2),
            (go(1), 1),
            (act("first"), 0),
        ] {
            let since = h.msg_count().await;
            assert_eq!(h.nav(msg.clone()).await, want, "{name}: {msg}");
            let keys = h.told("test:key", "key", since).await;
            assert_eq!(keys.len(), 1, "{name}: keys on {msg}: {keys:?}");
        }
    }
    h.close().await;
}

/// A deck that keeps its own slide number and scrolls to it on an arrow does
/// not see that the page was scrolled (#708): each control still goes from
/// the slide that shows, and stays there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deck_that_counts_goes_on_from_the_slide_shown() {
    let Some(h) = Harness::start().await else {
        return;
    };
    // `away`: the page is scrolled to its slide 6 by its user.
    let away = "<script>addEventListener('message', (e) => e.data === 'away' && \
         document.querySelectorAll('.slide')[5].scrollIntoView({ behavior: 'instant', block: 'center' }));</script></body>";
    let keynote = template("../skills/ppt-keynote/example.html").replacen("</body>", away, 1);
    let instant = keynote.replacen("behavior:'smooth'", "behavior:'instant'", 1);
    assert_ne!(instant, keynote);
    for (name, html) in [("smooth", &keynote), ("instant", &instant)] {
        // Right after Last, and with a number of its own that is not 0.
        for before in [0, 2] {
            let name = format!("{name} after {before} Next");
            h.load_deck(&name, html, 7).await;
            for at in 1..=before {
                h.nav_all(&name, &[(act("next"), at)]).await;
            }
            h.nav_and_stay(&name, act("last"), 6).await;
            h.nav_and_stay(&name, act("prev"), 5).await;
            h.nav_all(&name, &[(act("prev"), 4), (act("next"), 5)])
                .await;
            // Known by now to count: the way there passes no other slide.
            h.nav_all(&name, &[(act("last"), 6)]).await;
            h.nav_and_stay(&name, act("prev"), 5).await;
            h.nav_all(&name, &[(act("first"), 0)]).await;
            h.nav_and_stay(&name, act("next"), 1).await;
        }
        h.load_deck(name, html, 7).await;
        h.nav_all(name, &[(act("last"), 6)]).await;
        h.nav_and_stay(name, go(3), 3).await;
        h.load_deck(name, html, 7).await;
        h.eval("window.__send('away')").await;
        h.eval("new Promise((r) => setTimeout(r, 300))").await;
        h.nav_and_stay(name, act("prev"), 4).await;
    }

    // A deck that reads its place from the page, and moves two slides an
    // arrow: it does not count, and is left on the slide it went to.
    let pairs = "<!doctype html><html><head><style>body{margin:0} .slide{height:100vh}</style></head><body>
      <section class='slide'>0</section><section class='slide'>1</section><section class='slide'>2</section>
      <section class='slide'>3</section><section class='slide'>4</section><section class='slide'>5</section>
      <script>
        document.addEventListener('keydown', (e) => {
          const to = Math.round(scrollY / innerHeight) + ({ ArrowRight: 2, ArrowLeft: -2 }[e.key] || 0);
          document.querySelectorAll('.slide')[to]?.scrollIntoView({ behavior: 'smooth' });
        });
      </script></body></html>";
    h.load_deck("pairs", pairs, 6).await;
    h.nav_all("pairs", &[(act("last"), 5)]).await;
    h.nav_and_stay("pairs", act("prev"), 3).await;
    h.close().await;
}

/// A key that the user presses in such a deck does not hide that its number is
/// another one: one the deck does not hear (Shift, a copy) leaves the number
/// as it is, an arrow takes the deck along (#708).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_of_the_user_in_a_deck_that_counts_loses_no_slide() {
    let Some(h) = Harness::start().await else {
        return;
    };
    let keynote = template("../skills/ppt-keynote/example.html");
    for key in ["Shift", "Meta+c", "ArrowRight", "ArrowLeft"] {
        h.load_deck(key, &keynote, 7).await;
        h.frame_takes_input().await;
        for known in [false, true] {
            // Previous after Last tells that the deck counts.
            if known {
                h.nav_all(key, &[(act("last"), 6), (act("prev"), 5)]).await;
                h.nav_and_stay(key, act("first"), 0).await;
            }
            h.nav_and_stay(key, act("last"), 6).await;
            h.press(key).await;
            h.eval("new Promise((r) => setTimeout(r, 1000))").await;
            let shown = h.shown().await;
            assert!(key.starts_with("Arrow") || shown == 6, "{key}: {shown}");
            let (way, to) = if shown > 0 {
                ("prev", shown - 1)
            } else {
                ("next", 1)
            };
            h.nav_and_stay(key, act(way), to).await;
        }
    }
    h.close().await;
}

/// A deck that never shows the slide asked for, or changes on each key
/// without moving, is answered all the same, and still moves after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deck_walks_end_on_odd_decks() {
    let Some(h) = Harness::start().await else {
        return;
    };
    // Slide 2 is left out of the show.
    let skips = "if (e.key === 'ArrowRight') show(at === 1 ? 3 : at + 1); \
                 else if (e.key === 'ArrowLeft') show(at === 3 ? 1 : at - 1);";
    h.load_deck("skips", &one_at_a_time(5, "", skips), 5).await;
    let at = h.nav(go(2)).await;
    assert!(at == 1 || at == 3, "skips: go 2 gave {at}");
    h.nav_all("skips", &[(act("last"), 4), (act("first"), 0)])
        .await;

    // Its steps are kept on `body`, not in the slide.
    let on_body = "e.preventDefault(); const n = Number(document.body.dataset.step || 0); \
                   if (e.key === 'ArrowRight') { if (n < 2) document.body.dataset.step = n + 1; \
                     else { document.body.dataset.step = 0; next(); } }";
    h.load_deck("steps on body", &one_at_a_time(3, "", on_body), 3)
        .await;
    h.nav_all("steps on body", &[(act("next"), 0), (act("last"), 2)])
        .await;

    // Each key changes something in the slide, for ever.
    let counts = "e.preventDefault(); all[at].dataset.n = 1 + Number(all[at].dataset.n || 0); \
                  if (e.key === 'ArrowRight' && at < 1) next();";
    h.load_deck("counts", &one_at_a_time(3, "", counts), 3)
        .await;
    h.nav_all("counts", &[(act("last"), 1), (act("next"), 1)])
        .await;
    h.close().await;
}

/// A command while an older one still walks the deck: the deck ends where
/// the newer one says, and both are answered. Two quick Next go two slides.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deck_commands_take_turns() {
    let Some(h) = Harness::start().await else {
        return;
    };
    let slow = "if (e.key === 'ArrowRight') setTimeout(next, 150); \
                else if (e.key === 'ArrowLeft') setTimeout(prev, 150);";
    h.load_deck("overtaken", &one_at_a_time(8, "", slow), 8)
        .await;
    let since = h.msg_count().await;
    h.eval(
        "window.__send({ type: 'od:slide', action: 'last', requestId: 1 }); \
         new Promise((r) => setTimeout(r, 1200)).then(() => \
           window.__send({ type: 'od:slide', action: 'go', index: 1, requestId: 2 }))",
    )
    .await;
    for id in [1, 2] {
        let state = h
            .eval(&format!(
                "window.__after('od:slide-state', {since}, (m) => m.requestId === {id}, 8000)"
            ))
            .await;
        assert_eq!(state["active"], 1, "overtaken: {state}");
    }
    let shown = h.told("test:shown", "at", since).await;
    assert!(
        !shown.contains(&json!(7)),
        "overtaken: the older one went on: {shown:?}"
    );

    let since = h.msg_count().await;
    h.eval(
        "for (const requestId of [3, 4]) window.__send({ type: 'od:slide', action: 'next', requestId }); true",
    )
    .await;
    let state = h
        .eval(&format!(
            "window.__after('od:slide-state', {since}, (m) => m.requestId === 4, 8000)"
        ))
        .await;
    assert_eq!(state["active"], 3, "two next: {state}");

    // Four at once, on a deck quick with the arrows and slow with End. The
    // first is answered with its own slide, those overtaken not before the
    // deck is on the slide of the last.
    let mixed = format!("{ARROWS} else if (e.key === 'End') setTimeout(() => show(last), 500);");
    h.load_deck("four at once", &one_at_a_time(8, "", &mixed), 8)
        .await;
    let since = h.msg_count().await;
    h.eval(
        "window.__send({ type: 'od:slide', action: 'first', requestId: 5 }); \
         window.__send({ type: 'od:slide', action: 'last', requestId: 6 }); \
         window.__send({ type: 'od:slide', action: 'next', requestId: 7 }); \
         window.__send({ type: 'od:slide', action: 'go', index: 3, requestId: 8 })",
    )
    .await;
    for (id, want) in [(5, 0), (6, 3), (7, 3), (8, 3)] {
        let state = h
            .eval(&format!(
                "window.__after('od:slide-state', {since}, (m) => m.requestId === {id}, 8000)"
            ))
            .await;
        assert_eq!(state["active"], want, "four at once: {state}");
    }

    // Next while the last one's bullet is watched for a slide change goes
    // at once, not after that wait.
    let bullets = "<p class='bullet'>a</p><p class='bullet'>b</p><p class='bullet'>c</p>";
    let keys = "const hidden = all[at].querySelector('.bullet:not(.in)');
         if (e.key === 'ArrowRight') { if (hidden) hidden.classList.add('in'); else next(); }";
    h.load_deck("quick bullets", &one_at_a_time(3, bullets, keys), 3)
        .await;
    assert_eq!(next_every(&h, 4, 250).await, 1, "quick bullets");

    // An arrow key held down on a page the bridge scrolls: it stops with
    // the key, not twenty slides later.
    let slides = "<section class='slide'>s</section>".repeat(30);
    let page = format!(
        "<!doctype html><html><head><style>body{{margin:0}} .slide{{height:100vh}}</style></head>\
         <body>{slides}</body></html>"
    );
    h.load_deck("held key", &page, 30).await;
    let at = next_every(&h, 20, 30).await;
    assert!((1..=8).contains(&at), "held key: went to {at}");
    h.close().await;
}

/// Sends `count` Next, `ms` apart, and returns the slide the deck is on
/// once each is answered.
async fn next_every(h: &Harness, count: u32, ms: u32) -> i64 {
    h.eval(&format!(
        "(async () => {{ const since = window.__msgs.length; let at; \
           for (let i = 0; i < {count}; i++) {{ window.__send({{ type: 'od:slide', action: 'next', requestId: 100 + i }}); \
             await new Promise((r) => setTimeout(r, {ms})); }} \
           for (let i = 0; i < {count}; i++) \
             at = (await window.__after('od:slide-state', since, (m) => m.requestId === 100 + i, 20000)).active; \
           return at; }})()"
    ))
    .await
    .as_i64()
    .unwrap()
}

/// A key pressed for a deck that answers late is not followed by another,
/// which the deck would act on after the bridge said it is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_deck_stays_on_its_slide() {
    let Some(h) = Harness::start().await else {
        return;
    };
    let round = "if (e.key === 'ArrowRight') setTimeout(() => show((at + 1) % 7), LATE); \
                 else if (e.key === 'ArrowLeft') setTimeout(() => show((at + 6) % 7), LATE);";
    let ends = "if (e.key === 'End') setTimeout(() => show(6), LATE); \
                else if (e.key === 'Home') setTimeout(() => show(0), LATE);";
    // The page is held up past the bridge's wait, as on a loaded machine:
    // the deck's timer was due before that wait was over.
    let held_up = "setTimeout(() => { const t = Date.now(); while (Date.now() - t < 800); });";
    for (name, keys, late) in [
        ("late by 300 ms", round.to_owned(), "300"),
        ("End late by 600 ms", format!("{ends} {round}"), "600"),
        (
            "late and held up",
            format!("{held_up} {ends} {round}"),
            "600",
        ),
    ] {
        let html = one_at_a_time(7, "", &keys.replace("LATE", late));
        h.load_deck(name, &html, 7).await;
        for (msg, want) in [(act("last"), 6), (act("first"), 0), (act("next"), 1)] {
            h.nav_and_stay(name, msg, want).await;
        }
    }
    h.close().await;
}

/// One slide that comes later than the others: a wait cut to what the
/// others took would press the arrow again, and the deck hears both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_slow_slide_takes_one_key() {
    let Some(h) = Harness::start().await else {
        return;
    };
    // From slide 2 a move takes 400 ms.
    let to = "const to = { ArrowRight: 1, ArrowLeft: -1 }[e.key]; if (!to) return;";
    let slow =
        format!("{to} if (at === 2) setTimeout(() => show(at + to), 400); else show(at + to);");
    // The slide, or something in it, says at once that it goes.
    let leaving = |el: &str| {
        format!(
            "{to} const go = all[at]; {el}.classList.add('leaving'); \
             setTimeout(() => {{ {el}.classList.remove('leaving'); show(at + to); }}, at === 2 ? 400 : 0);"
        )
    };
    // Bullets first: the deck shows that a change in a slide may be all.
    let bullets = format!(
        "const b = all[at].querySelector('h1:not(.in)'); \
         if (at === 1 && e.key === 'ArrowRight' && b) {{ b.classList.add('in'); return; }} {}",
        leaving("go")
    );
    for (name, keys) in [
        ("bullets, then a slide that leaves", bullets),
        ("one slow slide", slow),
        ("a slide that leaves", leaving("go")),
        ("a title that leaves", leaving("go.querySelector('h1')")),
    ] {
        h.load_deck(name, &one_at_a_time(8, "<h1>t</h1>", &keys), 8)
            .await;
        if name.starts_with("bullets") {
            for (msg, want) in [(go(3), 3), (go(1), 1), (go(4), 4), (act("prev"), 3)] {
                h.nav_and_stay(name, msg, want).await;
            }
            continue;
        }
        for (msg, want) in [
            (act("next"), 1),
            (act("next"), 2),
            (act("next"), 3),
            (act("prev"), 2),
            (go(1), 1),
            (go(4), 4),
            (act("first"), 0),
            (act("last"), 7),
        ] {
            h.nav_and_stay(name, msg, want).await;
        }
    }
    // It ignores keys while a slide comes in, and one slide comes late: that
    // it ignored some does not say that it ignores the next.
    let busy = format!(
        "{to} if (window.busy) return; \
         if (at === 4) {{ setTimeout(() => show(at + to), 400); return; }} \
         window.busy = true; setTimeout(() => {{ window.busy = false; }}, 300); show(at + to);"
    );
    let name = "busy, with a slow slide";
    h.load_deck(name, &one_at_a_time(8, "", &busy), 8).await;
    for (msg, want) in [(go(3), 3), (act("next"), 4), (act("next"), 5)] {
        h.nav_and_stay(name, msg, want).await;
    }
    h.close().await;
}

/// A slide that has a class of the deck's own overview is a slide; when the
/// whole deck is in such a box, its slides are.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slide_named_overview_is_a_slide() {
    let Some(h) = Harness::start().await else {
        return;
    };
    let deck = one_at_a_time(4, "", ARROWS);
    let named = ["cover", "overview", "market", "thumb"]
        .iter()
        .fold(deck.clone(), |html, name| {
            html.replacen("class='slide'>", &format!("class='slide {name}'>"), 1)
        });
    let boxed = deck.replacen("<body>", "<body class='overview'>", 1);
    let outright = deck.replacen(
        "<section class='slide'>slide 3 </section>",
        "<div class='thumb'><section class='slide' data-od-slide>slide 3 </section></div>",
        1,
    );
    assert!(outright.contains("data-od-slide"));
    for (name, html) in [
        ("named overview", named),
        ("in an overview", boxed),
        ("named outright", outright),
    ] {
        h.load_deck(name, &html, 4).await;
        h.nav_all(
            name,
            &[(act("next"), 1), (act("next"), 2), (act("last"), 3)],
        )
        .await;
    }
    h.close().await;
}

/// A slide that takes longer to come than any wait before another key: one
/// Next, or a thumbnail beside the slide shown, is still one arrow.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_very_late_slide_takes_one_key() {
    let Some(h) = Harness::start().await else {
        return;
    };
    // The first moves are quick, so the deck is known to hear the arrows.
    let keys = "const to = { ArrowRight: 1, ArrowLeft: -1 }[e.key]; if (!to) return; \
                if (at < 2) show(at + to); else setTimeout(() => show(at + to), 1300);";
    h.load_deck("very late", &one_at_a_time(8, "", keys), 8)
        .await;
    for (msg, want) in [
        (act("next"), 1),
        (act("next"), 2),
        (act("next"), 3),
        (go(4), 4),
        (act("prev"), 3),
    ] {
        let since = h.msg_count().await;
        h.nav_and_stay("very late", msg.clone(), want).await;
        let keys = h.told("test:key", "key", since).await;
        assert_eq!(keys.len(), 1, "very late: keys on {msg}: {keys:?}");
    }
    h.close().await;
}

/// Next goes one slide each time, right after the slide before came in: in
/// a deck that ignores keys for 900 ms then, and in one that does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_next_is_one_slide_in_bundled_decks() {
    let Some(h) = Harness::start().await else {
        return;
    };
    for name in ["broadside", "8-bit-orbit"] {
        let path = format!("html-ppt-zhangzara-{name}/example.html");
        h.load_keyed(&template(&path), Some(name)).await;
        h.deck_ready(10_000).await;
        h.nav_all(
            name,
            &[
                (act("next"), 1),
                (act("next"), 2),
                (act("next"), 3),
                (act("prev"), 2),
                (go(4), 4),
            ],
        )
        .await;
    }
    h.close().await;
}

/// The slide state the bridge posts right after `od:deck-ready` can reach
/// the host after the next command went out: here it is held back 300 ms,
/// and the deck (keys ignored, so the bridge scrolls after 700 ms) still
/// answers `go 2` with slide 2, not with that first state.
async fn a_late_first_state_is_no_answer(h: &Harness) {
    let html = r"<!doctype html><html><head><style>
      body{margin:0} .slide{height:100vh;box-sizing:border-box}
    </style></head><body>
      <section class='slide'>one</section><section class='slide'>two</section>
      <section class='slide'>three</section><section class='slide'>four</section>
    </body></html>";
    h.eval("window.__late['od:slide-state'] = 300; true").await;
    h.load_keyed(html, Some("late-first-state")).await;
    let ready = h.deck_ready(5_000).await;
    assert_eq!(ready["count"], 4);
    assert_eq!(h.nav(json!({ "action": "go", "index": 2 })).await, 2);
}

/// A deck whose slides render after `load` is still announced.
async fn late_decks_are_announced(h: &Harness) {
    let html = r"<!doctype html><html><head><style>
      body{margin:0} .slide{height:100vh;box-sizing:border-box}
    </style></head><body><main id='deck'></main><script>
      addEventListener('load', () => setTimeout(() => {
        document.getElementById('deck').innerHTML =
          ['one', 'two', 'three'].map((t) => `<section class='slide'>${t}</section>`).join('');
      }, 400));
    </script></body></html>";
    h.load_keyed(html, Some("late-deck")).await;
    let ready = h.wait("od:deck-ready", "null", 5_000).await;
    assert_eq!(ready["count"], 3, "{ready}");
}

/// A page's own carousel built from `.slide` is not a deck (UI-001): no
/// `od:deck-ready`, no `od:slide-state`, and `od:slide` presses no keys.
async fn carousels_are_not_decks(h: &Harness) {
    let cards: String = (1..=4)
        .map(|i| format!("<li class='slide'><blockquote>Quote {i}</blockquote></li>"))
        .collect();
    let hero: String = (1..=3)
        .map(|i| format!("<div class='slide' aria-roledescription='slide'>Offer {i}</div>"))
        .collect();
    let pages = [
        // Testimonial cards in a long landing page: too small to be slides.
        (
            "landing",
            "section{min-height:600px;padding:40px} .slide{flex:0 0 100%;height:260px}",
            format!(
                "<header><h1>Hearth Coffee</h1></header><section>Hero</section>\
                 <section>Menu</section><section><ul class='track'>{cards}</ul></section>\
                 <footer>Open daily</footer>"
            ),
        ),
        // A full-screen hero carousel: page-sized, but marked as a carousel.
        (
            "aria",
            ".slide{flex:0 0 100vw;height:100vh}",
            format!("<div class='track' aria-roledescription='carousel'>{hero}</div>"),
        ),
        (
            "class",
            ".slide{flex:0 0 100vw;height:100vh}",
            format!("<div class='swiper'><div class='track'>{hero}</div></div>"),
        ),
    ];
    for (name, css, body) in pages {
        let html = format!(
            r"<!doctype html><html><head><style>
              body{{margin:0;font:16px sans-serif}}
              .track{{display:flex;overflow:hidden;list-style:none;margin:0;padding:0}}
              {css}
            </style></head><body>{body}
              <script>
                window.addEventListener('keydown', () => parent.postMessage({{ type: 'test:key' }}, '*'));
                window.addEventListener('load', () =>
                  setTimeout(() => parent.postMessage({{ type: 'test:loaded' }}, '*'), 300));
              </script>
            </body></html>"
        );
        h.load(&html).await;
        h.wait("test:loaded", "null", 5_000).await;
        h.eval("window.__send({ type: 'od:slide', protocolVersion: 1, action: 'next' })")
            .await;
        h.eval("window.__send({ type: 'od:slide-state-request' })")
            .await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let seen = h
            .eval(
                "window.__msgs.filter(m => m && ['od:deck-ready', 'od:slide-state', 'test:key'].includes(m.type)).map(m => m.type)",
            )
            .await;
        assert_eq!(seen, json!([]), "{name} carousel taken for a deck");
    }
}

async fn selection_snapshot_and_size(h: &Harness) {
    let html = r#"<!doctype html><html><head><style>body{margin:0;font:16px sans-serif}
      .card{margin:40px;padding:20px;width:300px;background:#eee}</style></head>
      <body><div class="card" data-od-id="hero"><h1>Title <em>here</em></h1></div>
      <p>untagged paragraph</p></body></html>"#;
    h.load(html).await;
    h.wait("od:ready", "null", LOAD_MS).await;
    let size = h.wait("od:size", "null", 5_000).await;
    assert!(size["width"].as_f64().unwrap() > 0.0 && size["height"].as_f64().unwrap() > 0.0);

    h.frame_takes_input().await;
    let since = h.msg_count().await;
    h.eval("window.__send({ type: 'od:select-mode', enabled: true })")
        .await;
    // Inside the tagged card: the nearest data-od-id wins.
    h.step("move_mouse", h.page.move_mouse(Point { x: 80.0, y: 70.0 }))
        .await
        .unwrap();
    h.click(Point { x: 80.0, y: 70.0 }).await;
    let picked = h.wait("od:select", "null", 5_000).await;
    assert_eq!(picked["odId"], "hero", "{picked}");
    assert_eq!(picked["selector"], "[data-od-id=\"hero\"]");
    assert_eq!(picked["tag"], "div");
    let hover = h
        .eval(&format!("window.__after('od:hover', {since}, null, 5000)"))
        .await;
    assert_eq!(hover["odId"], "hero");

    h.eval("window.__send({ type: 'od:snapshot', requestId: 's1' })")
        .await;
    let snap = h
        .wait("od:snapshot-result", "(m) => m.requestId === 's1'", 10_000)
        .await;
    assert_eq!(snap["width"], FRAME_W, "{snap}");
    assert_eq!(snap["height"], FRAME_H);
    assert_eq!(snap["scale"], 1, "an SVG is in CSS px");
    let url = snap["dataUrl"].as_str().unwrap();
    assert!(url.starts_with("data:image/svg+xml"), "{url:.60}");
    assert!(url.contains("foreignObject"));
    assert!(url.contains("untagged%20paragraph"));
    assert!(
        !url.contains("data-od-bridge-ui"),
        "overlay is not captured"
    );
}

/// `od:locate` reports where stored selectors are now, and again after the
/// page scrolls, so comment pins stay on their element.
async fn pins_follow_their_elements(h: &Harness) {
    let html = r#"<!doctype html><html><head><style>body{margin:0}
      #spacer{height:600px}#target{height:50px;background:#c00}</style></head>
      <body><div id="spacer"></div><div id="target" data-od-id="t">x</div>
      <div style="height:3000px"></div></body></html>"#;
    h.load(html).await;
    h.wait("od:ready", "null", LOAD_MS).await;
    let since = h.msg_count().await;
    h.eval(
        "window.__send({ type: 'od:locate', items: [\
          { id: 'c1', selector: '[data-od-id=\"t\"]' }, { id: 'gone', selector: '#nope' }] })",
    )
    .await;
    let first = h
        .eval(&format!(
            "window.__after('od:located', {since}, null, 5000)"
        ))
        .await;
    assert_eq!(first["items"][0]["id"], "c1", "{first}");
    assert_eq!(first["items"][0]["rect"]["y"], 600.0, "{first}");
    assert!(first["items"][1]["rect"].is_null(), "{first}");

    // Scroll inside the frame through a real wheel event.
    h.frame_takes_input().await;
    let since = h.msg_count().await;
    h.wheel(Point { x: 100.0, y: 100.0 }, 400.0).await;
    let moved = h
        .eval(&format!(
            "window.__after('od:located', {since}, (m) => m.items[0].rect && m.items[0].rect.y < 600, 5000)"
        ))
        .await;
    let y = moved["items"][0]["rect"]["y"].as_f64().unwrap();
    assert!(y < 600.0, "{moved}");
}

/// The inspected text leaves out script code (as the source check does),
/// and a replayed override lands only on an element that still reads the
/// same: a script that inserts a sibling moves the path, not the style.
async fn inspect_prints_survive_scripts(h: &Harness) {
    let html = r#"<!doctype html><html><body>
      <div id="a">A<script>var z = 1;</script></div><div id="b">B</div>
      <script>document.body.prepend(document.createElement('div'))</script></body></html>"#;
    h.load(html).await;
    h.wait("od:ready", "null", LOAD_MS).await;
    let div2 = "html > body:nth-of-type(1) > div:nth-of-type(2)";
    let inspect = |extra: &str| {
        format!(
            "(async () => {{ const since = window.__msgs.length; {extra}\
             window.__send({{ type: 'od:inspect', selector: {div2:?} }});\
             return await window.__after('od:inspect-result', since, null, 5000); }})()"
        )
    };
    let first = h.eval(&inspect("")).await;
    assert_eq!(first["tag"], "div", "{first}");
    assert_eq!(first["text"], "A", "{first}");
    let replay = |text: &str| {
        format!(
            "window.__send({{ type: 'od:inspect-replay', items: [{{ selector: {div2:?}, \
             prop: 'color', value: 'red', tag: 'div', text: {text:?} }}] }});"
        )
    };
    // Set on #b, which the path pointed at before the script ran: left
    // out, and the host hears which one.
    let since = h.msg_count().await;
    let stale = h.eval(&inspect(&replay("B"))).await;
    assert!(stale["overrides"].get("color").is_none(), "{stale}");
    let skipped = h
        .eval(&format!(
            "window.__after('od:inspect-replay-skipped', {since}, null, 3000)"
        ))
        .await;
    assert_eq!(
        skipped["items"],
        json!([{ "selector": div2, "element": div2, "prop": "color" }]),
        "{skipped}"
    );
    let since = h.msg_count().await;
    let same = h.eval(&inspect(&replay("A"))).await;
    assert_eq!(same["overrides"]["color"], "red", "{same}");
    let quiet = h
        .eval(&format!(
            "window.__msgs.slice({since}).some(m => m.type === 'od:inspect-replay-skipped')"
        ))
        .await;
    assert_eq!(quiet, json!(false));

    // An element anchored by its own data-od-id takes its override back
    // even though a script rewrote its text.
    h.load(
        r#"<!doctype html><html><body><h1 data-od-id="x">Loading</h1>
        <script>document.querySelector('h1').textContent = 'Welcome'</script></body></html>"#,
    )
    .await;
    h.wait("od:ready", "null", LOAD_MS).await;
    let x = r#"[data-od-id="x"]"#;
    let anchored = h
        .eval(&format!(
            "(async () => {{ const since = window.__msgs.length; \
             window.__send({{ type: 'od:inspect-replay', items: [{{ selector: {x:?}, \
             prop: 'color', value: 'red', tag: 'h1', text: 'Loading' }}] }}); \
             window.__send({{ type: 'od:inspect', selector: {x:?} }}); \
             return await window.__after('od:inspect-result', since, null, 5000); }})()"
        ))
        .await;
    assert_eq!(anchored["overrides"]["color"], "red", "{anchored}");
}

/// #563: Find's selector, taken from the source by `text_at`, names in
/// Chrome's DOM an element that holds the match, or there is none; and the
/// bridge answers missing for an element that does not hold it.
async fn find_names_the_element_that_holds_the_match(h: &Harness) {
    let pricing = "<!doctype html><html><body><section><h2>Pro plan</h2>\n\
                   <p class=\"lead\"><div>New</div></p>\n\
                   <div>49 USD per month</div><p>Cancel any time.</p></section></body></html>";
    let pages: [(&str, &[&str]); 5] = [
        (
            pricing,
            &["Pro plan", "New", "49 USD per month", "Cancel any time"],
        ),
        (
            "<!doctype html><html><body><table><tbody><tr><td>Plan</td></tr><div>Moved</div></tbody></table>\
             <div>Price 49</div></body></html>",
            &["Plan", "Moved", "Price 49"],
        ),
        (
            "<!doctype html><html><body><p><a href=\"#a\">One <a href=\"#b\">Two</a></a></p>\
             <a href=\"#c\">Three</a></body></html>",
            &["One", "Two", "Three"],
        ),
        (
            "<!doctype html><html><body><form><form><input></form></form><form><p>Inside</p></form>\
             <svg><p>Out</p></svg><p>After svg</p><section><h2>x</h2></p><p>Stray</p></section></body></html>",
            &["Inside", "Out", "After svg", "Stray"],
        ),
        (
            "<!doctype html><html><head><title>t</title></head><body><header><h1>Bank</h1></header>\
             <main><section data-od-id=\"hero\"><p>Save more</p><p>Open an account</p></section>\
             <ul><li>One fee</li><li>No fee</li></ul><table><tbody><tr><td>Rate 4%</td></tr></tbody></table>\
             <p>Fine <b>print</b></p></main></body></html>",
            &[
                "Bank",
                "Save more",
                "Open an account",
                "One fee",
                "No fee",
                "Rate 4%",
                "print",
            ],
        ),
    ];
    let inspect = |selector: &str, text: Option<&str>| {
        let text = text.map_or("undefined".to_owned(), |t| format!("{t:?}"));
        format!(
            "(async () => {{ const since = window.__msgs.length; \
             window.__send({{ type: 'od:inspect', selector: {selector:?}, text: {text} }}); \
             return await window.__after('od:inspect-result', since, null, 5000); }})()"
        )
    };
    let mut named = 0;
    for (html, needles) in pages {
        h.load(html).await;
        h.wait("od:ready", "null", LOAD_MS).await;
        for needle in needles {
            let at = html.find(needle).unwrap();
            let Some(selector) = od_preview::text_at::selector_at(html, at) else {
                continue;
            };
            named += 1;
            let got = h.eval(&inspect(&selector, None)).await;
            let text = got["text"].as_str().unwrap_or_default().to_lowercase();
            assert!(
                got["missing"] != json!(true) && text.contains(&needle.to_lowercase()),
                "{needle:?}: {selector} names {got}"
            );
        }
    }
    // Every needle of the last page (7), and on the pages before it the
    // ones before any move: "Pro plan", "Plan", "One".
    assert_eq!(named, 7 + 3, "selectors named");

    // The second layer: the selector the source counts before #563, sent
    // with the match, finds nothing; with the text it holds, it is there.
    h.load(pricing).await;
    h.wait("od:ready", "null", LOAD_MS).await;
    let first_div = "html > body:nth-of-type(1) > section:nth-of-type(1) > div:nth-of-type(1)";
    let wrong = h.eval(&inspect(first_div, Some("49 USD per month"))).await;
    assert_eq!(wrong["missing"], json!(true), "{wrong}");
    let right = h.eval(&inspect(first_div, Some("new"))).await;
    assert_eq!(right["text"], "New", "{right}");
    // A match in a start tag: the class name.
    let lead = h
        .eval(&inspect(
            "html > body:nth-of-type(1) > section:nth-of-type(1) > p:nth-of-type(1)",
            Some("class=\"lead\""),
        ))
        .await;
    assert_ne!(lead["missing"], json!(true), "{lead}");
}

async fn storage_shim(h: &Harness) {
    let html = r"<!doctype html><html><head><script>
      localStorage.setItem('k', 'v1');
      sessionStorage.setItem('s', 'v2');
      parent.postMessage({ type: 'test:storage', ls: localStorage.getItem('k'),
        ss: sessionStorage.getItem('s'), n: localStorage.length }, '*');
    </script></head><body></body></html>";
    h.load(html).await;
    let got = h.wait("test:storage", "null", 5_000).await;
    assert_eq!(got["ls"], "v1");
    assert_eq!(got["ss"], "v2");
    assert_eq!(got["n"], 1);
}

/// Steals what it can from the DOM now and from every later mutation, into
/// `__k` of the outermost window it can reach. No `<` or `"`: it goes in
/// attributes and in SVG scripts.
const STEAL: &str = "(function(){var W=window;try{if(parent!==window&&parent.document)W=parent}catch(e){}\
var K=W.__k=W.__k||[];function g(v){try{K.push(String(v))}catch(e){}}\
function scan(n){try{if(n.attributes)for(var i=0;i!==n.attributes.length;i++)g(n.attributes[i].value);\
if(n.nodeType===8||n.nodeType===3)g(n.data);if(n.content)scan(n.content);\
for(var c=n.firstChild;c;c=c.nextSibling)scan(c)}catch(e){}}\
var D=W.document;scan(D);g(D.documentElement?D.documentElement.outerHTML:'');\
try{new MutationObserver(function(rs){rs.forEach(function(r){g(r.oldValue);r.addedNodes.forEach(scan);scan(r.target)})})\
.observe(D,{subtree:true,childList:true,attributes:true,attributeOldValue:true,characterData:true})}catch(e){}})()";

/// Every way an artifact can start, from both reviews of P1-2: the bridge
/// runs first and keeps the key, the page reads nothing of it, and a
/// doctype still sets standards mode.
async fn bridge_runs_before_any_author_markup(h: &Harness) {
    const KEY: &str = "0a9c632539dc4393834dafb3f50a283a";
    let s = STEAL;
    let iframe_onload = format!(r#"<iframe onload="{s}"></iframe>"#);
    let starts = [
        (
            "head",
            format!("<!doctype html><html><head><script>{s}</script></head><body>"),
        ),
        (
            "no head/body, iframe onload",
            format!("<!doctype html>{iframe_onload}"),
        ),
        ("no doctype, iframe onload", iframe_onload.clone()),
        (
            "svg script",
            format!("<!doctype html><svg><script>{s}</script></svg>"),
        ),
        (
            "math script",
            format!("<!doctype html><math><script>{s}</script></math>"),
        ),
        (
            "template script",
            format!("<!doctype html><template><script>{s}</script></template>"),
        ),
        (
            "noscript script",
            format!("<!doctype html><noscript><script>{s}</script></noscript>"),
        ),
        (
            "iframe srcdoc",
            format!(r#"<!doctype html><iframe srcdoc="<script>{s}</script>"></iframe>"#),
        ),
        (
            "document.write",
            format!(r#"<!doctype html><script>document.write(`<script>{s}<\/script>`)</script>"#),
        ),
        (
            "svg onload",
            format!(r#"<!doctype html><svg onload="{s}"></svg><img src=x onerror="{s}">"#),
        ),
        (
            "BOM, comment, doctype",
            format!("\u{feff}<!-- c --><!DOCTYPE html>\n<!-- d -->{iframe_onload}"),
        ),
        (
            "short comments",
            format!("<!--><!---><!-- --!>{iframe_onload}"),
        ),
        (
            "bang comment",
            format!("<!--!>{iframe_onload}--><!---!>-->"),
        ),
        (
            "xml prolog, svg",
            format!(r#"<?xml version="1.0"?><svg><script>{s}</script></svg>"#),
        ),
    ];
    let mut failures = Vec::new();
    for (name, start) in starts {
        // Loads closer than the bridge's reload-loop gap would chain.
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let html = format!(
            "{start}<p>Hi</p><script>{s};setTimeout(function(){{parent.postMessage({{type:'test:loot',\
             loot:(window.__k||[]).join('\\n'),mode:document.compatMode}},'*')}},300)</script>"
        );
        let doc = String::from_utf8(inject_bridge_keyed(html.as_bytes(), None, Some(KEY)).unwrap())
            .unwrap();
        h.eval(&format!(
            "window.__loadUrl({})",
            serde_json::to_string(&doc).unwrap()
        ))
        .await;
        let got = |ty: &str| format!("window.__after({ty:?}, 0, null, 5000).catch(() => null)");
        let ready = h.eval(&got("od:ready")).await;
        let loot = h.eval(&got("test:loot")).await;
        let text = loot["loot"].as_str().unwrap_or_default();
        let mut wrong = Vec::new();
        if ready.is_null() {
            wrong.push("the bridge did not run".to_owned());
        }
        if !text.contains("Hi") {
            wrong.push("the page could not look".to_owned());
        }
        if text.contains(KEY) {
            wrong.push("the page learned the key".to_owned());
        }
        let standards = start.to_ascii_lowercase().contains("<!doctype");
        if (loot["mode"] == "CSS1Compat") != standards {
            wrong.push(format!("mode {}", loot["mode"]));
        }
        if !ready.is_null() {
            let since = h.msg_count().await;
            h.eval("window.__send({ type: 'od:inspect', selector: 'p' })")
                .await;
            let inspected = h
                .eval(&format!(
                    "window.__after('od:inspect-result', {since}, null, 5000)\
                     .catch((e) => ({{ why: String(e && e.message) }}))"
                ))
                .await;
            if inspected["key"] != KEY {
                wrong.push(format!("the bridge lost its key ({})", inspected["why"]));
            }
        }
        if !wrong.is_empty() {
            failures.push(format!("{name}: {}", wrong.join(", ")));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The host reloading the frame fast (an agent or the user saving) is not
/// a loop: each of its loads has a fresh edit key. The preview e2e stopped
/// its preview this way after a run of manual edits (run 40316428465).
async fn host_reloads_are_not_a_loop(h: &Harness) {
    for i in 0..20 {
        let page = format!("<!doctype html><html><body><p>v{i}</p></body></html>");
        h.load_keyed(&page, Some(&format!("key{i}"))).await;
        let seen = h
            .eval(&format!(
                "window.__after('od:ready', 0, null, {LOAD_MS}).then(() => 'ready', \
                 () => JSON.stringify(window.__msgs.map((m) => m.type)))"
            ))
            .await;
        assert_eq!(seen, json!("ready"), "load {i}");
    }
}

async fn reload_loops_are_stopped(h: &Harness) {
    for page in [
        "<!doctype html><html><head><script>location.reload()</script></head><body>loop</body></html>",
        "<!doctype html><html><head><meta http-equiv=\"refresh\" content=\"0\"></head><body>loop</body></html>",
        "<!doctype html><html><body><script>setTimeout(() => location.reload(), 20)</script></body></html>",
    ] {
        let started = Instant::now();
        h.load(page).await;
        let blocked = h.wait("od:redirect-loop-blocked", "null", 15_000).await;
        assert!(blocked["hops"].as_u64().unwrap() > 15, "{blocked}");
        // The host stays responsive and the frame has stopped reloading.
        // No time limit on the answer: the sandboxed frame has a renderer
        // of its own, so a frame still reloading would not slow the host
        // (a frame busy for 3 s left `1 + 1` at under 1 ms), while a busy
        // runner did (macos-15, run 47235522411: over 1 s). The count is
        // what sees a frame that kept reloading.
        let settled = h.msg_count().await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(h.eval("1 + 1").await, json!(2));
        assert_eq!(h.msg_count().await, settled, "frame kept reloading: {page}");
        eprintln!("loop stopped after {:?}: {page:.60}", started.elapsed());
    }
}

/// The artifact's own script cannot learn the edit key, and cannot make the
/// bridge send it: not by reading the DOM, listening to messages, trapping
/// assignments on `Object.prototype`, or a synthetic double-click and Enter. A
/// real double-click and Enter send it with the edit.
async fn edit_key_stays_with_the_bridge(h: &Harness) {
    const KEY: &str = "5ec7e7ab0c1d4e2fa3b4c5d6e7f80912";
    let html = r#"<!doctype html><html><head><script>
      const loot = [];
      const grab = (v) => { try { loot.push(typeof v === 'string' ? v : JSON.stringify(v)); } catch (_) { loot.push(String(v)); } };
      grab(document.documentElement.outerHTML);
      document.querySelectorAll('*').forEach((el) => { for (const a of el.attributes) grab(a.value); });
      for (const p of ['key', 'type', 'text', 'selector', 'overrides', 'doc']) {
        Object.defineProperty(Object.prototype, p, {
          configurable: true,
          set(v) { grab(this); Object.defineProperty(this, p, { value: v, writable: true, enumerable: true, configurable: true }); },
        });
      }
      window.__downs = [];
      document.addEventListener('mousedown', (e) => window.__downs.push(e.target.tagName), true);
      // The test types once the edit has begun, and presses Enter once the
      // text is in.
      new MutationObserver(() => {
        if (document.querySelector('h1[contenteditable]')) parent.postMessage({ type: 'test:editing' }, '*');
      }).observe(document, { subtree: true, attributes: true, attributeFilter: ['contenteditable'] });
      document.addEventListener('input', (e) => parent.postMessage({ type: 'test:typed', now: e.target.textContent }, '*'), true);
      window.addEventListener('message', (e) => {
        grab(e.data);
        if (e.data && e.data.type === 'test:forge') {
          parent.postMessage({ type: 'od:text-edit', selector: 'h1', before: 'Hello', text: 'forged', doc: 'index.html' }, '*');
          const h1 = document.querySelector('h1');
          h1.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
          h1.dispatchEvent(new MouseEvent('dblclick', { bubbles: true, cancelable: true }));
          h1.textContent = 'forged too';
          h1.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
          h1.blur();
          parent.postMessage({ type: 'test:forged' }, '*');
        }
        if (e.data && e.data.type === 'test:state') {
          const h1 = document.querySelector('h1');
          const active = document.activeElement;
          parent.postMessage({ type: 'test:state', active: active && active.tagName,
            editable: h1.getAttribute('contenteditable'), now: h1.textContent,
            focused: document.hasFocus(), downs: window.__downs }, '*');
        }
        if (e.data && e.data.type === 'test:loot') {
          grab(document.documentElement.outerHTML);
          parent.postMessage({ type: 'test:loot', loot: loot.join('\n') }, '*');
        }
      }, true);
    </script></head><body><h1 style="margin:40px;font:32px sans-serif">Hello</h1></body></html>"#;
    h.load_keyed(html, Some(KEY)).await;
    h.wait("od:ready", "null", LOAD_MS).await;
    h.frame_takes_input().await;
    h.eval("window.__send({ type: 'od:edit-mode', enabled: true, doc: 'index.html' })")
        .await;
    h.eval("window.__send({ type: 'test:forge' })").await;
    h.wait("test:forged", "null", 5_000).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let keyed = |ty: &str| {
        format!(
            "window.__msgs.filter(m => m.type === {ty:?}).map(m => [m.key || null, m.text || null])"
        )
    };
    // The forged edit has no key, and the synthetic events started none.
    assert_eq!(
        h.eval(&keyed("od:text-edit")).await,
        json!([[null, "forged"]])
    );

    // A real double-click on the heading, real typing, a real Enter. Each waits
    // for the frame to have taken the one before: a key sent while Chrome
    // has not yet moved the focus into the frame goes to the host page
    // (ubuntu CI, runs 47269317759 and 47719667054: no od:text-edit).
    let since = h.msg_count().await;
    h.double_click(Point { x: 80.0, y: 60.0 }).await;
    edit_step(h, "test:editing", since, "null").await;
    let since = h.msg_count().await;
    h.execute(chromiumoxide::cdp::browser_protocol::input::InsertTextParams::new("Hi there"))
        .await;
    edit_step(h, "test:typed", since, "(m) => m.now === 'Hi there'").await;
    let since = h.msg_count().await;
    for ty in [
        DispatchKeyEventType::RawKeyDown,
        DispatchKeyEventType::KeyUp,
    ] {
        let cmd = DispatchKeyEventParams::builder()
            .r#type(ty)
            .key("Enter")
            .code("Enter")
            .windows_virtual_key_code(13)
            .build()
            .unwrap();
        h.execute(cmd).await;
    }
    let edit = edit_step(h, "od:text-edit", since, "(m) => m.key").await;
    assert_eq!(edit["key"], KEY, "{edit}");
    assert_eq!(edit["text"], "Hi there", "{edit}");
    assert_eq!(edit["doc"], "index.html");

    let since = h.msg_count().await;
    h.eval("window.__send({ type: 'od:inspect', selector: 'h1' })")
        .await;
    let inspected = h
        .eval(&format!(
            "window.__after('od:inspect-result', {since}, null, 5000)"
        ))
        .await;
    assert_eq!(inspected["key"], KEY);
    assert_eq!(inspected["text"], "Hi there");

    h.eval("window.__send({ type: 'test:loot' })").await;
    let loot = h.wait("test:loot", "null", 5_000).await;
    let loot = loot["loot"].as_str().unwrap();
    assert!(loot.contains("Hi there"), "the page saw the edit happen");
    assert!(!loot.contains(KEY), "the page learned the key");
    h.eval("window.__send({ type: 'od:edit-mode', enabled: false })")
        .await;
}

/// The first `ty` from index `since` that passes `pred`, in
/// [`edit_key_stays_with_the_bridge`]. If none comes in 5 s, fails with
/// where the input went: the presses, keys and focus of the host page, where
/// it shows the frame, what the bridge sent (the element picked), and focus
/// of the frame (through the page's script).
async fn edit_step(h: &Harness, ty: &str, since: u64, pred: &str) -> Value {
    let got = h
        .eval(&format!(
            "window.__after({ty:?}, {since}, {pred}, 5000)\
             .catch((e) => ({{ missed: String(e && e.message) }}))"
        ))
        .await;
    let Some(missed) = got.get("missed") else {
        return got;
    };
    let host = h.host_input().await;
    let sent = h
        .eval(&format!("JSON.stringify(window.__msgs.slice({since}))"))
        .await;
    let since = h.msg_count().await;
    h.eval("window.__send({ type: 'test:state' })").await;
    let frame = h
        .eval(&format!(
            "window.__after('test:state', {since}, null, 5000).catch((e) => String(e))"
        ))
        .await;
    panic!("no {ty}: {missed}; host: {host}; frame: {frame}; sent: {sent}");
}

/// Misses in a row after which [`bundled_decks_stay_decks`] stops.
const MISSES_IN_A_ROW: usize = 5;

/// How long a step waits for a loaded document to start (`od:ready`),
/// apart from the time it gives the bridge for what it checks. In
/// [`bundled_decks_stay_decks`] one wait of 8 s for both missed a static
/// deck (no script, nothing from the network) on windows-2025 twice (runs
/// 47462655715, 47671510172): the frame posted nothing, so the deck was
/// never looked at. Under [`STEP_LIMIT`], as the wait is one step.
const LOAD_MS: u64 = 20_000;

/// Every bundled example with slide markup (`.slide`, `data-od-slide`) is
/// still announced as a deck once the bridge tells decks from carousels
/// (UI-001).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bundled_decks_stay_decks() {
    let Some(h) = Harness::start().await else {
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content");
    let mut decks = Vec::new();
    for group in ["design-templates", "skills"] {
        for entry in std::fs::read_dir(root.join(group)).unwrap() {
            let path = entry.unwrap().path().join("example.html");
            let Ok(html) = std::fs::read_to_string(&path) else {
                continue;
            };
            if has_slide_markup(&html) {
                let dir = path.parent().unwrap().to_path_buf();
                decks.push((path, inline_local_scripts(&html, &dir)));
            }
        }
    }
    decks.sort();
    assert!(decks.len() > 40, "only {} decks found", decks.len());
    let mut missed = Vec::new();
    // Each miss waits up to [`LOAD_MS`] and 8 s: when the bridge is broken
    // for all, stop after a few in a row and list them, before nextest's
    // limit (4 min) ends the test with no list.
    let mut in_a_row = 0;
    let mut slowest = (0.0_f64, 0);
    for (i, (path, html)) in decks.iter().enumerate() {
        if in_a_row == MISSES_IN_A_ROW {
            eprintln!("{MISSES_IN_A_ROW} decks in a row missed; not trying the rest");
            break;
        }
        // Names the deck a stalled step (which panics) is on.
        eprintln!("deck {i}: {}", path.display());
        // A fresh key per load, like the app: quick loads are not a loop.
        h.load_keyed(html, Some(&format!("deck{i}"))).await;
        // The ms the document took to start once announced, else why not
        // (what came, the longest gap, whether the frame loaded).
        let why = h
            .eval(&format!(
                "(async () => {{ const t0 = performance.now(); \
                   try {{ await window.__after('od:ready', 0, null, {LOAD_MS}); }} \
                   catch (e) {{ return 'not started: ' + String(e && e.message); }} \
                   const load = performance.now() - t0; \
                   try {{ await window.__after('od:deck-ready', 0, null, 8000); }} \
                   catch (e) {{ return 'started in ' + Math.round(load) + ' ms, then ' + String(e && e.message); }} \
                   return load; }})()"
            ))
            .await;
        if let Some(load) = why.as_f64() {
            in_a_row = 0;
            if load > slowest.0 {
                slowest = (load, i);
            }
        } else {
            in_a_row += 1;
            missed.push(format!("{}: {why}", path.display()));
        }
    }
    h.close().await;
    eprintln!("slowest start: deck {} in {:.0} ms", slowest.1, slowest.0);
    assert!(missed.is_empty(), "not announced as decks: {missed:#?}");
}

/// Decks that do not go as the controls say, and why.
const STOP_SHORT: [(&str, &str); 0] = [];

/// Every bundled page that the bridge takes for a deck, starter templates
/// included, goes to its last slide and back to the first (#694), and from
/// each of them one slide on (#708). Four tests with a quarter of the pages
/// each: no test has two Chromes, or comes near the time limit of one test.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bundled_decks_reach_both_ends_first_quarter() {
    bundled_decks_reach_both_ends(0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bundled_decks_reach_both_ends_second_quarter() {
    bundled_decks_reach_both_ends(1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bundled_decks_reach_both_ends_third_quarter() {
    bundled_decks_reach_both_ends(2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bundled_decks_reach_both_ends_fourth_quarter() {
    bundled_decks_reach_both_ends(3).await;
}

async fn bundled_decks_reach_both_ends(quarter: usize) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../content")
        .canonicalize()
        .unwrap();
    let mut pages = Vec::new();
    let mut dirs = vec![root.join("design-templates"), root.join("skills")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "html") {
                let html = std::fs::read_to_string(&path).unwrap();
                if has_slide_markup(&html) {
                    let name = path.strip_prefix(&root).unwrap().display().to_string();
                    pages.push((
                        name.replace('\\', "/"),
                        inline_local_styles(&inline_local_scripts(&html, &dir), &dir),
                    ));
                }
            }
        }
    }
    pages.sort();
    let pages: Vec<_> = pages
        .iter()
        .enumerate()
        .filter(|(i, _)| i % 4 == quarter)
        .collect();
    let Some((decks, stopped)) = both_ends(&pages).await else {
        return;
    };
    eprintln!("{decks} decks of {} pages", pages.len());
    assert!(decks > 15, "only {decks} decks found");
    let known = |name: &str| STOP_SHORT.iter().any(|(k, _)| *k == name);
    let news: Vec<_> = stopped.iter().filter(|(name, _)| !known(name)).collect();
    assert!(news.is_empty(), "do not reach both ends: {news:#?}");
}

type Pages<'a> = [(usize, &'a (String, String))];

/// How many of `pages` are decks, and those that do not go to the last
/// slide and back, with what they said. `None`: no browser, test skipped.
async fn both_ends(pages: &Pages<'_>) -> Option<(usize, Vec<(String, String)>)> {
    let h = Harness::start().await?;
    let mut decks = 0;
    let mut stopped = Vec::new();
    for (i, (name, html)) in pages {
        eprintln!("page {i}: {name}");
        h.load_keyed(html, Some(&format!("ends{i}"))).await;
        // The answer to each command by its id: some of these decks post
        // slide states of their own. A smooth scroll passes the slide asked
        // for on its way to another: Previous is read again at rest.
        let got = h
            .eval(&format!(
                "(async () => {{ await window.__after('od:ready', 0, null, {LOAD_MS}); \
                   const deck = await window.__after('od:deck-ready', 0, null, 1500).catch(() => null); \
                   if (!deck) return null; \
                   const t0 = performance.now(); \
                   const ask = (action, requestId) => {{ window.__send({{ type: 'od:slide', action, requestId }}); \
                     return window.__after('od:slide-state', 0, (m) => m.requestId === requestId, 20000); }}; \
                   const last = await ask('last', 1); \
                   const prev = await ask('prev', 2); \
                   await new Promise((r) => setTimeout(r, 900)); \
                   const since = window.__msgs.length; \
                   window.__send({{ type: 'od:slide-state-request' }}); \
                   const stays = await window.__after('od:slide-state', since, null, 3000); \
                   const first = await ask('first', 3); \
                   const next = await ask('next', 4); \
                   return {{ count: last.count, last: last.active, prev: prev.active, stays: stays.active, \
                     first: first.active, next: next.active, \
                     ms: Math.round(performance.now() - t0) }}; }})()"
            ))
            .await;
        if got.is_null() {
            continue;
        }
        decks += 1;
        eprintln!("{name}: {got}");
        let last = got["count"].as_i64().unwrap() - 1;
        let before = (last - 1).max(0);
        let want = [last, before, before, 0, last.min(1)];
        if ["last", "prev", "stays", "first", "next"].map(|k| got[k].as_i64()) != want.map(Some) {
            stopped.push((name.clone(), got.to_string()));
        }
    }
    h.close().await;
    Some((decks, stopped))
}

/// The frame is a srcdoc with no base URL: a deck runtime the example loads
/// from its own folder (`<script src="assets/deck-stage.js">`) goes inline,
/// as the daemon would have served it.
fn inline_local_scripts(html: &str, dir: &Path) -> String {
    let mut out = html.to_owned();
    while let Some(at) = out.find("<script src=\"") {
        let rest = &out[at + 13..];
        let src = &rest[..rest.find('"').unwrap()];
        let tag_end = at + out[at..].find("</script>").unwrap() + 9;
        let body = std::fs::read_to_string(dir.join(src)).unwrap_or_default();
        out.replace_range(at..tag_end, &format!("<script>{body}</script>"));
    }
    out
}

/// The same for the stylesheets (`<link rel="stylesheet" href="…">`), which
/// say how a deck shows its slides.
fn inline_local_styles(html: &str, dir: &Path) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find("<link ") {
        let end = at + rest[at..].find('>').unwrap() + 1;
        let tag = &rest[at..end];
        out.push_str(&rest[..at]);
        rest = &rest[end..];
        let css = tag
            .split_once("href=\"")
            .filter(|_| tag.contains("stylesheet"))
            .and_then(|(_, h)| std::fs::read_to_string(dir.join(h.split('"').next()?)).ok());
        match css {
            Some(css) => out.push_str(&format!("<style>{css}</style>")),
            None => out.push_str(tag),
        }
    }
    out + rest
}

/// An element whose class list has `slide`, or a `data-od-slide` attribute.
fn has_slide_markup(html: &str) -> bool {
    html.contains("data-od-slide")
        || html.match_indices("class=").any(|(at, _)| {
            let rest = &html[at + 6..];
            let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else {
                return false;
            };
            let value = &rest[1..];
            value[..value.find(quote).unwrap_or(0)]
                .split_whitespace()
                .any(|c| c == "slide")
        })
}
