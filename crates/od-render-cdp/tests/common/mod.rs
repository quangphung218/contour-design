//! Shared by the real-browser tests.

#![allow(dead_code)] // each test binary uses a subset

use od_export::RenderTarget;
use od_export::image::decode_rgb;
use od_render_cdp::{CdpRenderer, chrome_sandbox_works, find_chrome};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tracing::field::{Field, Visit};
use tracing::instrument::WithSubscriber;
use tracing::span;

/// A renderer for `exe` that works where the tests run: inside another
/// sandbox (the maintainer's pre-merge check runs `make check` under `sandbox-exec`) Chrome
/// cannot start its own, so the tests opt out of it there, as
/// `OD_CHROME_NO_SANDBOX=1` would. The product never decides this itself.
pub fn renderer(exe: &Path) -> CdpRenderer {
    static SANDBOX_OK: OnceLock<bool> = OnceLock::new();
    let ok = *SANDBOX_OK.get_or_init(|| find_chrome().is_ok_and(|c| chrome_sandbox_works(&c)));
    let renderer = CdpRenderer::with_executable(exe);
    if ok {
        renderer
    } else {
        renderer.without_chrome_sandbox()
    }
}

/// [`renderer`] for the browser this machine has, or `None` (the test
/// skips) when `OD_SKIP_CHROME_TESTS=1`. No browser found fails the test
/// with `missing`: these tests need one.
pub fn chrome_or_skip(missing: &str) -> Option<CdpRenderer> {
    if std::env::var("OD_SKIP_CHROME_TESTS").as_deref() == Ok("1") {
        eprintln!("OD_SKIP_CHROME_TESTS=1: skipping real-browser tests");
        return None;
    }
    Some(renderer(&find_chrome().expect(missing)))
}

/// Removes Gatekeeper's quarantine from `path` and everything inside it,
/// and checks none is left. A file this test process writes can carry it
/// (when what runs the tests quarantines what it creates), and LaunchServices
/// would then show "… Not Opened" on the screen of whoever runs the tests
/// for an unsigned bundle. A test must never show a dialog.
#[cfg(target_os = "macos")]
pub fn unquarantine(path: &Path) {
    const QUARANTINE: &str = "com.apple.quarantine";
    let _ = xattr::remove(path, QUARANTINE);
    let left = xattr::get(path, QUARANTINE).ok().flatten();
    assert!(left.is_none(), "{} is still quarantined", path.display());
    let is_dir = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
    if is_dir {
        for entry in std::fs::read_dir(path).unwrap() {
            unquarantine(&entry.unwrap().path());
        }
    }
}

/// `c` as a CSS colour, `#rrggbb`.
pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Writes `html` to `dir/name` and targets it.
pub fn write(dir: &Path, name: &str, html: &str) -> RenderTarget {
    let path = dir.join(name);
    std::fs::write(&path, html).unwrap();
    RenderTarget::new(path)
}

/// The colour of the pixel at (`x`, `y`) of a PNG.
pub fn pixel(png: &[u8], x: usize, y: usize) -> [u8; 3] {
    let rgb = decode_rgb(png).unwrap();
    let i = (y * rgb.width as usize + x) * 3;
    [rgb.pixels[i], rgb.pixels[i + 1], rgb.pixels[i + 2]]
}

/// How close two PNGs of one size are: PSNR over their RGB bytes, in dB
/// (infinite when equal).
pub fn psnr(a: &[u8], b: &[u8]) -> f64 {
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

/// One step of an export, as the renderer's log has it ("render step").
#[derive(Debug, Clone, Default)]
pub struct Step {
    pub what: String,
    pub took: Duration,
    pub ok: bool,
}

/// What `export` gives, and the steps that came to an end in it. A test that
/// wants to know that an export does not wait for ever counts them: how long
/// they take together says how busy the computer is.
pub async fn steps_of<T>(export: impl Future<Output = T>) -> (T, Vec<Step>) {
    // While `log` is the only subscriber, `tracing` asks the one of the thread
    // that logs a line first whether it is wanted, and keeps the answer: that
    // of another test has none. With two it asks all of them.
    static ANOTHER: OnceLock<tracing::Dispatch> = OnceLock::new();
    ANOTHER.get_or_init(|| tracing::Dispatch::new(Steps::default()));
    let log = Steps::default();
    let steps = Arc::clone(&log.0);
    let given = export.with_subscriber(log).await;
    let steps = std::mem::take(&mut *steps.lock().unwrap());
    (given, steps)
}

#[derive(Default)]
struct Steps(Arc<Mutex<Vec<Step>>>);

impl tracing::Subscriber for Steps {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event() && metadata.fields().field("step").is_some()
    }
    fn event(&self, event: &tracing::Event<'_>) {
        let mut step = Step::default();
        event.record(&mut step);
        self.0.lock().unwrap().push(step);
    }
    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

impl Visit for Step {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "step" {
            value.clone_into(&mut self.what);
        }
    }
    fn record_bool(&mut self, field: &Field, value: bool) {
        if field.name() == "ok" {
            self.ok = value;
        }
    }
    fn record_u128(&mut self, field: &Field, value: u128) {
        if field.name() == "ms" {
            self.took = Duration::from_millis(u64::try_from(value).unwrap());
        }
    }
    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}
