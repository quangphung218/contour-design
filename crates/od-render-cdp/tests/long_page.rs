//! A page taller than the image limit (#450): the full-page image holds the
//! whole page, scaled down to fit, and a page past the scale floor is cut
//! where the capture says. Real Chrome; skips with `OD_SKIP_CHROME_TESTS=1`.

use crate::common::{chrome_or_skip, hex, pixel, write};
use od_export::image::png_size;
use od_export::renderer::{MAX_PAGE_HEIGHT, MAX_SHOT_HEIGHT, MIN_PAGE_SCALE, max_captured_page};
use od_export::{CaptureOptions, DeckMode, ImageFormat, Renderer};
use std::time::Instant;

const BANDS: [[u8; 3]; 3] = [[230, 30, 30], [30, 200, 30], [30, 30, 230]];
const PAST: [u8; 3] = [220, 200, 20];

/// A page `bands` × `band` px of colour bands, then `past` px of yellow.
fn banded(band: u32, past: u32) -> String {
    let mut body: String = BANDS
        .iter()
        .map(|c| {
            format!(
                r#"<div style="height:{band}px;background:{}"></div>"#,
                hex(*c)
            )
        })
        .collect();
    if past > 0 {
        body.push_str(&format!(
            r#"<div style="height:{past}px;background:{}"></div>"#,
            hex(PAST)
        ));
    }
    format!("<!doctype html><html><body style=\"margin:0\">{body}</body></html>")
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) < 24)
}

/// The middle of each band, and the last row, show their colour.
fn assert_bands(png: &[u8], last: [u8; 3]) {
    let (w, h) = png_size(png).unwrap();
    let x = (w / 2) as usize;
    for (i, c) in BANDS.iter().enumerate() {
        let y = (h as usize * (2 * i + 1)) / 6;
        let px = pixel(png, x, y);
        assert!(near(px, *c), "band {i} at y={y} of {h}: {px:?}, want {c:?}");
    }
    // A row above the very last: at a cut, scaling blends in the row past it.
    let px = pixel(png, x, h as usize - 3);
    assert!(near(px, last), "last rows: {px:?}, want {last:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_taller_than_the_image_limit_is_captured_whole_or_cut_where_it_says() {
    let Some(renderer) = chrome_or_skip("long-page tests need Chrome, Edge or Chromium") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let full = CaptureOptions {
        full_page: true,
        ..CaptureOptions::default()
    };

    // 19,800 px fits the PNG limit at scale 1, but one screenshot repeats
    // the top past the GPU's texture size: stitched strips show the bottom.
    let page = write(dir.path(), "tall.html", &banded(6_600, 0));
    let shot = renderer.capture_page(&page, full).await.unwrap();
    assert!(shot.fit.is_whole(), "{:?}", shot.fit);
    assert_eq!(png_size(&shot.bytes), Some((1920, 19_800)));
    assert_bands(&shot.bytes, BANDS[2]);
    // 30,000 px: scaled to 2/3, whole, the bottom band in the last row.
    let page = write(dir.path(), "long.html", &banded(10_000, 0));
    let started = Instant::now();
    let shot = renderer.capture_page(&page, full).await.unwrap();
    eprintln!("30,000 px capture: {:?}", started.elapsed());
    if let Ok(out) = std::env::var("PROBE_OUT") {
        std::fs::write(out, &shot.bytes).unwrap();
    }
    assert_eq!(shot.fit.page_height, 30_000);
    assert_eq!(shot.fit.cut_at, None);
    assert!((shot.fit.scale - 2.0 / 3.0).abs() < 1e-9, "{:?}", shot.fit);
    let (w, h) = png_size(&shot.bytes).unwrap();
    assert!(
        (MAX_PAGE_HEIGHT - 2..=MAX_PAGE_HEIGHT).contains(&h),
        "{w}x{h}"
    );
    assert!((1279..=1281).contains(&w), "{w}x{h}");
    assert_bands(&shot.bytes, BANDS[2]);

    // 100,000 px: cut at 40,000 px at the scale floor; nothing past it.
    let top = max_captured_page(MAX_PAGE_HEIGHT);
    let band = top / 3;
    let past = 100_000 - 3 * band;
    let page = write(dir.path(), "longer.html", &banded(band, past));
    let started = Instant::now();
    let shot = renderer.capture_page(&page, full).await.unwrap();
    eprintln!("100,000 px capture: {:?}", started.elapsed());
    assert_eq!(shot.fit.page_height, 100_000);
    assert_eq!(shot.fit.cut_at, Some(top));
    assert_eq!(shot.fit.scale, MIN_PAGE_SCALE);
    let (w, h) = png_size(&shot.bytes).unwrap();
    assert!(
        (MAX_PAGE_HEIGHT - 2..=MAX_PAGE_HEIGHT).contains(&h),
        "{w}x{h}"
    );
    assert_bands(&shot.bytes, BANDS[2]);

    // JPEG and WebP: one shot, at most MAX_SHOT_HEIGHT px; the 30,000 px
    // page is cut where the scale floor stops.
    let page30 = write(dir.path(), "long30.html", &banded(10_000, 0));
    for format in [ImageFormat::Jpeg, ImageFormat::Webp] {
        let shot = renderer
            .capture_page(
                &page30,
                CaptureOptions {
                    format,
                    full_page: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(shot.fit.cut_at, Some(2 * MAX_SHOT_HEIGHT), "{format:?}");
        assert_eq!(shot.fit.scale, MIN_PAGE_SCALE);
        let magic: &[u8] = if format == ImageFormat::Jpeg {
            b"\xff\xd8"
        } else {
            b"RIFF"
        };
        assert!(shot.bytes.starts_with(magic), "{format:?}");
    }

    // Page slices (raster PDF) stop at the same height and say so.
    let started = Instant::now();
    let slices = renderer.render_slides(&page, DeckMode::Page).await.unwrap();
    eprintln!("100,000 px slices: {:?}", started.elapsed());
    let cut = slices.cut.unwrap();
    assert_eq!(
        (cut.page_height, cut.cut_at, cut.scale),
        (100_000, Some(top), 1.0)
    );
    let heights: u32 = slices.images.iter().map(|p| png_size(p).unwrap().1).sum();
    assert_eq!(heights, top);
    let last = slices.images.last().unwrap();
    let (lw, lh) = png_size(last).unwrap();
    let px = pixel(last, (lw / 2) as usize, lh as usize - 3);
    assert!(
        near(px, BANDS[2]),
        "last slice ends in the last band: {px:?}"
    );
}
