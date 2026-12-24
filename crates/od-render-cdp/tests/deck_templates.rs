//! Real Chrome exports the bundled decks to a vector PDF that looks like
//! their slides: one page per slide, the slide's shape, and each page,
//! rasterised, matches the slide's screenshot.
//!
//! Each deck is bundled as the daemon bundles an export
//! (`standalone::bundle`, lenient): the renderer loads the page alone, so a
//! template's `assets/` must be inlined first.
//!
//! By default a sample runs, one test per deck so the decks print in
//! parallel: one bundled template per way a deck printed wrong
//! ([`SAMPLE`]), and decks written here for what no bundled one does
//! ([`written`]). `OD_DECK_TEMPLATES=all` makes
//! `bundled_deck_templates_print_as_their_slides_look` run every bundled
//! deck: each `example.html` in `content/design-templates` and
//! `content/skills` with slide markup, found as `od-preview`'s
//! `bundled_decks_stay_decks` finds them (68 in Nov 2026, about 8 min in a
//! debug build). A comma-separated list of folder names, or of the decks
//! written here, runs those. `OD_DECK_DUMP=<dir>` writes each deck's PDF
//! and slide screenshots to `<dir>/<deck>/` to look at.
//!
//! Needs Chrome (see `chrome.rs`); `OD_SKIP_CHROME_TESTS=1` skips it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;
use crate::common::psnr;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use od_export::image::decode_rgb;
use od_export::standalone::bundle;
use od_export::{AssetMeta, AssetSource, DeckMode, Options, RenderTarget, Renderer, Slides};
use od_render_cdp::find_chrome;
use std::path::{Path, PathBuf};

/// One template per way a bundled deck printed unlike its slides.
const SAMPLE: &[&str] = &[
    // `.slide.active { display: flex }`: printed without the deck's active
    // class, the slide lost its layout.
    "html-ppt-zhangzara-block-frame",
    // A script sets the slide strip's width to N×100vw: the page came out
    // N slides wide and Chrome shrank it onto the paper.
    "html-ppt-zhangzara-mat",
    // A centred box (`top: 50%; translateY(-50%)`) reaches past the slide's
    // bottom before its transform: Chrome broke the slide across pages.
    "html-ppt-zhangzara-soft-editorial",
    // `<deck-stage>` (shadow DOM, its own print rules) from `assets/`.
    "html-ppt-zhangzara-pin-and-paper",
    // A slide painted by a gradient over a white parent.
    "html-ppt-graphify-dark-graph",
];

/// Bundled decks that print unlike their screen on purpose, with why: their
/// pages still count and keep the slide's shape, but are not compared with
/// the screenshots.
const OWN_PRINT_LAYOUT: &[(&str, &str)] = &[(
    "ib-pitch-book",
    "its `@media print` lays each slide's card full-bleed (100 % × 100 %, no \
     scale, no shadow) where the screen shows a centred 1320×820 card. The PDF \
     keeps the deck's print design (review of #287): ignoring print rules \
     broke `<deck-stage>` decks (1 page for 11 slides).",
)];

/// Folders under `content/` that hold bundled decks.
const GROUPS: &[&str] = &["design-templates", "skills"];

