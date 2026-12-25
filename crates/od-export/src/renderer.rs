//! The browser-engine boundary (spec 4.2): everything that needs a real
//! layout engine goes through [`Renderer`]. The daemon does not know what is
//! underneath (`od-render-cdp` drives Chrome; tests use a fake).

use crate::standalone::{AssetSource, MAX_ASSET_BYTES, Unusable};
use futures_util::future::BoxFuture;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Default capture size: 1920×1080, the deck stage of the original app.
pub const DEFAULT_WIDTH: u32 = 1920;
pub const DEFAULT_HEIGHT: u32 = 1080;
/// Tallest PNG a full-page capture produces (spec 4.2).
pub const MAX_PAGE_HEIGHT: u32 = 20_000;
/// Tallest image one browser screenshot gives right. Past the GPU's
/// texture size (16,384 px on an Apple GPU, less on some) Chrome repeats
/// the top of the page instead (#450), so a taller PNG is taken in
/// strips of this height and stitched; JPEG and WebP, which only the
/// browser encodes, stop at it.
pub const MAX_SHOT_HEIGHT: u32 = 8_192;
/// Smallest scale a full-page capture goes down to so a long page fits:
/// below it text gets too small to read.
pub const MIN_PAGE_SCALE: f64 = 0.5;

/// Tallest page kept whole in an image at most `max_image` px tall: that
/// height at [`MIN_PAGE_SCALE`].
#[must_use]
pub fn max_captured_page(max_image: u32) -> u32 {
    let px = (f64::from(max_image) / MIN_PAGE_SCALE).floor();
    if px >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        // In range, checked just above.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let px = px as u32;
        px
    }
}

/// How a page of a given scroll height goes into a full-page capture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageFit {
    /// The page's full scroll height, CSS px.
    pub page_height: u32,
    /// CSS px captured from the top: the whole page unless cut.
    pub height: u32,
    /// Image px per CSS px: `1.0`, or less so the capture fits.
    pub scale: f64,
    /// Set when the page is taller than [`max_captured_page`]: the CSS px
    /// height where the capture stops.
    pub cut_at: Option<u32>,
}

impl PageFit {
    /// `true` when the image is the page as is (no scale, no cut): nothing
    /// to tell the user.
    #[must_use]
    pub fn is_whole(&self) -> bool {
        self.cut_at.is_none() && self.scale >= 1.0
    }
}

/// Fits a page `scroll_height` CSS px tall into a full-page image at most
/// `max_image` px tall: whole at scale 1 up to `max_image`, scaled down to
/// fit up to [`max_captured_page`], cut there beyond. The width scales too
/// (a 1920 px page at 0.5 is 960 px wide; a narrower viewport narrower).
#[must_use]
pub fn fit_page(scroll_height: u32, max_image: u32) -> PageFit {
    let page_height = scroll_height.max(1);
    let height = page_height.min(max_captured_page(max_image));
    let scale = if height <= max_image {
        1.0
    } else {
        (f64::from(max_image) / f64::from(height)).max(MIN_PAGE_SCALE)
    };
    PageFit {
        page_height,
        height,
        scale,
        cut_at: (page_height > height).then_some(height),
    }
}

/// CSS selector for slide surfaces; presenter clones are filtered out.
pub const SLIDE_SELECTOR: &str = ".slide, [data-screen-label], .deck-slide, .ppt-slide";
pub const SLIDE_CLONE_SELECTOR: &str = ".mini-slide, .overview, .notes-overlay, .thumb";
/// Deck chrome (progress bars, notes, nav) hidden during capture.
pub const HIDE_CHROME_SELECTOR: &str = ".progress-bar, .notes-overlay, aside.notes, .speaker-notes, .deck-nav, .deck-hint, .deck-counter";

/// Whether the page is a deck: decided by the caller or by finding slides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeckMode {
    #[default]
    Auto,
    Deck,
    Page,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
}

