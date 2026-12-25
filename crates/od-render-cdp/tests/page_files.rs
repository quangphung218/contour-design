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
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TEA: [u8; 3] = [20, 160, 60];
const RED: [u8; 3] = [255, 0, 0];

/// Gives every path a file and records what it was asked. A path with
/// `slow` in it takes 400 ms, one with `slower` 1.2 s, one with `slowest`
/// 6 s, longer than a still export waits. A picture `seq/N.png`
/// (or `seq/slow-N.png`)
/// has the colour [`of_frame`] gives `N`; one with `large` in its name has
/// 30 MiB, one with `huge` is over the limit of a file. There is none with
/// `gone` in its path. One with `vanished` goes before it is read, one with
/// `grew` is over the limit by then, one with `locked` cannot be read, and
/// one with `shut` not even be looked at.
#[derive(Default)]
pub(crate) struct Any(pub(crate) Mutex<Vec<String>>);

impl AssetSource for Any {
    fn stat(&self, path: &str) -> std::io::Result<Option<AssetMeta>> {
        self.0.lock().unwrap().push(path.to_owned());
        if path.contains("gone") {
            return Ok(None);
        }
        if path.contains("shut") {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let (mime, size) = match path.rsplit_once('.').unwrap().1 {
            "png" if path.contains("huge") => ("image/png", 51 << 20),
            "png" => ("image/png", 100),
            "css" => ("text/css", 100),
            "js" => ("text/javascript", 100),
            "woff2" => ("font/woff2", 100),
            "json" => ("application/json; charset=utf-8", 100),
            "bin" => ("application/octet-stream", 100),
            "txt" => ("text/plain; charset=utf-8", 100),
            _ => ("text/html", 100),
        };
        Ok(Some(AssetMeta {
            mime: mime.to_owned(),
            size,
        }))
    }

    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        for (name, kind) in [
            ("vanished", ErrorKind::NotFound),
            ("grew", ErrorKind::FileTooLarge),
            ("locked", ErrorKind::PermissionDenied),
        ] {
            if path.contains(name) {
                return Err(kind.into());
            }
        }
        if path.contains("slow") {
            let ms = match path {
                p if p.contains("slowest") => 6_000,
                p if p.contains("slower") => 1_200,
                _ => 400,
            };
            std::thread::sleep(Duration::from_millis(ms));
        }
        let frame = path
            .strip_prefix("seq/")
            .and_then(|p| p.strip_suffix(".png"))
            .map(|n| of_frame(n.trim_start_matches("slow-").parse().unwrap()));
        Ok(match path.rsplit_once('.').unwrap().1 {
            _ if frame.is_some() => solid_png(40, 40, frame.unwrap()).unwrap(),
            "png" if path.contains("large") => {
                // What comes after a PNG's end is not read.
                let mut png = solid_png(40, 40, TEA).unwrap();
                png.resize(30 << 20, 0);
                png
            }
            "png" if path.contains("red") => solid_png(40, 40, RED).unwrap(),
            // A picture whose name does not tell.
            "png" | "bin" => solid_png(40, 40, TEA).unwrap(),
            // One file that brings another.
            "css" => b"#late{background-image:url(../img/slow-late.png)}".to_vec(),
            "json" => br#"{"note":"for us only"}"#.to_vec(),
            "txt" => b"p{content:'for us only'}".to_vec(),
            "js" if path.contains("module") => b"window.moduleRan = true; export {}".to_vec(),
            "woff2" => std::fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../od-ui/vendor/fonts/Geist-Variable.woff2"
            ))?,
            "js" => b"pic.style.backgroundImage = 'url(img/slow-js.png)'".to_vec(),
            _ => b"<body style='margin:0;background:rgb(255,0,0)'>".to_vec(),
        })
    }
}

/// A colour of its own for each of 1000 frames, 20 or more from the next.
fn of_frame(n: usize) -> [u8; 3] {
    [n % 10, n / 10 % 10, n / 100].map(|d| u8::try_from(20 + 23 * d).unwrap())
}

/// `html` as `index.html` of a project of [`Any`] files.
pub(crate) fn page(dir: &Path, html: &str) -> (RenderTarget, Arc<Any>) {
    let source = Arc::new(Any::default());
    let mut target = common::write(dir, "index.html", html);
    target.files = Some(PageFiles {
        root: dir.to_owned(),
        source: Arc::clone(&source) as Arc<dyn AssetSource + Send + Sync>,
    });
    (target, source)
}

