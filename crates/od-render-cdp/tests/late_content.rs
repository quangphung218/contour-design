//! What a page adds after a short timer or on scroll is in its export
//! (#691), and a page that never stands still is exported all the same.
//! The page's own files come from `page_files::Any`: any `*red*.png` is
//! red, any other picture tea green, 40×40.
//!
//! Needs Chrome (see `chrome.rs`); `OD_SKIP_CHROME_TESTS=1` skips it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;
use crate::page_files::{Any, count, page};

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use od_export::renderer::frame_file_name;
use od_export::{
    CaptureOptions, DeckMode, FrameOptions, ImageFormat, RenderError, RenderTarget, Rendered,
    Renderer,
};
use od_render_cdp::CdpRenderer;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) const TEA: [u8; 3] = [20, 160, 60];
const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [30, 60, 220];
const GOLD: [u8; 3] = [240, 170, 20];

const FULL: CaptureOptions = CaptureOptions {
    format: ImageFormat::Png,
    full_page: true,
};

/// The page of the issue: a menu put in after 300 ms, a section shown once
/// it is scrolled to.
const ISSUE: &str = r#"<!doctype html><meta charset="utf-8">
<style>.sk{height:120px;width:400px;background:#ddd}.r{opacity:0}.r.in{opacity:1}</style>
<h1>Menu</h1><div id="menu"><div class="sk"></div></div>
<div style="height:900px"></div>
<section class="r"><h2>Book a table</h2><img src="b-red.png"></section>
<script>
setTimeout(() => { menu.innerHTML = '<h2>Lotus tea</h2><img src="a.png">' }, 300);
new IntersectionObserver(es => es.forEach(e => e.isIntersecting && e.target.classList.add('in')))
  .observe(document.querySelector('.r'));
</script>"#;

/// How many pixels of every page of `pdf`, drawn at one pixel per point,
/// are `rgb`.
pub(crate) fn count_pdf(pdf: &[u8], rgb: [u8; 3]) -> usize {
    let pdf = Pdf::new(pdf.to_vec()).unwrap();
    let settings = PixmapSettings {
        x_scale: 1.0,
        y_scale: 1.0,
        bg_color: WHITE,
    };
    let near = |p: &&[u8; 4]| p.iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 8);
    pdf.pages()
        .iter()
        .map(|page| {
            let map = hayro::render(
                page,
                &RenderCache::new(),
                &InterpreterSettings::default(),
                &RenderSettings::default(),
                &settings,
            );
            let pixels = map.data_as_u8_slice().as_chunks::<4>().0;
            pixels.iter().filter(near).count()
        })
        .sum()
}

/// [`page`] in a small window: quick to go through and to draw.
fn small(dir: &Path, html: &str) -> (RenderTarget, Arc<Any>) {
    let (mut target, files) = page(dir, html);
    (target.width, target.height) = (800, 500);
    (target, files)
}

async fn png(renderer: &CdpRenderer, target: &RenderTarget) -> Vec<u8> {
    renderer.capture_page(target, FULL).await.unwrap().bytes
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_of_the_issue_exports_whole() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(dir.path(), ISSUE);
    let shot = png(&renderer, &target).await;
    assert_eq!(
        (count(&shot, TEA), count(&shot, RED)),
        (1_600, 1_600),
        "PNG: the menu's picture, the last section's"
    );
    let pdf = renderer
        .print_pdf(&target, DeckMode::Page)
        .await
        .unwrap()
        .bytes;
    let shown = (count_pdf(&pdf, TEA), count_pdf(&pdf, RED));
    assert!(shown.0 > 700 && shown.1 > 700, "PDF: {shown:?}");
    // The raster PDF and `deck: null` go through the page's slices.
    let slices = renderer
        .render_slides(&target, DeckMode::Auto)
        .await
        .unwrap();
    let shown: usize = slices.images.iter().map(|s| count(s, TEA)).sum();
    assert_eq!(shown, 1_600, "slices");
    renderer.close_browsers().await;
}

/// A picture of its own colour is put in by each way a page has to wait a
/// little: every one is in the PNG and the PDF.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_timer_of_up_to_two_seconds_adds_is_exported() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(
        dir.path(),
        r#"<!doctype html><style>body{margin:0}img,i,iframe{display:block;border:0;width:40px;height:40px}</style>
<x-card></x-card><div id="all"></div>
<iframe srcdoc="<body style='margin:0'><script>setTimeout(() => { document.body.style.background = 'rgb(20,160,60)' }, 700)</script>"></iframe>
<script>
const add = () => { const i = new Image(); i.src = 'tea.png?' + all.childElementCount; all.append(i); };
for (const ms of [0, 100, 300, 600, 900, 2000]) setTimeout(add, ms);
setTimeout('add()', 50);
setTimeout((a, b) => { if (a + b === 3) add(); }, 40, 1, 2);
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
(async () => { await wait(300); await wait(1500); await wait(1500); add(); })();
let left = 8;
const ticks = setInterval(() => { if (!--left) { clearInterval(ticks); add(); } }, 200);
requestAnimationFrame(function draw(at) { at > 1500 ? add() : requestAnimationFrame(draw); });
requestIdleCallback(() => setTimeout(add, 400));
onload = () => setTimeout(() => { const i = new Image(); i.onload = () => setTimeout(add, 500); i.src = 'slow-red.png'; }, 100);
const gone = setTimeout(() => { document.body.style.background = 'rgb(255,0,0)'; }, 400);
clearTimeout(gone);
customElements.define('x-card', class extends HTMLElement { connectedCallback() {
  const root = this.attachShadow({ mode: 'open' });
  setTimeout(() => { root.innerHTML = '<i style="display:block;width:40px;height:40px;background:rgb(20,160,60)"></i>'; }, 800);
} });
</script>"#,
    );
    // A chain is waited for 2.5 s after it began or last added something:
    // the one of 3.3 s is past that.
    let shot = renderer.capture_page(&target, FULL).await.unwrap();
    let pictures = count(&shot.bytes, TEA) / 1_600;
    assert!((14..=15).contains(&pictures), "PNG: {pictures}");
    assert_eq!(count(&shot.bytes, RED), 0, "a cancelled timer ran");
    assert!(!shot.late);
    let pdf = renderer.print_pdf(&target, DeckMode::Page).await.unwrap();
    assert!(count_pdf(&pdf.bytes, TEA) > 13 * 800, "PDF");
    assert!(!pdf.late);
    renderer.close_browsers().await;
}

