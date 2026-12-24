//! One browser kept running between exports: started once for exports in
//! a row, each export in a browser context of its own that goes with it,
//! closed once idle or on `close_browsers`, started again after it was
//! killed.
//!
//! Most tests start Chrome through a wrapper that writes its pid (`exec`
//! keeps it) to count starts. Needs Chrome like `chrome.rs`;
//! `OD_SKIP_CHROME_TESTS=1` skips it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

mod common;

use od_export::{DeckMode, RenderTarget, Renderer};
use od_render_cdp::{CdpRenderer, find_chrome};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DECK: &str = "<!doctype html><html><head><style>\
body{margin:0} .slide{width:1280px;height:720px;background:#fff}\
</style></head><body>\
<section class=\"slide\"><h1>One</h1></section>\
<section class=\"slide\"><h1>Two</h1></section>\
</body></html>";

fn chrome() -> Option<PathBuf> {
    if std::env::var("OD_SKIP_CHROME_TESTS").as_deref() == Ok("1") {
        eprintln!("OD_SKIP_CHROME_TESTS=1: skipping real-browser tests");
        return None;
    }
    Some(find_chrome().expect("Chrome/Edge/Chromium is required for these tests"))
}

/// A browser at `dir/chrome-with-pid` that appends its pid to
/// `dir/starts` and runs Chrome under it.
#[cfg(unix)]
fn counting(dir: &Path, exe: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let wrapper = dir.join("chrome-with-pid");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\necho $$ >> '{}'\nexec '{}' \"$@\"\n",
            dir.join("starts").display(),
            exe.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    wrapper
}