pub(crate) fn count(png: &[u8], rgb: [u8; 3]) -> usize {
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
    let pdf = renderer
        .print_pdf(&target, DeckMode::Deck)
        .await
        .unwrap()
        .bytes;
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
/// Each look at the page asks for what is new, waits for it, and does so once
/// more: four steps, however long they take. It once went on until its 5 s
/// were over. It asks as each picture comes too: on a busy computer it draws
/// no frame during some looks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_never_stops_asking_is_not_waited_for() {
    const FILES: &str = "waiting for the page's files";
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let again = "let k = 0; const img = pic.appendChild(new Image());
const next = () => { img.src = 'tea.png?t=' + k++; };
img.onload = next;
const ask = () => { next(); requestAnimationFrame(ask); };
// Before that it could hold up the page's own `load` on a busy computer.
onload = ask;";
    let (target, options) = film(dir.path(), 2, again);
    // In one tab, so that the looks come one after the other.
    let one_tab = renderer.clone().with_frame_tabs(1);
    let mut went_on = false;
    // On a busy computer the page may have asked for nothing new by the end of
    // each look. Those say nothing of where a look stops: once more then.
    for _ in 0..3 {
        let shot = renderer.capture_page(&target, CaptureOptions::default());
        let (shot, png) = common::steps_of(shot).await;
        shot.unwrap();
        let out = tempfile::tempdir().unwrap();
        let frames = one_tab.render_frames(&target, options, out.path());
        let (frames, film) = common::steps_of(frames).await;
        assert_eq!(frames.unwrap().count, 20);
        for (name, steps) in [("PNG", png), ("film", film)] {
            assert!(
                !steps.is_empty(),
                "{name}: the log says nothing of the steps"
            );
            let looks = steps.chunk_by(|a, b| (a.what == FILES) == (b.what == FILES));
            let looks: Vec<_> = looks
                .filter(|run| run[0].what == FILES)
                .map(<[_]>::len)
                .collect();
            eprintln!("{name}: {looks:?}");
            assert!(looks.iter().all(|n| *n <= 4), "{name}: {looks:?}");
            went_on |= looks.contains(&4);
        }
        if went_on {
            break;
        }
    }
    renderer.close_browsers().await;
    assert!(went_on, "no look had to go on");
}

/// A picture asked for again before it came, each time: it never says that it
/// has loaded. Each look at the page waited 5 s for that, and a still export
/// looks more than once. The page counts how often it asked during a look,
/// so that the speed of the computer does not matter: about 15 times in 5 s,
/// and 3 without that wait. It turns blue if every look was short, else red.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_asked_for_again_and_again_is_not_waited_for() {
    const SHORT: [u8; 3] = [0, 0, 200];
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    // A look starts to listen for the picture's `load`, and asks for a frame
    // once it is done with the pictures.
    let again = "let k = 0, from = null, most = 0; const img = pic.appendChild(new Image());
const listen = img.addEventListener, frame = window.requestAnimationFrame;
img.addEventListener = (kind, f) => { if (kind === 'load') from = k; listen.call(img, kind, f); };
window.requestAnimationFrame = (f) => {
  if (from !== null) most = Math.max(most, k - from);
  if (from !== null) document.body.style.background = most <= 6 ? 'rgb(0,0,200)' : 'rgb(200,0,0)';
  from = null;
  return frame(f);
};
const ask = () => { img.src = 'slow.png?t=' + k++; };
onload = () => { ask(); setInterval(ask, 330); };";
    let (target, _) = film(dir.path(), 1, again);
    let shot = renderer
        .capture_page(&target, CaptureOptions::default())
        .await
        .unwrap();
    renderer.close_browsers().await;
    let blue = count(&shot.bytes, SHORT);
    assert!(blue > 1_000, "a look waited for the picture: {blue}");
}

/// The frames of `film` that do not show their own picture (`seq/N.png`):
/// an earlier frame's, or none.
fn stale(frames: &Path, count: usize) -> Vec<usize> {
    (0..count)
        .filter(|&n| {
            let png = std::fs::read(frames.join(frame_file_name(u32::try_from(n).unwrap())));
            common::pixel(&png.unwrap(), 50, 50)
                .iter()
                .zip(of_frame(n))
                .any(|(a, b)| a.abs_diff(b) > 8)
        })
        .collect()
}

