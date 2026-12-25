//! Real Chrome: frame N of a film shows the page as it is at N / fps, however
//! long the computer took to get to that frame. The clock of the page's
//! animations is the film's, not the computer's: nightly 51685728863 had a
//! film whose box never moved, as its animation was over before the first
//! frame was asked for.
//!
//! Needs Chrome, Edge or Chromium (`OD_CHROME_PATH` or a standard install).
//! Missing browser = failure, unless `OD_SKIP_CHROME_TESTS=1` is set.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use od_export::image::{Rgb, decode_rgb};
use od_export::renderer::frame_file_name;
use od_export::{FrameOptions, RenderTarget, Renderer};
use od_render_cdp::CdpRenderer;
use std::path::Path;
use std::time::Duration;

/// The page is busy for this long right after it loaded, ms: longer than any
/// animation of [`ROWS`], as a slow computer is.
const BUSY_MS: u32 = 2500;
const FPS: u32 = 10;
const FRAMES: u32 = 20;
const ROW: usize = 40;

/// How a row's box moves: its name, its HTML (`<b>` is the box, at the left
/// edge), and where its left edge is `t` ms into the film.
type Row = (&'static str, &'static str, fn(f64) -> f64);

/// `(t - from) / 1000 * speed` between `from` and `to` ms, else 0.
fn moving(t: f64, from: f64, to: f64, speed: f64) -> f64 {
    if (from..to).contains(&t) {
        (t - from) / 1000.0 * speed
    } else {
        0.0
    }
}

