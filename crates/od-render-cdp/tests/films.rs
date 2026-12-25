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
    let out = tempfile::tempdir().unwrap();
    let options = FrameOptions {
        fps: FPS,
        duration_ms: 2000,
        require_timeline: false,
    };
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