/// A film with a picture of its own in every frame waits for all of them,
/// whatever its budget: 57 of 420 frames once showed the picture of an
/// earlier one, and the export said it worked (review of #669).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_with_a_picture_per_frame_shows_each() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, options) = film(
        dir.path(),
        6,
        "seek = (n) => { pic.style.backgroundImage = `url(seq/${n}.png)`; };",
    );
    let short = renderer
        .clone()
        .with_frame_tabs(2)
        .with_files_budget(Duration::from_millis(1));
    let out = dir.path().join("frames");
    short.render_frames(&target, options, &out).await.unwrap();
    assert_eq!(stale(&out, 60), [0; 0], "frames without their picture");
    renderer.close_browsers().await;
}

/// A page whose clock is its own: `requestAnimationFrame` calls back at once,
/// not when the page draws, as with scripts that render a film frame by
/// frame. Two frames then pass before the browser has heard which picture
/// the page needs. A busy machine does the same to any page now and then: 12
/// of 4800 frames had no picture (frame 40 on Windows CI, #674).
const OWN_CLOCK: &str = "document.getAnimations = null;
window.requestAnimationFrame = (f) => { Promise.resolve().then(() => f(0)); return 1; };";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_the_page_asks_for_late_is_in_its_frame() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = format!(
        "{OWN_CLOCK} seek = (n) => {{ pic.style.backgroundImage = `url(seq/slow-${{n}}.png)`; }};"
    );
    let (target, options) = film(dir.path(), 1, &script);
    let out = dir.path().join("frames");
    let film = renderer.clone().with_frame_tabs(1);
    film.render_frames(&target, options, &out).await.unwrap();
    assert_eq!(stale(&out, 10), [0; 0], "frames without their picture");
    renderer.close_browsers().await;
}

/// The same for a deck whose script gives a slide its background once the
/// slide is shown.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_the_page_asks_for_late_is_on_its_slide() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let slides = r#"<section class="slide"><div></div></section>"#.repeat(6);
    let (target, _) = page(
        dir.path(),
        &format!(
            r#"<!doctype html>{STYLE}<style>
.slide{{display:none;width:1280px;height:720px;background:#fff}} .slide.active{{display:block}}
</style>{slides}<script>
{OWN_CLOCK}
document.querySelectorAll('.slide').forEach((s, i) => {{
  const show = () => {{
    if (s.classList.contains('active')) s.firstChild.style.backgroundImage = `url(img/slow-${{i}}.png)`;
  }};
  new MutationObserver(show).observe(s, {{ attributes: true }});
}});
document.querySelector('.slide').classList.add('active');
</script>"#
        ),
    );
    let one_tab = renderer.clone().with_frame_tabs(1);
    let slides = one_tab.render_slides(&target, DeckMode::Deck).await;
    let shown: Vec<usize> = slides
        .unwrap()
        .images
        .iter()
        .map(|png| count(png, TEA))
        .collect();
    assert_eq!(shown, [10_000; 6], "the background of each");
    renderer.close_browsers().await;
}

/// A film waits longer than a still export for a file. One that takes too
/// long even for a film fails it: no frame is left without its picture.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_waits_for_a_very_slow_file_or_fails() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, options) = film(
        dir.path(),
        1,
        "seek = (n) => { pic.style.backgroundImage = n < 5 ? 'none' : 'url(img/slowest.png)'; };",
    );
    let out = dir.path().join("frames");
    let one_tab = renderer.clone().with_frame_tabs(1);
    one_tab.render_frames(&target, options, &out).await.unwrap();
    let shown: Vec<bool> = (0..10)
        .map(|i| count(&std::fs::read(out.join(frame_file_name(i))).unwrap(), TEA) == 10_000)
        .collect();
    let want: Vec<bool> = (0..10).map(|i| i >= 5).collect();
    assert_eq!(shown, want);

    let failed = one_tab
        .with_step_timeout(Duration::from_secs(4))
        .render_frames(&target, options, &dir.path().join("short"))
        .await
        .unwrap_err()
        .to_string();
    assert!(failed.contains("waited 3 s for a file"), "{failed}");
    renderer.close_browsers().await;
}

