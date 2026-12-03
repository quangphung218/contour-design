//! The bundled Motion templates (`content/design-templates/motion-*`, Industry
//! "Motion") rendered to MP4 with real Chrome and ffmpeg, as `media generate
//! --model hyperframes-html` would. Each film must render every frame, move
//! (the poster frame differs from the opening frame) and encode to H.264.
//!
//! Frames captured in several tabs at once must be the frames one tab
//! captures, and one tab failing fails the film (both run by default).
//!
//! Rendering every film to MP4 is hundreds of frames each, so that is opt-in:
//! `cargo test -p od-render-cdp --test it motion_templates:: -- --ignored --nocapture`.
//! `OD_MOTION_TEMPLATES=a,b` picks the films (default: three), and
//! `OD_MOTION_OUT=<dir>` keeps the MP4s and poster frames there.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use od_export::hyperframes::{composition, frame_count};
use od_export::image::decode_rgb;
use od_export::renderer::frame_file_name;
use od_export::{FrameOptions, RenderTarget, Renderer};
use od_render_cdp::ffmpeg::{encode_mp4, find_ffmpeg};
use od_render_cdp::find_chrome;
use std::path::{Path, PathBuf};
use std::time::Instant;

const DEFAULT: &str = "motion-logo-reveal,motion-social-story,motion-example-bike-share-year";

fn templates_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/design-templates")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "renders whole films (minutes); run with --ignored"]
async fn motion_templates_render_to_mp4() {
    let renderer = common::renderer(&find_chrome().expect("Chrome is required"));
    let ffmpeg = find_ffmpeg().expect("ffmpeg is required");
    let ids = std::env::var("OD_MOTION_TEMPLATES").unwrap_or_else(|_| DEFAULT.to_owned());
    let scratch = tempfile::tempdir().unwrap();
    let out = std::env::var_os("OD_MOTION_OUT")
        .map_or_else(|| scratch.path().to_path_buf(), PathBuf::from);
    std::fs::create_dir_all(&out).unwrap();
    for id in ids.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let source = templates_root().join(id).join("example.html");
        let html = std::fs::read_to_string(&source)
            .unwrap_or_else(|e| panic!("{}: {e}", source.display()));
        let meta = composition(&html).unwrap();
        let duration_ms = meta.duration_ms.unwrap();
        let mut target = RenderTarget::new(source);
        target.width = meta.width;
        target.height = meta.height;
        let frames_dir = scratch.path().join(format!("{id}-frames"));
        let started = Instant::now();
        let frames = renderer
            .render_frames(
                &target,
                FrameOptions {
                    fps: meta.fps,
                    duration_ms,
                    require_timeline: true,
                },
                &frames_dir,
            )
            .await
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        let captured = started.elapsed();
        assert_eq!(
            u64::from(frames.count),
            frame_count(duration_ms, meta.fps),
            "{id}"
        );
        assert_eq!((frames.width, frames.height), (meta.width, meta.height));
        // The film moves: opening and poster frames differ.
        let poster_at = poster_time(&html) * f64::from(meta.fps);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // small, positive
        let poster_frame = poster_at.round() as u32;
        let first = std::fs::read(frames_dir.join(frame_file_name(0))).unwrap();
        let poster = std::fs::read(frames_dir.join(frame_file_name(poster_frame))).unwrap();
        assert_ne!(
            first, poster,
            "{id}: the poster frame equals the first frame"
        );
        std::fs::write(out.join(format!("{id}-poster.png")), &poster).unwrap();
        let mp4 = out.join(format!("{id}.mp4"));
        encode_mp4(&ffmpeg, &frames_dir, frames.fps, &mp4)
            .await
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        let size = std::fs::metadata(&mp4).unwrap().len();
        assert!(size > 10_000, "{id}: {size} bytes");
        println!(
            "{id}: {} frames {}x{} @ {} fps, captured in {:.1} s, total {:.1} s, {} KiB",
            frames.count,
            frames.width,
            frames.height,
            frames.fps,
            captured.as_secs_f64(),
            started.elapsed().as_secs_f64(),
            size / 1024
        );
    }
}

/// `data-poster-time` of the root, in seconds.
fn poster_time(html: &str) -> f64 {
    let at = html.find("data-poster-time=\"").unwrap() + "data-poster-time=\"".len();
    html[at..].split('"').next().unwrap().parse().unwrap()
}

