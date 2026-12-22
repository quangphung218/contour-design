//! The project files a page loads while it renders (`RenderTarget::files`,
//! #661), through the request gate (`src/gate.rs`). What a project may give
//! is od-server's to say (`tests/export_chrome.rs` there); here is what the
//! gate does with it.
//!
//! Needs Chrome (see `chrome.rs`); `OD_SKIP_CHROME_TESTS=1` skips it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use base64::Engine;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use od_export::image::{decode_rgb, solid_png};
use od_export::pptx_editable::Element;
use od_export::renderer::frame_file_name;
use od_export::{
    AssetMeta, AssetSource, CaptureOptions, DeckMode, FrameOptions, PageFiles, RenderTarget,
    Renderer,
};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TEA: [u8; 3] = [20, 160, 60];
const RED: [u8; 3] = [255, 0, 0];

/// Gives every path a file and records what it was asked. A path with
/// `slow` in it takes 400 ms, one with `slower` 1.2 s.
#[derive(Default)]
struct Any(Mutex<Vec<String>>);

impl AssetSource for Any {
    fn stat(&self, path: &str) -> std::io::Result<Option<AssetMeta>> {
        self.0.lock().unwrap().push(path.to_owned());
        let (mime, size) = match path.rsplit_once('.').unwrap().1 {
            "png" if path.contains("huge") => ("image/png", 51 << 20),
            "png" => ("image/png", 100),
            "css" => ("text/css", 100),
            "js" => ("text/javascript", 100),
            _ => ("text/html", 100),
        };
        Ok(Some(AssetMeta {
            mime: mime.to_owned(),
            size,
        }))
    }

    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        if path.contains("slow") {
            let ms = if path.contains("slower") { 1_200 } else { 400 };
            std::thread::sleep(Duration::from_millis(ms));
        }
        Ok(match path.rsplit_once('.').unwrap().1 {
            "png" if path.contains("red") => solid_png(40, 40, RED).unwrap(),
            "png" => solid_png(40, 40, TEA).unwrap(),
            // One file that brings another.
            "css" => b"#late{background-image:url(../img/slow-late.png)}".to_vec(),
            "js" => b"pic.style.backgroundImage = 'url(img/slow-js.png)'".to_vec(),
            _ => b"<body style='margin:0;background:rgb(255,0,0)'>".to_vec(),
        })
    }
}

/// `html` as `index.html` of a project of [`Any`] files.
fn page(dir: &Path, html: &str) -> (RenderTarget, Arc<Any>) {
    let source = Arc::new(Any::default());
    let mut target = common::write(dir, "index.html", html);
    target.files = Some(PageFiles {
        root: dir.to_owned(),
        source: Arc::clone(&source) as Arc<dyn AssetSource + Send + Sync>,
    });
    (target, source)
}

fn count(png: &[u8], rgb: [u8; 3]) -> usize {
    let image = decode_rgb(png).unwrap();
    let near = |p: &&[u8; 3]| p.iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 8);
    image.pixels.as_chunks::<3>().0.iter().filter(near).count()
}

const STYLE: &str = "<style>*{margin:0} div,img{display:block;width:100px;height:100px}</style>";

/// A stylesheet and a script added by a script, each bringing a background
/// that takes a while to read: the capture waits for all of it. A frame's
/// document does not load, though the source would give one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_loaded_file_brings_is_waited_for_and_no_frame_loads() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, source) = page(
        dir.path(),
        &format!(
            r#"<!doctype html>{STYLE}<div id="late"></div><div id="pic"></div><script>
onload = () => {{
  const css = document.createElement('link'); css.rel = 'stylesheet'; css.href = 'css/a.css'; document.head.append(css);
  const js = document.createElement('script'); js.src = 'b.js'; document.body.append(js);
  const frame = document.createElement('iframe'); frame.src = 'frame.html'; document.body.append(frame);
}};
</script>"#
        ),
    );
    let png = renderer
        .capture_page(&target, CaptureOptions::default())
        .await
        .unwrap()
        .bytes;
    assert_eq!(count(&png, TEA), 20_000, "both backgrounds");
    assert_eq!(count(&png, RED), 0, "another document was loaded");
    let asked = source.0.lock().unwrap().clone();
    assert!(!asked.iter().any(|p| p.ends_with(".html")), "{asked:?}");
    renderer.close_browsers().await;
}

/// A page whose script goes to another page of the project: that page is
/// never what the export shows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_cannot_go_to_another_page() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, source) = page(
        dir.path(),
        "<!doctype html><script>onload = () => { location.href = 'other.html'; };</script>",
    );
    if let Ok(shot) = renderer
        .capture_page(&target, CaptureOptions::default())
        .await
    {
        assert_eq!(count(&shot.bytes, RED), 0, "another document was loaded");
    }
    let asked = source.0.lock().unwrap().clone();
    assert!(asked.is_empty(), "{asked:?}");
    renderer.close_browsers().await;
}