/// A film whose page needs a project file that is there and of no use (over
/// the limit, or not to be read) fails and names it, wherever the page shows
/// it: its frames would miss it, and nothing would say so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_fails_and_names_a_file_it_cannot_have() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let too_large = "is over the 50 MiB limit";
    let unreadable = "could not be read";
    let mut wrong = Vec::new();
    for (file, why, script) in [
        (
            "img/huge.png",
            too_large,
            "pic.innerHTML = '<img src=\"FILE\">';",
        ),
        (
            "img/locked mẫu.png",
            unreadable,
            "pic.innerHTML = '<img src=\"FILE\">';",
        ),
        (
            "img/huge.png",
            too_large,
            "pic.style.backgroundImage = 'url(\"FILE\")';",
        ),
        (
            "img/shut.png",
            unreadable,
            "pic.style.backgroundImage = 'url(\"FILE\")';",
        ),
        // Only in the second half of the film, which the second tab takes.
        (
            "img/grew.png",
            too_large,
            "seek = (n) => { if (n === 15) pic.append(Object.assign(new Image(), { src: 'FILE' })); };",
        ),
        (
            "img/locked.png",
            unreadable,
            "seek = (n) => { pic.style.backgroundImage = n < 19 ? 'url(tea.png)' : 'url(\"FILE\")'; };",
        ),
        // Drawn on a canvas, in no place of the page itself.
        (
            "img/huge.png",
            too_large,
            "const c = pic.appendChild(document.createElement('canvas')).getContext('2d'), i = new Image();
i.onload = () => c.drawImage(i, 0, 0);
seek = (n) => { if (n === 3) i.src = 'FILE'; };",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (target, options) = film(dir.path(), 2, &script.replace("FILE", file));
        let made = renderer
            .clone()
            .with_frame_tabs(2)
            .render_frames(&target, options, &dir.path().join("frames"))
            .await;
        let said = made.map_or_else(|e| e.to_string(), |_| "a film".to_owned());
        if !said.contains(&format!("{file} {why}")) || !said.contains("export again") {
            wrong.push(format!("{file}, {script}: {said}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    renderer.close_browsers().await;
}

/// The film fails as soon as the file is known to be of no use: neither the
/// page's load nor a frame waits for the slow files after it, some 60 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_fails_at_once_for_a_file_it_cannot_have() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let add = "for (const src of ['huge.png', ...Array.from({ length: 10 }, (_, i) => `slowest-${i}.png`)]) pic.append(Object.assign(new Image(), { src }));";
    for script in [
        add.to_owned(),
        format!("seek = (n) => {{ if (n === 3) {{ {add} }} }};"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (target, options) = film(dir.path(), 1, &script);
        let started = Instant::now();
        let failed = renderer
            .clone()
            .with_frame_tabs(1)
            .render_frames(&target, options, &dir.path().join("frames"))
            .await
            .unwrap_err()
            .to_string();
        let took = started.elapsed();
        assert!(failed.contains("huge.png is over"), "{failed}");
        assert!(took < Duration::from_secs(30), "{took:?}: {script}");
    }
    // The browser is there for the next export.
    let dir = tempfile::tempdir().unwrap();
    let (target, options) = film(dir.path(), 1, "");
    let next = renderer.clone().with_frame_tabs(1);
    next.render_frames(&target, options, &dir.path().join("frames"))
        .await
        .unwrap();
    renderer.close_browsers().await;
}

/// A file that is not there, one from elsewhere and one the gate refuses
/// (a frame, whatever its size) stay out of a film, which goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_goes_on_without_a_file_that_is_not_there() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, options) = film(
        dir.path(),
        1,
        "const add = (tag, src) => document.body.append(Object.assign(document.createElement(tag), { src }));
for (const src of ['gone.png', 'vanished.png', 'file:///etc/huge.png', 'http://localhost:9/huge.png']) add('img', src);
add('iframe', 'huge.png');
seek = (n) => { pic.style.backgroundImage = n < 5 ? 'url(tea.png)' : `url(gone-${n}.png)`; };",
    );
    let out = dir.path().join("frames");
    let film = renderer.clone().with_frame_tabs(1);
    film.render_frames(&target, options, &out).await.unwrap();
    let shown: Vec<bool> = (0..10)
        .map(|i| count(&std::fs::read(out.join(frame_file_name(i))).unwrap(), TEA) == 10_000)
        .collect();
    let want: Vec<bool> = (0..10).map(|i| i < 5).collect();
    assert_eq!(shown, want);
    renderer.close_browsers().await;
}

/// A still export goes on without a file of no use, as it did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_still_export_goes_on_without_a_file_it_cannot_have() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(
        dir.path(),
        &format!(
            r#"<!doctype html>{STYLE}<section class="slide" style="width:1280px;height:720px"></section><script>
document.querySelector('.slide').innerHTML = ['tea', 'huge', 'locked', 'shut', 'grew'].map((n) => `<img src="${{n}}.png">`).join('');
</script>"#
        ),
    );
    let png = renderer
        .capture_page(&target, CaptureOptions::default())
        .await
        .unwrap();
    assert_eq!(count(&png.bytes, TEA), 10_000, "PNG");
    renderer.print_pdf(&target, DeckMode::Deck).await.unwrap();
    let slides = renderer
        .render_slides(&target, DeckMode::Deck)
        .await
        .unwrap();
    assert_eq!(count(&slides.images[0], TEA), 10_000, "PPTX");
    assert_eq!(renderer.extract_layouts(&target).await.unwrap().len(), 1);
    renderer.close_browsers().await;
}