const ROWS: &[Row] = &[
    (
        "CSS animation, fill none, shorter than the film",
        r#"<b style="animation: go .75s linear"></b>"#,
        |t| moving(t, 0.0, 750.0, 800.0),
    ),
    (
        "CSS animation, fill none, as long as the film",
        r#"<b style="animation: go 2s linear"></b>"#,
        |t| moving(t, 0.0, 2000.0, 300.0),
    ),
    (
        "CSS animation after a delay, fill both",
        r#"<b style="animation: go .75s .45s linear both"></b>"#,
        |t| (t - 450.0).clamp(0.0, 750.0) / 1000.0 * 800.0,
    ),
    (
        "CSS animation without end",
        r#"<b style="animation: go .75s linear infinite"></b>"#,
        |t| (t % 750.0) / 1000.0 * 800.0,
    ),
    (
        "transition a script starts on load",
        r#"<b id="transition" style="transition: transform .75s linear"></b>
<script>transition.offsetWidth; transition.style.transform = 'translateX(600px)';</script>"#,
        |t| t.min(750.0) / 1000.0 * 800.0,
    ),
    (
        "Web Animations, fill none",
        r#"<b id="web"></b><script>web.animate(GO, 750);</script>"#,
        |t| moving(t, 0.0, 750.0, 800.0),
    ),
    (
        "Web Animations at twice the speed",
        r#"<b id="twice"></b><script>twice.animate(GO, 1500).playbackRate = 2;</script>"#,
        |t| moving(t, 0.0, 750.0, 800.0),
    ),
    (
        "Web Animations backwards",
        r#"<b id="reversed"></b><script>reversed.animate(GO, { duration: 750, fill: 'both' }).reverse();</script>"#,
        |t| {
            if t < 750.0 {
                600.0 - t / 1000.0 * 800.0
            } else {
                0.0
            }
        },
    ),
    (
        "class taken off when the animation ends",
        r#"<style>.once { animation: go .75s linear both; }</style><b id="once" class="once"></b>
<script>once.addEventListener('animationend', () => once.classList.remove('once'));</script>"#,
        |t| moving(t, 0.0, 750.0, 800.0),
    ),
    (
        "one animation after another, by animationend",
        r#"<style>.one { animation: go .45s linear; } .two { animation: on .75s linear; }
@keyframes on { to { transform: translateX(600px); } }</style>
<b id="chain" class="one"></b>
<script>chain.addEventListener('animationend', () => { chain.className = chain.className === 'one' ? 'two' : ''; });</script>"#,
        |t| moving(t, 0.0, 450.0, 600.0 / 0.45) + moving(t, 450.0, 1200.0, 800.0),
    ),
    (
        "one animation after another, by onfinish, the first at twice the speed",
        r#"<b id="finish"></b>
<script>const first = finish.animate(GO, 1100);
first.playbackRate = 2;
first.onfinish = () => finish.animate(GO, 750);</script>"#,
        |t| moving(t, 0.0, 550.0, 600.0 / 0.55) + moving(t, 550.0, 1300.0, 800.0),
    ),
    (
        "Web Animations backwards, fill none",
        r#"<b id="bare"></b><script>bare.animate(GO, 750).reverse();</script>"#,
        |t| {
            if t < 750.0 {
                600.0 - t / 1000.0 * 800.0
            } else {
                0.0
            }
        },
    ),
    (
        "one animation after another begins, by animationstart",
        r#"<style>.wait { animation: still 1s .65s linear; } @keyframes still { to { opacity: 1; } }</style>
<b id="starts" class="wait"></b>
<script>starts.addEventListener('animationstart', () => starts.animate(GO, 750));</script>"#,
        |t| moving(t, 650.0, 1400.0, 800.0),
    ),
    (
        "one animation after another, by a timer that the end of the first sets",
        r#"<b id="timed"></b>
<script>timed.animate(GO, 650).onfinish = () => setTimeout(() => setTimeout(() => timed.animate(GO, 750), 0), 0);</script>"#,
        |t| moving(t, 0.0, 650.0, 600.0 / 0.65) + moving(t, 650.0, 1400.0, 800.0),
    ),
    (
        "in a closed shadow root",
        r#"<div id="sealed"></div><script>sealed.attachShadow({ mode: 'closed' }).innerHTML =
'<style>@keyframes go { to { transform: translateX(600px); } } b { position: absolute; left: 0; width: 40px; height: 40px; background: #000; animation: go .75s linear both; }</style><b></b>';</script>"#,
        |t| t.min(750.0) / 1000.0 * 800.0,
    ),
    (
        "in what an SVG <use> shows",
        r##"<svg width="800" height="40" style="position:absolute;left:0;top:0"><style>.used { animation: go .75s linear both; }</style>
<defs><rect id="shape" class="used" width="40" height="40"/></defs><use href="#shape"/></svg>"##,
        |t| t.min(750.0) / 1000.0 * 800.0,
    ),
    (
        "SVG animate",
        r#"<svg width="800" height="40" style="position:absolute;left:0;top:0"><rect width="40" height="40"><animate attributeName="x" from="0" to="600" dur="0.75s" fill="freeze"/></rect></svg>"#,
        |t| t.min(750.0) / 1000.0 * 800.0,
    ),
    (
        "SVG animate, one after another",
        r#"<svg width="800" height="40" style="position:absolute;left:0;top:0"><rect width="40" height="40"><animate id="first" attributeName="x" from="0" to="600" dur="0.75s"/><animate attributeName="x" from="0" to="300" begin="first.end" dur="0.75s"/></rect></svg>"#,
        |t| moving(t, 0.0, 750.0, 800.0) + moving(t, 750.0, 1500.0, 400.0),
    ),
    (
        "in a shadow root",
        r#"<div id="host"></div><script>host.attachShadow({ mode: 'open' }).innerHTML =
'<style>@keyframes go { to { transform: translateX(600px); } } b { position: absolute; left: 0; width: 40px; height: 40px; background: #000; animation: go .75s linear; }</style><b></b>';</script>"#,
        |t| moving(t, 0.0, 750.0, 800.0),
    ),
    (
        "in a frame",
        r#"<iframe style="position:absolute;left:0;top:0;width:800px;height:40px;border:0" srcdoc="<style>body { margin: 0; } @keyframes go { to { transform: translateX(600px); } } b { position: absolute; left: 0; width: 40px; height: 40px; background: #000; animation: go .75s linear; }</style><b></b>"></iframe>"#,
        |t| moving(t, 0.0, 750.0, 800.0),
    ),
];

