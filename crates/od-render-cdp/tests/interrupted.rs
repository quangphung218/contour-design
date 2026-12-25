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
use std::time::Duration;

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

/// The longest that one step may take.
const STEP: Duration = Duration::from_secs(8);

/// Exports each page as PNG and as PDF: the square is there, and `late`
/// says what `lost` does. Every page is tried before the test fails.
///
/// No step may run out of its own time, [`STEP`]: the whole wait ends before
/// that, so a page that hangs costs it once and not once a step.
async fn export(pages: &[(&str, &str)], lost: bool) {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let renderer = renderer.with_step_timeout(STEP);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("other.html"), "elsewhere").unwrap();
    let mut wrong = Vec::new();
    for (name, script) in pages {
        let (mut target, _) = page(dir.path(), &with(script));
        (target.width, target.height) = (800, 500);
        let kinds = ["PNG", "PDF"].map(|kind| {
            let export = common::steps_of(one(&renderer, &target, kind));
            async move { (kind, export.await) }
        });
        for (kind, (found, steps)) in futures_util::future::join_all(kinds).await {
            let hung: Vec<_> = steps.iter().filter(|s| s.took >= STEP).collect();
            eprintln!("{name}, {kind}: {found:?}, {hung:?}");
            assert!(!steps.is_empty(), "the log says nothing of the steps");
            let is_whole = found.as_ref().is_ok_and(|(green, late)| {
                (if kind == "PNG" {
                    *green == 10_000
                } else {
                    *green > 4_000
                }) && *late == lost
            });
            if !is_whole || !hung.is_empty() {
                wrong.push(format!("{name}, {kind}: {found:?}, {hung:?}"));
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

/// Ways to leave a page that the gate does not see, and one to hang it.
const LEAVE: [(&str, &str); 6] = [
    ("blank", "location.href = 'about:blank';"),
    ("back", "history.back();"),
    (
        "blob",
        "location.href = URL.createObjectURL(new Blob(['elsewhere'], { type: 'text/html' }));",
    ),
    ("script", "location.href = 'javascript:\"elsewhere\"';"),
    ("open", "open('about:blank', '_self');"),
    ("hung", "for (;;);"),
];

/// Runs `leave` 0.3 s after the page has loaded, while the export waits for
/// a picture that takes 1.2 s: before the page has settled, however fast the
/// computer is.
fn before_it_settles(leave: &str) -> String {
    format!(
        "onload = () => {{
  const img = new Image();
  img.src = 'red-slower.png';
  document.body.append(img);
  setTimeout(() => {{ {leave} }}, 300);
}};"
    )
}

/// A page lost during the wait, for whatever reason, is loaded again and
/// exported as it is then, with a word that some may be missing. Here it
/// goes in the middle of the wait, as it is scrolled through.
///
/// What took it away does so again: the second time before it has settled,
/// as on a busy computer, where an export failed with "Inspected target
/// navigated or closed".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_lost_during_the_wait_is_exported_without_one() {
    let twice = LEAVE.map(|(name, leave)| {
        let again = before_it_settles(leave);
        let script = format!(
            "if (window[Symbol.for('od.watch')]) addEventListener('scroll', () => {{ {leave} }}); else {again}"
        );
        (name, script)
    });
    let mut pages: Vec<_> = twice.iter().map(|(n, s)| (*n, s.as_str())).collect();
    // Another document in its place, without an error: what an export
    // sees of it is that its mark is gone, here once the page is
    // measured again.
    pages.push((
        "replaced",
        "let n = 0; const { fonts } = document; Object.defineProperty(document, 'fonts', { get() { if (++n > 2) delete window[Symbol.for('od.here')]; return fonts; } })",
    ));
    export(&pages, true).await;
}

