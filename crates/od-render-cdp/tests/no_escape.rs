//! A rendered page loads nothing but itself: no other `file://` URL (a
//! local file must not end up in an exported PNG/PDF/MP4) and no network,
//! IP literals and `localhost` included. MP4 frames are checked in every
//! tab they are captured in.
//!
//! Needs Chrome (see `chrome.rs`); `OD_SKIP_CHROME_TESTS=1` skips it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use od_export::image::decode_rgb;
use od_export::renderer::frame_file_name;
use od_export::{CaptureOptions, DeckMode, FrameOptions, RenderTarget, Renderer};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn center(png: &[u8]) -> [u8; 3] {
    let rgb = decode_rgb(png).unwrap();
    let i = ((rgb.height as usize / 2) * rgb.width as usize + rgb.width as usize / 2) * 3;
    [rgb.pixels[i], rgb.pixels[i + 1], rgb.pixels[i + 2]]
}

/// The local file's colour. Blocked, its frame shows Chrome's grey error
/// page instead.
fn is_red(px: [u8; 3]) -> bool {
    px[0] > 200 && px[1] < 60 && px[2] < 60
}

/// A file outside the export, in `dir`: solid red if it ever shows. Its
/// `file://` URL.
fn red_local_file(dir: &Path) -> String {
    let local = dir.join("local.html");
    std::fs::write(
        &local,
        "<body style='margin:0;background:rgb(255,0,0)'></body>",
    )
    .unwrap();
    format!("file://{}", local.canonicalize().unwrap().display())
}

/// A loopback listener: its port, and how many connections it got. Pages
/// ask it both by IP literal and as `localhost`. The launch switch
/// `host-resolver-rules` (`MAP * ~NOTFOUND , EXCLUDE localhost`) already
/// stops `127.0.0.1` in Chrome 158 (probed), and the proxy with no address
/// stops `localhost` too.
fn counting_listener() -> (u16, Arc<AtomicUsize>) {
    counting_listener_at("127.0.0.1:0")
}

fn counting_listener_at(address: &str) -> (u16, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind(address).unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    {
        let hits = Arc::clone(&hits);
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                hits.fetch_add(1, Ordering::SeqCst);
                drop(conn); // answer nothing, close at once
            }
        });
    }
    (port, hits)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn page_cannot_frame_local_files_or_reach_ip_literals() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let outside = tempfile::tempdir().unwrap();
    let local_url = red_local_file(outside.path());
    let (port, hits) = counting_listener();

    let dir = tempfile::tempdir().unwrap();
    let page = dir.path().join("page.html");
    std::fs::write(
        &page,
        format!(
            "<!doctype html><body style='margin:0;background:rgb(0,0,255)'>\
<iframe src='{local_url}' style='border:0;width:100vw;height:100vh'></iframe>\
<img src='http://127.0.0.1:{port}/ping.png'>\
<img src='http://localhost:{port}/ping.png'></body>"
        ),
    )
    .unwrap();
    let png = renderer
        .capture_page(&RenderTarget::new(page), CaptureOptions::default())
        .await
        .unwrap()
        .bytes;
    let px = center(&png);
    assert!(!is_red(px), "the local file was rendered: {px:?}");

    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "the page reached 127.0.0.1:{port}"
    );
}