/// The pids `counting`'s browsers wrote, one per start.
#[cfg(unix)]
fn starts(dir: &Path) -> Vec<i32> {
    std::fs::read_to_string(dir.join("starts"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

/// Whether a process `pid` is there. Not through `ps`: it is setuid root on
/// macOS and cannot run inside `sandbox-exec` (the pre-merge check). The
/// browsers counted are our children, and closing one `wait`s for it, so
/// none lingers unreaped.
fn runs(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let pid = nix::unistd::Pid::from_raw(i32::try_from(pid).unwrap());
        !matches!(
            nix::sys::signal::kill(pid, None),
            Err(nix::errno::Errno::ESRCH)
        )
    }
    #[cfg(windows)]
    {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    }
}

/// Waits up to `limit` for `pid` to stop running; whether it did.
async fn ends_within(pid: u32, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    while runs(pid) {
        if Instant::now() > until {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    true
}

fn deck(dir: &Path) -> RenderTarget {
    common::write(dir, "deck.html", DECK)
}

/// A PDF, then the slides' layouts (the PPTX export) of the same deck: one
/// browser start.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_exports_start_one_browser() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let renderer = common::renderer(&counting(dir.path(), &exe));
    let target = deck(dir.path());

    let pdf = renderer
        .print_pdf(&target, DeckMode::Auto)
        .await
        .unwrap()
        .bytes;
    assert!(pdf.starts_with(b"%PDF"));
    let layouts = renderer.extract_layouts(&target).await.unwrap();
    assert_eq!(layouts.len(), 2);
    assert_eq!(
        starts(dir.path()).len(),
        1,
        "every export started a browser"
    );
}

/// No export for the idle time: the browser quits.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_browser_quits() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let renderer =
        common::renderer(&counting(dir.path(), &exe)).with_idle_timeout(Duration::from_millis(300));
    renderer
        .print_pdf(&deck(dir.path()), DeckMode::Auto)
        .await
        .unwrap();
    let [pid] = starts(dir.path())[..] else {
        panic!("{:?}", starts(dir.path()))
    };
    let pid = u32::try_from(pid).unwrap();
    // Idle (0.3 s) and closing (it quits within a second or two).
    assert!(
        ends_within(pid, Duration::from_secs(15)).await,
        "the browser still runs 15 s after its last export"
    );
    assert!(renderer.browser_pids().is_empty());
}

/// An export leaves no tab and no browser context in the browser kept
/// running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_export_leaves_no_tab() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let renderer = common::renderer(&exe);
    let target = deck(dir.path());
    renderer.print_pdf(&target, DeckMode::Auto).await.unwrap();
    // A tab per slide, each in a context of its own.
    let tabs = renderer.clone().with_frame_tabs(2);
    let slides = tabs.render_slides(&target, DeckMode::Auto).await.unwrap();
    assert_eq!(slides.images.len(), 2);
    assert_eq!(tabs.extract_layouts(&target).await.unwrap().len(), 2);

    assert_no_tab_left(&renderer).await;
    renderer.close_browsers().await;
}

/// No page of an export left open in `renderer`'s browsers, and no browser
/// context of one.
async fn assert_no_tab_left(renderer: &CdpRenderer) {
    let (pages, contexts) = renderer.open_tabs().await;
    assert!(
        !pages.iter().any(|url| url.starts_with("file:")),
        "tabs left: {pages:?}"
    );
    assert_eq!(contexts, 0, "browser contexts left; pages {pages:?}");
}

/// Nine 960×540 slides; showing slide 8 throws (the deck's own
/// `setAttribute` on it), which in four tabs is the last tab's first.
const FAILS_ON_SLIDE_8: &str = r#"<!doctype html><html><head><style>
body{margin:0} .slide{width:960px;height:540px;background:#fff}
</style></head><body>
<section class="slide">1</section><section class="slide">2</section><section class="slide">3</section>
<section class="slide">4</section><section class="slide">5</section><section class="slide">6</section>
<section class="slide">7</section><section class="slide" id="broken">8</section><section class="slide">9</section>
<script>
const broken = document.getElementById('broken');
broken.setAttribute = function (name, value) {
  if (name === 'data-od-capture-active') throw new Error('slide 8 broke');
  return Element.prototype.setAttribute.call(this, name, value);
};
</script></body></html>"#;

/// A deck's slide failing in a tab beside the first fails the slides and
/// the layouts (PPTX, PNG deck, editable PPTX), with the slide it failed
/// on, while the other tabs capture fine; every tab and context goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slide_failing_in_another_tab_fails_the_export_and_leaves_no_tab() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let renderer = common::renderer(&exe);
    let target = common::write(dir.path(), "deck.html", FAILS_ON_SLIDE_8);
    let tabs = renderer.clone().with_frame_tabs(4);

    let err = tabs
        .render_slides(&target, DeckMode::Auto)
        .await
        .expect_err("slide 8 failed")
        .to_string();
    assert!(err.contains("showing slide 8"), "{err}");
    let err = tabs
        .extract_layouts(&target)
        .await
        .expect_err("slide 8 failed")
        .to_string();
    assert!(err.contains("showing slide 8"), "{err}");

    assert_no_tab_left(&renderer).await;
    renderer.close_browsers().await;
}

/// A deck that shows eight or nine slides, by a coin toss on load: tabs
/// load at one size and are fitted alike (#532), so only a deck unlike
/// itself from one load to the next differs between them.
const EIGHT_OR_NINE: &str = r#"<!doctype html><html><head><style>
body{margin:0} .slide{width:960px;height:540px;background:#fff}
</style></head><body>
<section class="slide">1</section><section class="slide">2</section><section class="slide">3</section>
<section class="slide">4</section><section class="slide">5</section><section class="slide">6</section>
<section class="slide">7</section><section class="slide">8</section>
<script>
if (Math.random() < 0.5) document.body.insertAdjacentHTML('beforeend', '<section class="slide">9</section>');
</script></body></html>"#;

/// A tab beside the first that shows the deck with other slides than the
/// first fails the export rather than capture slides that are not there;
/// every tab and context goes. The tabs agree by chance at most one export
/// in eight, so a few tries see them disagree.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deck_unlike_itself_in_another_tab_fails_the_export() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let renderer = common::renderer(&exe);
    let mut target = common::write(dir.path(), "deck.html", EIGHT_OR_NINE);
    (target.width, target.height) = (1280, 720);
    let tabs = renderer.clone().with_frame_tabs(4);

    let mut err = None;
    for _ in 0..12 {
        match tabs.render_slides(&target, DeckMode::Auto).await {
            Ok(slides) => assert!(matches!(slides.images.len(), 8 | 9)),
            Err(e) => {
                err = Some(e.to_string());
                break;
            }
        }
    }
    let err = err.expect("the tabs disagreed in none of 12 exports");
    assert!(
        err.contains("slides in another tab,") && err.contains("in the first"),
        "{err}"
    );

    assert_no_tab_left(&renderer).await;
    renderer.close_browsers().await;
}

/// The page writes all it can keep (local storage, IndexedDB, a cookie,
/// Cache Storage, a service worker); the next export of the same page
/// finds none of it. A `file:` page gets no cookie and no service worker
/// (Chrome), and the renderer loads nothing else; they are tried anyway.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_export_sees_nothing_of_the_one_before() {
    const WRITE: &str = r"(async () => {
        localStorage.setItem('od-left', 'yes');
        const db = await new Promise((ok, no) => {
            const r = indexedDB.open('od-left', 1);
            r.onupgradeneeded = () => r.result.createObjectStore('s');
            r.onsuccess = () => ok(r.result);
            r.onerror = () => no(r.error);
        });
        await new Promise((ok) => {
            const t = db.transaction('s', 'readwrite');
            t.objectStore('s').put('yes', 'k');
            t.oncomplete = ok;
        });
        db.close();
        document.cookie = 'od_left=yes; max-age=3600';
        try { await (await caches.open('od-left')).put('/x', new Response('yes')); } catch (e) {}
        try { await navigator.serviceWorker.register('sw.js'); } catch (e) {}
        return {
            local: localStorage.getItem('od-left'),
            idb: (await indexedDB.databases()).map((d) => d.name),
        };
    })()";
    const READ: &str = r"(async () => {
        let cached = [];
        try { cached = await caches.keys(); } catch (e) {}
        let workers = [];
        try { workers = await navigator.serviceWorker.getRegistrations(); } catch (e) {}
        return {
            local: localStorage.getItem('od-left'),
            idb: (await indexedDB.databases()).map((d) => d.name),
            cookie: document.cookie,
            cached,
            workers: workers.length,
        };
    })()";
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let renderer = common::renderer(&exe);
    let target = common::write(dir.path(), "page.html", "<!doctype html><h1>Kept?</h1>");

    let wrote = renderer.evaluate(&target, WRITE).await.unwrap();
    // Within one export it is all there: the test reads what a page keeps.
    assert_eq!(wrote["local"], "yes", "{wrote}");
    assert_eq!(wrote["idb"], serde_json::json!(["od-left"]), "{wrote}");

    let read = renderer.evaluate(&target, READ).await.unwrap();
    assert_eq!(
        read,
        serde_json::json!({"local": null, "idb": [], "cookie": "", "cached": [], "workers": 0}),
        "the second export saw the first one's storage"
    );
    renderer.close_browsers().await;
}