/// Sections that show once they are scrolled to, each in one of the ways
/// pages do it, under a header and links that follow the scrolling: the
/// sections are there, the header and the links are as at the top.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_scrolling_shows_is_exported_with_the_page_back_at_its_top() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let section = |id: &str, class: &str| {
        format!(r#"<div style="height:900px"></div><section id="{id}" class="{class}"></section>"#)
    };
    let all = [
        section("once", "hide"),
        section("again", ""),
        section("late", ""),
        section("listened", "hide"),
        section("throttled", "hide"),
        section("debounced", "hide"),
        section("drawn", ""),
        section("followed", ""),
    ]
    .concat();
    let (target, _) = page(
        dir.path(),
        &format!(
            r##"<!doctype html><style>
html{{scroll-behavior:smooth}} body{{margin:0}}
header{{position:fixed;top:0;left:0;width:100%;height:50px;background:rgb(30,60,220)}}
header.away{{background:rgb(255,0,0)}}
a{{position:fixed;top:60px;width:40px;height:40px}} a.on{{background:rgb(240,170,20)}}
section{{height:100px;width:100px;margin-left:200px;background:rgb(20,160,60);transition:opacity .6s}}
.hide{{opacity:0}} .hide.in{{opacity:1}}
#late,#drawn{{background:none}}
img{{width:100px;height:100px;display:block}}
@keyframes rise{{from{{opacity:0}}to{{opacity:1}}}}
#followed{{animation:rise linear both;animation-timeline:view();animation-range:entry 0% entry 100%}}
</style><header></header><a href="#top" class="on"></a><a href="#again" style="left:50px"></a>
<div id="top" style="height:200px"></div>{all}<img loading="lazy" src="lazy.png" style="margin-left:200px"><div style="height:600px"></div>
<script>
const $ = (id) => document.getElementById(id);
const links = document.querySelectorAll('a');
new IntersectionObserver((es, o) => es.forEach((e) => {{ if (e.isIntersecting) {{ e.target.classList.add('in'); o.disconnect(); }} }}), {{ threshold: 1 }}).observe($('once'));
new IntersectionObserver((es, o) => es.forEach((e) => {{ if (e.isIntersecting) {{ o.disconnect();
  setTimeout(() => {{ $('late').innerHTML = '<img src="late.png">'; }}, 300); }} }})).observe($('late'));
const spy = new IntersectionObserver((es) => es.forEach((e) => {{ if (e.isIntersecting) links.forEach((a) => a.classList.toggle('on', a.hash === '#' + e.target.id)); }}));
spy.observe($('top')); spy.observe($('again'));
const near = (el) => el.getBoundingClientRect().top < innerHeight * .8;
let last = 0;
addEventListener('scroll', () => {{
  document.querySelector('header').classList.toggle('away', scrollY > 10);
  if (near($('listened'))) $('listened').classList.add('in');
}}, {{ passive: true }});
let timer = 0;
document.addEventListener('scroll', () => {{
  timer = timer || setTimeout(() => {{ timer = 0; const b = $('throttled').getBoundingClientRect(); if (b.top < innerHeight && b.bottom > 0) $('throttled').classList.add('in'); }}, 100);
}});
let pause = 0;
document.addEventListener('scroll', () => {{
  clearTimeout(pause);
  pause = setTimeout(() => {{ const b = $('debounced').getBoundingClientRect(); if (b.top < innerHeight && b.bottom > 0) $('debounced').classList.add('in'); }}, 100);
}});
// A library's loop that runs from the start and draws by itself.
let from = 0;
(function draw(at) {{
  if (!from && near($('drawn'))) from = at;
  if (from) $('drawn').style.background = `rgba(20,160,60,${{Math.min(1, (at - from) / 900)}})`;
  requestAnimationFrame(draw);
}})(0);
</script>"##
        ),
    );
    let shot = renderer.capture_page(&target, FULL).await.unwrap();
    assert!(!shot.late);
    let rgb = |x, y| common::pixel(&shot.bytes, x, y);
    let is = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 8);
    for (i, name) in [
        "once",
        "again",
        "late",
        "listened",
        "throttled",
        "debounced",
        "drawn",
        "followed",
        "lazy",
    ]
    .into_iter()
    .enumerate()
    {
        // The lazy picture follows the last section at once.
        let y = if name == "lazy" {
            8_250
        } else {
            200 + 900 + i * 1_000 + 50
        };
        let got = rgb(250, y);
        assert!(is(got, TEA), "{name}: {got:?}");
    }
    assert!(is(rgb(960, 25), BLUE), "the header: {:?}", rgb(960, 25));
    assert!(is(rgb(20, 80), GOLD), "the first link: {:?}", rgb(20, 80));
    assert!(is(rgb(70, 80), [255; 3]), "the second: {:?}", rgb(70, 80));
    let header = count(&shot.bytes, BLUE);
    assert_eq!(header, 1920 * 50, "the header is there once, at the top");
    let pdf = renderer.print_pdf(&target, DeckMode::Page).await.unwrap();
    let shown = count_pdf(&pdf.bytes, TEA) / 5_625;
    assert!(shown >= 8, "PDF: {shown} of 9 sections");
    renderer.close_browsers().await;
}