/// Frames written to a fresh folder, in film order.
async fn frames_in(
    renderer: &od_render_cdp::CdpRenderer,
    target: &RenderTarget,
    options: FrameOptions,
    dir: &Path,
) -> Vec<Vec<u8>> {
    let frames = renderer
        .render_frames(target, options, dir)
        .await
        .unwrap_or_else(|e| panic!("{}: {e}", target.html_path.display()));
    (0..frames.count)
        .map(|i| std::fs::read(dir.join(frame_file_name(i))).unwrap())
        .collect()
}

/// How close two PNGs of one size are: PSNR over their RGB bytes, in dB
/// (infinite when equal).
fn psnr(a: &[u8], b: &[u8]) -> f64 {
    if a == b {
        return f64::INFINITY;
    }
    let (a, b) = (decode_rgb(a).unwrap(), decode_rgb(b).unwrap());
    assert_eq!((a.width, a.height), (b.width, b.height));
    let sum: u64 = a
        .pixels
        .iter()
        .zip(&b.pixels)
        .map(|(x, y)| u64::from(x.abs_diff(*y)).pow(2))
        .sum();
    if sum == 0 {
        return f64::INFINITY;
    }
    #[allow(clippy::cast_precision_loss)] // far below 2^52
    let mse = sum as f64 / a.pixels.len() as f64;
    10.0 * (255.0_f64.powi(2) / mse).log10()
}

/// Frames captured in more tabs than one must look like one tab's within
/// this (dB). They need not be the same bytes: Chrome redraws only what
/// changed since the last frame, so a tab that starts mid-film edges a line
/// a pixel apart from one that drew every frame before (`motion-kpi-counters`:
/// 9 pixels of its sparklines, 71 dB). A frame from the wrong time is far
/// below (the next frame of either film here: under 40 dB).
const SAME_FRAME_DB: f64 = 45.0;

/// A whole film of `source`, at `1 / shrink` of its size (quicker; the
/// runs and seeks do not depend on it), captured in `tabs` tabs and in one:
/// each frame within [`SAME_FRAME_DB`].
async fn parallel_matches_sequential(
    renderer: &od_render_cdp::CdpRenderer,
    source: PathBuf,
    shrink: u32,
    tabs: usize,
) {
    let html =
        std::fs::read_to_string(&source).unwrap_or_else(|e| panic!("{}: {e}", source.display()));
    let meta = composition(&html).unwrap();
    let mut target = RenderTarget::new(source.clone());
    target.width = meta.width / shrink;
    target.height = meta.height / shrink;
    let options = FrameOptions {
        fps: meta.fps,
        duration_ms: 0,
        require_timeline: true,
    };
    let scratch = tempfile::tempdir().unwrap();
    let one = frames_in(
        &renderer.clone().with_frame_tabs(1),
        &target,
        options,
        &scratch.path().join("one"),
    )
    .await;
    let many = frames_in(
        &renderer.clone().with_frame_tabs(tabs),
        &target,
        options,
        &scratch.path().join("many"),
    )
    .await;
    assert_eq!(one.len(), many.len(), "{}", source.display());
    // The film moves, so a frame taken at the wrong time shows.
    assert!(
        one.windows(2).any(|w| psnr(&w[0], &w[1]) < SAME_FRAME_DB),
        "{} stands still",
        source.display()
    );
    let apart: Vec<usize> = (0..one.len())
        .filter(|&i| psnr(&one[i], &many[i]) < SAME_FRAME_DB)
        .collect();
    // For each of the first few: how far, where, and whether it is a frame
    // one tab took at another time (a stale capture) rather than a new image.
    let say = |i: usize| {
        let near = |j: Option<usize>| {
            j.and_then(|j| one.get(j))
                .map_or_else(|| "-".to_owned(), |f| format!("{:.1}", psnr(f, &many[i])))
        };
        format!(
            "{i}: {:.1} dB in {:?} (vs one tab's {}: {}, {}: {})",
            psnr(&one[i], &many[i]),
            diff_box(&one[i], &many[i]),
            i.saturating_sub(1),
            near(i.checked_sub(1)),
            i + 1,
            near(Some(i + 1)),
        )
    };
    assert!(
        apart.is_empty(),
        "{}: {} of {} frames captured in {tabs} tabs differ from one tab's (frames {:?}): {}",
        source.display(),
        apart.len(),
        one.len(),
        apart,
        apart
            .iter()
            .take(4)
            .map(|&i| say(i))
            .collect::<Vec<_>>()
            .join("; ")
    );
}