/// A slide that contains its own layout (`contain: layout`) holds its
/// `position: fixed` boxes: each slide shows only its own. Print lost that
/// when the slide's `contain` was replaced (review of #285): every page drew
/// every slide's box, at the page's corner.
const FIXED_IN_CONTAINED_SLIDES: &str = r#"<!doctype html><html><head><style>
html,body{margin:0;background:#222}
.slide{position:relative;width:1920px;height:1080px;background:#f4efe6;contain:layout;overflow:hidden}
.mark{position:fixed;width:400px;height:400px}
h1{margin:0;padding:120px;font:96px sans-serif;color:#1c1b1a}
</style></head><body>
<section class="slide"><h1>One</h1><div class="mark" style="left:100px;top:500px;background:#c0392b"></div></section>
<section class="slide"><h1>Two</h1><div class="mark" style="left:760px;top:340px;background:#2e86de"></div></section>
<section class="slide"><h1>Three</h1><div class="mark" style="left:1420px;top:600px;background:#27ae60"></div></section>
</body></html>"#;

/// A deck that moves its slide strip itself: a script watches each slide's
/// `.active` class and sets the strip's inline `transform`, as
/// `kami-deck` does for the host bridge. Giving every slide the class (to
/// print it, or to show one for its screenshot) set the script off, and its
/// inline write replaced the export's own inline `transform: none`
/// (review of #285): pages and screenshots showed the wrong slide or none.
const SCRIPT_FOLLOWS_ACTIVE: &str = r#"<!doctype html><html><head><style>
html,body{margin:0;overflow:hidden;background:#222}
#deck{display:flex;width:300vw;height:100vh}
.slide{flex:0 0 100vw;width:100vw;height:100vh;position:relative;overflow:hidden}
.s1{background:#1b3a5c;color:#faf9f5}.s2{background:#f4efe6;color:#1c1b1a}.s3{background:#7a2e2e;color:#faf9f5}
h1{margin:0;padding:120px;font:120px sans-serif}
.box{position:absolute;width:500px;height:300px;background:#e0b040}
</style></head><body><div id="deck">
<section class="slide s1 active"><h1>One</h1><div class="box" style="left:200px;top:500px"></div></section>
<section class="slide s2"><h1>Two</h1><div class="box" style="left:800px;top:600px"></div></section>
<section class="slide s3"><h1>Three</h1><div class="box" style="left:1300px;top:400px"></div></section>
</div><script>
const deck = document.getElementById('deck');
const slides = Array.from(document.querySelectorAll('.slide'));
let idx = 0;
function apply(n) {
  idx = n;
  deck.style.transform = 'translateX(' + (-n * 100) + 'vw)';
  slides.forEach((s, i) => s.classList.toggle('active', i === n));
}
const mo = new MutationObserver(() => {
  for (let i = 0; i < slides.length; i++) {
    if (slides[i].classList.contains('active') && i !== idx) { apply(i); return; }
  }
});
slides.forEach((s) => mo.observe(s, { attributes: true, attributeFilter: ['class'] }));
apply(0);
</script></body></html>"#;

/// A deck that shows only its active slide (`display: none` otherwise) and
/// whose script keeps `active` on one slide: when print adds the class to
/// every slide, the script takes it off all but one (review of #285).
const SCRIPT_KEEPS_ONE_ACTIVE: &str = r#"<!doctype html><html><head><style>
html,body{margin:0;overflow:hidden;background:#222}
.slide{display:none;width:100vw;height:100vh;position:relative;overflow:hidden}
.slide.active{display:block}
.s1{background:#1b3a5c;color:#faf9f5}.s2{background:#f4efe6;color:#1c1b1a}.s3{background:#7a2e2e;color:#faf9f5}
h1{margin:0;padding:120px;font:120px sans-serif}
</style></head><body>
<section class="slide s1 active"><h1>One</h1></section>
<section class="slide s2"><h1>Two</h1></section>
<section class="slide s3"><h1>Three</h1></section>
<script>
const slides = Array.from(document.querySelectorAll('.slide'));
let idx = 0;
function go(n) {
  idx = n;
  slides.forEach((s, i) => s.classList.toggle('active', i === n));
}
const mo = new MutationObserver(() => {
  for (let i = 0; i < slides.length; i++) {
    if (slides[i].classList.contains('active') && i !== idx) { go(i); return; }
  }
});
slides.forEach((s) => mo.observe(s, { attributes: true, attributeFilter: ['class'] }));
go(0);
</script></body></html>"#;

/// A deck that keeps its windows on one slide, as `html-ppt`'s runtime does
/// for its presenter view: going to a slide (here, a slide given `active`)
/// tells the other windows through a `BroadcastChannel` and `localStorage`,
/// and each follows. The tabs of one capture share a browser context
/// (#524): a tab that followed another onto its slide would draw that
/// slide's title colour on its own. Eight slides, so the default run
/// captures it in two tabs as well.
/// Eight 1280×720 slides whose bar a script sizes once on load from
/// `innerWidth`: a tab loaded at the slides' size instead of the target's
/// drew a narrower bar on slides 5–8 than the first tab on 1–4 (#532).
const VIEWPORT_ON_LOAD: &str = r#"<!doctype html><html><head><style>
html,body{margin:0;background:#222}
.slide{width:1280px;height:720px;position:relative;overflow:hidden}
.bar{position:absolute;left:0;top:0;height:160px;background:#e0b040}
</style></head><body>
<section class="slide" style="background:#1b3a5c"><div class="bar"></div></section>
<section class="slide" style="background:#f4efe6"><div class="bar"></div></section>
<section class="slide" style="background:#7a2e2e"><div class="bar"></div></section>
<section class="slide" style="background:#2e5e3a"><div class="bar"></div></section>
<section class="slide" style="background:#4a3a6e"><div class="bar"></div></section>
<section class="slide" style="background:#6e5a2a"><div class="bar"></div></section>
<section class="slide" style="background:#2a5e6e"><div class="bar"></div></section>
<section class="slide" style="background:#5e2a4a"><div class="bar"></div></section>
<script>
const w = innerWidth / 3;
document.querySelectorAll('.bar').forEach((b) => { b.style.width = w + 'px'; });
</script>
</body></html>"#;

const SYNCED_WINDOWS: &str = r#"<!doctype html><html><head><style>
html,body{margin:0;overflow:hidden;background:#222}
.slide{display:none;width:100vw;height:100vh;position:relative;overflow:hidden}
.slide.active{display:block}
h1{margin:0;padding:120px;font:120px sans-serif;color:#faf9f5}
.slide.active h1{color:#e0b040}
</style></head><body>
<section class="slide active" style="background:#1b3a5c"><h1>One</h1></section>
<section class="slide" style="background:#f4efe6"><h1>Two</h1></section>
<section class="slide" style="background:#7a2e2e"><h1>Three</h1></section>
<section class="slide" style="background:#2e5e3a"><h1>Four</h1></section>
<section class="slide" style="background:#4a3a6e"><h1>Five</h1></section>
<section class="slide" style="background:#6e5a2a"><h1>Six</h1></section>
<section class="slide" style="background:#2a5e6e"><h1>Seven</h1></section>
<section class="slide" style="background:#5e2a4a"><h1>Eight</h1></section>
<script>
const slides = Array.from(document.querySelectorAll('.slide'));
let bc = null;
try { bc = new BroadcastChannel('synced-windows'); } catch (e) {}
let idx = 0;
function go(n, remote) {
  idx = n;
  slides.forEach((s, i) => s.classList.toggle('active', i === n));
  if (remote) return;
  if (bc) bc.postMessage({ go: n });
  try { localStorage.setItem('synced-windows', String(n) + ':' + Math.random()); } catch (e) {}
}
if (bc) bc.onmessage = (e) => go(e.data.go, true);
addEventListener('storage', (e) => {
  if (e.key === 'synced-windows' && e.newValue) go(parseInt(e.newValue, 10), true);
});
const mo = new MutationObserver(() => {
  for (let i = 0; i < slides.length; i++) {
    if (slides[i].classList.contains('active') && i !== idx) { go(i, false); return; }
  }
});
slides.forEach((s) => mo.observe(s, { attributes: true, attributeFilter: ['class'] }));
</script></body></html>"#;

/// A slide with padding and the default `box-sizing: content-box`: its
/// measured size (`offsetWidth`) holds the padding, and a print or capture
/// box given that size as `width` grew by the padding again, so each slide
/// ran onto a second page (`ppt-keynote`).
const PADDED_SLIDES: &str = r#"<!doctype html><html><head><style>
html,body{margin:0;background:#222}
.slide{width:1280px;height:720px;padding:64px 80px;position:relative;overflow:hidden;font:72px sans-serif}
.s1{background:#1b3a5c;color:#faf9f5}.s2{background:#f4efe6;color:#1c1b1a}.s3{background:#7a2e2e;color:#faf9f5}
.foot{position:absolute;right:80px;bottom:48px;width:600px;height:300px;background:#e0b040}
</style></head><body>
<section class="slide s1">One<div class="foot"></div></section>
<section class="slide s2">Two<div class="foot"></div></section>
<section class="slide s3">Three<div class="foot"></div></section>
</body></html>"#;

/// Slides inside a framed deck (`margin`, `padding`, `border` on the
/// parents, as `digits-fintech-swiss-template` and `deck-guizang-editorial`
/// do): the first slide started below the page's top and ran onto a second.
/// A parent's `min-height` past the slides left a blank page at the end.
const FRAMED_DECK: &str = r#"<!doctype html><html><head><style>
*{box-sizing:border-box}
html,body{margin:0;background:#222}
main{margin:24px auto;border:12px solid #888;padding:8px;width:1360px}
.slides{padding:24px;display:grid;gap:24px;min-height:2600px}
.slide{width:1280px;height:720px;position:relative;overflow:hidden;font:72px sans-serif;padding:64px}
.s1{background:#1b3a5c;color:#faf9f5}.s2{background:#f4efe6;color:#1c1b1a}.s3{background:#7a2e2e;color:#faf9f5}
</style></head><body><main><div class="slides">
<section class="slide s1">One</section>
<section class="slide s2">Two</section>
<section class="slide s3">Three</section>
</div></main></body></html>"#;

/// Slides in a strip with `will-change: transform` under a banner
/// (`ib-pitch-book`): like a transform, it makes the strip hold the slide's
/// `position: fixed` and its stacking, so a screenshot showed the slide
/// below the banner, under the deck's own fixed controls.
const WILL_CHANGE_STRIP: &str = r#"<!doctype html><html><head><style>
*{box-sizing:border-box}
html,body{margin:0;height:100%;overflow:hidden;background:#222}
.deck{display:flex;flex-direction:column;width:100vw;height:100vh}
.banner{flex:0 0 160px;background:#111}
.stage{flex:1;display:flex;will-change:transform}
.slide{min-width:100vw;height:100%;position:relative;overflow:hidden;font:72px sans-serif;padding:64px}
.s1{background:#f4efe6;color:#1c1b1a}.s2{background:#e8f0e0;color:#1c1b1a}.s3{background:#f0e0e8;color:#1c1b1a}
.nav{position:fixed;right:40px;bottom:40px;width:300px;height:120px;background:#111;z-index:10}
</style></head><body><div class="deck"><div class="banner"></div><div class="stage">
<section class="slide s1">One</section>
<section class="slide s2">Two</section>
<section class="slide s3">Three</section>
</div></div><div class="nav"></div></body></html>"#;

/// [`WILL_CHANGE_STRIP`] with every other property that makes a box hold
/// its descendants' `position: fixed`, one per nested parent (review of
/// #287): the screenshot must keep the slide at the viewport's corner past
/// each of them. `container-type` is left out: Chrome no longer gives a
/// container layout containment, so it holds no fixed box (probed).
const CONTAINING_CHAIN: &str = r#"<!doctype html><html><head><style>
*{box-sizing:border-box}
html,body{margin:0;height:100%;overflow:hidden;background:#222}
.deck{display:flex;flex-direction:column;width:100vw;height:100vh}
.banner{flex:0 0 160px;background:#111}
.chain{flex:1;min-height:0}.chain div{height:100%}
.c-transform{transform:translateX(0)}.c-translate{translate:0px}.c-rotate{rotate:0deg}.c-scale{scale:1}
.c-perspective{perspective:1000px}.c-filter{filter:blur(0)}.c-backdrop{backdrop-filter:blur(1px)}
.c-contain{contain:paint}.c-visibility{content-visibility:auto}
.c-will-change{will-change:transform}.c-preserve{transform-style:preserve-3d}
.chain .stage{display:flex}
.slide{min-width:100vw;height:100%;position:relative;overflow:hidden;font:72px sans-serif;padding:64px}
.s1{background:#f4efe6;color:#1c1b1a}.s2{background:#e8f0e0;color:#1c1b1a}.s3{background:#f0e0e8;color:#1c1b1a}
.nav{position:fixed;right:40px;bottom:40px;width:300px;height:120px;background:#111;z-index:10}
</style></head><body><div class="deck"><div class="banner"></div><div class="chain">
<div class="c-transform"><div class="c-translate"><div class="c-rotate"><div class="c-scale">
<div class="c-perspective"><div class="c-filter"><div class="c-backdrop"><div class="c-contain">
<div class="c-visibility"><div class="c-will-change"><div class="c-preserve">
<div class="stage">
<section class="slide s1">One</section>
<section class="slide s2">Two</section>
<section class="slide s3">Three</section>
</div></div></div></div></div></div></div></div></div></div></div></div>
</div></div><div class="nav"></div></body></html>"#;

/// [`CONTAINING_CHAIN`] with the properties that start a stacking context
/// but hold no fixed box, one per nested parent: inside one, the shown
/// slide's `z-index` only counts within that parent, so a large deck
/// control outside it (`.nav`, `z-index: 10`) drew over the screenshot.
const STACKING_CHAIN: &str = r#"<!doctype html><html><head><style>
*{box-sizing:border-box}
html,body{margin:0;height:100%;overflow:hidden;background:#222}
.deck{display:flex;flex-direction:column;width:100vw;height:100vh}
.banner{flex:0 0 160px;background:#111}
.chain{flex:1;min-height:0}.chain div{height:100%}
.k-z{position:relative;z-index:1}.k-opacity{opacity:.999}.k-isolation{isolation:isolate}
.k-clip{clip-path:inset(0)}.k-mask{mask-image:linear-gradient(#000,#000)}
.chain .stage{display:flex}
.slide{min-width:100vw;height:100%;position:relative;overflow:hidden;font:72px sans-serif;padding:64px}
.s1{background:#f4efe6;color:#1c1b1a}.s2{background:#e8f0e0;color:#1c1b1a}.s3{background:#f0e0e8;color:#1c1b1a}
.nav{position:fixed;right:40px;bottom:40px;width:800px;height:400px;background:#111;z-index:10}
</style></head><body><div class="deck"><div class="banner"></div><div class="chain">
<div class="k-z"><div class="k-opacity"><div class="k-isolation"><div class="k-clip"><div class="k-mask">
<div class="stage">
<section class="slide s1">One</section>
<section class="slide s2">Two</section>
<section class="slide s3">Three</section>
</div></div></div></div></div></div>
</div></div><div class="nav"></div></body></html>"#;

/// [`SCRIPT_FOLLOWS_ACTIVE`] with the strip's move animated
/// (`transition: transform`) and navigation dots whose transitions the
/// script sets off with it, as `kami-deck` has: the export ended both,
/// then held the strip's `transform: none` again, which started a new
/// transition from the script's position. A transition outranks
/// `!important`, so the screenshot caught the strip at the slide's own
/// offset, the slide off screen.
const ANIMATED_STRIP: &str = r#"<!doctype html><html><head><style>
html,body{margin:0;overflow:hidden;background:#222}
#deck{position:fixed;inset:0;display:flex;width:300vw;height:100vh;transition:transform .9s cubic-bezier(.77,0,.175,1);will-change:transform}
.slide{flex:0 0 100vw;width:100vw;height:100vh;position:relative;overflow:hidden}
.s1{background:#1b3a5c;color:#faf9f5}.s2{background:#f4efe6;color:#1c1b1a}.s3{background:#7a2e2e;color:#faf9f5}
h1{margin:0;padding:120px;font:120px sans-serif}
#nav{position:fixed;left:50%;bottom:40px;z-index:10;display:flex;gap:8px}
.dot{width:10px;height:10px;background:#bbb;transition:width .3s,background-color .3s}
.dot.active{width:28px;background:#333}
</style></head><body><div id="nav"><i class="dot"></i><i class="dot"></i><i class="dot"></i></div><div id="deck">
<section class="slide s1 active"><h1>One</h1></section>
<section class="slide s2"><h1>Two</h1></section>
<section class="slide s3"><h1>Three</h1></section>
</div><script>
const deck = document.getElementById('deck');
const slides = Array.from(document.querySelectorAll('.slide'));
let idx = 0;
function apply(n) {
  idx = n;
  deck.style.transform = 'translateX(' + (-n * 100) + 'vw)';
  slides.forEach((s, i) => s.classList.toggle('active', i === n));
  dots.forEach((d, i) => d.classList.toggle('active', i === n));
}
const dots = Array.from(document.querySelectorAll('.dot'));
const mo = new MutationObserver(() => {
  for (let i = 0; i < slides.length; i++) {
    if (slides[i].classList.contains('active') && i !== idx) { apply(i); return; }
  }
});
slides.forEach((s) => mo.observe(s, { attributes: true, attributeFilter: ['class'] }));
apply(0);
</script></body></html>"#;

/// Cells per page compared: small enough to ignore antialiasing and font
/// hinting, large enough to see a line of text move.
const GRID: (usize, usize) = (240, 135);
/// A cell differs when its colour is off by more than this (0–255, mean of RGB).
const CELL_TOLERANCE: f64 = 40.0;
/// A page matches its slide when at most this share of cells differs.
/// The sample stays under 2 % and every bundled `html-ppt-*` template under
/// 4.5 % (Nov 2026); the faults above reached 10–65 %.
const PAGE_TOLERANCE: f64 = 0.05;

/// A deck to print: its HTML, bundled, and where it came from.
#[derive(Clone)]
struct Deck {
    name: String,
    html: String,
    /// For a deck written here, each slide's background: the PDF page and
    /// the screenshot must both show it, since a fault on the path they
    /// share would make them match each other and still be wrong.
    backgrounds: Vec<[u8; 3]>,
}

/// Two tests per deck of the default run, [`SAMPLE`] and [`written`]: its
/// PDF against its slides, and its slides and layouts in tabs against one
/// tab's (apart, so each stays well under a minute on a busy runner).
/// Listed in `DECK_TESTS` (checked against both by
/// `a_test_prints_each_sampled_and_written_deck`).
macro_rules! deck_tests {
    ($($test:ident, $tabs:ident => $deck:literal,)*) => {
        /// The decks the tests below print, one each.
        const DECK_TESTS: &[&str] = &[$($deck),*];
        $(
            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn $test() {
                if chrome_skipped() {
                    return;
                }
                print_as_their_slides_look(vec![deck($deck)]).await;
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn $tabs() {
                if chrome_skipped() {
                    return;
                }
                capture_in_tabs_as_in_one(vec![deck($deck)]).await;
            }
        )*
    };
}

deck_tests! {
    prints_html_ppt_zhangzara_block_frame, tabs_html_ppt_zhangzara_block_frame => "html-ppt-zhangzara-block-frame",
    prints_html_ppt_zhangzara_mat, tabs_html_ppt_zhangzara_mat => "html-ppt-zhangzara-mat",
    prints_html_ppt_zhangzara_soft_editorial, tabs_html_ppt_zhangzara_soft_editorial => "html-ppt-zhangzara-soft-editorial",
    prints_html_ppt_zhangzara_pin_and_paper, tabs_html_ppt_zhangzara_pin_and_paper => "html-ppt-zhangzara-pin-and-paper",
    prints_html_ppt_graphify_dark_graph, tabs_html_ppt_graphify_dark_graph => "html-ppt-graphify-dark-graph",
    prints_fixed_in_contained_slides, tabs_fixed_in_contained_slides => "fixed-in-contained-slides",
    prints_script_follows_active, tabs_script_follows_active => "script-follows-active",
    prints_script_keeps_one_active, tabs_script_keeps_one_active => "script-keeps-one-active",
    prints_padded_slides, tabs_padded_slides => "padded-slides",
    prints_framed_deck, tabs_framed_deck => "framed-deck",
    prints_animated_strip, tabs_animated_strip => "animated-strip",
    prints_containing_chain, tabs_containing_chain => "containing-chain",
    prints_stacking_chain, tabs_stacking_chain => "stacking-chain",
    prints_will_change_strip, tabs_will_change_strip => "will-change-strip",
    prints_synced_windows, tabs_synced_windows => "synced-windows",
    prints_viewport_on_load, tabs_viewport_on_load => "viewport-on-load",
}

/// The default run prints every deck of [`SAMPLE`] and [`written`], each
/// once: a deck dropped from `deck_tests!` would no longer be checked.
#[test]
fn a_test_prints_each_sampled_and_written_deck() {
    let mut want: Vec<String> = SAMPLE
        .iter()
        .map(|n| (*n).to_owned())
        .chain(written().into_iter().map(|d| d.name))
        .collect();
    let mut have: Vec<String> = DECK_TESTS.iter().map(|n| (*n).to_owned()).collect();
    want.sort();
    have.sort();
    assert_eq!(have, want, "decks with a test of their own");
}

/// Every bundled deck with `OD_DECK_TEMPLATES=all`, or the comma-separated
/// decks it names, in one test. Without it the tests above cover the sample.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bundled_deck_templates_print_as_their_slides_look() {
    if chrome_skipped() {
        return;
    }
    let Some(decks) = chosen_decks() else {
        eprintln!("OD_DECK_TEMPLATES is not set: the per-deck tests print the sample");
        return;
    };
    print_as_their_slides_look(decks.clone()).await;
    capture_in_tabs_as_in_one(decks).await;
}

fn chrome_skipped() -> bool {
    let skip = std::env::var("OD_SKIP_CHROME_TESTS").as_deref() == Ok("1");
    if skip {
        eprintln!("OD_SKIP_CHROME_TESTS=1: skipping real-browser tests");
    }
    skip
}

/// Prints each of `decks` to PDF and compares every page with its slide.
async fn print_as_their_slides_look(decks: Vec<Deck>) {
    let renderer = common::renderer(&find_chrome().expect("Chrome is required"));
    let scratch = tempfile::tempdir().unwrap();
    let mut wrong = Vec::new();
    for Deck {
        name,
        html,
        backgrounds,
    } in &decks
    {
        let path = scratch.path().join(format!("{name}.html"));
        std::fs::write(&path, html).unwrap();
        let deck = RenderTarget::new(path);

        let pdf = renderer
            .print_pdf(&deck, DeckMode::Auto)
            .await
            .unwrap()
            .bytes;
        let slides = renderer.render_slides(&deck, DeckMode::Auto).await.unwrap();
        if let Some(dir) = std::env::var_os("OD_DECK_DUMP") {
            let dir = Path::new(&dir).join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("deck.pdf"), &pdf).unwrap();
            for (i, png) in slides.images.iter().enumerate() {
                std::fs::write(dir.join(format!("slide-{}.png", i + 1)), png).unwrap();
            }
        }
        if !slides.deck {
            wrong.push(format!("{name}: not seen as a deck"));
            continue;
        }
        let pages = raster_pages(&pdf);
        if pages.len() != slides.images.len() {
            wrong.push(format!(
                "{name}: {} pages for {} slides",
                pages.len(),
                slides.images.len()
            ));
            continue;
        }
        let own_layout = OWN_PRINT_LAYOUT.iter().find(|(n, _)| n == name);
        if let Some((_, why)) = own_layout {
            eprintln!("{name}: pages not compared with the slides: {why}");
        }
        let mut worst = 0.0_f64;
        for (i, (page, png)) in pages.iter().zip(&slides.images).enumerate() {
            let n = i + 1;
            let slide = decode_rgb(png).unwrap();
            // The paper is 13.333 in wide; its height keeps the slide's shape.
            let want = page.width_pt * f64::from(slides.height) / f64::from(slides.width);
            if (page.width_pt - 960.0).abs() > 1.0 || (page.height_pt - want).abs() > 1.0 {
                wrong.push(format!(
                    "{name} page {n}: {:.0}×{:.0} pt for a {}×{} slide",
                    page.width_pt, page.height_pt, slides.width, slides.height
                ));
                continue;
            }
            let (sw, sh) = (slide.width as usize, slide.height as usize);
            let shot = cells(&slide.pixels, sw, sh);
            if let Some(want) = backgrounds.get(i) {
                // Bottom left, clear of the slides' text and boxes.
                let at = (GRID.1 - 3) * GRID.0 + 2;
                for (what, cell) in [("page", page.cells[at]), ("screenshot", shot[at])] {
                    if cell
                        .iter()
                        .zip(want)
                        .any(|(c, w)| (c - f64::from(*w)).abs() > 12.0)
                    {
                        wrong.push(format!(
                            "{name} {what} {n}: background {cell:.0?}, not {want:?}"
                        ));
                    }
                }
            }
            if own_layout.is_some() {
                continue;
            }
            let off = differing(&page.cells, &shot);
            worst = worst.max(off);
            if off > PAGE_TOLERANCE {
                wrong.push(format!(
                    "{name} page {n}: {:.1} % of the page differs from the slide",
                    off * 100.0
                ));
            }
        }
        if own_layout.is_some() {
            eprintln!("{name}: {} pages, not compared", pages.len());
        } else {
            eprintln!(
                "{name}: {} pages, worst {:.1} % off",
                pages.len(),
                worst * 100.0
            );
        }
    }
    assert!(
        wrong.is_empty(),
        "PDF pages unlike their slides ({} decks checked):\n{}",
        decks.len(),
        wrong.join("\n")
    );
}

/// Slides captured in more tabs than one must look like one tab's within
/// this (dB), as MP4 frames do (`motion_templates.rs`). Two slides of a
/// deck are far below it.
const SAME_SLIDE_DB: f64 = 45.0;

/// Bundled decks whose slides one tab does not capture the same way twice,
/// or not as a window among others does, with why: only the count and size
/// of their slides are compared across tabs.
const UNSTEADY_CAPTURE: &[(&str, &str)] = &[
    (
        "html-ppt-zhangzara-8-bit-orbit",
        "its script places stars and particles with `Math.random()`: two one-tab \
         captures came out 36.7–40.5 dB apart on slides 1, 4, 7 and 10 (#524).",
    ),
    (
        "kami-deck",
        "its fixed dot nav (`#nav`, `backdrop-filter`) comes out missing, or as \
         its pill without the dots, in a capture with one window, and whole \
         when other windows are open, even in the first tab's own slides: \
         32.6–43.9 dB (#524). Two one-tab captures match (104.9 dB).",
    ),
];

/// How many tabs the deck is captured in against one: a deck shorter than
/// that gets a tab per slide.
const TABS: usize = 4;

/// The slides of `deck` captured in [`TABS`] tabs against `one`, one tab's:
/// as many, each in its place within [`SAME_SLIDE_DB`]; and its layouts for
/// the editable PPTX measured in [`TABS`] tabs, the same as in one. What
/// differs, one line each.
async fn tabs_match_one(
    renderer: &od_render_cdp::CdpRenderer,
    deck: &RenderTarget,
    name: &str,
    one: &Slides,
) -> Vec<String> {
    let tabs = renderer.clone().with_frame_tabs(TABS);
    let many = tabs.render_slides(deck, DeckMode::Auto).await.unwrap();
    if let Some(dir) = std::env::var_os("OD_DECK_DUMP") {
        let dir = Path::new(&dir).join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for (i, png) in many.images.iter().enumerate() {
            std::fs::write(dir.join(format!("slide-{}-tabs.png", i + 1)), png).unwrap();
        }
    }
    if (many.images.len(), many.width, many.height) != (one.images.len(), one.width, one.height) {
        return vec![format!(
            "{name}: {} slides of {}×{} in {TABS} tabs, {} of {}×{} in one",
            many.images.len(),
            many.width,
            many.height,
            one.images.len(),
            one.width,
            one.height
        )];
    }
    if let Some((_, why)) = UNSTEADY_CAPTURE.iter().find(|(n, _)| *n == name) {
        eprintln!("{name}: slides in {TABS} tabs not compared with one tab's: {why}");
        return Vec::new();
    }
    let mut wrong = Vec::new();
    let mut worst = f64::INFINITY;
    for (i, (a, b)) in one.images.iter().zip(&many.images).enumerate() {
        let db = psnr(a, b);
        worst = worst.min(db);
        if db < SAME_SLIDE_DB {
            wrong.push(format!(
                "{name} slide {}: {db:.1} dB from one tab's in {TABS} tabs",
                i + 1
            ));
        }
    }
    let layouts_one = renderer
        .clone()
        .with_frame_tabs(1)
        .extract_layouts(deck)
        .await
        .unwrap();
    let layouts_many = tabs.extract_layouts(deck).await.unwrap();
    if layouts_one.len() != layouts_many.len() {
        wrong.push(format!(
            "{name}: {} layouts in {TABS} tabs, {} in one",
            layouts_many.len(),
            layouts_one.len()
        ));
    }
    for (i, (a, b)) in layouts_one.iter().zip(&layouts_many).enumerate() {
        if a != b {
            wrong.push(format!(
                "{name} slide {}: layout in {TABS} tabs differs from one tab's",
                i + 1
            ));
        }
    }
    eprintln!("{name}: slides in {TABS} tabs, worst {worst:.1} dB from one tab");
    wrong
}

/// Captures each of `decks` in [`TABS`] tabs and in one, and compares them
/// ([`tabs_match_one`]).
async fn capture_in_tabs_as_in_one(decks: Vec<Deck>) {
    let renderer = common::renderer(&find_chrome().expect("Chrome is required"));
    let scratch = tempfile::tempdir().unwrap();
    let mut wrong = Vec::new();
    for Deck { name, html, .. } in &decks {
        let path = scratch.path().join(format!("{name}.html"));
        std::fs::write(&path, html).unwrap();
        let deck = RenderTarget::new(path);
        let one = renderer
            .clone()
            .with_frame_tabs(1)
            .render_slides(&deck, DeckMode::Auto)
            .await
            .unwrap();
        if !one.deck {
            wrong.push(format!("{name}: not seen as a deck"));
            continue;
        }
        wrong.extend(tabs_match_one(&renderer, &deck, name, &one).await);
    }
    assert!(
        wrong.is_empty(),
        "slides in tabs unlike one tab's ({} decks checked):\n{}",
        decks.len(),
        wrong.join("\n")
    );
}

/// Every bundled deck with `OD_DECK_TEMPLATES=all`, or the comma-separated
/// folders (or decks written here) it names; `None` when it is unset or empty.
fn chosen_decks() -> Option<Vec<Deck>> {
    match std::env::var("OD_DECK_TEMPLATES").ok().as_deref() {
        Some("all") => {
            let content = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content");
            Some(
                bundled(&content)
                    .iter()
                    .map(|(n, d)| load(n, d))
                    .chain(written())
                    .collect(),
            )
        }
        Some(list) if !list.trim().is_empty() => {
            Some(list.split(',').map(str::trim).map(deck).collect())
        }
        _ => None,
    }
}

/// The deck written here named `name`, else the bundled deck in that folder.
fn deck(name: &str) -> Deck {
    if let Some(deck) = written().into_iter().find(|d| d.name == name) {
        return deck;
    }
    let content = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content");
    let dir = bundled(&content)
        .into_iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("{name} is not a bundled deck"))
        .1;
    load(name, &dir)
}

/// The bundled deck in `dir`, as the export route bundles it.
fn load(name: &str, dir: &Path) -> Deck {
    Deck {
        name: name.to_owned(),
        html: bundled_html(dir),
        backgrounds: Vec::new(),
    }
}

/// The decks written here, each slide's background with them.
fn written() -> Vec<Deck> {
    [
        (
            "fixed-in-contained-slides",
            FIXED_IN_CONTAINED_SLIDES,
            vec![[244, 239, 230]; 3],
        ),
        (
            "script-follows-active",
            SCRIPT_FOLLOWS_ACTIVE,
            vec![[27, 58, 92], [244, 239, 230], [122, 46, 46]],
        ),
        (
            "script-keeps-one-active",
            SCRIPT_KEEPS_ONE_ACTIVE,
            vec![[27, 58, 92], [244, 239, 230], [122, 46, 46]],
        ),
        (
            "padded-slides",
            PADDED_SLIDES,
            vec![[27, 58, 92], [244, 239, 230], [122, 46, 46]],
        ),
        (
            "framed-deck",
            FRAMED_DECK,
            vec![[27, 58, 92], [244, 239, 230], [122, 46, 46]],
        ),
        (
            "animated-strip",
            ANIMATED_STRIP,
            vec![[27, 58, 92], [244, 239, 230], [122, 46, 46]],
        ),
        (
            "containing-chain",
            CONTAINING_CHAIN,
            vec![[244, 239, 230], [232, 240, 224], [240, 224, 232]],
        ),
        (
            "stacking-chain",
            STACKING_CHAIN,
            vec![[244, 239, 230], [232, 240, 224], [240, 224, 232]],
        ),
        (
            "synced-windows",
            SYNCED_WINDOWS,
            vec![
                [27, 58, 92],
                [244, 239, 230],
                [122, 46, 46],
                [46, 94, 58],
                [74, 58, 110],
                [110, 90, 42],
                [42, 94, 110],
                [94, 42, 74],
            ],
        ),
        (
            "viewport-on-load",
            VIEWPORT_ON_LOAD,
            vec![
                [27, 58, 92],
                [244, 239, 230],
                [122, 46, 46],
                [46, 94, 58],
                [74, 58, 110],
                [110, 90, 42],
                [42, 94, 110],
                [94, 42, 74],
            ],
        ),
        (
            "will-change-strip",
            WILL_CHANGE_STRIP,
            vec![[244, 239, 230], [232, 240, 224], [240, 224, 232]],
        ),
    ]
    .into_iter()
    .map(|(name, html, backgrounds)| Deck {
        name: name.to_owned(),
        html: html.to_owned(),
        backgrounds,
    })
    .collect()
}

/// Every bundled `example.html` with slide markup, by folder name.
fn bundled(content: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for group in GROUPS {
        for entry in std::fs::read_dir(content.join(group)).unwrap().flatten() {
            let dir = entry.path();
            let Ok(html) = std::fs::read_to_string(dir.join("example.html")) else {
                continue;
            };
            if has_slide_markup(&html) {
                out.push((entry.file_name().to_string_lossy().into_owned(), dir));
            }
        }
    }
    out.sort();
    out
}

/// `example.html` in `dir` with its local files inlined, as the export
/// route bundles a project's entry.
fn bundled_html(dir: &Path) -> String {
    let html = std::fs::read_to_string(dir.join("example.html")).unwrap();
    let options = Options {
        lenient: true,
        ..Options::default()
    };
    bundle("example.html", &html, &Dir(dir.to_owned()), &options)
        .unwrap()
        .html
}

/// An element whose class list has `slide`, or a `data-od-slide` attribute
/// (as `od-preview/tests/bridge_browser.rs` tells a bundled deck).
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

struct Page {
    width_pt: f64,
    height_pt: f64,
    cells: Vec<[f64; 3]>,
}

/// Every page of `pdf` rasterised on white, as [`GRID`] cells.
fn raster_pages(pdf: &[u8]) -> Vec<Page> {
    let pdf = Pdf::new(pdf.to_vec()).unwrap();
    let cache = RenderCache::new();
    let interpreter = InterpreterSettings::default();
    let settings = RenderSettings::default();
    pdf.pages()
        .iter()
        .map(|page| {
            let (w, h) = page.render_dimensions();
            // Two pixels a cell across: enough for text to average out.
            #[allow(clippy::cast_precision_loss)] // a few hundred cells
            let scale = 2.0 * GRID.0 as f32 / w;
            let pixmap = hayro::render(
                page,
                &cache,
                &interpreter,
                &settings,
                &PixmapSettings {
                    x_scale: scale,
                    y_scale: scale,
                    bg_color: WHITE,
                },
            );
            let (pw, ph) = (usize::from(pixmap.width()), usize::from(pixmap.height()));
            let rgb: Vec<u8> = pixmap
                .data_as_u8_slice()
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            Page {
                width_pt: f64::from(w),
                height_pt: f64::from(h),
                cells: cells(&rgb, pw, ph),
            }
        })
        .collect()
}

/// `rgb` (`w`×`h`, 3 bytes a pixel) averaged into [`GRID`] cells.
#[allow(clippy::cast_precision_loss)] // pixel counts and sums stay far below 2^52
fn cells(rgb: &[u8], w: usize, h: usize) -> Vec<[f64; 3]> {
    let (gw, gh) = GRID;
    let mut out = Vec::with_capacity(gw * gh);
    for gy in 0..gh {
        let (y0, y1) = (gy * h / gh, ((gy + 1) * h / gh).max(gy * h / gh + 1));
        for gx in 0..gw {
            let (x0, x1) = (gx * w / gw, ((gx + 1) * w / gw).max(gx * w / gw + 1));
            let mut sum = [0.0; 3];
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    let at = (y * w + x) * 3;
                    for c in 0..3 {
                        sum[c] += f64::from(rgb[at + c]);
                    }
                }
            }
            let n = ((y1.min(h) - y0) * (x1.min(w) - x0)).max(1) as f64;
            out.push(sum.map(|s| s / n));
        }
    }
    out
}

/// The share of cells whose mean colour differs by more than [`CELL_TOLERANCE`].
#[allow(clippy::cast_precision_loss)]
fn differing(a: &[[f64; 3]], b: &[[f64; 3]]) -> f64 {
    let off = a
        .iter()
        .zip(b)
        .filter(|(p, q)| {
            p.iter()
                .zip(q.iter())
                .map(|(x, y)| (x - y).abs())
                .sum::<f64>()
                / 3.0
                > CELL_TOLERANCE
        })
        .count();
    off as f64 / a.len().max(1) as f64
}

/// A template folder read as the project it becomes.
struct Dir(PathBuf);

impl AssetSource for Dir {
    fn stat(&self, path: &str) -> std::io::Result<Option<AssetMeta>> {
        let mime = match path.rsplit('.').next().unwrap_or("") {
            "html" | "htm" => "text/html",
            "css" => "text/css",
            "js" | "mjs" => "text/javascript",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "woff2" => "font/woff2",
            _ => "application/octet-stream",
        };
        Ok(std::fs::metadata(self.0.join(path))
            .ok()
            .filter(std::fs::Metadata::is_file)
            .map(|m| AssetMeta {
                mime: mime.to_owned(),
                size: m.len(),
            }))
    }
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        std::fs::read(self.0.join(path))
    }
}