/// The browser killed between two exports: the second starts a new one.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_killed_between_exports_is_started_again() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let renderer = common::renderer(&counting(dir.path(), &exe));
    let target = deck(dir.path());
    renderer.print_pdf(&target, DeckMode::Auto).await.unwrap();
    let [pid] = starts(dir.path())[..] else {
        panic!("{:?}", starts(dir.path()))
    };
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(pid),
        nix::sys::signal::Signal::SIGKILL,
    )
    .unwrap();

    let pdf = renderer
        .print_pdf(&target, DeckMode::Auto)
        .await
        .unwrap()
        .bytes;
    assert!(pdf.starts_with(b"%PDF"));
    let started = starts(dir.path());
    assert_eq!(started.len(), 2, "{started:?}");
    renderer.close_browsers().await;
}

/// Sends `signal` to `pid`, as a kill or a hang would come.
#[cfg(unix)]
fn signal(pid: i32, signal: nix::sys::signal::Signal) {
    let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), signal);
}

/// Kills, when dropped, every browser `counting` started in its folder: a
/// stopped one would otherwise outlive a failed test.
#[cfg(unix)]
struct KillStarts(PathBuf);

#[cfg(unix)]
impl Drop for KillStarts {
    fn drop(&mut self) {
        for pid in starts(&self.0) {
            signal(pid, nix::sys::signal::Signal::SIGKILL);
        }
    }
}