/// A placeholder below the first screen that the page takes away as it is
/// scrolled to stays away, however it does it, and what came for it is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_placeholder_gone_as_it_was_scrolled_to_stays_away() {
    placeholders(300).await;
}

/// The same for a load that ends once the window has gone past.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_placeholder_gone_late_stays_away() {
    placeholders(800).await;
}

/// A page with a section below the first screen, `html`, and `then`, run when
/// it is scrolled to. In it, `later` runs something after `ms`, `s` is the
/// section, `sk` the placeholder (three red bars), `text` what comes for it
/// (green).
fn loading(html: &str, then: &str, ms: u32) -> String {
    format!(
        r#"<!doctype html><style>*{{margin:0}} section{{position:absolute;top:1000px;left:0}} p{{height:50px;width:100px;margin-bottom:10px;background:rgb(255,0,0)}}
u{{display:block;height:50px;width:100px;background:rgb(20,160,60)}} [hidden]{{display:none}}</style>
<div style="height:1600px"></div>{html}<script>
const [s, sk, text] = ['s', 'sk', 'text'].map((id) => document.getElementById(id));
const later = (f) => setTimeout(f, {ms});
new IntersectionObserver((es, o) => {{ if (es.some((e) => e.isIntersecting)) {{ o.disconnect(); {then} }} }}).observe(s);
</script>"#
    )
}