/// A script that stops the page's loads while a picture is being read: the
/// browser drops that request, and its answer is refused. The gate goes on:
/// the images after it still come. A file over the export's limit is not
/// read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_dropped_meanwhile_does_not_stop_the_others() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(
        dir.path(),
        &format!(
            r#"<!doctype html>{STYLE}<div id="all"></div><script>
const add = (url) => {{ const i = new Image(); i.src = url; all.append(i); return i; }};
onload = () => {{
  const first = add('slow-red.png');
  setTimeout(() => {{
    stop();
    first.src = 'tea.png?1';
    add('tea.png?2');
    add('huge-red.png');
  }}, 150);
}};
</script>"#
        ),
    );
    let png = renderer
        .capture_page(&target, CaptureOptions::default())
        .await
        .unwrap()
        .bytes;
    assert_eq!(count(&png, TEA), 20_000, "both images");
    assert_eq!(count(&png, RED), 0);
    renderer.close_browsers().await;
}

/// A film that shows a new background from its second second on, captured in
/// two tabs: every frame from there on shows it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_shows_the_files_its_script_loads_on_the_way() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (mut target, _) = page(
        dir.path(),
        &format!(
            r#"<!doctype html>{STYLE}<div data-composition-id="main" data-width="320" data-height="180" data-duration="2" id="pic"></div>
<script>
window.__timelines = {{ main: {{ duration: () => 2, pause() {{}}, seek(t) {{
  pic.style.backgroundImage = t < 1 ? 'none' : 'url(img/slow-tea.png)';
}} }} }};
</script>"#
        ),
    );
    (target.width, target.height) = (320, 180);
    let options = FrameOptions {
        fps: 10,
        duration_ms: 2000,
        require_timeline: true,
    };
    let out = dir.path().join("frames");
    let film = renderer.clone().with_frame_tabs(2);
    film.render_frames(&target, options, &out).await.unwrap();
    let shown: Vec<bool> = (0..20)
        .map(|i| count(&std::fs::read(out.join(frame_file_name(i))).unwrap(), TEA) == 10_000)
        .collect();
    let want: Vec<bool> = (0..20).map(|i| i >= 10).collect();
    assert_eq!(shown, want);
    renderer.close_browsers().await;
}