/// On a busy computer the page is gone before the wait began: no reason to
/// fail either. One that hangs then has used up its step.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_lost_before_the_wait_is_exported_without_one() {
    let early = LEAVE
        .into_iter()
        .filter(|(name, _)| *name != "hung")
        .map(|(name, leave)| (name, before_it_settles(leave)))
        .collect::<Vec<_>>();
    let mut pages: Vec<_> = early.iter().map(|(n, s)| (*n, s.as_str())).collect();
    // By several short timers, which add up. The first one, a script as a
    // string, still runs in the page that is loaded again.
    let chain = before_it_settles(
        "const b = document.querySelector('b'); b.style.display = 'none';
setTimeout(\"document.querySelector('b').style.display = ''\", 50);
const leave = () => { location.href = 'about:blank'; };
setTimeout(() => setTimeout(() => setTimeout(leave, 100), 100), 100);",
    )
    .replace("}, 300)", "}, 0)");
    let interval = before_it_settles(
        "let n = 0; setInterval(() => { if (++n === 3) location.href = 'about:blank'; }, 100);",
    )
    .replace("}, 300)", "}, 0)");
    pages.push(("a chain of timers", &chain));
    pages.push(("an interval", &interval));
    export(&pages, true).await;
}

/// Nor when it goes while it still loads, here for a picture that takes 1.2 s:
/// the export was blank, and said nothing of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_goes_while_it_loads_is_not_exported_blank() {
    let while_loading = LEAVE
        .into_iter()
        // A script's text in the same place is no other page.
        .filter(|(name, _)| !["hung", "script"].contains(name))
        .map(|(name, leave)| {
            let script = format!(
                "document.write('<img src=red-slower.png>'); setTimeout(() => {{ {leave} }}, 300);"
            );
            (name, script)
        })
        .collect::<Vec<_>>();
    let pages: Vec<_> = while_loading
        .iter()
        .map(|(n, s)| (*n, s.as_str()))
        .collect();
    export(&pages, true).await;
}

/// What a timer showed before the wait, here while a picture takes 1.2 s to
/// load, is there when the page is loaded again. It was held then if its
/// delay was over 250 ms, and the content was missing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_page_has_what_its_timers_showed_as_it_loaded() {
    let show = "document.querySelector('b').style.display = ''";
    let shown = |timers: &str, leave: &str| {
        format!(
            "document.write('<img src=red-slower.png>'); document.querySelector('b').style.display = 'none'; const show = () => {{ {show}; }}; {timers}; {leave}"
        )
    };
    // As it is scrolled through, and by a timer that is set when the page has
    // loaded: its own delay is shorter than that of the one that ran.
    let scrolled = "addEventListener('scroll', () => { location.href = 'about:blank'; });";
    let timed = "addEventListener('load', () => setTimeout(() => { location.href = 'about:blank'; }, 300));";
    let pages = [
        ("400 ms", shown("setTimeout(show, 400)", scrolled)),
        ("800 ms", shown("setTimeout(show, 800)", scrolled)),
        (
            "a chain",
            shown("setTimeout(() => setTimeout(show, 300), 300)", scrolled),
        ),
        (
            "an interval",
            shown(
                "let n = 0; setInterval(() => { if (++n === 4) show(); }, 150)",
                scrolled,
            ),
        ),
        (
            "400 ms, left by a timer",
            shown("setTimeout(show, 400)", timed),
        ),
        (
            "a script as a string",
            shown("window.show = show; setTimeout('show()', 400)", scrolled),
        ),
        (
            "no delay",
            shown("setTimeout(show, 400); setTimeout(() => {}, Infinity)", scrolled),
        ),
        // The page has loaded by then: it is the export that waits.
        (
            "a lazy picture",
            shown("setTimeout(show, 400)", scrolled)
                .replace("<img src", "<img loading=lazy style=margin-top:4000px src"),
        ),
        (
            "a picture added on load",
            shown("setTimeout(show, 400)", scrolled).replace(
                "document.write('<img src=red-slower.png>');",
                "addEventListener('load', () => document.body.append(Object.assign(new Image(), { src: 'red-slower.png' })));",
            ),
        ),
    ];
    let pages: Vec<_> = pages.iter().map(|(n, s)| (*n, s.as_str())).collect();
    export(&pages, true).await;
}

/// The same when one of those timers takes it away the second time: it is
/// loaded a last time, and they are held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_lost_again_by_a_timer_that_had_run_is_exported() {
    let script = "document.write('<img src=red-slower.png>');
const watched = window[Symbol.for('od.watch')];
if (watched) addEventListener('scroll', () => { location.href = 'about:blank'; });
setTimeout(() => { if (!watched) location.href = 'about:blank'; }, 600);";
    export(&[("again", script)], true).await;
}