async fn placeholders(ms: u32) {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let bars = "<p></p><p></p><p></p>";
    let two =
        format!(r#"<section id="s"><div id="sk">{bars}</div><u id="text" hidden></u></section>"#);
    let by_class = |more: &str| {
        format!(
            "<style>#sk{{display:none}} .loading #sk{{display:block}} {more}</style>{}",
            two.replace(" hidden", "")
        )
    };
    let pages = [
        (
            "display",
            two.clone(),
            "later(() => { sk.style.display = 'none'; text.hidden = false; })",
        ),
        (
            "hidden",
            two.clone(),
            "later(() => { sk.hidden = true; text.hidden = false; })",
        ),
        (
            "hidden at once",
            two.clone(),
            "sk.hidden = true; later(() => { text.hidden = false; })",
        ),
        (
            "tabs",
            two.replace(bars, "<p></p>"),
            "later(() => { sk.style.display = 'none'; text.hidden = false; })",
        ),
        (
            "removed",
            two.clone(),
            "later(() => { sk.remove(); text.hidden = false; })",
        ),
        (
            "faded",
            two.clone(),
            "later(() => { sk.style.transition = 'opacity .2s'; sk.style.opacity = 0; text.hidden = false; })",
        ),
        (
            "loading, loaded",
            by_class("#text{display:none} .loaded #text{display:block}"),
            "s.className = 'loading'; later(() => { s.className = 'loaded'; })",
        ),
        (
            "loading",
            by_class(""),
            "s.classList.add('loading'); later(() => s.classList.remove('loading'))",
        ),
        (
            "loading, put in",
            by_class("").replace(r#"<u id="text"></u>"#, ""),
            "s.classList.add('loading'); later(() => { s.classList.remove('loading'); s.append(document.createElement('u')); })",
        ),
    ];
    let mut wrong = Vec::new();
    for (name, html, then) in pages {
        let (target, _) = small(dir.path(), &loading(&html, then, ms));
        let shot = renderer.capture_page(&target, FULL).await.unwrap();
        let found = (count(&shot.bytes, RED), count(&shot.bytes, TEA), shot.late);
        eprintln!("{name}, {ms} ms: {found:?}");
        if found != (0, 5_000, false) {
            wrong.push((name, found));
        }
    }
    assert!(wrong.is_empty(), "{ms} ms: {wrong:?}");
    renderer.close_browsers().await;
}

/// Content that shows only while it is in the window is missing from the
/// export, which says so. It says nothing of a placeholder that went, also
/// one that comes for a moment each time, or of what belongs to the window.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn content_hidden_again_is_told_as_missing() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let watch = |what: &str, then: &str| {
        format!(
            "new IntersectionObserver((es) => es.forEach((e) => {{ {then} }})).observe({what});"
        )
    };
    let toggle = "e.target.classList.toggle('in', e.isIntersecting);";
    // Its name, its style, its script, green squares there, whether it says so.
    let pages = [
        ("itself", "#a,#b{opacity:0} .in{opacity:1!important}", watch("a", toggle) + &watch("b", toggle), 0, true),
        ("cards by a class", "section i{opacity:0} .in i{opacity:1}", watch("a.parentNode", toggle), 0, true),
        ("not displayed", "section i{display:none} .in i{display:block}", watch("s", toggle), 0, true),
        (
            "scrolled up past",
            "#b{opacity:0} .in{opacity:1!important}",
            "addEventListener('scroll', () => b.classList.toggle('in', b.getBoundingClientRect().top < innerHeight * .9));".to_owned(),
            1,
            true,
        ),
        // The page shows them for good.
        ("once", "#a,#b{opacity:0} .in{opacity:1!important}", watch("a", "if (e.isIntersecting) a.className = b.className = 'in';"), 2, false),
        // A placeholder, at each visit.
        (
            "loading again",
            "u{opacity:0} .loading u{opacity:1}",
            watch("s", "if (e.isIntersecting) { s.className = 'loading'; setTimeout(() => { s.className = ''; }, 800); }"),
            2,
            false,
        ),
        ("a mark", ".in i{margin-left:1px}", watch("s", toggle), 2, false),
        (
            "of the window",
            "b{position:fixed;opacity:0;width:9px;height:9px;top:0;background:rgb(255,0,0)} .in{opacity:1}",
            "addEventListener('scroll', () => up.classList.toggle('in', scrollY > 300));".to_owned(),
            2,
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, style, script, squares, says) in pages {
        let (target, _) = small(
            dir.path(),
            &format!(
                r#"<!doctype html><style>*{{margin:0}} section{{height:900px}}
i{{display:block;width:100px;height:100px;background:rgb(20,160,60)}} u{{display:block;width:50px;height:50px;background:rgb(255,0,0)}} {style}</style>
<b id="up"></b><div style="height:1200px"></div><section id="s"><i id="a"></i><i id="b"></i><u></u></section><script>{script}</script>"#
            ),
        );
        let started = Instant::now();
        let shot = renderer.capture_page(&target, FULL).await.unwrap();
        let found = (count(&shot.bytes, TEA) / 10_000, shot.late);
        eprintln!("{name}: {found:?}, {:?}", started.elapsed());
        if found != (squares, says) {
            wrong.push((name, found));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
    renderer.close_browsers().await;
}

/// The rule for all pages: one that is whole before it is scrolled exports
/// the same as if nobody had scrolled it. Not so for what it hides for good
/// once past: that looks like a placeholder that faded (`docs/spec.md`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_whole_without_scrolling_is_no_worse_for_it() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    // The same page, deaf to the scrolling: what an export that does not
    // scroll takes.
    let deaf = "<script>window.IntersectionObserver = class { observe() {} disconnect() {} };
const on = addEventListener; window.addEventListener = (type, ...rest) => { if (type !== 'scroll') on(type, ...rest); };</script>";
    let whole =
        r#"<section id="s"><div id="sk"><p></p><p></p><p></p></div><u id="text"></u></section>"#;
    let off = |rule: &str| format!("<style>{rule}</style>{whole}");
    let pages = [
        (
            "a class that shows a placeholder for a while",
            off("#sk{display:none} .loading #sk{display:block}"),
            "s.className = 'loading'; later(() => { s.className = ''; })",
        ),
        (
            "a placeholder shown for a while",
            off("#sk{opacity:0} #sk.on{opacity:1}"),
            "sk.className = 'on'; later(() => { sk.className = ''; })",
        ),
        (
            "a mark on the section in view",
            off("#sk{display:none} .now #text{background:rgb(255,0,0)}"),
            "new IntersectionObserver((es) => s.classList.toggle('now', es[0].isIntersecting)).observe(s)",
        ),
        (
            "a header, a hint and a popup",
            off(
                "#sk{display:none} b{position:fixed;width:50px;height:50px;top:0;background:rgb(30,60,220)} #hint{position:absolute;top:100px} #pop{display:none;left:200px}",
            ) + r#"<b id="head"></b><b id="hint"></b><b id="pop"></b>"#,
            "head.style.top = '-50px'; hint.remove(); later(() => { pop.style.display = 'block'; })",
        ),
    ];
    let mut wrong = Vec::new();
    for (name, html, then) in pages {
        for ms in [300, 800] {
            let html = loading(&html, then, ms);
            let (target, _) = small(
                dir.path(),
                &html.replacen("<style>", &format!("{deaf}<style>"), 1),
            );
            let still = png(&renderer, &target).await;
            assert_eq!(
                (count(&still, RED), count(&still, TEA)),
                (0, 5_000),
                "{name}: not whole"
            );
            let (target, _) = small(dir.path(), &html);
            let shot = png(&renderer, &target).await;
            if shot != still {
                wrong.push((name, ms, count(&shot, RED), count(&shot, TEA)));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
    renderer.close_browsers().await;
}

/// Pages that never stand still are exported, without waiting for the whole
/// budget and without a word when they add nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_never_stands_still_is_exported() {
    never_still(0).await;
}

/// The other half of those pages.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_never_stands_still_is_exported_too() {
    never_still(1).await;
}

async fn never_still(half: usize) {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    // The browser's start is not what is timed.
    let blank = common::write(dir.path(), "blank.html", "<!doctype html>");
    png(&renderer, &blank).await;
    let still = [
        (
            "clock",
            "setInterval(() => { box.textContent = new Date().toISOString(); }, 100)",
        ),
        (
            "chained clock",
            "(function tick() { box.innerHTML = '<b>' + Date.now() + '</b>'; setTimeout(tick, 1000); })()",
        ),
        (
            "carousel",
            "let i = 0; setInterval(() => { [...box.children].forEach((c, k) => { c.hidden = k !== i % 3; }); i++; }, 300)",
        ),
        (
            "counter",
            "let n = 0; (function up() { box.textContent = n++ + ' cups'; requestAnimationFrame(up); })()",
        ),
        (
            "long number",
            "setInterval(() => { box.textContent += '7'; }, 100)",
        ),
        (
            "moving",
            "(function move(t) { box.style.transform = `translateX(${t % 300}px)`; requestAnimationFrame(move); })(0)",
        ),
        (
            "long carousel",
            "for (let i = 0; i < 9; i++) box.append(document.createElement('p')); const all = [...box.children]; let n = 0;
setInterval(() => { all[n].classList.remove('active'); n = (n + 1) % 12; all[n].classList.add('active'); }, 1000)",
        ),
        (
            "fading carousel",
            "for (let i = 0; i < 9; i++) box.append(document.createElement('p')); const all = [...box.children]; let n = 0;
setInterval(() => { all[n].style.opacity = 0; n = (n + 1) % 12; all[n].style.opacity = 1; }, 1000)",
        ),
        // Pages that make new elements at each beat, and fill them once they
        // are in: the page holds no more than before.
        (
            "clock of new elements",
            "let s = box; setInterval(() => { if (s !== box) s.append('gone'); s = document.createElement('span'); box.replaceChildren(s); s.textContent = new Date().toLocaleTimeString('en-US'); }, 500)",
        ),
        (
            "table drawn again",
            "const draw = () => { box.replaceChildren(); for (let i = 0; i < 3; i++) { const li = document.createElement('li'); box.append(li); li.className = 'row'; li.innerHTML = '<b>Tea</b> ' + Date.now(); } }; draw(); setInterval(draw, 1000)",
        ),
        (
            "table faded in again",
            "const draw = () => { const li = document.createElement('li'); box.replaceChildren(li); setTimeout(() => { li.textContent = 'Tea'; li.classList.add('in'); li.style.opacity = 1; }, 50); }; draw(); setInterval(draw, 1000)",
        ),
        (
            "list turned round",
            "setTimeout(() => { for (const c of box.children) c.className = 'row'; }, 50); setInterval(() => box.append(box.firstElementChild), 300)",
        ),
        (
            "preloads",
            "let k = 0; (function next() { const i = new Image(); i.onload = () => setTimeout(next, 400); i.src = 'p.png?' + k++; })()",
        ),
        (
            "animation",
            "box.animate([{ opacity: 1 }, { opacity: .5 }], { duration: 500, iterations: Infinity })",
        ),
    ];
    for (name, script) in still.into_iter().skip(half).step_by(2) {
        let of_its_own = tempfile::tempdir_in(dir.path()).unwrap();
        let (target, _) = small(
            of_its_own.path(),
            &format!(
                "<!doctype html><div id=box><i>a</i><i>b</i><i>c</i></div><script>{script}</script>"
            ),
        );
        let started = Instant::now();
        let shot = renderer.capture_page(&target, FULL).await.unwrap();
        let took = started.elapsed();
        eprintln!("{name}: {took:?}");
        assert!(!shot.late, "{name} adds nothing");
        assert!(took < Duration::from_secs(8), "{name}: {took:?}");
    }
    renderer.close_browsers().await;
}

/// Items shown one after another, for longer than a clock is waited for, are
/// content, however they are hidden; a page that goes on adding says that
/// some may be missing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_goes_on_adding_is_waited_for() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (staggered, _) = page(
        dir.path(),
        &format!(
            "<!doctype html><style>i{{opacity:0;display:block;width:40px;height:40px;background:rgb(20,160,60)}}i.in{{opacity:1}}</style>{}<script>
const all = [...document.querySelectorAll('i')]; let n = 0;
const next = () => {{ all[n].classList.add('in'); if (++n < all.length) setTimeout(next, 500); }}; setTimeout(next, 500);
</script>",
            "<i></i>".repeat(10)
        ),
    );
    let shot = renderer.capture_page(&staggered, FULL).await.unwrap();
    assert_eq!((count(&shot.bytes, TEA) / 1_600, shot.late), (10, false));
    // So are those a script made, shown as it takes a class away.
    let (staggered, _) = page(
        dir.path(),
        r#"<!doctype html><style>i{display:block;width:40px;height:40px;background:rgb(20,160,60)}.off{opacity:0}</style><div id="app"></div><script>
onload = () => setTimeout(() => {
  for (let k = 0; k < 10; k++) app.insertAdjacentHTML('beforeend', '<i class=off></i>');
  let n = 0;
  const next = () => { app.children[n].className = ''; if (++n < 10) setTimeout(next, 500); }; setTimeout(next, 500);
}, 100);
</script>"#,
    );
    let shot = renderer.capture_page(&staggered, FULL).await.unwrap();
    assert_eq!((count(&shot.bytes, TEA) / 1_600, shot.late), (10, false));

    let (feed, _) = page(
        dir.path(),
        "<!doctype html><script>setInterval(() => document.body.append(document.createElement('hr')), 100)</script>",
    );
    let started = Instant::now();
    let shot = renderer.capture_page(&feed, FULL).await.unwrap();
    assert!(shot.late, "a page that goes on adding");
    let took = started.elapsed();
    assert!(took < Duration::from_secs(20), "{took:?}");
    let print = renderer.print_pdf(&feed, DeckMode::Page).await.unwrap();
    assert!(print.late);
    renderer.close_browsers().await;
}

/// What the page itself hides again is not brought back: the slide a
/// carousel left, below the first screen, and a button that shows only while
/// the page is scrolled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_page_hides_again_stays_hidden() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(
        dir.path(),
        r#"<!doctype html><style>body{margin:0}
#show{position:relative;height:100px;margin-top:1700px} #show i{position:absolute;left:0;top:0;width:100px;height:100px;opacity:0;background:rgb(20,160,60)}
#show i+i{left:100px} #show i.on{opacity:1}
.up{display:none;position:fixed;right:0;bottom:0;width:40px;height:40px;background:rgb(255,0,0)} .up.in{display:block}
.foot{position:fixed;right:50px;bottom:-60px;width:40px;height:40px;background:rgb(255,0,0);opacity:0} .foot.in{bottom:0;opacity:1}
.side{position:absolute;top:1500px;left:300px;width:40px;height:40px;background:rgb(255,0,0);display:none} .side.in{display:block}
</style><div id="show"><i class="on"></i><i></i><i></i><i></i></div><div style="height:2000px"></div><b class="up"></b><b class="foot"></b><b class="side"></b><script>
const all = [...document.querySelectorAll('i')]; let n = 0;
setInterval(() => { all[n].classList.remove('on'); n = (n + 1) % 4; all[n].classList.add('on'); }, 90);
addEventListener('scroll', () => document.querySelectorAll('b').forEach((b) => b.classList.toggle('in', scrollY > 300)));
</script>"#,
    );
    for _ in 0..3 {
        let shot = png(&renderer, &target).await;
        assert_eq!(count(&shot, TEA), 10_000, "one slide of the carousel");
        assert_eq!(count(&shot, RED), 0, "a button for a page scrolled down");
    }
    renderer.close_browsers().await;
}