/// The browser kept running hangs (stopped, its connection still open)
/// between two exports: the second lets it go after the context wait and
/// opens its page on a new one, well within the open limit; the export
/// after that keeps the new one.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hung_browser_is_let_go_of_and_the_export_opens_on_a_new_one() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let _kill = KillStarts(dir.path().to_path_buf());
    let renderer = common::renderer(&counting(dir.path(), &exe));
    let target = deck(dir.path());
    renderer.print_pdf(&target, DeckMode::Auto).await.unwrap();
    let [pid] = starts(dir.path())[..] else {
        panic!("{:?}", starts(dir.path()))
    };
    signal(pid, nix::sys::signal::Signal::SIGSTOP);

    let started = Instant::now();
    let pdf = renderer
        .print_pdf(&target, DeckMode::Auto)
        .await
        .unwrap()
        .bytes;
    assert!(pdf.starts_with(b"%PDF"));
    eprintln!("opened on a new browser in {:?}", started.elapsed());
    // The context wait (10 s) and a start (seconds), below the 30 s a
    // browser kept running gets for the whole open, and far below 90 s.
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
    renderer.print_pdf(&target, DeckMode::Auto).await.unwrap();
    let started = starts(dir.path());
    assert_eq!(started.len(), 2, "{started:?}");
    renderer.close_browsers().await;
}

/// A page that stops animation frames: settling it never ends.
const NO_FRAMES: &str = "<!doctype html><html><head><script>\
window.requestAnimationFrame = function () { return 0; };\
</script></head><body><h1>Frozen</h1></body></html>";

/// The browser hangs during an export, so its context cannot be disposed
/// when the export fails: the browser goes with it. Running again later, it
/// is not handed to the next export, which could find that export's tab
/// and storage there. Another export still on it is not ended under it:
/// the browser quits once that one is done.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_context_that_cannot_be_disposed_takes_the_browser_with_it() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let _kill = KillStarts(dir.path().to_path_buf());
    let renderer = common::renderer(&counting(dir.path(), &exe));
    let target = deck(dir.path());
    renderer.print_pdf(&target, DeckMode::Auto).await.unwrap();
    let [pid] = starts(dir.path())[..] else {
        panic!("{:?}", starts(dir.path()))
    };

    let late = common::write(dir.path(), "late.html", LATE_FRAME);
    let other = tokio::spawn({
        let renderer = renderer.clone();
        async move { renderer.print_pdf(&late, DeckMode::Auto).await }
    });
    tab_opens(&renderer, "late.html").await;
    let frozen = common::write(dir.path(), "frozen.html", NO_FRAMES);
    // Only this export gives up early: a short step for the others failed
    // printing on a loaded machine. Clones share the browser.
    let export = tokio::spawn({
        let renderer = renderer.clone().with_step_timeout(Duration::from_secs(3));
        async move { renderer.print_pdf(&frozen, DeckMode::Auto).await }
    });
    // Once its page is open (settling waits forever), the browser hangs.
    tab_opens(&renderer, "frozen.html").await;
    signal(pid, nix::sys::signal::Signal::SIGSTOP);
    let failed = tokio::time::timeout(Duration::from_secs(60), export)
        .await
        .expect("the export still waits a minute on")
        .unwrap();
    assert!(failed.is_err(), "{failed:?}");
    // Running again: only letting it go keeps it from the next export.
    signal(pid, nix::sys::signal::Signal::SIGCONT);

    renderer.print_pdf(&target, DeckMode::Auto).await.unwrap();
    let started = starts(dir.path());
    assert_eq!(
        started.len(),
        2,
        "the browser that kept a context was handed on: {started:?}"
    );
    let pdf = other.await.unwrap();
    assert!(pdf.unwrap().bytes.starts_with(b"%PDF"));
    assert!(
        ends_within(u32::try_from(pid).unwrap(), Duration::from_secs(20)).await,
        "the browser let go of still runs after its last export"
    );
    renderer.close_browsers().await;
}