/// A film with every one of [`ROWS`], busy for `busy` ms once it is loaded.
fn film(dir: &Path, busy: u32) -> RenderTarget {
    let rows: String = ROWS
        .iter()
        .enumerate()
        .map(|(i, (_, html, _))| {
            format!(r#"<div class="row" style="top:{}px">{html}</div>"#, i * ROW)
        })
        .collect();
    let html = format!(
        r#"<!doctype html><html><head><style>
html, body {{ margin: 0; background: #fff; }}
@keyframes go {{ to {{ transform: translateX(600px); }} }}
.row {{ position: absolute; left: 0; width: 800px; height: {ROW}px; }}
.row > b {{ position: absolute; left: 0; width: 40px; height: {ROW}px; background: #000; }}
</style><script>
const GO = {{ transform: ['none', 'translateX(600px)'] }};
addEventListener('load', () => requestAnimationFrame(() => requestAnimationFrame(() => {{
  const end = performance.now() + {busy};
  while (performance.now() < end);
}})));
</script></head><body>
<div data-composition-id="main" data-duration="2" data-width="800" data-height="840">{rows}</div>
</body></html>"#
    );
    let mut target = common::write(dir, "film.html", &html);
    (target.width, target.height) = (800, 840);
    target
}

/// Where the box of row `row` begins in a frame.
fn left_edge(rgb: &Rgb, row: usize) -> Option<usize> {
    let width = rgb.width as usize;
    let y = row * ROW + ROW / 2;
    (0..width).find(|x| rgb.pixels[(y * width + x) * 3] < 128)
}

/// The frames of `target`, captured in `tabs` tabs.
async fn shots(renderer: &CdpRenderer, target: &RenderTarget, tabs: usize) -> Vec<Rgb> {
    let options = FrameOptions {
        fps: FPS,
        duration_ms: 2000,
        require_timeline: false,
    };
    shots_of(renderer, target, tabs, options).await
}

/// [`shots`], with other `options`.
async fn shots_of(
    renderer: &CdpRenderer,
    target: &RenderTarget,
    tabs: usize,
    options: FrameOptions,
) -> Vec<Rgb> {
    let out = tempfile::tempdir().unwrap();
    let frames = renderer
        .clone()
        .with_frame_tabs(tabs)
        .render_frames(target, options, out.path())
        .await
        .unwrap();
    assert_eq!(frames.count, FRAMES);
    (0..FRAMES)
        .map(|i| decode_rgb(&std::fs::read(out.path().join(frame_file_name(i))).unwrap()).unwrap())
        .collect()
}

/// Every frame of [`film`], captured in `tabs` tabs: each box is where it is
/// at that frame's time.
async fn each_frame_is_at_its_time(renderer: &CdpRenderer, target: &RenderTarget, tabs: usize) {
    let shots = shots(renderer, target, tabs).await;
    let mut wrong = Vec::new();
    for (row, (name, _, place)) in ROWS.iter().enumerate() {
        let is: Vec<_> = shots.iter().map(|s| left_edge(s, row)).collect();
        let want: Vec<f64> = (0..FRAMES)
            .map(|i| place(f64::from(i * 1000 / FPS)))
            .collect();
        #[allow(clippy::cast_precision_loss)] // at most 800
        let is_right = is
            .iter()
            .zip(&want)
            .all(|(is, want)| is.is_some_and(|is| (is as f64 - want).abs() <= 1.5));
        if !is_right {
            wrong.push(format!("{name}:\n  is   {is:?}\n  want {want:.0?}"));
        }
    }
    assert!(wrong.is_empty(), "in {tabs} tabs:\n{}", wrong.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_frame_of_a_film_is_at_its_time() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    each_frame_is_at_its_time(&renderer, &film(dir.path(), 0), 1).await;
    renderer.close_browsers().await;
}

/// The page's animations would all be over by the first frame.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_frame_of_a_film_on_a_slow_computer_is_at_its_time() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    each_frame_is_at_its_time(&renderer, &film(dir.path(), BUSY_MS), 1).await;
    renderer.close_browsers().await;
}

/// Each tab but the first begins in the middle of the film, on a slow computer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_frame_of_a_film_in_four_tabs_is_at_its_time() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    each_frame_is_at_its_time(&renderer, &film(dir.path(), BUSY_MS), 4).await;
    renderer.close_browsers().await;
}

/// An animation that follows the scroll position has no time to set. It
/// failed the export; now it stays as the page shows it, and the rest moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_with_an_animation_that_follows_the_scrolling_is_captured() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut target = common::write(
        dir.path(),
        "film.html",
        r#"<!doctype html><style>
body { margin: 0; height: 3000px; }
@keyframes go { to { transform: translateX(600px); } }
b { position: absolute; left: 0; width: 40px; height: 40px; background: #000; }
</style><div data-composition-id="main" data-duration="2">
<b style="top: 0; animation: go 2s linear"></b>
<b style="top: 40px; animation: go linear both; animation-timeline: scroll()"></b></div>"#,
    );
    (target.width, target.height) = (800, 600);
    let shots = shots(&renderer, &target, 1).await;
    let of_row = |row| shots.iter().map(|s| left_edge(s, row)).collect::<Vec<_>>();
    let moved: Vec<_> = (0..20).map(|i| Some(i * 30)).collect();
    assert_eq!(of_row(0), moved);
    assert_eq!(of_row(1), [Some(0); 20]);
    renderer.close_browsers().await;
}

/// A timeline that switches a class on midway starts a transition there. Each
/// tab shows it alike, also one that begins while it runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transition_that_a_timeline_starts_begins_at_its_frame() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut target = common::write(
        dir.path(),
        "film.html",
        r#"<!doctype html><style>
body { margin: 0; }
b { position: absolute; left: 0; width: 40px; height: 40px; background: #000; transition: transform .8s linear; }
b.on { transform: translateX(600px); }
</style><div data-composition-id="main" data-duration="2"><b id="box"></b></div>
<script>window.__timelines = { main: { duration: () => 2, pause() {}, seek(t) { box.classList.toggle('on', t >= 0.7); } } };</script>"#,
    );
    (target.width, target.height) = (800, 600);
    let want: Vec<_> = (0..20_usize)
        .map(|i| Some(i.saturating_sub(7).min(8) * 75))
        .collect();
    for tabs in [1, 4] {
        let shots = shots(&renderer, &target, tabs).await;
        let is: Vec<_> = shots.iter().map(|s| left_edge(s, 0)).collect();
        assert_eq!(is, want, "in {tabs} tabs");
    }
    renderer.close_browsers().await;
}

/// A page that plays its animations by itself, by the computer's clock, until
/// the export pauses its timeline: the film begins at 0 s all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_that_played_by_itself_begins_at_its_start() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut target = common::write(
        dir.path(),
        "film.html",
        r#"<!doctype html><style>
body { margin: 0; }
b { position: absolute; left: 0; width: 40px; height: 40px; background: #000; }
</style><div data-composition-id="main" data-duration="2"><b id="box"></b></div>
<script>
const go = box.animate({ transform: ['none', 'translateX(600px)'] }, { duration: 2000, fill: 'both' });
const began = performance.now() - 300;
let playing = true;
(function play() {
  if (!playing) return;
  go.currentTime = performance.now() - began;
  requestAnimationFrame(play);
})();
window.__timelines = { main: { duration: () => 2, pause() { playing = false; }, seek() {} } };
</script>"#,
    );
    (target.width, target.height) = (800, 600);
    let shots = shots(&renderer, &target, 1).await;
    let is: Vec<_> = shots.iter().map(|s| left_edge(s, 0)).collect();
    let want: Vec<_> = (0..20).map(|i| Some(i * 30)).collect();
    assert_eq!(is, want);
    renderer.close_browsers().await;
}

/// The left edge of the box in each frame of a film of `body`, in `tabs` tabs.
async fn edges(
    renderer: &CdpRenderer,
    body: &str,
    tabs: usize,
    require_timeline: bool,
) -> Vec<Option<usize>> {
    let dir = tempfile::tempdir().unwrap();
    let mut target = common::write(
        dir.path(),
        "film.html",
        &format!(
            r#"<!doctype html><style>
body {{ margin: 0; }}
#box {{ position: absolute; left: 0; top: 0; width: 40px; height: 40px; background: #000; }}
</style><div data-composition-id="main" data-duration="2">{body}</div>"#
        ),
    );
    (target.width, target.height) = (800, 600);
    let options = FrameOptions {
        fps: FPS,
        duration_ms: 2000,
        require_timeline,
    };
    let shots = shots_of(renderer, &target, tabs, options).await;
    shots.iter().map(|s| left_edge(s, 0)).collect()
}

/// `px` a frame, from the left edge on.
fn steady(px: usize) -> Vec<Option<usize>> {
    (0..20).map(|i| Some(i * px)).collect()
}

const SVG: &str = r#"<svg id="s" width="800" height="40" style="position:absolute;left:0;top:0"><rect width="40" height="40"><animate attributeName="x" from="0" to="600" dur="2s" fill="freeze"/></rect></svg>"#;
const MOVED: &str = r#"<b id="box"></b><script>window.a = box.animate({ transform: ['none', 'translateX(600px)'] }, 2000);</script>"#;

/// Films whose timeline moves the box itself, by the means a page has: what
/// it has set last is what the frame shows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_timeline_sets_is_what_the_frame_shows() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let films = [
        (
            "the time of an SVG, at half speed",
            SVG,
            "s.pauseAnimations(); s.setCurrentTime(t / 2);",
            15,
        ),
        (
            "an animation made again for each frame",
            r#"<b id="box"></b>"#,
            "if (window.a) a.cancel(); window.a = box.animate(GO, 2000); a.pause(); a.currentTime = t * 1000;",
            30,
        ),
        (
            "the time of an animation made once, at half speed",
            r#"<b id="box"></b>"#,
            "window.a = window.a || box.animate(GO, 2000); a.pause(); a.currentTime = t * 500;",
            15,
        ),
        (
            "the time of an animation there from the start, at half speed",
            MOVED,
            "a.pause(); a.currentTime = t * 500;",
            15,
        ),
        (
            "the time of an animation that is not paused",
            MOVED,
            "a.currentTime = t * 500;",
            15,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, html, seek, px) in films {
        // With a transition on the page no frame is skipped on the way.
        for (style, tabs) in [("", 1), ("<i style='transition: color 1s'></i>", 4)] {
            let body = format!(
                "{html}{style}<script>const GO = {{ transform: ['none', 'translateX(600px)'] }};
window.__timelines = {{ main: {{ duration: () => 2, pause() {{}}, seek(t) {{ {seek} }} }} }};</script>"
            );
            let is = edges(&renderer, &body, tabs, true).await;
            if is != steady(px) {
                wrong.push(format!("{name}, {tabs} tabs, {style:?}: {is:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    renderer.close_browsers().await;
}

/// What a timeline sets once, at 1 s, stays so, or goes on from there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_timeline_sets_once_lasts() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let paused: Vec<_> = (0..20_usize).map(|i| Some(i.min(10) * 30)).collect();
    let on = steady(30);
    let back: Vec<_> = (0..20_usize)
        .map(|i| Some(if i < 10 { i } else { 9 } * 30))
        .collect();
    let again: Vec<_> = (0..20_usize).map(|i| Some(i % 10 * 30)).collect();
    let svg = SVG;
    let moved = MOVED;
    let mut wrong = Vec::new();
    let once = [
        ("an SVG paused", svg, "s.pauseAnimations();", &paused),
        // `pause` alone is no time: pages stop what they play that way, and
        // leave it to the export to move on.
        ("an animation paused", moved, "a.pause();", &on),
        (
            "an animation paused at its middle",
            moved,
            "a.pause(); a.currentTime = 900;",
            &back,
        ),
        (
            "an animation begun again",
            moved,
            "a.currentTime = 0;",
            &again,
        ),
    ];
    for (name, html, set, want) in once {
        let body = format!(
            "{html}<i style='transition: color 1s'></i><script>let isSet = false;
window.__timelines = {{ main: {{ duration: () => 2, pause() {{}}, seek(t) {{ if (t >= 1 && !isSet) {{ isSet = true; {set} }} }} }} }};</script>"
        );
        for tabs in [1, 4] {
            let is = edges(&renderer, &body, tabs, true).await;
            if is != *want {
                wrong.push(format!("{name}, {tabs} tabs: {is:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    renderer.close_browsers().await;
}

/// A timeline that moves an element with a `transition` starts a new one at
/// each frame, from where the one before it had come to. The box follows a
/// little behind, as it does on the screen; it stood still.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_element_with_a_transition_follows_its_timeline() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    // It reads the layout too, as many do: the transition begins right there.
    let body = r#"<b id="box" style="transition: all .3s linear"></b><script>
window.__timelines = { main: { duration: () => 2, pause() {}, seek(t) { box.style.transform = `translateX(${t * 300}px)`; box.getBoundingClientRect(); } } };</script>"#;
    let one = edges(&renderer, body, 1, true).await;
    // Each frame goes a third of the way that is left: 90 px behind for good
    // are 60 px at the time the frame is taken.
    let mut at = 0.0_f64;
    let mut want = vec![0.0];
    for i in 1..20 {
        want.push(at);
        at += (f64::from(i) * 30.0 - at) / 3.0;
    }
    #[allow(clippy::cast_precision_loss)] // at most 800
    let is_right = one
        .iter()
        .zip(&want)
        .all(|(is, want)| is.is_some_and(|is| (is as f64 - want).abs() <= 2.0));
    assert!(is_right, "is {one:?}\nwant {want:.0?}");
    assert_eq!(edges(&renderer, body, 4, true).await, one, "in four tabs");
    renderer.close_browsers().await;
}

/// What a script draws by the time that `requestAnimationFrame` gives it
/// moves on, by the computer's clock, and all callbacks of one frame get one
/// time. That time stood still with the clock of the animations.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_time_of_an_animation_frame_goes_on() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let body = r#"<b id="box"></b><script>
let first = null, drawn = null, apart = 0;
(function draw(ts) {
  if (ts !== undefined) {
    if (first === null) first = ts;
    drawn = ts;
    box.style.transform = `translateX(${apart || Math.min((ts - first) / 20, 700)}px)`;
  }
  requestAnimationFrame(draw);
  requestAnimationFrame((ts) => { if (ts !== drawn) apart = 700; });
})();
cancelAnimationFrame(requestAnimationFrame(() => { apart = 700; }));
window.__timelines = { main: { duration: () => 2, pause() {}, seek() {} } };</script>"#;
    let is = edges(&renderer, body, 1, true).await;
    assert!(
        is.windows(2).all(|w| w[0] < w[1]) && is[19] < Some(690),
        "{is:?}"
    );
    renderer.close_browsers().await;
}

/// A page that registers its timeline once an animation is over gets there,
/// and the film begins at 0 s: with the timeline, and with that animation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_timeline_registered_after_an_animation_is_waited_for() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let timeline = "window.__timelines = { main: { duration: () => 2, pause() {}, seek(t) { box.style.transform = `translateX(${t * 300}px)`; } } };";
    let one = format!(
        r#"<b id="box"></b><i id="intro"></i><script>(async () => {{
  await intro.animate({{ opacity: [0, 1] }}, 300).finished;
  {timeline}
}})();</script>"#
    );
    let two = format!(
        r#"<b id="box"></b><i id="intro"></i><script>
intro.animate({{ opacity: [0, 1] }}, 6000).onfinish = () => {{
  intro.animate({{ opacity: [0, 1] }}, 6000).onfinish = () => {{ {timeline} }};
}};</script>"#
    );
    for body in [&one, &two] {
        let is = edges(&renderer, body, 1, true).await;
        assert_eq!(is, steady(30), "{body}");
    }
    // One that the film can do without is not looked for ahead of it: what
    // else the page does on the way there cannot be undone. It comes when the
    // film gets there, at 0.3 s.
    let mut from_there = steady(30);
    from_there[..3].fill(Some(0));
    for tabs in [1, 4] {
        let is = edges(&renderer, &one, tabs, false).await;
        assert_eq!(is, from_there, "in {tabs} tabs");
    }
    // The animations it waited for are part of the film, one after the other.
    let shown = r#"<b id="box"></b><script>
const GO = { transform: ['none', 'translateX(500px)'] };
box.animate(GO, 500).finished.then(() => box.animate(GO, 1000).finished).then(() => {
  window.__timelines = { main: { duration: () => 2, pause() {}, seek() {} } };
});</script>"#;
    let want: Vec<_> = (0..20_usize)
        .map(|i| match i {
            0..5 => Some(i * 100),
            5..15 => Some((i - 5) * 50),
            _ => Some(0),
        })
        .collect();
    assert_eq!(edges(&renderer, shown, 1, true).await, want);
    assert_eq!(edges(&renderer, shown, 4, true).await, want, "in four tabs");
    // Also when a timer comes between them: longer than a stop on the way.
    let apart = shown.replace(
        ".then(() => box.animate",
        ".then(() => new Promise((r) => setTimeout(r, 100))).then(() => box.animate",
    );
    for tabs in [1, 4] {
        let is = edges(&renderer, &apart, tabs, true).await;
        assert_eq!(is, want, "with a timer, in {tabs} tabs");
    }
    renderer.close_browsers().await;
}

/// What a page does by a timer while its film waits for the timeline is not
/// in the film's time: an animation it starts then begins at 0 s, and a scene
/// that is on is not over yet. The film once went ahead of such a page, and
/// the second scene was in all of its frames.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_takes_its_time_is_not_overtaken() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    const TIMELINE: &str =
        "window.__timelines = { main: { duration: () => 2, pause() {}, seek() {} } };";
    let ready = |start: &str| {
        format!(
            r#"<style>@keyframes go {{ to {{ transform: translateX(600px); }} }}
#box.ready {{ animation: go 2s linear; }}</style><b id="box"></b><i id="intro"></i>
<script>intro.animate({{ opacity: [0, 1] }}, 1000);
setTimeout(() => {{ {start} {TIMELINE} }}, 800);</script>"#
        )
    };
    let scenes = |timeline: &str| {
        format!(
            r#"<style>@keyframes one {{ to {{ opacity: 1; }} }}
#box {{ animation: one 1.5s linear; }} #box.two {{ animation: none; left: 400px; }}</style><b id="box"></b>
<script>box.addEventListener('animationend', () => box.classList.add('two'));
{timeline}</script>"#
        )
    };
    let second: Vec<_> = (0..20)
        .map(|i| Some(if i < 15 { 0 } else { 400 }))
        .collect();
    let late = format!("setTimeout(() => {{ {TIMELINE} }}, 800);");
    let films = [
        (
            "a class",
            ready("box.classList.add('ready');"),
            true,
            steady(30),
        ),
        (
            "an animation",
            ready("box.animate({ transform: ['none', 'translateX(600px)'] }, 2000);"),
            true,
            steady(30),
        ),
        ("scenes", scenes(&late), true, second.clone()),
        (
            // Its `setTimeout` calls back at once: ours must still wait.
            "scenes, with timers of its own",
            scenes(&format!(
                "{late} window.setTimeout = (f) => {{ Promise.resolve().then(f); return 1; }};"
            )),
            true,
            second.clone(),
        ),
        (
            "scenes, and no timeline ever",
            scenes("window.__timelines = window.__timelines || {};"),
            false,
            second,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, body, has_timeline, want) in films {
        for required in [true, false] {
            // Without the timeline it needs, a film fails.
            if required && !has_timeline {
                continue;
            }
            for tabs in [1, 4] {
                let is = edges(&renderer, &body, tabs, required).await;
                if is != want {
                    wrong.push(format!("{name}, required: {required}, {tabs} tabs: {is:?}"));
                }
            }
        }
    }
    renderer.close_browsers().await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The film goes ahead of a page after 5 s: of its time, not of the
/// computer's, so not while the page is only busy. What the page then starts
/// as it registers the timeline begins at 0 s all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_takes_longer_still_begins_at_its_start() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    const TIMELINE: &str =
        "window.__timelines = { main: { duration: () => 2, pause() {}, seek() {} } };";
    let scenes = format!(
        r#"<style>@keyframes one {{ to {{ opacity: 1; }} }}
#box {{ animation: one 1.5s linear; }} #box.two {{ animation: none; left: 400px; }}</style><b id="box"></b>
<script>box.addEventListener('animationend', () => box.classList.add('two'));
setTimeout(() => {{ const end = performance.now() + 5500; while (performance.now() < end); }}, 700);
setTimeout(() => {{ {TIMELINE} }}, 800);</script>"#
    );
    let ready = format!(
        r#"<style>@keyframes go {{ to {{ transform: translateX(600px); }} }}
#box.ready {{ animation: go 2s linear; }}</style><b id="box"></b><i id="intro"></i>
<script>intro.animate({{ opacity: [0, 1] }}, 1000);
setTimeout(() => {{ box.classList.add('ready'); {TIMELINE} }}, 6000);</script>"#
    );
    let second = (0..20)
        .map(|i| Some(if i < 15 { 0 } else { 400 }))
        .collect();
    let films = [
        ("busy for 5.5 s", scenes, second),
        ("an animation with the timeline", ready, steady(30)),
    ];
    let mut wrong = Vec::new();
    for tabs in [1, 4] {
        // Side by side: most of it is waiting.
        let all = films
            .iter()
            .map(|(_, body, _)| edges(&renderer, body, tabs, true));
        let shown = futures_util::future::join_all(all).await;
        for ((name, _, want), is) in films.iter().zip(shown) {
            if is != *want {
                wrong.push(format!("{name}, {tabs} tabs: {is:?}"));
            }
        }
    }
    renderer.close_browsers().await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A page that does not say how long it is, in a film of a known length, has
/// no need of a timeline either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_without_a_length_or_a_timeline_is_not_overtaken() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut target = common::write(
        dir.path(),
        "film.html",
        r#"<!doctype html><style>
body { margin: 0; } @keyframes one { to { opacity: 1; } }
#box { position: absolute; left: 0; width: 40px; height: 40px; background: #000; animation: one 1.5s linear; }
#box.two { animation: none; left: 400px; }
</style><div data-composition-id="main"><b id="box"></b></div>
<script>box.addEventListener('animationend', () => box.classList.add('two'));</script>"#,
    );
    (target.width, target.height) = (800, 600);
    let shots = shots(&renderer, &target, 1).await;
    renderer.close_browsers().await;
    let is: Vec<_> = shots.iter().map(|s| left_edge(s, 0)).collect();
    let want: Vec<_> = (0..20)
        .map(|i| Some(if i < 15 { 0 } else { 400 }))
        .collect();
    assert_eq!(is, want);
}

/// A film whose length only its timeline says needs it, also when nobody
/// asks for one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_timeline_that_says_the_length_is_waited_for() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut target = common::write(
        dir.path(),
        "film.html",
        r#"<!doctype html><style>body { margin: 0; }
#box { position: absolute; left: 0; width: 40px; height: 40px; background: #000; }</style>
<div data-composition-id="main"><b id="box"></b><i id="intro"></i></div><script>
intro.animate({ opacity: [0, 1] }, 300).onfinish = () => {
  window.__timelines = { main: { duration: () => 2, pause() {}, seek(t) { box.style.transform = `translateX(${t * 300}px)`; } } };
};</script>"#,
    );
    (target.width, target.height) = (800, 600);
    let options = FrameOptions {
        fps: FPS,
        duration_ms: 0,
        require_timeline: false,
    };
    let shots = shots_of(&renderer, &target, 1, options).await;
    renderer.close_browsers().await;
    let is: Vec<_> = shots.iter().map(|s| left_edge(s, 0)).collect();
    assert_eq!(is, steady(30));
}