/// What a page changes for good once it is scrolled is as it was before:
/// here, what is on the first screen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_scrolling_changed_on_the_first_screen_is_as_it_was() {
    scrolled(false).await;
}

/// The same for what is fixed to the window: in a PDF, it would be on every
/// page.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_scrolling_changed_in_the_window_is_as_it_was() {
    scrolled(true).await;
}

async fn scrolled(in_the_window: bool) {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let hint = r#"<b id="it" style="top:0"></b>"#;
    let popup = r#"<b id="it" class="pop off"></b>"#;
    let once =
        |then: &str| format!("addEventListener('scroll', () => {{ {then} }}, {{ once: true }})");
    let far = |then: &str| {
        format!(
            "let done = 0; addEventListener('scroll', () => {{ if (scrollY > 400 && !done) {{ done = 1; {then} }} }})"
        )
    };
    let follow = |then: &str, by: &str| {
        format!(
            "it.style.position = 'fixed'; let c = 0; (function draw() {{ c += (Math.min(scrollY, 100) - c) * {by}; {then}; requestAnimationFrame(draw); }})()"
        )
    };
    // Enough of them not to be back at the first one by the end.
    let forty = &format!("<b></b>{}", r#"<b class="off"></b>"#.repeat(39));
    let turn = "all[n].classList.add('off'); n = (n + 1) % 40; all[n].classList.remove('off');";
    let turn = |by: &str| {
        format!(
            "const all = document.querySelectorAll('b'); all.forEach((b, k) => {{ b.style.left = k * 17 + 'px'; }}); let n = 0; const turn = () => {{ {turn} }}; {by}"
        )
    };
    // Its name, what the page has, what its script does, red squares.
    let pages = [
        ("hint, class", hint, once("it.classList.add('off')"), 1),
        ("hint, style", hint, once("it.style.opacity = 0"), 1),
        ("hint, removed", hint, once("it.style.opacity = 0; setTimeout(() => it.remove(), 300)"), 1),
        ("hint, by the body", hint, once("document.body.classList.add('scrolled')"), 1),
        (
            "top block",
            hint,
            "new IntersectionObserver((es) => { if (!es[0].isIntersecting) it.classList.add('off'); }).observe(it)".to_owned(),
            1,
        ),
        (
            "top block, faded",
            hint,
            "new IntersectionObserver((es) => { if (!es[0].isIntersecting) it.classList.add('clear'); }).observe(it)".to_owned(),
            1,
        ),
        ("popup", popup, far("it.classList.remove('off')"), 0),
        (
            "popup, new",
            "",
            far("document.body.insertAdjacentHTML('beforeend', '<b class=pop></b>')"),
            0,
        ),
        ("popup, late", popup, far("setTimeout(() => { it.className = 'pop'; }, 400)"), 0),
        (
            "popup, dialog",
            r#"<dialog id="it"></dialog>"#,
            far("it.showModal()"),
            0,
        ),
        (
            "bar, shown",
            r#"<b id="it" class="bar clear"></b>"#,
            far("it.classList.remove('clear')"),
            0,
        ),
        (
            "bar",
            r#"<b id="it" class="bar"></b>"#,
            far("it.style.background = 'rgb(9,9,9)'"),
            1,
        ),
        // Something else came in its place, or it was further down.
        (
            "hint, replaced",
            r#"<p><b id="it" style="top:0"></b></p>"#,
            once("it.replaceWith(document.createElement('u'))"),
            0,
        ),
        (
            "below, removed",
            r#"<b id="it" style="top:800px"></b>"#,
            far("it.remove()"),
            0,
        ),
        // The page changes these by itself: one at a time, as ever.
        (
            "carousel",
            forty,
            turn("setInterval(turn, 90); addEventListener('scroll', () => all.forEach((b) => b.classList.add('past')));"),
            1,
        ),
        (
            "carousel, by frames",
            forty,
            turn("let at = 0; (function draw(t) { if (t - at > 90) { at = t; turn(); } requestAnimationFrame(draw); })(0)"),
            1,
        ),
        // A loop that runs from the start and follows the scroll little by
        // little: it has come back to the top.
        (
            "header, slid by a loop",
            hint,
            follow("it.style.transform = `translateY(${-c}px)`", ".1"),
            1,
        ),
        (
            "header, faded by a loop",
            hint,
            follow("it.style.opacity = 1 - c / 100", ".08"),
            1,
        ),
        (
            "header",
            hint,
            "let y = 0; it.style.position = 'fixed'; addEventListener('scroll', () => { it.classList.toggle('off', scrollY > y); y = scrollY; })".to_owned(),
            1,
        ),
    ];
    let is_of_the_window = |name: &str| {
        ["popup", "bar", "header"]
            .iter()
            .any(|n| name.starts_with(n))
    };
    for (name, html, script, squares) in pages {
        if is_of_the_window(name) != in_the_window {
            continue;
        }
        // The section below is content: it stays as the scrolling left it,
        // also the one that the end of the first screen cuts.
        let (target, _) = small(
            dir.path(),
            &format!(
                r#"<!doctype html><style>*{{margin:0}} b{{position:absolute;left:0}} b,dialog{{width:100px;height:100px;background:rgb(255,0,0);transition:opacity .3s}}
dialog{{border:0;padding:0;outline:0}} dialog::backdrop{{background:none}}
.pop{{position:fixed;top:300px}} .bar{{position:sticky;display:block;top:0}} .off,.scrolled b{{display:none}} .clear{{opacity:0}}
i{{position:absolute;left:300px;width:100px;height:100px;opacity:0;background:rgb(20,160,60)}} i.in{{opacity:1}}</style>
{html}<i style="top:450px"></i><i style="top:1000px"></i><div style="height:1600px"></div><script>
const show = new IntersectionObserver((es) => es.forEach((e) => {{ if (e.isIntersecting) e.target.classList.add('in'); }}), {{ threshold: 1 }});
document.querySelectorAll('i').forEach((i) => show.observe(i));
{script}
</script>"#
            ),
        );
        let shot = renderer.capture_page(&target, FULL).await.unwrap();
        let red = count(&shot.bytes, RED);
        eprintln!("{name}: {red} red, {:?}", shot.fit);
        assert_eq!(red, squares * 10_000, "{name}");
        assert_eq!(count(&shot.bytes, TEA), 20_000, "{name}: the sections");
        assert!(!shot.late, "{name}");
        if name.starts_with("popup") {
            let pdf = renderer.print_pdf(&target, DeckMode::Page).await.unwrap();
            assert_eq!(count_pdf(&pdf.bytes, RED), 0, "{name}: the PDF");
        }
    }
    renderer.close_browsers().await;
}

/// A feed that adds a block each time its end is reached, for ever: the
/// export goes on for a few screens, says that some may be missing, and the
/// PDF is printed in time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_feed_without_an_end_is_exported() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (feed, _) = page(
        dir.path(),
        r#"<!doctype html><style>*{margin:0}p{height:700px}</style><div id="all"></div><b id="end">.</b><script>
const add = () => { for (let i = 0; i < 2; i++) all.append(document.createElement('p')); };
add();
new IntersectionObserver((es) => { if (es[0].isIntersecting) add(); }).observe(end);
</script>"#,
    );
    let shot = renderer.capture_page(&feed, FULL).await.unwrap();
    assert!(shot.late, "{:?}", shot.fit);
    let height = shot.fit.page_height;
    assert!((3_000..12_000).contains(&height), "{height}");
    let pdf = renderer.print_pdf(&feed, DeckMode::Page).await.unwrap();
    assert!(pdf.late);
    renderer.close_browsers().await;
}