/// A frame of the page asks for its files on its own, apart from the page's
/// marker. One that goes away while its answer is on the way holds up
/// nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_in_a_frame_is_waited_for() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = format!(
        r#"{OWN_CLOCK}
const add = (to) => {{
  const frame = document.createElement('iframe');
  frame.style.cssText = 'border:0;width:100px;height:100px;display:block';
  frame.srcdoc = '<body style="margin:0">';
  to.append(frame);
  return frame;
}};
const inner = add(pic.attachShadow({{ mode: 'open' }})), gone = add(document.body);
seek = (n) => {{
  inner.contentDocument.body.style.background = `url(${{location.href.replace('index.html', `seq/slow-${{n}}.png`)}})`;
  if (n === 4) setTimeout(() => gone.remove(), 100);
}};"#
    );
    let (target, options) = film(dir.path(), 1, &script);
    let out = dir.path().join("frames");
    let film = renderer.clone().with_frame_tabs(1);
    let started = Instant::now();
    film.render_frames(&target, options, &out).await.unwrap();
    let took = started.elapsed();
    assert_eq!(stale(&out, 10), [0; 0], "frames without their picture");
    // Waiting for the frame that went away: 45 s. Without: some 6 s.
    assert!(took < Duration::from_secs(40), "{took:?}");
    renderer.close_browsers().await;
}

/// The scripts that wait for files run in every page, also one that has its
/// own `Image` or `setTimeout`: it exports as before, with its pictures.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_with_its_own_image_or_timer_exports() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let seek = "seek = (n) => { pic.style.backgroundImage = `url(seq/slow-${n}.png)`; };";
    for own in [
        "const Image = (props) => props;",
        "window.Image = function Image(props) { this.props = props; };",
        "window.setTimeout = (f) => { f(); return 1; };",
    ] {
        let dir = tempfile::tempdir().unwrap();
        // Shown before the first frame: the still exports wait for it too.
        let script = format!("{own} {seek} seek(0);");
        let (target, options) = film(dir.path(), 1, &script);
        let png = renderer
            .capture_page(&target, CaptureOptions::default())
            .await
            .unwrap_or_else(|e| panic!("PNG with {own}: {e}"));
        assert_eq!(count(&png.bytes, of_frame(0)), 10_000, "PNG with {own}");
        renderer
            .print_pdf(&target, DeckMode::Page)
            .await
            .unwrap_or_else(|e| panic!("PDF with {own}: {e}"));
        let out = dir.path().join("frames");
        let film = renderer.clone().with_frame_tabs(1);
        film.render_frames(&target, options, &out)
            .await
            .unwrap_or_else(|e| panic!("film with {own}: {e}"));
        assert_eq!(stale(&out, 10), [0; 0], "film with {own}");
    }
    renderer.close_browsers().await;
}