impl ImageFormat {
    /// Tallest full-page image of this format: [`MAX_PAGE_HEIGHT`] for a
    /// PNG (stitched), [`MAX_SHOT_HEIGHT`] for JPEG and WebP (one shot).
    #[must_use]
    pub fn max_page_image(self) -> u32 {
        match self {
            Self::Png => MAX_PAGE_HEIGHT,
            Self::Jpeg | Self::Webp => MAX_SHOT_HEIGHT,
        }
    }

    #[must_use]
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }

    #[must_use]
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }
}

/// The project files a page may load while it renders: what its scripts add
/// (`innerHTML`, `style.backgroundImage`) is in no bundle (#661).
#[derive(Clone)]
pub struct PageFiles {
    /// The folder on disk that stands for the project's: the page lies in it
    /// where it lies in the project, so its relative URLs name the same
    /// files. Nothing but the page needs to be there.
    pub root: PathBuf,
    /// Reads a file by project path. The renderer hands it whatever path the
    /// page asks for, `..` included: refusing one outside the project is the
    /// source's.
    pub source: Arc<dyn AssetSource + Send + Sync>,
}

impl std::fmt::Debug for PageFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageFiles")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// An HTML file on disk to load (bundled, see `standalone`), plus the
/// viewport to lay it out in.
#[derive(Debug, Clone)]
pub struct RenderTarget {
    pub html_path: PathBuf,
    pub width: u32,
    pub height: u32,
    /// What the page may load besides itself; `None`: nothing.
    pub files: Option<PageFiles>,
}

impl RenderTarget {
    #[must_use]
    pub fn new(html_path: PathBuf) -> Self {
        Self {
            html_path,
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            files: None,
        }
    }
}

/// Output of [`Renderer::render_slides`].
#[derive(Debug, Clone, PartialEq)]
pub struct Slides {
    /// `true` when slides were found (deck); `false` for page mode, where the
    /// images are consecutive viewport-high slices of the page.
    pub deck: bool,
    pub width: u32,
    pub height: u32,
    /// One PNG per slide (or page slice), in order.
    pub images: Vec<Vec<u8>>,
    /// Page mode only, when the page is taller than the slices go (where a
    /// full-page PNG stops): its height and the cut. Slices are at scale 1.
    pub cut: Option<PageFit>,
    /// The page was still adding content when the export stopped waiting for
    /// it (#691): some may be missing.
    pub late: bool,
}

/// Output of [`Renderer::print_pdf`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printed {
    /// The PDF.
    pub bytes: Vec<u8>,
    /// As [`Slides::late`].
    pub late: bool,
}

/// Output of [`Renderer::capture_page`].
#[derive(Debug, Clone, PartialEq)]
pub struct Capture {
    /// The image, in the format asked for.
    pub bytes: Vec<u8>,
    /// How the page went in: always whole for a viewport capture.
    pub fit: PageFit,
    /// As [`Slides::late`].
    pub late: bool,
}

/// Output of [`Renderer::render_image`].
#[derive(Debug, Clone, PartialEq)]
pub enum Rendered {
    /// The page is a deck: its slides.
    Deck(Slides),
    /// It is an ordinary page: its image.
    Page(Capture),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptureOptions {
    pub format: ImageFormat,
    /// Capture the whole scroll height, as [`fit_page`] fits it.
    pub full_page: bool,
}

/// Timeline capture for MP4 export (spec 1.3, 4.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameOptions {
    pub fps: u32,
    /// Timeline length; `0` asks the renderer to measure the page's
    /// registered timelines instead.
    pub duration_ms: u64,
    /// Fail unless the root composition registered its timeline in
    /// `window.__timelines` (a script that failed, was blocked or never
    /// ran would give a film that does not move).
    pub require_timeline: bool,
}

/// Output of [`Renderer::render_frames`]: `count` PNGs named
/// [`FRAME_FILE_PATTERN`] (1-based) in the output folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSet {
    pub count: u32,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
}