/// A deck that a script builds a moment after the page has loaded is a deck,
/// in each of its tabs; so is it when the export insists on one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deck_built_late_is_a_deck() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(
        dir.path(),
        r#"<!doctype html><style>*{margin:0}.slide{width:640px;height:360px;background:rgb(20,160,60)}</style><script>
setTimeout(() => { for (let i = 0; i < 8; i++) document.body.insertAdjacentHTML('beforeend', '<section class="slide"></section>'); }, 500);
</script>"#,
    );
    let tabs = renderer.clone().with_frame_tabs(2);
    for mode in [DeckMode::Auto, DeckMode::Deck] {
        let slides = tabs.render_slides(&target, mode).await.unwrap();
        assert!(slides.deck, "{mode:?}");
        let whole: Vec<usize> = slides.images.iter().map(|s| count(s, TEA)).collect();
        assert_eq!(whole, [640 * 360; 8], "{mode:?}");
    }
    assert_eq!(tabs.extract_layouts(&target).await.unwrap().len(), 8);
    let options = CaptureOptions {
        full_page: true,
        ..CaptureOptions::default()
    };
    let image = tabs.render_image(&target, DeckMode::Auto, options).await;
    assert!(matches!(image.unwrap(), Rendered::Deck(d) if d.images.len() == 8));
    let image = tabs.render_image(&target, DeckMode::Page, options).await;
    assert!(matches!(image.unwrap(), Rendered::Page(_)));

    // Slide after slide: each tab waits for all, whatever it finds there.
    let (target, _) = page(
        dir.path(),
        r#"<!doctype html><style>*{margin:0}.slide{width:640px;height:360px;background:rgb(20,160,60)}</style><script>
let n = 0;
const more = setInterval(() => { document.body.insertAdjacentHTML('beforeend', '<section class="slide"></section>'); if (++n === 16) clearInterval(more); }, 100);
</script>"#,
    );
    let slides = renderer.clone().with_frame_tabs(4);
    let slides = slides.render_slides(&target, DeckMode::Auto).await.unwrap();
    assert_eq!((slides.images.len(), slides.late), (16, false));
    let pdf = renderer.print_pdf(&target, DeckMode::Auto).await.unwrap();
    assert_eq!(Pdf::new(pdf.bytes).unwrap().pages().len(), 16);

    // The first slide is there as the page has loaded, the others follow.
    let (target, _) = page(
        dir.path(),
        r#"<!doctype html><style>*{margin:0}.slide{width:640px;height:360px;background:rgb(20,160,60)}</style><script>
const add = () => document.body.insertAdjacentHTML('beforeend', '<section class="slide"></section>');
addEventListener('DOMContentLoaded', () => { add(); setTimeout(() => { add(); add(); add(); }, 1000); });
</script>"#,
    );
    let slides = tabs.render_slides(&target, DeckMode::Auto).await.unwrap();
    assert_eq!(slides.images.len(), 4);

    // Another tab that loads the page faster finds half of the slides there
    // at once; the first tab found none, and waited.
    let deck = |script: &str| {
        format!(
            r#"<!doctype html><style>*{{margin:0}}section{{width:640px;height:360px;background:rgb(20,160,60)}}</style>{}<script>
const mark = (from, to) => [...document.querySelectorAll('section')].slice(from, to).forEach((s) => s.classList.add('slide'));
{script}
</script>"#,
            "<section></section>".repeat(8)
        )
    };
    let (target, files) = page(
        dir.path(),
        &deck("new Image().src = 'tea.png'; setTimeout(() => mark(0, 8), 1500)"),
    );
    let faster = async {
        while files.0.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let html = deck("mark(0, 4); setTimeout(() => mark(4, 8), 1000)");
        common::write(dir.path(), "index.html", &html);
    };
    let (slides, ()) = tokio::join!(tabs.render_slides(&target, DeckMode::Auto), faster);
    assert_eq!(slides.unwrap().images.len(), 8);

    // One that never has a slide is still none.
    let (target, _) = page(dir.path(), ISSUE);
    let none = renderer.render_slides(&target, DeckMode::Deck).await;
    assert!(matches!(none, Err(RenderError::NotADeck)), "{none:?}");
    renderer.close_browsers().await;
}