/// Text that comes in letter by letter: a tab that begins after 300 starts
/// and ends of animations gets there, though all of them together take longer
/// than one step may.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_that_begins_after_many_animations_gets_there() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let letters: String = (0..150)
        .map(|k| format!(r#"<i style="animation-delay:{}ms">a</i>"#, k * 6))
        .collect();
    let mut target = common::write(
        dir.path(),
        "film.html",
        &format!(
            r#"<!doctype html><style>
body {{ margin: 0; }}
@keyframes show {{ from {{ opacity: 0; }} }}
@keyframes go {{ to {{ transform: translateX(600px); }} }}
i {{ animation: show .1s both; }}
b {{ position: absolute; left: 0; top: 0; width: 40px; height: 40px; background: #000; animation: go 2s linear; }}
</style><div data-composition-id="main" data-duration="2"><b></b><p style="margin-top:80px">{letters}</p></div>
<script>1</script>"#
        ),
    );
    (target.width, target.height) = (800, 600);
    let quick = renderer.clone().with_step_timeout(Duration::from_secs(4));
    let shots = shots(&quick, &target, 2).await;
    let is: Vec<_> = shots.iter().map(|s| left_edge(s, 0)).collect();
    let want: Vec<_> = (0..20).map(|i| Some(i * 30)).collect();
    assert_eq!(is, want);
    renderer.close_browsers().await;
}
