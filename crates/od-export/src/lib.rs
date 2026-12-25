//! Exports that need no browser engine (spec 4.2): one-file HTML, ZIP
//! archives, and assembling rendered slides into PDF and PPTX. Work that
//! needs a layout engine goes through the [`Renderer`] trait. Also the
//! plain text of Office files for the Studio viewer ([`office`]).

pub mod archive;
mod file_type;
pub mod hyperframes;
pub mod image;
pub mod office;
pub mod pdf;
pub mod pptx;
pub mod pptx_editable;
mod pptx_notes;
pub mod renderer;
mod script_refs;
pub mod standalone;

pub use renderer::{
    Capture, CaptureOptions, DeckMode, FilmMiss, FrameOptions, FrameSet, ImageFormat, PageFiles,
    PageFit, Printed, RenderError, RenderResult, RenderTarget, Rendered, Renderer, Slides,
    fit_page, max_captured_page,
};
pub use standalone::{AssetMeta, AssetSource, Limits, Options, StandaloneError, StandaloneHtml};