/// A film is shown frame by frame: its page keeps the timers it came with.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_is_not_watched() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(
        dir.path(),
        r#"<!doctype html><body style="margin:0"><i id="box" style="display:block;width:40px;height:40px"></i><script>
box.style.background = String(setTimeout).includes('[native code]') ? 'rgb(20,160,60)' : 'rgb(255,0,0)';
</script>"#,
    );
    let options = FrameOptions {
        fps: 5,
        duration_ms: 400,
        require_timeline: false,
    };
    let frames = dir.path().join("frames");
    renderer
        .render_frames(&target, options, &frames)
        .await
        .unwrap();
    let first = std::fs::read(frames.join(frame_file_name(0))).unwrap();
    assert_eq!(count(&first, TEA), 1_600);
    renderer.close_browsers().await;
}

/// A picture that a timer only fetches, whose `load` event then sets a timer
/// of its own: nothing is pending while it is on its way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_fetched_picture_brings_is_exported() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(
        dir.path(),
        r#"<!doctype html><div id="box"></div><script>
setTimeout(() => {
  const i = new Image();
  i.onload = () => setTimeout(() => { box.append(i); }, 500);
  i.src = 'slow-tea.png';
}, 300);
</script>"#,
    );
    assert_eq!(count(&png(&renderer, &target).await, TEA), 1_600);
    renderer.close_browsers().await;
}