/// The page's timers are held then, ours are not: a picture that does not
/// come is given up after 5 s as ever. These take 18 s, one after the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_page_does_not_wait_for_its_pictures_without_end() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let renderer = renderer.with_step_timeout(STEP);
    let dir = tempfile::tempdir().unwrap();
    let script = "if (window[Symbol.for('od.watch')]) addEventListener('scroll', () => { location.href = 'about:blank'; });
else onload = () => { for (const n of [1, 2, 3]) document.body.append(Object.assign(new Image(), { src: `red-slowest-${n}.png` })); };";
    let (mut target, _) = page(dir.path(), &with(script));
    (target.width, target.height) = (800, 500);
    let found = one(&renderer, &target, "PNG").await;
    renderer.close_browsers().await;
    assert_eq!(found, Ok((10_000, true)));
}

/// A page that goes to another one at once, each time it loads: an error
/// says so. The export showed the browser's error page.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_is_only_a_way_to_another_one_fails() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(dir.path(), &with("location.href = 'other.html';"));
    for kind in ["PNG", "PDF"] {
        let said = one(&renderer, &target, kind).await.unwrap_err();
        assert!(said.contains("goes to another one"), "{kind}: {said}");
    }
    renderer.close_browsers().await;
}

/// A deck that was lost shows all of its slides: what each one adds by a
/// timer once it is shown has its turn, however many slides came before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_deck_has_what_each_slide_adds() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let renderer = renderer.with_step_timeout(STEP).with_frame_tabs(1);
    let dir = tempfile::tempdir().unwrap();
    // A script builds it, so that the export waits for it.
    let (deck, _) = page(
        dir.path(),
        r#"<!doctype html><style>*{margin:0} b{display:block;width:100px;height:100px;background:rgb(20,160,60)}
.slide{display:none;width:1280px;height:720px;background:#fff} .slide.active{display:block}</style><body>
<script>
const build = () => {
  for (let i = 0; i < 10; i++) document.body.append(Object.assign(document.createElement('section'), { className: 'slide' }));
  const slides = document.querySelectorAll('.slide');
  const show = (s) => { if (s.classList.contains('active') && !s.firstChild) setTimeout(() => s.append(document.createElement('b')), 40); };
  new MutationObserver((all) => all.forEach((r) => show(r.target))).observe(document.body, { subtree: true, attributes: true, attributeFilter: ['class'] });
  slides[0].classList.add('active');
};
onload = () => { build(); setTimeout(() => { location.href = 'about:blank'; }, 900); };
</script>"#,
    );
    let slides = renderer.render_slides(&deck, DeckMode::Deck).await.unwrap();
    renderer.close_browsers().await;
    let green: Vec<usize> = slides.images.iter().map(|png| count(png, TEA)).collect();
    assert_eq!((green, slides.late), (vec![10_000; 10], true));
}

/// A page may be gone between two steps, and no step says so: the export was
/// blank. What tells is that the mark is gone which it got as it loaded, here
/// in a deck, which is not waited for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_gone_without_an_error_is_loaded_again() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (deck, _) = page(
        dir.path(),
        r#"<!doctype html><style>*{margin:0} b{display:block;width:100px;height:100px;background:rgb(20,160,60)}
.slide{width:1280px;height:720px;background:#fff}</style><section class="slide"><b></b></section><section class="slide"><b></b></section>
<script>const { fonts } = document;
if (window[Symbol.for('od.watch')]) Object.defineProperty(document, 'fonts', { get() { delete window[Symbol.for('od.here')]; return fonts; } });</script>"#,
    );
    let slides = renderer.render_slides(&deck, DeckMode::Deck).await.unwrap();
    renderer.close_browsers().await;
    let green: Vec<usize> = slides.images.iter().map(|png| count(png, TEA)).collect();
    assert_eq!((green, slides.late), (vec![10_000; 2], true));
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
            "a query of its own",
            "history.replaceState(null, '', '?a=1#b')",
        ),
        (
            "elsewhere on load",
            "onload = () => { location.href = 'other.html'; }",
        ),
    ];
    export(&pages, false).await;
}