/// Waits, at most 20 s, until a tab of the browsers kept running shows the
/// page `name`.
#[cfg(unix)]
async fn tab_opens(renderer: &CdpRenderer, name: &str) {
    let until = Instant::now() + Duration::from_secs(20);
    while !renderer
        .open_tabs()
        .await
        .0
        .iter()
        .any(|url| url.ends_with(name))
    {
        assert!(Instant::now() < until, "{name} never opened");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A page whose first animation frame comes 35 s late: settling it takes
/// that long, then the export succeeds.
#[cfg(unix)]
const LATE_FRAME: &str = "<!doctype html><html><head><script>\
var raf = window.requestAnimationFrame.bind(window); var held = false;\
window.requestAnimationFrame = function (cb) {\
if (held) { return raf(cb); } held = true;\
return setTimeout(function () { raf(cb); }, 35000); };\
</script></head><body><h1>Late</h1></body></html>";

/// A page whose script never ends: it never loads.
#[cfg(unix)]
const NEVER_LOADS: &str = "<!doctype html><html><head><script>while (true) {}</script>\
</head><body><h1>Never</h1></body></html>";

/// A page that loads after its script has run for 4 s.
#[cfg(unix)]
const SLOW_LOAD: &str = "<!doctype html><html><head><script>\
var until = Date.now() + 4000; while (Date.now() < until) {}\
</script></head><body><h1>Slow</h1></body></html>";

/// One export's page never loads while another export runs on the same
/// browser: the failing one says so, and the browser, which still answers,
/// stays for the other, which succeeds.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failing_page_leaves_the_other_export_running() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let _kill = KillStarts(dir.path().to_path_buf());
    let renderer = common::renderer(&counting(dir.path(), &exe));
    renderer
        .print_pdf(&deck(dir.path()), DeckMode::Auto)
        .await
        .unwrap();

    let late = common::write(dir.path(), "late.html", LATE_FRAME);
    let started = Instant::now();
    let other = tokio::spawn({
        let renderer = renderer.clone();
        async move {
            let pdf = renderer.print_pdf(&late, DeckMode::Auto).await;
            (pdf, started.elapsed())
        }
    });
    tab_opens(&renderer, "late.html").await;
    let never = common::write(dir.path(), "never.html", NEVER_LOADS);
    let failed = renderer.print_pdf(&never, DeckMode::Auto).await;
    eprintln!("the failing page: {failed:?} after {:?}", started.elapsed());
    let (pdf, took) = other.await.unwrap();
    eprintln!(
        "the other export: {:?} after {took:?}",
        pdf.as_ref().map(|p| p.bytes.len())
    );
    assert!(pdf.unwrap().bytes.starts_with(b"%PDF"));
    let Err(e) = failed else {
        panic!("a page that never loads printed")
    };
    assert!(e.to_string().contains("a script on the page"), "{e}");
    let started = starts(dir.path());
    assert_eq!(
        started.len(),
        1,
        "the failing page took the browser: {started:?}"
    );
    renderer.close_browsers().await;
}

/// The browser kept running hangs after the export's context and tab are
/// made, while the page loads: the export lets it go once the open on a
/// kept browser runs out (30 s) and it no longer answers, and opens the page
/// on a new one. Waiting the whole open limit instead (90 s) leaves no
/// time for that.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_that_hangs_while_the_page_loads_is_let_go_of() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let _kill = KillStarts(dir.path().to_path_buf());
    let renderer = common::renderer(&counting(dir.path(), &exe));
    renderer
        .print_pdf(&deck(dir.path()), DeckMode::Auto)
        .await
        .unwrap();
    let [pid] = starts(dir.path())[..] else {
        panic!("{:?}", starts(dir.path()))
    };

    let slow = common::write(dir.path(), "slow.html", SLOW_LOAD);
    let started = Instant::now();
    let export = tokio::spawn({
        let renderer = renderer.clone();
        async move { renderer.print_pdf(&slow, DeckMode::Auto).await }
    });
    tab_opens(&renderer, "slow.html").await;
    signal(pid, nix::sys::signal::Signal::SIGSTOP);

    let pdf = export.await.unwrap();
    eprintln!("opened on a new browser in {:?}", started.elapsed());
    assert!(pdf.unwrap().bytes.starts_with(b"%PDF"));
    // 30 s, the 5 s question, a start and the 4 s load: about 40 s. The
    // bound leaves a loaded runner room and stays below the 90 s limit.
    assert!(
        started.elapsed() < Duration::from_secs(75),
        "{:?}",
        started.elapsed()
    );
    let started = starts(dir.path());
    assert_eq!(started.len(), 2, "{started:?}");
    renderer.close_browsers().await;
}

