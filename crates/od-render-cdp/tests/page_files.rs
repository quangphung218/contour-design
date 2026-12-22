//! The project files a page loads while it renders (`RenderTarget::files`,
//! #661), through the request gate (`src/gate.rs`). What a project may give
//! is od-server's to say (`tests/export_chrome.rs` there); here is what the
//! gate does with it.
//!
//! Needs Chrome (see `chrome.rs`); `OD_SKIP_CHROME_TESTS=1` skips it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use od_export::image::{decode_rgb, solid_png};
use od_export::renderer::frame_file_name;
use od_export::{
    AssetMeta, AssetSource, CaptureOptions, FrameOptions, PageFiles, RenderTarget, Renderer,
};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TEA: [u8; 3] = [20, 160, 60];
const RED: [u8; 3] = [255, 0, 0];

/// Gives every path a file and records what it was asked. A path with
/// `slow` in it takes a while.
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
            std::thread::sleep(Duration::from_millis(400));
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