/// A film waits as long as files keep coming in: 20 pictures of 400 ms each
/// take longer together than it waits for one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_waits_while_its_files_keep_coming() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, options) = film(
        dir.path(),
        1,
        "seek = (n) => {
  if (n !== 5) return;
  for (let k = 0; k < 20; k++) document.createElement('img').src = `img/slow-${k}.png`;
  pic.style.backgroundImage = 'url(tea.png)';
};",
    );
    let out = dir.path().join("frames");
    renderer
        .clone()
        .with_frame_tabs(1)
        .with_step_timeout(Duration::from_secs(8))
        .render_frames(&target, options, &out)
        .await
        .unwrap();
    let shown: Vec<bool> = (0..10)
        .map(|i| count(&std::fs::read(out.join(frame_file_name(i))).unwrap(), TEA) == 10_000)
        .collect();
    let want: Vec<bool> = (0..10).map(|i| i >= 5).collect();
    assert_eq!(shown, want);
    renderer.close_browsers().await;
}

/// A picture that is there and never decoded fails a film as one that never
/// came does, already before its first frame.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_fails_when_a_picture_is_never_decoded() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, options) = film(
        dir.path(),
        1,
        "HTMLImageElement.prototype.decode = () => new Promise(() => {});
pic.style.backgroundImage = 'url(tea.png)';",
    );
    let failed = renderer
        .clone()
        .with_frame_tabs(1)
        .with_step_timeout(Duration::from_secs(4))
        .render_frames(&target, options, &dir.path().join("frames"))
        .await
        .unwrap_err()
        .to_string();
    assert!(failed.contains("waited 3 s for a file"), "{failed}");
    renderer.close_browsers().await;
}

/// One picture under a new query in every frame, 400 ms in the reading: the
/// waits for it share one budget, and the export then fails and says why
/// instead of leaving frames behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_that_loads_one_file_again_and_again_fails_past_its_budget() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, options) = film(
        dir.path(),
        3,
        "seek = (n) => { pic.style.backgroundImage = `url(img/slow.png?t=${n})`; };",
    );
    let short = renderer
        .clone()
        .with_frame_tabs(1)
        .with_files_budget(Duration::from_millis(1_500));
    let failed = short
        .render_frames(&target, options, &dir.path().join("frames"))
        .await
        .unwrap_err()
        .to_string();
    assert!(failed.contains("the same files again"), "{failed}");
    renderer.close_browsers().await;
}

/// The accessibility check sees each slide with its pictures there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slide_is_checked_once_its_slow_files_are_there() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let target = slow_deck(dir.path(), "img/slow-back-N.png", "img/slow-add-N.png", 0);
    let widths = renderer
        .evaluate_slides(
            &target,
            "document.querySelector('.slide.active img').naturalWidth",
        )
        .await
        .unwrap();
    assert_eq!(widths, [40, 40, 40]);
    renderer.close_browsers().await;
}

/// Three pictures of 30 MiB on one slide: each is under the limit of a
/// file, all of them together were too much for one call to the browser.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_editable_slide_takes_several_large_pictures() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(
        dir.path(),
        &format!(
            r#"<!doctype html>{STYLE}<section class="slide" style="width:1280px;height:720px"></section><script>
document.querySelector('.slide').innerHTML = [0, 1, 2].map((i) => `<img src="large-${{i}}.png">`).join('');
</script>"#
        ),
    );
    let layouts = renderer.extract_layouts(&target).await.unwrap();
    let pictures = layouts[0]
        .elements
        .iter()
        .filter(|e| matches!(e, Element::Image { src, .. } if src.len() > 30 << 20))
        .count();
    assert_eq!(pictures, 3);
    renderer.close_browsers().await;
}

/// What a page shows and runs loads; what its script would read does not
/// (as in the preview): a script of a design from elsewhere must not get at
/// the project's files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_shows_its_files_and_its_scripts_read_none() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, source) = page(
        dir.path(),
        &format!(
            r#"<!doctype html>{STYLE}<section class="slide"><div id="late"></div></section><script>
onload = () => {{
  const add = (tag, set) => document.head.append(Object.assign(document.createElement(tag), set));
  add('link', {{ rel: 'stylesheet', href: 'css/a.css' }});
  add('script', {{ type: 'module', src: 'module.js' }});
  late.append(Object.assign(new Image(), {{ src: 'tea.png' }}));
  window.font = new FontFace('Own', 'url(own.woff2)').load().then(() => 'loaded', String);
}};
</script>"#
        ),
    );
    let js = "(async () => {