/// Frame file names, in ffmpeg's `printf` syntax.
pub const FRAME_FILE_PATTERN: &str = "frame-%08d.png";

/// File name of frame `index` (0-based) under [`FRAME_FILE_PATTERN`].
#[must_use]
pub fn frame_file_name(index: u32) -> String {
    format!("frame-{:08}.png", u64::from(index) + 1)
}

/// Why a film stops: a file its page needs would be missing from it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FilmMiss {
    /// The project file is over [`MAX_ASSET_BYTES`].
    #[error(
        "{path} is over the {} MiB limit for one file, and the film would miss it; make the file smaller, then export again",
        MAX_ASSET_BYTES / (1024 * 1024)
    )]
    TooLarge { path: String },
    /// The disk or its permissions do not let the project file be read.
    #[error(
        "{path} could not be read, and the film would miss it; check that the file opens and that you may read it, then export again"
    )]
    Unreadable { path: String },
    /// Some file did not load in `seconds`; which one is not known.
    #[error(
        "the page waited {seconds} s for a file that did not load, and the film would miss it; try again, and if it fails again, make the page's pictures smaller"
    )]
    Late { seconds: u64 },
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    /// No browser engine on this machine (spec decision 2: Chrome only).
    #[error("{0}")]
    Unavailable(String),
    /// The page has no slides but the caller asked for a deck.
    #[error("this artifact is not a slide deck; export it as PDF or an image instead")]
    NotADeck,
    #[error("{0} is not supported by this renderer")]
    Unsupported(&'static str),
    #[error("render failed: {0}")]
    Failed(String),
    /// A film that would miss a file. Its own variant, so that the UI words
    /// it in the user's language.
    #[error("render failed: {0}")]
    FilmMisses(FilmMiss),
}

impl RenderError {
    /// The failure of a film whose page needs the project file `path` and
    /// cannot have it. A still export shows what is missing; a film of
    /// thousands of frames does not.
    #[must_use]
    pub fn film_misses(path: &str, why: Unusable) -> Self {
        let path = path.to_owned();
        Self::FilmMisses(match why {
            Unusable::TooLarge => FilmMiss::TooLarge { path },
            Unusable::Unreadable => FilmMiss::Unreadable { path },
        })
    }
}

pub type RenderResult<T> = Result<T, RenderError>;

