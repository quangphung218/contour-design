//! What a page does by itself while an export waits for it does not cost the
//! export (#691): a page goes elsewhere, loads again, opens a dialog, or is
//! lost altogether. The rule: a page that exports without a wait exports
//! with one.
//!
//! Needs Chrome (see `chrome.rs`); `OD_SKIP_CHROME_TESTS=1` skips it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;
use crate::late_content::{TEA, count_pdf};
use crate::page_files::{count, page};

use od_export::{CaptureOptions, DeckMode, ImageFormat, RenderTarget, Renderer};
use od_render_cdp::CdpRenderer;
use std::time::{Duration, Instant};

const FULL: CaptureOptions = CaptureOptions {
    format: ImageFormat::Png,
    full_page: true,
};

/// A page with a green square that runs `script`, taller than its window,
/// and that has something to wait for: a timer of 1.8 s.
fn with(script: &str) -> String {
    format!(
        r#"<!doctype html><style>*{{margin:0}} b{{display:block;width:100px;height:100px;background:rgb(20,160,60)}}</style>
<b></b><form id="form" action="other.html"></form><div style="height:1400px"></div>
<script>setTimeout(() => {{}}, 1800); addEventListener('scroll', () => {{}});
{script}</script>"#
    )
}

/// Exports each page as PNG and as PDF: the square is there, and `late`
/// says what `lost` does. Every page is tried before the test fails.
async fn export(pages: &[(&str, &str)], lost: bool) {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    // A step that hangs ends soon, and so does the whole wait.
    let renderer = renderer.with_step_timeout(Duration::from_secs(8));
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("other.html"), "elsewhere").unwrap();
    let mut wrong = Vec::new();
    for (name, script) in pages {
        let (mut target, _) = page(dir.path(), &with(script));
        (target.width, target.height) = (800, 500);
        for kind in ["PNG", "PDF"] {
            let started = Instant::now();
            let found = one(&renderer, &target, kind).await;
            let took = started.elapsed();
            eprintln!("{name}, {kind}: {found:?}, {took:?}");
            let is_whole = found.as_ref().is_ok_and(|(green, late)| {
                (if kind == "PNG" {
                    *green == 10_000
                } else {
                    *green > 4_000
                }) && *late == lost
            });
            if !is_whole || took > Duration::from_secs(16) {
                wrong.push((name, kind, found, took));
            }
        }
    }
    renderer.close_browsers().await;
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The green pixels of the export of `target` as `kind`, and its `late`.
async fn one(
    renderer: &CdpRenderer,
    target: &RenderTarget,
    kind: &str,
) -> Result<(usize, bool), String> {
    if kind == "PNG" {
        let shot = renderer.capture_page(target, FULL).await;
        shot.map(|s| (count(&s.bytes, TEA), s.late))
    } else {
        let pdf = renderer.print_pdf(target, DeckMode::Page).await;
        pdf.map(|p| (count_pdf(&p.bytes, TEA), p.late))
    }
    .map_err(|e| e.to_string())
}

/// A page that goes to another one stays: its export is of this page.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_goes_elsewhere_meanwhile_is_exported() {
    let pages = [
        (
            "href",
            "setTimeout(() => { location.href = 'other.html'; }, 1000)",
        ),
        (
            "replace",
            "setTimeout(() => location.replace('other.html'), 800)",
        ),
        (
            "the network",
            "setTimeout(() => { location.href = 'https://example.com/'; }, 500)",
        ),
        (
            "meta refresh",
            r#"document.head.insertAdjacentHTML('beforeend', '<meta http-equiv="refresh" content="1;url=other.html">')"#,
        ),
        ("form", "setTimeout(() => form.submit(), 500)"),
    ];
    export(&pages, false).await;
}

/// So does one that loads itself again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_loads_again_meanwhile_is_exported() {
    let pages = [
        ("reload", "setTimeout(() => location.reload(), 1000)"),
        (
            "search",
            "setTimeout(() => { location.search = '?a=1'; }, 500)",
        ),
        (
            "meta refresh of itself",
            r#"document.head.insertAdjacentHTML('beforeend', '<meta http-equiv="refresh" content="1">')"#,
        ),
        ("close", "setTimeout(() => window.close(), 500)"),
        ("hash", "setTimeout(() => { location.hash = '#a'; }, 500)"),
    ];
    export(&pages, false).await;
}