/// The names a page has for things of its own (`Map`, `setTimeout`) are not
/// those the wait uses.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_with_names_of_its_own_is_waited_for() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(
        dir.path(),
        r#"<!doctype html><div style="height:2000px"></div><section></section><script>
setTimeout(() => { document.querySelector('section').innerHTML = '<img src="tea.png">'; }, 600);
</script><script>
class Map {} const scrollTo = 1; const now = 2;
window.setTimeout = (f) => { f(); return 0; }; window.MutationObserver = null;
addEventListener('scroll', () => {});
</script>"#,
    );
    let shot = renderer.capture_page(&target, FULL).await.unwrap();
    assert_eq!((count(&shot.bytes, TEA), shot.late), (1_600, false));
    renderer.close_browsers().await;
}

/// How long a still export of a page or deck that stands still takes: run by
/// hand before and after a change of the wait
/// (`cargo test -p od-render-cdp --test it late_content::timing -- --ignored --nocapture`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "prints times, checks nothing"]
async fn timing() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let still = |sections: usize| {
        let body: String = (0..sections)
            .map(|i| format!("<section style='height:900px'><h2>Tea {i}</h2><p>Lotus</p><img src='t{i}.png'></section>"))
            .collect();
        format!("<!doctype html><style>body{{margin:0}}</style>{body}")
    };
    let slides: String = (0..20)
        .map(|i| {
            format!(
                "<section class='slide{}'><h1>Slide {i}</h1></section>",
                if i == 0 { " active" } else { "" }
            )
        })
        .collect();
    let deck = format!(
        "<!doctype html><style>*{{margin:0}}.slide{{display:none;width:1920px;height:1080px}}.slide.active{{display:block}}</style>{slides}"
    );
    let watched = still(20)
        + "<script>const o = new IntersectionObserver(() => {}); document.querySelectorAll('section').forEach((s) => o.observe(s))</script>";
    for (name, html) in [
        ("static page", still(2)),
        ("static page, 18,000 px", still(20)),
        ("18,000 px, watched", watched),
        ("deck, 20 slides", deck),
        ("issue", ISSUE.to_owned()),
    ] {
        let of_its_own = tempfile::tempdir_in(dir.path()).unwrap();
        let (target, _) = page(of_its_own.path(), &html);
        for kind in ["png", "pdf", "slides"] {
            let mut took = Vec::new();
            for _ in 0..8 {
                let started = Instant::now();
                match kind {
                    "png" => drop(renderer.capture_page(&target, FULL).await.unwrap()),
                    "pdf" => drop(renderer.print_pdf(&target, DeckMode::Auto).await.unwrap()),
                    _ => drop(
                        renderer
                            .render_slides(&target, DeckMode::Auto)
                            .await
                            .unwrap(),
                    ),
                }
                took.push(started.elapsed());
            }
            took.remove(0);
            took.sort();
            eprintln!(
                "{name:24} {kind:7} median {:>5} ms, best {:>5} ms",
                took[3].as_millis(),
                took[0].as_millis()
            );
        }
    }
    renderer.close_browsers().await;
}