/// MP4 frames come from extra tabs too (`Session::open_tab`, invariant 15),
/// each holding the first tab's request gate. A 2 s film (60 frames) that
/// frames a local red file and asks the listener, captured in 2 and in 4
/// tabs: no frame shows red, the listener gets nothing. Without the gate in
/// `open_tab`, frames 30–59 (the second tab's) show red and `localhost` is
/// reached.
///
/// The listener is asked by `fetch`, not `<img>`: with a blocked `<img>`
/// beside the blocked frame, a tab drew no more animation frames now and
/// then under `run-all-compositor-stages-before-draw` (MP4's
/// `DRAW_SWITCHES`), and the film failed after 60 s (review of #511: 5 of
/// 15 runs; none with `fetch`, none without the switch).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mp4_tabs_cannot_frame_local_files_or_reach_ip_literals() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let outside = tempfile::tempdir().unwrap();
    let local_url = red_local_file(outside.path());
    let (port, hits) = counting_listener();

    let dir = tempfile::tempdir().unwrap();
    let page = dir.path().join("index.html");
    std::fs::write(
        &page,
        format!(
            r#"<!doctype html><body style="margin:0;background:rgb(0,0,255)">
<div data-composition-id="main" data-width="320" data-height="180" data-duration="2">
<iframe src="{local_url}" style="position:fixed;inset:0;border:0;width:100vw;height:100vh"></iframe></div>
<script>
for (const host of ["127.0.0.1", "localhost"]) fetch(`http://${{host}}:{port}/ping`).catch(() => {{}});
window.__timelines = {{ main: {{ duration: () => 2, pause() {{}}, seek(t) {{}} }} }};
</script></body>"#
        ),
    )
    .unwrap();
    let mut target = RenderTarget::new(page);
    target.width = 320;
    target.height = 180;
    let options = FrameOptions {
        fps: 30,
        duration_ms: 2000,
        require_timeline: true,
    };
    for tabs in [2, 4] {
        let frames_dir = dir.path().join(format!("frames-{tabs}"));
        let frames = renderer
            .clone()
            .with_frame_tabs(tabs)
            .render_frames(&target, options, &frames_dir)
            .await
            .unwrap();
        assert_eq!(frames.count, 60);
        let red: Vec<u32> = (0..frames.count)
            .filter(|&i| {
                let png = std::fs::read(frames_dir.join(frame_file_name(i))).unwrap();
                is_red(center(&png))
            })
            .collect();
        assert!(
            red.is_empty(),
            "{tabs} tabs: the local file was rendered in frames {red:?}"
        );
    }

    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "a tab reached 127.0.0.1:{port}"
    );
}

/// A deck's slides and layouts come from extra tabs too (#524), each with
/// the first tab's request gate. Eight slides, each framing a local red
/// file, and a script asking the listener, captured in four tabs: no slide
/// shows red, the listener gets nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deck_tabs_cannot_frame_local_files_or_reach_ip_literals() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let outside = tempfile::tempdir().unwrap();
    let local_url = red_local_file(outside.path());
    let (port, hits) = counting_listener();

    let dir = tempfile::tempdir().unwrap();
    let slides: String = (1..=8)
        .map(|n| {
            format!(r#"<section class="slide"><iframe src="{local_url}?{n}"></iframe></section>"#)
        })
        .collect();
    let page = dir.path().join("index.html");
    std::fs::write(
        &page,
        format!(
            r#"<!doctype html><head><style>
body{{margin:0}} .slide{{width:640px;height:360px;background:rgb(0,0,255)}}
iframe{{border:0;width:100%;height:100%}}
</style></head><body>{slides}
<script>
for (const host of ["127.0.0.1", "localhost"]) fetch(`http://${{host}}:{port}/ping`).catch(() => {{}});
</script></body>"#
        ),
    )
    .unwrap();
    let target = RenderTarget::new(page);
    let four = renderer.clone().with_frame_tabs(4);
    let slides = four.render_slides(&target, DeckMode::Deck).await.unwrap();
    assert_eq!(slides.images.len(), 8);
    let red: Vec<usize> = (0..slides.images.len())
        .filter(|&i| is_red(center(&slides.images[i])))
        .collect();
    assert!(
        red.is_empty(),
        "the local file was rendered in slides {red:?}"
    );
    assert_eq!(four.extract_layouts(&target).await.unwrap().len(), 8);

    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "a tab reached 127.0.0.1:{port}"
    );
}