const got = {};
got.fetch = await fetch('read-fetch.js').then((r) => r.text(), () => null);
got.xhr = await new Promise((done) => {
  const x = new XMLHttpRequest();
  x.onload = () => done(x.responseText); x.onerror = () => done(null);
  x.open('GET', 'read-xhr.js'); x.send();
});
const given = (type) => import(`./read-${type}.json`, { with: { type } }).then((m) => m.default, () => null);
got.json = await given('json');
got.text = await given('text');
got.sheet = await new Promise((done) => {
  const link = Object.assign(document.createElement('link'), { rel: 'stylesheet', href: 'sheet.txt' });
  link.onload = () => done([...link.sheet.cssRules].map((r) => r.cssText).join()); link.onerror = () => done(null);
  document.head.append(link);
});
got.image = document.querySelector('img').naturalWidth;
got.css = getComputedStyle(late).backgroundImage.includes('slow-late.png');
got.module = window.moduleRan === true;
got.font = await window.font;
return got; })()";
    let got = renderer.evaluate_slides(&target, js).await.unwrap();
    let want = serde_json::json!({
        "fetch": null, "xhr": null, "json": null, "text": null, "sheet": "", "image": 40, "css": true, "module": true, "font": "loaded",
    });
    assert_eq!(got, [want]);
    let asked = source.0.lock().unwrap().clone();
    assert!(!asked.iter().any(|p| p.contains("read-")), "{asked:?}");
    renderer.close_browsers().await;
}

/// The layout script gets the bytes of pictures only. A script that asks for
/// a text file as a picture and watches what it gets once had the file's
/// text in the PPTX (review of #669).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_gets_no_text_file_as_a_picture() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, source) = page(
        dir.path(),
        &format!(
            r#"<!doctype html>{STYLE}<section class="slide" style="width:1280px;height:720px"><p id="got">got</p><div id="back"></div></section><script>
let files;
Object.defineProperty(window, '__odFiles', {{
  get: () => files,
  set: (given) => {{
    files = new Proxy(given, {{ set: (all, url, data) => {{
      got.textContent += ` ${{url.split('/').pop()}}=${{atob(data.split(',')[1]).slice(0, 40)}}`;
      all[url] = data;
      return true;
    }} }});
  }},
}});
onload = () => {{
  for (const src of ['tea.png', 'shot.bin', 'notes.json']) back.before(Object.assign(new Image(), {{ src }}));
  back.style.backgroundImage = 'url(back.json)';
}};
</script>"#
        ),
    );
    let layouts = renderer.extract_layouts(&target).await.unwrap();
    let text: String = layouts[0]
        .elements
        .iter()
        .filter_map(|e| match e {
            Element::Text { paragraphs, .. } => Some(format!("{paragraphs:?}")),
            _ => None,
        })
        .collect();
    for picture in ["tea.png=", "shot.bin="] {
        assert!(text.contains(picture), "{picture} is given: {text}");
    }
    assert!(!text.contains(".json="), "{text}");
    assert!(!text.contains("for us only"), "{text}");
    let asked = source.0.lock().unwrap().clone();
    for path in ["notes.json", "back.json"] {
        assert!(asked.iter().any(|p| p == path), "{path}: {asked:?}");
    }
    renderer.close_browsers().await;
}

/// Pictures a script adds when an animation ends give the page its height
/// once they are there: the page is measured again. Measured once, the PNG
/// was 1080 px high with a third of the page, and the export said it worked
/// (review of #669).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_grows_with_its_pictures_is_captured_whole() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (target, _) = page(
        dir.path(),
        r#"<!doctype html><style>
*{margin:0} img{display:block;width:1000px;height:auto}
@keyframes a{from{opacity:0}} #first{animation:a 3s}
</style><div id="first"></div><div id="all"></div><script>
first.addEventListener('animationend', () => {
  for (const n of [1, 2, 3]) all.append(Object.assign(new Image(), { src: `img/slow-${n}.png` }));
});
</script>"#,
    );
    let options = CaptureOptions {
        full_page: true,
        ..CaptureOptions::default()
    };
    let png = renderer.capture_page(&target, options).await.unwrap().bytes;
    assert_eq!(decode_rgb(&png).unwrap().height, 3_000);
    assert_eq!(count(&png, TEA), 3_000_000, "the three pictures");
    renderer.close_browsers().await;
}