/// Nobody is there to answer a dialog: it is closed, whenever it opens.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_opens_a_dialog_is_exported() {
    let pages = [
        ("alert", "setTimeout(() => alert('Welcome'), 500)"),
        ("alert at load", "alert('Welcome')"),
        (
            "alert on scroll",
            "addEventListener('scroll', () => alert('Hi'), { once: true })",
        ),
        (
            "confirm and prompt",
            // Refused, as nobody said yes.
            "setTimeout(() => { if (confirm('Sure?') || prompt('Name?') !== null) document.body.innerHTML = ''; }, 500)",
        ),
        (
            "beforeunload",
            "addEventListener('beforeunload', (e) => { e.preventDefault(); e.returnValue = 'x'; }); setTimeout(() => { location.href = 'other.html'; }, 500)",
        ),
    ];
    export(&pages, false).await;
}

/// A deck's slides are captured in several tabs, and each loads the page:
/// the dialog of every tab is closed, not only the first one's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deck_that_opens_a_dialog_is_captured_in_every_tab() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let renderer = renderer
        .with_step_timeout(Duration::from_secs(8))
        .with_frame_tabs(4);
    let dir = tempfile::tempdir().unwrap();
    let slides = r#"<section class="slide"><b></b></section>"#.repeat(12);
    let mut wrong = Vec::new();
    for (name, script) in [
        ("at load", "alert('Welcome')"),
        ("later", "setTimeout(() => alert('Welcome'), 300)"),
    ] {
        let (deck, _) = page(
            dir.path(),
            &format!(
                r#"<!doctype html><style>*{{margin:0}} b{{display:block;width:100px;height:100px;background:rgb(20,160,60)}}
.slide{{display:none;width:1280px;height:720px;background:#fff}} .slide.active{{display:block}}</style>{slides}
<script>document.querySelector('.slide').classList.add('active'); {script}</script>"#
            ),
        );
        let slides = renderer.render_slides(&deck, DeckMode::Deck).await;
        let green = slides.map(|s| {
            let green: Vec<usize> = s.images.iter().map(|png| count(png, TEA)).collect();
            (green, s.late)
        });
        eprintln!("{name}: {green:?}");
        if !matches!(&green, Ok((g, false)) if *g == [10_000; 12]) {
            wrong.push((name, green.map_err(|e| e.to_string())));
        }
    }
    renderer.close_browsers().await;
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A page lost during the wait, for whatever reason, is loaded again and
/// exported as it is then, with a word that some may be missing. Nothing the
/// gate sees takes these away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_lost_during_the_wait_is_exported_without_one() {
    let pages = [
        (
            "blank",
            "setTimeout(() => { location.href = 'about:blank'; }, 700)",
        ),
        ("hung", "setTimeout(() => { for (;;); }, 700)"),
        // Another document in its place, without an error: what an export
        // sees of it is that its mark is gone, here once the page is
        // measured again.
        (
            "replaced",
            "let n = 0; const { fonts } = document; Object.defineProperty(document, 'fonts', { get() { if (++n > 2) delete window[Symbol.for('od.here')]; return fonts; } })",
        ),
    ];
    export(&pages, true).await;
}

/// A page that loads itself once more as it loads, to pass a cache for
/// example, is exported as it is after that. One that goes away in its
/// `onload` stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_loads_again_as_it_loads_is_exported() {
    let pages = [
        (
            "reload once",
            "if (!sessionStorage.again) { sessionStorage.again = 1; document.querySelector('b').remove(); location.reload(); }",
        ),
        (
            "reload once, on load",
            "onload = () => { if (!sessionStorage.again) { sessionStorage.again = 1; location.reload(); } }",
        ),
        (
            "elsewhere on load",
            "onload = () => { location.href = 'other.html'; }",
        ),
    ];
    export(&pages, false).await;
}