/// The four browser-engine operations of spec 4.2.
pub trait Renderer: Send + Sync {
    /// Deck → one PNG per slide. In [`DeckMode::Page`] (or `Auto` without
    /// slides) the page is cut into viewport-high slices instead.
    fn render_slides<'a>(
        &'a self,
        target: &'a RenderTarget,
        mode: DeckMode,
    ) -> BoxFuture<'a, RenderResult<Slides>>;

    /// Timeline → one PNG per frame at `fps`, written to `out_dir` (frames
    /// of a long video do not fit in memory).
    fn render_frames<'a>(
        &'a self,
        target: &'a RenderTarget,
        options: FrameOptions,
        out_dir: &'a Path,
    ) -> BoxFuture<'a, RenderResult<FrameSet>>;

    /// Vector PDF through the print pipeline. Decks print one slide per
    /// 13.333×7.5 in page.
    fn print_pdf<'a>(
        &'a self,
        target: &'a RenderTarget,
        mode: DeckMode,
    ) -> BoxFuture<'a, RenderResult<Printed>>;

    /// One image of the page, and how a full page went into it.
    fn capture_page<'a>(
        &'a self,
        target: &'a RenderTarget,
        options: CaptureOptions,
    ) -> BoxFuture<'a, RenderResult<Capture>>;

    /// [`Self::render_slides`] of a deck, [`Self::capture_page`] of any other
    /// page, for a caller that does not know which `target` is. A renderer
    /// that has to load the page to tell does both from one load.
    fn render_image<'a>(
        &'a self,
        target: &'a RenderTarget,
        mode: DeckMode,
        options: CaptureOptions,
    ) -> BoxFuture<'a, RenderResult<Rendered>> {
        Box::pin(async move {
            if mode != DeckMode::Page {
                let slides = self.render_slides(target, mode).await?;
                if slides.deck {
                    return Ok(Rendered::Deck(slides));
                }
            }
            self.capture_page(target, options).await.map(Rendered::Page)
        })
    }

    /// Deck → one measured layout per slide, for the editable PPTX
    /// ([`crate::pptx_editable`]). Renderers without it say so.
    fn extract_layouts<'a>(
        &'a self,
        target: &'a RenderTarget,
    ) -> BoxFuture<'a, RenderResult<Vec<crate::pptx_editable::SlideLayout>>> {
        let _ = target;
        Box::pin(async { Err(RenderError::Unsupported("editable PPTX")) })
    }

    /// The value of the page script `js` (an expression, awaited if it is a
    /// promise) on the settled page: once for a page, once per slide of a
    /// deck with that slide shown alone, in order. For the accessibility
    /// check (#527). Renderers without it say so.
    fn evaluate_slides<'a>(
        &'a self,
        target: &'a RenderTarget,
        js: &'a str,
    ) -> BoxFuture<'a, RenderResult<Vec<serde_json::Value>>> {
        let _ = (target, js);
        Box::pin(async { Err(RenderError::Unsupported("accessibility check")) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: u32 = MAX_PAGE_HEIGHT;

    #[test]
    fn a_page_up_to_the_image_limit_is_captured_as_is() {
        for h in [0, 1, 1080, PNG] {
            let fit = fit_page(h, PNG);
            assert!(fit.is_whole(), "{h}: {fit:?}");
            assert_eq!(fit.height, h.max(1));
        }
    }

    #[test]
    fn a_longer_page_is_scaled_down_whole_until_the_scale_floor() {
        // The issue's page: 30,379 px at 1920 px wide.
        let fit = fit_page(30_379, PNG);
        assert_eq!((fit.height, fit.cut_at), (30_379, None));
        assert!((fit.scale - 20_000.0 / 30_379.0).abs() < 1e-9);
        assert!(f64::from(fit.height) * fit.scale <= f64::from(PNG));
        assert!(!fit.is_whole());
        let top = max_captured_page(PNG);
        assert_eq!(top, 40_000);
        let at_floor = fit_page(top, PNG);
        assert_eq!((at_floor.scale, at_floor.cut_at), (MIN_PAGE_SCALE, None));
        assert_eq!(f64::from(top) * MIN_PAGE_SCALE, f64::from(PNG));
    }

    #[test]
    fn a_page_past_the_floor_is_cut_and_says_where() {
        let fit = fit_page(100_000, PNG);
        assert_eq!(fit.page_height, 100_000);
        assert_eq!(fit.height, 40_000);
        assert_eq!(fit.cut_at, Some(40_000));
        assert_eq!(fit.scale, MIN_PAGE_SCALE);
    }

    #[test]
    fn jpeg_and_webp_stop_at_one_shot() {
        for f in [ImageFormat::Jpeg, ImageFormat::Webp] {
            let max = f.max_page_image();
            assert_eq!(max, MAX_SHOT_HEIGHT);
            assert!(fit_page(MAX_SHOT_HEIGHT, max).is_whole());
            let fit = fit_page(12_000, max);
            assert_eq!(fit.cut_at, None);
            assert!(f64::from(fit.height) * fit.scale <= f64::from(max));
            let fit = fit_page(30_379, max);
            assert_eq!(fit.cut_at, Some(16_384));
            assert_eq!(fit.scale, MIN_PAGE_SCALE);
        }
        assert_eq!(ImageFormat::Png.max_page_image(), MAX_PAGE_HEIGHT);
    }

    #[test]
    fn the_width_scales_with_the_height() {
        // `--width 390` on a 30,000 px page: 260 px wide, still whole.
        let fit = fit_page(30_000, PNG);
        assert!((390.0 * fit.scale - 260.0).abs() < 1.0, "{fit:?}");
    }
}