/// The browser hangs under one export while another runs on it; the hang
/// passes. The first lets it go and opens on a new browser; the other,
/// still holding the old one, is not ended under it, and the old browser
/// quits once that export is done.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_let_go_of_under_another_export_quits_when_it_is_done() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let _kill = KillStarts(dir.path().to_path_buf());
    let renderer = common::renderer(&counting(dir.path(), &exe));
    let target = deck(dir.path());
    renderer.print_pdf(&target, DeckMode::Auto).await.unwrap();
    let [pid] = starts(dir.path())[..] else {
        panic!("{:?}", starts(dir.path()))
    };

    let late = common::write(dir.path(), "late.html", LATE_FRAME);
    let other = tokio::spawn({
        let renderer = renderer.clone();
        async move { renderer.print_pdf(&late, DeckMode::Auto).await }
    });
    tab_opens(&renderer, "late.html").await;
    signal(pid, nix::sys::signal::Signal::SIGSTOP);
    let first = tokio::spawn({
        let renderer = renderer.clone();
        async move { renderer.print_pdf(&target, DeckMode::Auto).await }
    });
    // The context wait (10 s) lets it go and a new browser starts.
    let until = Instant::now() + Duration::from_secs(60);
    while starts(dir.path()).len() < 2 {
        assert!(Instant::now() < until, "no new browser started");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    signal(pid, nix::sys::signal::Signal::SIGCONT);

    assert!(first.await.unwrap().unwrap().bytes.starts_with(b"%PDF"));
    let pdf = other.await.unwrap();
    assert!(pdf.unwrap().bytes.starts_with(b"%PDF"));
    assert!(
        ends_within(u32::try_from(pid).unwrap(), Duration::from_secs(20)).await,
        "the browser let go of still runs after its last export"
    );
    let started = starts(dir.path());
    assert_eq!(started.len(), 2, "{started:?}");
    renderer.close_browsers().await;
}

/// `close_browsers` (the daemon shutting down) ends the browser kept
/// running at once, whatever the idle time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_the_renderers_browsers_leaves_none() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let renderer = common::renderer(&exe);
    renderer
        .print_pdf(&deck(dir.path()), DeckMode::Auto)
        .await
        .unwrap();
    let pids = renderer.browser_pids();
    // A child of ours: on macOS an `.app` starts through LaunchServices
    // instead, and has no pid here.
    if pids.is_empty() && cfg!(target_os = "macos") {
        renderer.close_browsers().await;
        return eprintln!("the browser is not our child: nothing to count");
    }
    let [pid] = pids[..] else { panic!("{pids:?}") };
    renderer.close_browsers().await;
    assert!(
        ends_within(pid, Duration::from_secs(5)).await,
        "the browser still runs after close_browsers"
    );
    assert!(renderer.browser_pids().is_empty());
}

/// Exports one after the other, two at a time, with the idle timer running
/// out between them: none fails, whichever wins.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exports_racing_the_idle_timer_all_succeed() {
    let Some(exe) = chrome() else { return };
    let dir = tempfile::tempdir().unwrap();
    let renderer = common::renderer(&exe).with_idle_timeout(Duration::from_millis(1));
    let target = common::write(dir.path(), "page.html", "<!doctype html><h1>Race</h1>");
    let stream = |renderer: CdpRenderer, target: RenderTarget| async move {
        for _ in 0..6 {
            renderer
                .capture_page(&target, od_export::CaptureOptions::default())
                .await
                .unwrap();
        }
    };
    tokio::join!(
        stream(renderer.clone(), target.clone()),
        stream(renderer.clone(), target.clone())
    );
    renderer.close_browsers().await;
}

/// A browser that never starts: the export waiting for it to start gets
/// its own failure, not a word about another sandbox for having waited.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiting_for_a_start_that_fails_says_nothing_of_the_sandbox() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let never = dir.path().join("never-starts");
    std::fs::write(&never, "#!/bin/sh\nexec sleep 600\n").unwrap();
    std::fs::set_permissions(&never, std::fs::Permissions::from_mode(0o755)).unwrap();
    let renderer = CdpRenderer::with_executable(&never).with_launch_timeout(Duration::from_secs(1));
    let target = deck(dir.path());
    let started = Instant::now();
    let (a, b) = tokio::join!(
        renderer.print_pdf(&target, DeckMode::Auto),
        renderer.print_pdf(&target, DeckMode::Auto)
    );
    for result in [a, b] {
        let Err(od_export::RenderError::Unavailable(msg)) = result else {
            panic!("{result:?}")
        };
        assert!(!msg.contains("did not show the page"), "{msg}");
        assert!(msg.contains("cannot start"), "{msg}");
    }
    eprintln!("both failed in {:?}", started.elapsed());
}