/// Three slides, each with a background at `back` that loads once the slide
/// is shown, and an image at `add` (`N`: the slide's number) that its script
/// adds then, in the slide with `active`. The image has its own size, 40 px,
/// and is asked for after `before` other files the slide does not show.
fn slow_deck(dir: &Path, back: &str, add: &str, before: usize) -> RenderTarget {
    let slides: String = (0..3)
        .map(|i| {
            format!(
                r#"<section class="slide{}"><div style="background-image:url({})"></div><img></section>"#,
                if i == 0 { " active" } else { "" },
                back.replace('N', &i.to_string())
            )
        })
        .collect();
    page(
        dir,
        &format!(
            r#"<!doctype html>{STYLE}<style>
.slide img{{width:auto;height:auto}} .slide{{display:none;position:relative;width:1280px;height:720px;background:#fff}} .slide.active{{display:block}}
</style>{slides}<script>
document.querySelectorAll('.slide').forEach((s, i) => {{
  const show = () => {{
    const img = s.querySelector('img');
    if (!s.classList.contains('active') || img.src) return;
    for (let k = 0; k < {before}; k++) new Image().src = `img/slow-other-${{i}}-${{k}}.png`;
    img.src = '{add}'.replace('N', i);
  }};
  new MutationObserver(show).observe(s, {{ attributes: true }});
  show();
}});
</script>"#
        ),
    )
    .0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slide_is_captured_once_its_slow_files_are_there() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let target = slow_deck(dir.path(), "img/slow-back-N.png", "img/slow-add-N.png", 0);
    let slides = renderer
        .render_slides(&target, DeckMode::Deck)
        .await
        .unwrap();
    let shown: Vec<usize> = slides.images.iter().map(|png| count(png, TEA)).collect();
    assert_eq!(shown, [11_600; 3], "the background and the image of each");
    renderer.close_browsers().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_editable_slide_is_measured_once_its_slow_files_are_there() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    // The layout gets a picture's bytes apart from the page's own load:
    // what it needs the page to have is the image's size.
    let target = slow_deck(dir.path(), "img/back-N.png", "img/slow-add-N.png", 2);
    let layouts = renderer.extract_layouts(&target).await.unwrap();
    let pictures: Vec<usize> = layouts
        .iter()
        .map(|slide| {
            let tea = |src: &str| {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(src.split_once(',').unwrap().1)
                    .unwrap();
                count(&bytes, TEA) > 0
            };
            slide
                .elements
                .iter()
                .filter(|e| matches!(e, Element::Image { src, .. } if tea(src)))
                .count()
        })
        .collect();
    assert_eq!(pictures, [2; 3], "the background and the image of each");
    renderer.close_browsers().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deck_is_printed_once_its_slow_files_are_there() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let target = slow_deck(dir.path(), "img/slower-back-N.png", "img/add-N.png", 0);
    let pdf = renderer.print_pdf(&target, DeckMode::Deck).await.unwrap();
    let pdf = Pdf::new(pdf).unwrap();
    let shown: Vec<bool> = pdf
        .pages()
        .iter()
        .map(|page| {
            let map = hayro::render(
                page,
                &RenderCache::new(),
                &InterpreterSettings::default(),
                &RenderSettings::default(),
                &PixmapSettings {
                    x_scale: 1.0,
                    y_scale: 1.0,
                    bg_color: WHITE,
                },
            );
            let pixels = map.data_as_u8_slice().as_chunks::<4>().0;
            let tea = |p: &&[u8; 4]| p.iter().zip(TEA).all(|(a, b)| a.abs_diff(b) <= 8);
            // The background alone is 75 points a side.
            pixels.iter().filter(tea).count() > 5_000
        })
        .collect();
    assert_eq!(shown, [true; 3]);
    renderer.close_browsers().await;
}

/// A film `seconds` long at 10 fps with an element `pic`; `script` may set
/// `seek`, called with each frame's number.
fn film(dir: &Path, seconds: u32, script: &str) -> (RenderTarget, FrameOptions) {
    let (mut target, _) = page(
        dir,
        &format!(
            r#"<!doctype html>{STYLE}<div data-composition-id="main" data-width="320" data-height="180" data-duration="{seconds}" id="pic"></div>
<script>
let seek = () => {{}};
{script}
window.__timelines = {{ main: {{ duration: () => {seconds}, pause() {{}}, seek: (t) => seek(Math.round(t * 10)) }} }};
</script>"#
        ),
    );
    (target.width, target.height) = (320, 180);
    let options = FrameOptions {
        fps: 10,
        duration_ms: u64::from(seconds) * 1000,
        require_timeline: true,
    };
    (target, options)
}

/// A page that asks for its picture under a new query in every frame it
/// draws: there is always one more to wait for. The PNG once took 21 s, a
/// film of 90 frames 189 s (review of #669); without files, 1 s and 4 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_never_stops_asking_exports_in_time() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let again = "let k = 0; const img = pic.appendChild(new Image());
(function ask() { img.src = 'tea.png?t=' + k++; requestAnimationFrame(ask); })();";
    let (target, options) = film(dir.path(), 9, again);
    // The browser's start is not what is timed.
    let blank = common::write(dir.path(), "blank.html", "<!doctype html>");
    renderer
        .capture_page(&blank, CaptureOptions::default())
        .await
        .unwrap();

    let started = Instant::now();
    renderer
        .capture_page(&target, CaptureOptions::default())
        .await
        .unwrap();
    let png = started.elapsed();
    let started = Instant::now();
    renderer
        .render_frames(&target, options, &dir.path().join("frames"))
        .await
        .unwrap();
    let film = started.elapsed();
    assert!(png < Duration::from_secs(8), "PNG: {png:?}");
    assert!(film < Duration::from_secs(80), "film: {film:?}");
    renderer.close_browsers().await;
}

/// Every frame asks for another file, 400 ms in the reading: the export
/// waits for them until its budget is spent, all frames together, then
/// captures what is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_export_waits_for_files_within_one_budget() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, options) = film(
        dir.path(),
        1,
        "seek = (n) => { pic.style.backgroundImage = `url(img/slow-${n}.png)`; };",
    );
    let shown = async |renderer: &od_render_cdp::CdpRenderer, out: &str| {
        let out = dir.path().join(out);
        renderer
            .render_frames(&target, options, &out)
            .await
            .unwrap();
        (0..10)
            .map(|i| count(&std::fs::read(out.join(frame_file_name(i))).unwrap(), TEA) == 10_000)
            .collect::<Vec<bool>>()
    };
    let one_tab = renderer.clone().with_frame_tabs(1);
    assert_eq!(shown(&one_tab, "all").await, [true; 10]);
    let short = one_tab.with_files_budget(Duration::from_millis(1_500));
    let some = shown(&short, "some").await;
    assert!(some[0] && !some[9], "{some:?}");
    renderer.close_browsers().await;
}