/// The box `(left, top, right, bottom)` holding every pixel that differs
/// between two PNGs of one size; `None` when none does.
fn diff_box(a: &[u8], b: &[u8]) -> Option<(u32, u32, u32, u32)> {
    let (a, b) = (decode_rgb(a).unwrap(), decode_rgb(b).unwrap());
    let mut found: Option<(u32, u32, u32, u32)> = None;
    for (k, (p, q)) in a.pixels.chunks(3).zip(b.pixels.chunks(3)).enumerate() {
        if p != q {
            let k = u32::try_from(k).unwrap();
            let (x, y) = (k % a.width, k / a.width);
            found = Some(found.map_or((x, y, x, y), |(l, t, r, bt)| {
                (l.min(x), t.min(y), r.max(x), bt.max(y))
            }));
        }
    }
    found
}

/// Frames captured in several tabs are the frames one tab captures, though
/// each tab seeks straight to its own run with no frames before it. Two
/// whole template films at 960×540 (four runs: cut at 2/4/6 s and
/// 1.5/3/4.5 s), and a
/// film whose stagger starts in the first run and goes on across the
/// other three (runs of 0.5 s).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frames_captured_in_tabs_match_frames_captured_in_one() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    for id in ["motion-kpi-counters", "motion-logo-reveal"] {
        let source = templates_root().join(id).join("example.html");
        parallel_matches_sequential(&renderer, source, 2, 4).await;
    }
    let dir = tempfile::tempdir().unwrap();
    let stagger = dir.path().join("index.html");
    std::fs::write(&stagger, stagger_film()).unwrap();
    parallel_matches_sequential(&renderer, stagger, 1, 4).await;
}

/// A 2 s film on the motion runtime the bundled video skills inline: eight
/// bars move in one after another (`stagger`), each drawing its start
/// values when its own part starts, from 0.2 s to 1.9 s.
fn stagger_film() -> String {
    let template = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../content/skills/8-bit-orbit-video-template/assets/template.html"),
    )
    .unwrap();
    let start = template.find("<script>").unwrap();
    let end = start + template[start..].find("</script>").unwrap() + "</script>".len();
    let runtime = &template[start..end];
    assert!(runtime.contains("/* Motion runtime written for Contour"));
    let bars: String = (0..8)
        .map(|k| format!(r#"<div class="bar" style="top:{}px"></div>"#, 20 + k * 40))
        .collect();
    format!(
        r##"<!DOCTYPE html><html><head>{runtime}<style>
body {{ margin: 0; background: #101820; }}
.bar {{ position: absolute; left: 40px; width: 320px; height: 28px; border-radius: 14px;
  background: linear-gradient(90deg, #f2aa4c, #e8505b); }}
</style></head>
<body><div data-composition-id="main" data-width="640" data-height="360" data-duration="2" data-fps="30">
{bars}
</div><script>
const tl = gsap.timeline({{ paused: true }});
tl.from(".bar", {{ x: -360, opacity: 0, rotation: -8, duration: 0.6, ease: "back.out(1.4)", stagger: 0.15 }}, 0.2);
window.__timelines = {{ main: tl }};
</script></body></html>"##
    )
}

/// One tab failing midway fails the whole film, with the frame it failed
/// on: here the film's timeline throws from 3.5 s, inside the last of four
/// runs, while the other tabs capture fine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_failing_midway_fails_the_film() {
    let Some(renderer) = common::chrome_or_skip("Chrome is required") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("index.html");
    std::fs::write(&source, FAILS_FROM_3_5_S).unwrap();
    let mut target = RenderTarget::new(source);
    target.width = 320;
    target.height = 180;
    let options = FrameOptions {
        fps: 30,
        duration_ms: 4000,
        require_timeline: true,
    };
    let err = renderer
        .with_frame_tabs(4)
        .render_frames(&target, options, &dir.path().join("frames"))
        .await
        .expect_err("a frame failed")
        .to_string();
    assert!(err.contains("showing frame 106"), "{err}");
}

/// A film whose timeline throws when sought to 3.5 s or later.
pub const FAILS_FROM_3_5_S: &str = r#"<!DOCTYPE html><html><body>
<div data-composition-id="main" data-width="320" data-height="180" data-duration="4">
<div id="bar" style="height:20px;background:#c00"></div></div>
<script>
window.__timelines = { main: {
  duration: () => 4,
  pause() {},
  seek(t) {
    if (t >= 3.5) throw new Error("the film broke at " + t);
    document.getElementById("bar").style.width = (t * 80) + "px";
  },
} };
</script></body></html>"#;