/// The accessibility check (`Renderer::evaluate_slides`, #527) opens the
/// page on its own path: it holds the same request gate. A deck whose
/// slides ask the listener by `fetch` and frame a local file: nothing
/// reaches the listener, and the frame shows no local file to the script.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_accessibility_check_cannot_frame_local_files_or_reach_ip_literals() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let outside = tempfile::tempdir().unwrap();
    let local_url = red_local_file(outside.path());
    let (port, hits) = counting_listener();

    let dir = tempfile::tempdir().unwrap();
    let page = dir.path().join("deck.html");
    std::fs::write(
        &page,
        format!(
            r#"<!doctype html><html lang="en"><head><style>
.slide{{display:none;width:1280px;height:720px}}.slide.active{{display:block}}
</style></head><body>
<section class="slide active"><iframe src="{local_url}" title="local"></iframe></section>
<section class="slide"><img alt="" src="http://localhost:{port}/ping.png"></section>
<script>
for (const h of ['127.0.0.1', 'localhost'])
  fetch('http://' + h + ':{port}/ping').catch(() => {{}});
</script></body></html>"#
        ),
    )
    .unwrap();
    // Whether the frame shows the red file, as the script sees it.
    let js = "(() => { const f = document.querySelector('iframe'); \
let red = false; try { red = !!(f && f.contentDocument && \
getComputedStyle(f.contentDocument.body).backgroundColor === 'rgb(255, 0, 0)'); } \
catch (e) {} return { red }; })()";
    let pages = renderer
        .evaluate_slides(&RenderTarget::new(page), js)
        .await
        .unwrap();
    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(pages.iter().all(|p| p["red"] == false), "{pages:?}");

    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "the page reached 127.0.0.1:{port}"
    );
    renderer.close_browsers().await;
}

/// The ways out the request gate does not see (review of #669): a WebSocket
/// to `localhost`, WebRTC over UDP (STUN) and TCP (TURN) to this machine and
/// to its address on the network, and what a sandboxed frame, a process of
/// its own without the gate, asks for. Nothing arrives at any listener. The
/// page's policy refuses the WebSocket before the browser's switches would.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_has_no_way_out_past_the_gate() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    // The address other machines reach this one at, if it has one: a route
    // is looked up, nothing is sent.
    let route = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let own = match route.connect("192.0.2.1:9") {
        Ok(()) => route.local_addr().unwrap().ip().to_string(),
        Err(_) => "127.0.0.1".to_owned(),
    };
    let udp = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    udp.set_nonblocking(true).unwrap();
    let stun = udp.local_addr().unwrap().port();
    let (tcp, turns) = counting_listener_at("0.0.0.0:0");
    let (web, asks) = counting_listener();

    let out = format!(
        r#"
const servers = ['127.0.0.1', 'localhost', '{own}'].flatMap((h) => [
  {{ urls: `stun:${{h}}:{stun}` }},
  {{ urls: `turn:${{h}}:{tcp}?transport=tcp`, username: 'u', credential: 'p' }},
]);
const pc = new RTCPeerConnection({{ iceServers: servers }});
pc.createDataChannel('x');
pc.createOffer().then((o) => pc.setLocalDescription(o));
new WebSocket('ws://localhost:{web}/out');
new Image().src = 'http://localhost:{web}/out.png';
"#
    );
    let dir = tempfile::tempdir().unwrap();
    let frame = format!("<script>{out}</script>").replace('"', "&quot;");
    let target = common::write(
        dir.path(),
        "index.html",
        &format!(
            r#"<!doctype html><section class="slide">x<iframe sandbox="allow-scripts" srcdoc="{frame}"></iframe></section>
<script>
window.refused = [];
addEventListener('securitypolicyviolation', (e) => refused.push(e.effectiveDirective));
{out}
</script>"#
        ),
    );
    let refused = renderer
        .evaluate_slides(
            &target,
            "new Promise((done) => setTimeout(() => done(window.refused), 1500))",
        )
        .await
        .unwrap();
    assert_eq!(refused, [serde_json::json!(["connect-src"])]);
    let packet = udp.recv_from(&mut [0; 64]);
    assert!(packet.is_err(), "WebRTC sent UDP: {packet:?}");
    assert_eq!(turns.load(Ordering::SeqCst), 0, "WebRTC connected over TCP");
    assert_eq!(asks.load(Ordering::SeqCst), 0, "the page reached localhost");
    renderer.close_browsers().await;
}
