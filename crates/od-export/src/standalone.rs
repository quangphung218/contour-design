//! One-file HTML export: walks the entry's dependency graph and embeds every
//! same-project asset as a `data:` URL (spec 1.3, 4.2).
//!
//! - HTML is rewritten with `lol_html` (streaming, no DOM).
//! - CSS `url()` and `@import` are embedded recursively; an import cycle is an
//!   error.
//! - ES modules are rewritten to `od-project:/<path>` specifiers and resolved
//!   through one generated import map, so module cycles keep working.
//! - Remote (`http:`, `https:`, `//`) references stay external and are listed
//!   in a JSON manifest inside the output.
//! - A path in a script stays as written: the script may show it, compare
//!   it or build on it. The project files scripts name are reported
//!   instead ([`StandaloneHtml::script_files`]).
//! - Each place gets only a file it can use ([`AssetKind::takes`]): a script
//!   could read any other file's text back from there, and it would leave
//!   with the export unseen. What is left out is reported
//!   ([`StandaloneHtml::left_out`]).
//! - A file that is not there, or that the source refuses, stops nothing: the
//!   page goes on without it, as in the preview, and it is reported
//!   ([`StandaloneHtml::absent`]).
//!
//! Limits (spec 4.2): entry 2 MiB, 2,500 graph nodes, 50 MiB per asset,
//! 100 MiB output. Exceeding one is [`StandaloneError::LimitExceeded`], which
//! the HTTP layer maps to 413.

use crate::file_type::{
    is_captions, is_css, is_font, is_framed, is_manifest, is_media, is_script, shows_as_picture,
};
use crate::script_refs::ScriptRefs;
use base64::Engine;
use lol_html::html_content::{ContentType, Element};
use lol_html::{RewriteStrSettings, element, rewrite_str, text};
use od_contracts::srcset::{Candidate, candidates};
use regex::Regex;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::ErrorKind;
use std::sync::LazyLock;

pub const MAX_ENTRY_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_GRAPH_NODES: usize = 2_500;
pub const MAX_ASSET_BYTES: u64 = 50 * 1024 * 1024;
pub const MAX_OUTPUT_BYTES: u64 = 100 * 1024 * 1024;

/// Specifier prefix for embedded project modules, mapped by the import map.
pub const PROJECT_MODULE_PREFIX: &str = "od-project:/";
/// `id` of the JSON manifest listing external dependencies.
pub const MANIFEST_ID: &str = "od-standalone-manifest";

const PLACEHOLDER: &str = "<!--od-standalone-head-7f3a-->";
/// Nested HTML (iframes) deeper than this is left external-free but unembedded.
const MAX_HTML_DEPTH: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub entry_bytes: u64,
    pub graph_nodes: usize,
    pub asset_bytes: u64,
    pub output_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entry_bytes: MAX_ENTRY_BYTES,
            graph_nodes: MAX_GRAPH_NODES,
            asset_bytes: MAX_ASSET_BYTES,
            output_bytes: MAX_OUTPUT_BYTES,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub limits: Limits,
    /// The bundle only feeds the renderer: references to files that are not
    /// there stay as written (else they become [`NOT_THERE`]), and the scripts
    /// are not read for the files they name.
    pub lenient: bool,
}

/// What [`AssetSource::stat`] reports for one project file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetMeta {
    pub mime: String,
    pub size: u64,
}

/// Read access to project files by normalized project path (`a/b.css`).
pub trait AssetSource {
    /// `Ok(None)` when the file does not exist.
    ///
    /// # Errors
    /// I/O or path-safety errors; [`Unusable::of`] says which kinds are which.
    fn stat(&self, path: &str) -> std::io::Result<Option<AssetMeta>>;

    /// # Errors
    /// I/O errors, with the kinds of [`Self::stat`].
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>>;

    /// Every file there is, by project path, to find the ones the page's
    /// scripts name ([`StandaloneHtml::script_files`]). None by default:
    /// then none is reported.
    fn list(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Why a project file that is there is of no use to an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unusable {
    /// Over [`MAX_ASSET_BYTES`].
    TooLarge,
    /// The disk or its permissions do not let it be read.
    Unreadable,
}

impl Unusable {
    /// What an [`AssetSource`]'s error `e` says of the file. `None`: there is
    /// no such file for the page, as it is gone (`NotFound`) or the source
    /// refuses its path (`InvalidInput`).
    #[must_use]
    pub fn of(e: &std::io::Error) -> Option<Self> {
        match e.kind() {
            ErrorKind::NotFound | ErrorKind::InvalidInput => None,
            ErrorKind::FileTooLarge => Some(Self::TooLarge),
            _ => Some(Self::Unreadable),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StandaloneError {
    #[error("{limit} {actual} exceeds the limit of {max}")]
    LimitExceeded {
        limit: &'static str,
        actual: u64,
        max: u64,
        /// The project file over it, when it is a limit of one file the
        /// page loads.
        path: Option<String>,
    },
    #[error("{dependency} points outside the project")]
    PathOutsideProject { dependency: String },
    #[error("dependency cycle: {}", chain.join(" -> "))]
    DependencyCycle { chain: Vec<String> },
    #[error("invalid source {path}: {message}")]
    InvalidSource { path: String, message: String },
    /// The project file `path`, which the page loads.
    #[error("{source}")]
    Unreadable {
        path: String,
        source: std::io::Error,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl StandaloneError {
    /// Stable kind for the HTTP error details.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::LimitExceeded { .. } => "limit-exceeded",
            Self::PathOutsideProject { .. } => "path-outside-project",
            Self::DependencyCycle { .. } => "dependency-cycle",
            Self::InvalidSource { .. } => "invalid-source",
            Self::Unreadable { .. } | Self::Io(_) => "io",
        }
    }

    /// The project file that stopped the bundle although it is there, and
    /// why. `None` for any other reason.
    #[must_use]
    pub fn unusable_file(&self) -> Option<(&str, Unusable)> {
        match self {
            Self::LimitExceeded {
                path: Some(path), ..
            } => Some((path, Unusable::TooLarge)),
            Self::Unreadable { path, source } => Some((path, Unusable::of(source)?)),
            _ => None,
        }
    }
}

pub type Result<T> = std::result::Result<T, StandaloneError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandaloneHtml {
    pub html: String,
    /// Remote URLs left as-is, sorted and deduplicated.
    pub external_dependencies: Vec<String>,
    /// Number of distinct project files embedded.
    pub embedded: usize,
    /// Project files the page's scripts name by path, which the output does
    /// not hold under that path: a script that loads one finds nothing
    /// (#661). Sorted. Found by reading the scripts, not running them, so
    /// one may be named and not needed. Empty when lenient.
    pub script_files: Vec<String>,
    /// What the page loads and there is no file for: project paths, and URLs
    /// as written that lead out of the project. Sorted. The page says these
    /// names, no project does: one may be any text.
    pub absent: Vec<String>,
    /// Why the source refused a path of `absent` that is not just missing (a
    /// link out of the project), the first one: a film stops at it.
    pub refused: Option<String>,
    /// Project files the page loads where a file of their type is of no
    /// use, so the output holds them nowhere. Sorted.
    pub left_out: Vec<String>,
    /// The project folder the page's relative URLs start from: its own, or
    /// the one its `<base href>` names, which `html` no longer has. No `/`
    /// at its end; empty for the project's root.
    pub page_dir: String,
}

/// Bundles `html` (the content of project file `entry_path`) into one file.
///
/// # Errors
/// See [`StandaloneError`].
pub fn bundle(
    entry_path: &str,
    html: &str,
    source: &dyn AssetSource,
    options: &Options,
) -> Result<StandaloneHtml> {
    let entry = normalize(entry_path).ok_or_else(|| StandaloneError::PathOutsideProject {
        dependency: entry_path.to_owned(),
    })?;
    let limits = options.limits;
    let entry_bytes = html.len() as u64;
    if entry_bytes > limits.entry_bytes {
        return Err(StandaloneError::LimitExceeded {
            limit: "entryBytes",
            actual: entry_bytes,
            max: limits.entry_bytes,
            path: None,
        });
    }
    let bundler = Bundler {
        source,
        options: *options,
        nodes: HashSet::from([entry.clone()]),
        held: HashSet::from([entry.clone()]),
        absent: BTreeSet::new(),
        refused: None,
        cache: HashMap::new(),
        modules: BTreeMap::new(),
        external: Vec::new(),
        scripts: ScriptRefs::default(),
        page_dir: dir_of(&entry).to_owned(),
        stack: vec![entry.clone()],
        output_budget: entry_bytes,
    };
    let cell = RefCell::new(bundler);
    let body = rewrite_html(&cell, &entry, html, 0)?;
    let mut bundler = cell.into_inner();
    let head = bundler.head_block();
    let html = insert_head(&body, &head);
    let out = html.len() as u64;
    if out > limits.output_bytes {
        return Err(StandaloneError::LimitExceeded {
            limit: "outputBytes",
            actual: out,
            max: limits.output_bytes,
            path: None,
        });
    }
    bundler.external.sort();
    bundler.external.dedup();
    let script_files = if bundler.scripts.is_empty() {
        Vec::new()
    } else {
        bundler.scripts.found_in(&source.list(), &bundler.nodes)
    };
    let mut left_out: Vec<String> = bundler.nodes.difference(&bundler.held).cloned().collect();
    left_out.sort();
    Ok(StandaloneHtml {
        html,
        script_files,
        left_out,
        absent: bundler.absent.into_iter().collect(),
        refused: bundler.refused,
        page_dir: bundler.page_dir,
        external_dependencies: bundler.external,
        embedded: bundler.held.len() - 1,
    })
}

// ---------------------------------------------------------------------------
// Paths and references

/// Collapses `.`/`..` in a `/`-separated project path. `None` when it climbs
/// above the project root.
pub(crate) fn normalize(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn percent_decode(raw: &str) -> String {
    fn hex(b: u8) -> Option<u8> {
        char::from(b)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    }
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_owned())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reference {
    /// Nothing to do (`#frag`, `data:`, `javascript:`, empty).
    Keep,
    External(String),
    Local {
        path: String,
        fragment: String,
    },
}

static SCHEME_RE: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::unwrap_used)] // literal pattern
    Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]*:").unwrap()
});

/// Classifies `raw` as written in a file whose directory is `base_dir`.
pub(crate) fn classify(raw: &str, base_dir: &str) -> std::result::Result<Reference, String> {
    let value = raw.trim();
    if value.is_empty() || value.starts_with('#') {
        return Ok(Reference::Keep);
    }
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("http:") || lower.starts_with("https:") || value.starts_with("//") {
        return Ok(Reference::External(value.to_owned()));
    }
    if SCHEME_RE.is_match(value) {
        // data:, blob:, javascript:, mailto:, od-project:, …
        return Ok(Reference::Keep);
    }
    let (rest, fragment) = match value.find('#') {
        Some(i) => (&value[..i], value[i..].to_owned()),
        None => (value, String::new()),
    };
    let rest = rest.split('?').next().unwrap_or("");
    if rest.is_empty() {
        return Ok(Reference::Keep);
    }
    let decoded = percent_decode(rest);
    let joined = if let Some(abs) = decoded.strip_prefix('/') {
        abs.to_owned()
    } else if base_dir.is_empty() {
        decoded
    } else {
        format!("{base_dir}/{decoded}")
    };
    match normalize(&joined) {
        Some(path) if !path.is_empty() => Ok(Reference::Local { path, fragment }),
        Some(_) => Ok(Reference::Keep),
        None => Err(value.to_owned()),
    }
}

fn data_url(mime: &str, bytes: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:{mime};base64,{b64}")
}

fn base_mime(mime: &str) -> String {
    mime.split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

// ---------------------------------------------------------------------------
// Bundler

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum AssetKind {
    /// Shown as a picture.
    Picture,
    /// A `url()` in CSS, but that of an `@import`.
    CssUrl,
    /// A stylesheet, linked or imported.
    Css,
    /// `<video>`, `<audio>` and their `<source>`.
    Media,
    /// `<track>`.
    Captions,
    /// `<iframe>`: a page is bundled itself.
    Frame,
    /// `<object>`, `<embed>`: a page goes as it is.
    Object,
    Manifest,
    Preload,
    ClassicScript,
}

impl AssetKind {
    /// Whether a file is of use there. One that is not is left out: the
    /// page gets [`NOTHING`].
    fn takes(self, mime: &str, path: &str, bytes: &[u8]) -> bool {
        match self {
            Self::Picture => shows_as_picture(mime, bytes),
            Self::CssUrl => shows_as_picture(mime, bytes) || is_font(mime, bytes),
            Self::Css => is_css(mime, path),
            Self::Media => is_media(mime, bytes),
            Self::Captions => is_captions(bytes),
            Self::Frame | Self::Object => is_framed(mime, bytes),
            Self::Manifest => is_manifest(bytes),
            // Whatever its `as` says: any type a page shows, plays or runs.
            // Not what a script fetches (`as="fetch"`).
            Self::Preload => {
                shows_as_picture(mime, bytes)
                    || is_font(mime, bytes)
                    || is_media(mime, bytes)
                    || is_captions(bytes)
                    || is_css(mime, path)
                    || is_script(mime, path)
            }
            Self::ClassicScript => is_script(mime, path),
        }
    }
}

/// Stands for a file the page does not get: it holds nothing. Never written
/// in a `srcset`, where a comma at a URL's end ends the candidate and its
/// descriptor would be read as the next URL.
const NOTHING: &str = "data:,";
/// [`NOTHING`] for a module, which loads as a script type only.
const NO_MODULE: &str = "data:text/javascript,";
/// Stands for a file that is not there. It has no comma, so it is no `data:`
/// URL and the browser fails to load it as it fails the file itself: the page
/// shows what `<object>` holds for that case, and `onerror` runs. [`NOTHING`]
/// is a file that loads. Never written in a `srcset`: the browser may pick it.
const NOT_THERE: &str = "data:x";

struct Bundler<'a> {
    source: &'a dyn AssetSource,
    options: Options,
    /// Distinct project files visited (graph nodes).
    nodes: HashSet<String>,
    /// Those of `nodes` the output holds; the others were of no use where
    /// the page loads them.
    held: HashSet<String>,
    /// [`StandaloneHtml::absent`].
    absent: BTreeSet<String>,
    /// [`StandaloneHtml::refused`].
    refused: Option<String>,
    cache: HashMap<(String, AssetKind), String>,
    /// path → processed module data URL; `None` while in progress.
    modules: BTreeMap<String, Option<String>>,
    external: Vec<String>,
    /// What the scripts of the page name; left empty when lenient.
    scripts: ScriptRefs,
    /// The folder a script's paths are relative to: the page's own, or its
    /// `<base>`'s, not the script file's.
    page_dir: String,
    /// Chain of files being processed, for error messages and CSS cycles.
    stack: Vec<String>,
    output_budget: u64,
}

impl Bundler<'_> {
    fn limits(&self) -> Limits {
        self.options.limits
    }

    fn visit(&mut self, path: &str) -> Result<()> {
        if self.nodes.insert(path.to_owned()) && self.nodes.len() > self.limits().graph_nodes {
            return Err(StandaloneError::LimitExceeded {
                limit: "graphNodes",
                actual: self.nodes.len() as u64,
                max: self.limits().graph_nodes as u64,
                path: None,
            });
        }
        Ok(())
    }

    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.output_budget += bytes as u64;
        let max = self.limits().output_bytes;
        if self.output_budget > max {
            return Err(StandaloneError::LimitExceeded {
                limit: "outputBytes",
                actual: self.output_budget,
                max,
                path: None,
            });
        }
        Ok(())
    }

    /// Notes the project files `js`, a script of this page, may load.
    fn scan_script(&mut self, js: &str) {
        if !self.options.lenient {
            self.scripts.scan(js, &self.page_dir);
        }
    }

    /// Stats and reads one local file. `Ok(None)`: there is none for the
    /// page, and it is in `absent`.
    fn load(&mut self, path: &str) -> Result<Option<(String, Vec<u8>)>> {
        let meta = match self.source.stat(path) {
            Ok(Some(meta)) => meta,
            Ok(None) => return self.without(path, &ErrorKind::NotFound.into()),
            Err(e) => return self.without(path, &e),
        };
        let max = self.limits().asset_bytes;
        if meta.size > max {
            return Err(StandaloneError::LimitExceeded {
                limit: "assetBytes",
                actual: meta.size,
                max,
                path: Some(path.to_owned()),
            });
        }
        match self.source.read(path) {
            Ok(bytes) => {
                self.visit(path)?;
                Ok(Some((base_mime(&meta.mime), bytes)))
            }
            Err(e) => self.without(path, &e),
        }
    }

    /// Goes on without the file at `path`, which `e` says is not there for
    /// the page; an error when it is there and cannot be read.
    fn without<T>(&mut self, path: &str, e: &std::io::Error) -> Result<Option<T>> {
        if Unusable::of(e).is_some() {
            return Err(StandaloneError::Unreadable {
                path: path.to_owned(),
                source: std::io::Error::new(e.kind(), e.to_string()),
            });
        }
        if e.kind() != ErrorKind::NotFound {
            self.refused.get_or_insert_with(|| e.to_string());
        }
        self.absent.insert(path.to_owned());
        Ok(None)
    }

    /// What the page gets for a file in `absent`; `None` keeps what it has.
    /// A frame is left empty: it would show the browser's error page.
    fn in_place_of_absent(&self, kind: Option<AssetKind>) -> Option<String> {
        let url = if kind == Some(AssetKind::Frame) {
            NOTHING
        } else {
            NOT_THERE
        };
        (!self.options.lenient).then(|| url.to_owned())
    }

    /// What the page gets for `url`, which leads out of the project; a module
    /// when `kind` is `None`. The renderer never sees such a URL.
    fn outside(&mut self, url: String, kind: Option<AssetKind>) -> String {
        self.absent.insert(url);
        self.in_place_of_absent(kind).unwrap_or_else(|| {
            let nothing = if kind.is_some() { NOTHING } else { NO_MODULE };
            nothing.to_owned()
        })
    }

    /// Resolves one reference from a file in `base_dir`; returns the value
    /// to write back, or `None` to keep the original.
    fn embed_ref(&mut self, raw: &str, base_dir: &str, kind: AssetKind) -> Result<Option<String>> {
        match classify(raw, base_dir) {
            Ok(Reference::Keep) => Ok(None),
            Ok(Reference::External(url)) => {
                self.external.push(url);
                Ok(None)
            }
            Ok(Reference::Local { path, fragment }) => Ok(self
                .embed_path(&path, kind)?
                .map(|url| format!("{url}{fragment}"))),
            Err(url) => Ok(Some(self.outside(url, Some(kind)))),
        }
    }

    fn embed_path(&mut self, path: &str, kind: AssetKind) -> Result<Option<String>> {
        let key = (path.to_owned(), kind);
        if let Some(hit) = self.cache.get(&key) {
            return Ok(Some(hit.clone()));
        }
        let Some((mime, bytes)) = self.load(path)? else {
            return Ok(self.in_place_of_absent(Some(kind)));
        };
        if !kind.takes(&mime, path, &bytes) {
            self.cache.insert(key, NOTHING.to_owned());
            return Ok(Some(NOTHING.to_owned()));
        }
        self.held.insert(path.to_owned());
        let url = match kind {
            AssetKind::Css => {
                if self.stack.iter().any(|p| p == path) {
                    let mut chain = self.stack.clone();
                    chain.push(path.to_owned());
                    return Err(StandaloneError::DependencyCycle { chain });
                }
                let css = utf8(path, bytes)?;
                self.stack.push(path.to_owned());
                let out = self.rewrite_css(&css, dir_of(path));
                self.stack.pop();
                data_url("text/css;charset=utf-8", out?.as_bytes())
            }
            AssetKind::Frame if mime == "text/html" && self.stack.len() <= MAX_HTML_DEPTH => {
                if self.stack.iter().any(|p| p == path) {
                    // A page framing itself: leave the frame empty.
                    return Ok(Some("about:blank".to_owned()));
                }
                let html = utf8(path, bytes)?;
                let nested = self.nested_html(path, &html)?;
                data_url("text/html;charset=utf-8", nested.as_bytes())
            }
            AssetKind::ClassicScript => {
                self.scan_script(&String::from_utf8_lossy(&bytes));
                data_url("text/javascript", &bytes)
            }
            _ => data_url(
                if mime.is_empty() {
                    "application/octet-stream"
                } else {
                    &mime
                },
                &bytes,
            ),
        };
        // Nested assets travel inside their parent's URL; charge only what
        // lands in the top-level document.
        if self.stack.len() == 1 {
            self.charge(url.len())?;
        }
        self.cache.insert(key, url.clone());
        Ok(Some(url))
    }

    /// A framed page gets its own complete bundle (own import map).
    fn nested_html(&mut self, path: &str, html: &str) -> Result<String> {
        let saved_modules = std::mem::take(&mut self.modules);
        let saved_external = self.external.len();
        self.stack.push(path.to_owned());
        let inner = RefCell::new(Bundler {
            source: self.source,
            options: self.options,
            nodes: std::mem::take(&mut self.nodes),
            held: std::mem::take(&mut self.held),
            absent: std::mem::take(&mut self.absent),
            refused: self.refused.take(),
            cache: std::mem::take(&mut self.cache),
            modules: BTreeMap::new(),
            external: Vec::new(),
            scripts: std::mem::take(&mut self.scripts),
            page_dir: dir_of(path).to_owned(),
            stack: std::mem::take(&mut self.stack),
            output_budget: self.output_budget,
        });
        let body = rewrite_html(&inner, path, html, self.stack.len());
        let mut inner = inner.into_inner();
        let head = inner.head_block();
        self.nodes = std::mem::take(&mut inner.nodes);
        self.held = std::mem::take(&mut inner.held);
        self.absent = std::mem::take(&mut inner.absent);
        self.refused = inner.refused.take();
        self.cache = std::mem::take(&mut inner.cache);
        self.stack = std::mem::take(&mut inner.stack);
        self.scripts = std::mem::take(&mut inner.scripts);
        self.output_budget = inner.output_budget;
        self.external.truncate(saved_external);
        self.external.append(&mut inner.external);
        self.modules = saved_modules;
        self.stack.pop();
        Ok(insert_head(&body?, &head))
    }

    /// The module's `data:` URL, empty while it is in progress;
    /// [`NO_MODULE`] for a file that is no script.
    fn embed_module(&mut self, path: &str) -> Result<Option<String>> {
        if let Some(entry) = self.modules.get(path) {
            // In progress (a cycle) or done: the import map resolves it.
            return Ok(entry.clone().or_else(|| Some(String::new())));
        }
        let Some((mime, bytes)) = self.load(path)? else {
            return Ok(self.in_place_of_absent(None));
        };
        if !is_script(&mime, path) {
            return Ok(Some(NO_MODULE.to_owned()));
        }
        self.held.insert(path.to_owned());
        self.modules.insert(path.to_owned(), None);
        let js = utf8(path, bytes)?;
        self.stack.push(path.to_owned());
        let out = self.rewrite_module(&js, dir_of(path));
        self.stack.pop();
        let out = out?;
        self.scan_script(&out);
        let url = data_url("text/javascript", out.as_bytes());
        self.charge(url.len())?;
        self.modules.insert(path.to_owned(), Some(url.clone()));
        Ok(Some(url))
    }

    /// Rewrites a module specifier; `None` keeps it.
    fn module_specifier(&mut self, spec: &str, base_dir: &str) -> Result<Option<String>> {
        let relative = spec.starts_with("./") || spec.starts_with("../") || spec.starts_with('/');
        if !relative {
            if matches!(classify(spec, base_dir), Ok(Reference::External(_))) {
                self.external.push(spec.to_owned());
            }
            return Ok(None);
        }
        match classify(spec, base_dir) {
            Ok(Reference::Local { path, .. }) => Ok(self.embed_module(&path)?.map(|url| {
                if url == NO_MODULE || url == NOT_THERE {
                    url
                } else {
                    format!("{PROJECT_MODULE_PREFIX}{path}")
                }
            })),
            Ok(_) => Ok(None),
            Err(url) => Ok(Some(self.outside(url, None))),
        }
    }

    fn rewrite_module(&mut self, js: &str, base_dir: &str) -> Result<String> {
        replace_all(&MODULE_RE, js, |caps| {
            let (Some(whole), Some(spec)) = (caps.get(0), caps.get(3).or_else(|| caps.get(5)))
            else {
                return Ok(None);
            };
            let Some(new_spec) = self.module_specifier(spec.as_str(), base_dir)? else {
                return Ok(None);
            };
            let text = whole.as_str();
            let (start, end) = (spec.start() - whole.start(), spec.end() - whole.start());
            Ok(Some(format!(
                "{}{new_spec}{}",
                &text[..start],
                &text[end..]
            )))
        })
    }

    fn rewrite_css(&mut self, css: &str, base_dir: &str) -> Result<String> {
        let css = CSS_COMMENT_RE.replace_all(css, "");
        let css = replace_all(&CSS_IMPORT_RE, &css, |caps| {
            let raw = caps
                .iter()
                .skip(1)
                .flatten()
                .next()
                .map_or("", |m| m.as_str());
            Ok(self
                .embed_ref(raw, base_dir, AssetKind::Css)?
                .map(|url| format!("@import url({url})")))
        })?;
        replace_all(&CSS_URL_RE, &css, |caps| {
            let raw = caps
                .get(2)
                .or_else(|| caps.get(3))
                .or_else(|| caps.get(4))
                .map_or("", |m| m.as_str());
            Ok(self
                .embed_ref(raw, base_dir, AssetKind::CssUrl)?
                .map(|url| format!("url({url})")))
        })
    }

    fn rewrite_srcset(&mut self, srcset: &str, base_dir: &str) -> Result<Option<String>> {
        let mut changed = false;
        let mut parts = Vec::new();
        for Candidate { url, descriptor } in candidates(srcset) {
            let url = match self.embed_ref(url, base_dir, AssetKind::Picture)? {
                Some(new) => {
                    changed = true;
                    let file = new.split('#').next();
                    if file == Some(NOTHING) || file == Some(NOT_THERE) {
                        continue; // the browser picks among the others
                    }
                    new
                }
                None => url.to_owned(),
            };
            parts.push(if descriptor.is_empty() {
                url
            } else {
                format!("{url} {descriptor}")
            });
        }
        Ok(changed.then(|| parts.join(", ")))
    }

    /// Import map plus the external-dependency manifest, for `<head>`.
    fn head_block(&self) -> String {
        let mut out = String::new();
        let imports: serde_json::Map<String, serde_json::Value> = self
            .modules
            .iter()
            .filter_map(|(path, url)| {
                url.as_ref().map(|u| {
                    (
                        format!("{PROJECT_MODULE_PREFIX}{path}"),
                        serde_json::Value::String(u.clone()),
                    )
                })
            })
            .collect();
        if !imports.is_empty() {
            let map = serde_json::json!({ "imports": imports });
            out.push_str("<script type=\"importmap\">");
            out.push_str(&script_safe_json(&map));
            out.push_str("</script>");
        }
        let mut external = self.external.clone();
        external.sort();
        external.dedup();
        let manifest = serde_json::json!({ "externalDependencies": external });
        out.push_str(&format!(
            "<script type=\"application/json\" id=\"{MANIFEST_ID}\">{}</script>",
            script_safe_json(&manifest)
        ));
        out
    }
}

fn utf8(path: &str, bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| StandaloneError::InvalidSource {
        path: path.to_owned(),
        message: "not UTF-8 text".to_owned(),
    })
}

/// JSON that cannot close the surrounding `<script>`.
fn script_safe_json(value: &serde_json::Value) -> String {
    value.to_string().replace("</", "<\\/")
}

fn insert_head(body: &str, head: &str) -> String {
    if let Some(i) = body.find(PLACEHOLDER) {
        let mut out = String::with_capacity(body.len() + head.len());
        out.push_str(&body[..i]);
        out.push_str(head);
        out.push_str(&body[i + PLACEHOLDER.len()..]);
        return out;
    }
    // No <head>: after the doctype, if any.
    let at = DOCTYPE_RE.find(body).map_or(0, |m| m.end());
    format!("{}{head}{}", &body[..at], &body[at..])
}

/// `Regex::replace_all` with a fallible closure; `Ok(None)` keeps the match.
fn replace_all<F>(re: &Regex, input: &str, mut f: F) -> Result<String>
where
    F: FnMut(&regex::Captures<'_>) -> Result<Option<String>>,
{
    let mut out = String::with_capacity(input.len());
    let mut last = 0;
    for caps in re.captures_iter(input) {
        let Some(m) = caps.get(0) else { continue };
        out.push_str(&input[last..m.start()]);
        match f(&caps)? {
            Some(replacement) => out.push_str(&replacement),
            None => out.push_str(m.as_str()),
        }
        last = m.end();
    }
    out.push_str(&input[last..]);
    Ok(out)
}

#[allow(clippy::unwrap_used)] // literal patterns
static CSS_COMMENT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").unwrap());
#[allow(clippy::unwrap_used)]
static CSS_IMPORT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)@import\s*(?:["']([^"']+)["']|url\(\s*(?:"([^"]*)"|'([^']*)'|([^)'"\s]+))\s*\))"#,
    )
    .unwrap()
});
#[allow(clippy::unwrap_used)]
static CSS_URL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)url\(\s*(?:(")([^"]*)"|'([^']*)'|([^)'"\s]+))\s*\)"#).unwrap()
});
#[allow(clippy::unwrap_used)]
static MODULE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(\bimport\s*(?:[\w$*{}\s,]+?\s*from\s*)?|\bexport\s*[\w$*{}\s,]+?\s*from\s*)(["'])([^"'\n]+)["']|\bimport\s*\(\s*(["'])([^"'\n]+)["']\s*\)"#,
    )
    .unwrap()
});
#[allow(clippy::unwrap_used)]
static DOCTYPE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*<!doctype[^>]*>").unwrap());

// ---------------------------------------------------------------------------
// HTML

/// lol_html handlers cannot return our error type; the first error is kept
/// here and a marker error stops the rewrite.
struct Failure;

impl std::fmt::Debug for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("standalone bundling failed")
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}
impl std::error::Error for Failure {}

/// Attributes that load a resource, per element.
const URL_ATTRS: &[(&str, &str, AssetKind)] = &[
    ("img", "src", AssetKind::Picture),
    ("source", "src", AssetKind::Media),
    ("video", "src", AssetKind::Media),
    ("video", "poster", AssetKind::Picture),
    ("audio", "src", AssetKind::Media),
    ("track", "src", AssetKind::Captions),
    ("embed", "src", AssetKind::Object),
    ("object", "data", AssetKind::Object),
    ("input", "src", AssetKind::Picture),
    ("image", "href", AssetKind::Picture),
    ("image", "xlink:href", AssetKind::Picture),
    ("iframe", "src", AssetKind::Frame),
];

const EMBED_LINK_RELS: &[&str] = &[
    "icon",
    "shortcut",
    "apple-touch-icon",
    "apple-touch-startup-image",
    "mask-icon",
    "manifest",
    "preload",
];

fn rewrite_html(
    cell: &RefCell<Bundler<'_>>,
    owner: &str,
    html: &str,
    depth: usize,
) -> Result<String> {
    let base_dir = RefCell::new(dir_of(owner).to_owned());
    let failure: RefCell<Option<StandaloneError>> = RefCell::new(None);
    let style_buf = RefCell::new(String::new());
    let script_buf = RefCell::new(String::new());
    let head_seen = RefCell::new(false);
    let inline_module = RefCell::new(false);
    let inline_scanned = RefCell::new(false);
    let _ = depth;

    let fail = |err: StandaloneError| -> Box<dyn std::error::Error + Send + Sync> {
        failure.borrow_mut().get_or_insert(err);
        Box::new(Failure)
    };

    let set_attr = |el: &mut Element<'_, '_>,
                    name: &str,
                    kind: AssetKind|
     -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let Some(raw) = el.get_attribute(name) else {
            return Ok(());
        };
        let dir = base_dir.borrow().clone();
        let new = cell
            .borrow_mut()
            .embed_ref(&raw, &dir, kind)
            .map_err(fail)?;
        if let Some(new) = new {
            el.set_attribute(name, &new)?;
        }
        Ok(())
    };

    let mut handlers = vec![
        element!("head", |el| {
            if !*head_seen.borrow() {
                *head_seen.borrow_mut() = true;
                el.prepend(PLACEHOLDER, ContentType::Html);
            }
            Ok(())
        }),
        element!("base[href]", |el| {
            let raw = el.get_attribute("href").unwrap_or_default();
            let reference = classify(&raw, &base_dir.borrow());
            if let Ok(Reference::Local { path, .. }) = reference {
                // `<base href="assets/">` names a directory.
                let dir = if raw.trim_end().ends_with('/') {
                    path
                } else {
                    dir_of(&path).to_owned()
                };
                cell.borrow_mut().page_dir.clone_from(&dir);
                *base_dir.borrow_mut() = dir;
            }
            el.remove();
            Ok(())
        }),
        element!("link[href]", |el| {
            let rel = el
                .get_attribute("rel")
                .unwrap_or_default()
                .to_ascii_lowercase();
            let rels: Vec<&str> = rel.split_ascii_whitespace().collect();
            if rels.contains(&"stylesheet") {
                return set_attr(el, "href", AssetKind::Css);
            }
            if rels.contains(&"modulepreload")
                || rels.contains(&"prefetch")
                || rels.contains(&"dns-prefetch")
                || rels.contains(&"preconnect")
            {
                // Hints only; the import map already carries local modules.
                let href = el.get_attribute("href").unwrap_or_default();
                let reference = classify(&href, &base_dir.borrow());
                if matches!(reference, Ok(Reference::Local { .. }) | Err(_)) {
                    el.remove();
                }
                return Ok(());
            }
            if rels.iter().any(|r| EMBED_LINK_RELS.contains(r)) {
                let kind = if rels.contains(&"preload") {
                    AssetKind::Preload
                } else if rels.contains(&"manifest") {
                    AssetKind::Manifest
                } else {
                    AssetKind::Picture
                };
                return set_attr(el, "href", kind);
            }
            Ok(())
        }),
        element!("script[src]", |el| {
            let module = el
                .get_attribute("type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("module"));
            if !module {
                return set_attr(el, "src", AssetKind::ClassicScript);
            }
            let raw = el.get_attribute("src").unwrap_or_default();
            let dir = base_dir.borrow().clone();
            let reference = classify(&raw, &dir);
            match reference {
                Ok(Reference::Local { path, .. }) => {
                    let url = cell.borrow_mut().embed_module(&path).map_err(fail)?;
                    if let Some(url) = url.filter(|u| !u.is_empty()) {
                        el.set_attribute("src", &url)?;
                    }
                }
                Ok(Reference::External(url)) => cell.borrow_mut().external.push(url),
                Ok(Reference::Keep) => {}
                Err(url) => {
                    let url = cell.borrow_mut().outside(url, None);
                    el.set_attribute("src", &url)?;
                }
            }
            Ok(())
        }),
        element!("img[srcset], source[srcset]", |el| {
            let Some(raw) = el.get_attribute("srcset") else {
                return Ok(());
            };
            let dir = base_dir.borrow().clone();
            let new = cell.borrow_mut().rewrite_srcset(&raw, &dir).map_err(fail)?;
            if let Some(new) = new {
                el.set_attribute("srcset", &new)?;
            }
            Ok(())
        }),
        element!("[style]", |el| {
            let Some(raw) = el.get_attribute("style") else {
                return Ok(());
            };
            if !raw.to_ascii_lowercase().contains("url(") {
                return Ok(());
            }
            let dir = base_dir.borrow().clone();
            let new = cell.borrow_mut().rewrite_css(&raw, &dir).map_err(fail)?;
            el.set_attribute("style", &new)?;
            Ok(())
        }),
        text!("style", |t| {
            style_buf.borrow_mut().push_str(t.as_str());
            if t.last_in_text_node() {
                let css = std::mem::take(&mut *style_buf.borrow_mut());
                let dir = base_dir.borrow().clone();
                let new = cell.borrow_mut().rewrite_css(&css, &dir).map_err(fail)?;
                t.replace(&new, ContentType::Html);
            } else {
                t.remove();
            }
            Ok(())
        }),
        element!("script", |el| {
            // Text handlers match on the start tag only; remember whether
            // this script's body is an inline module.
            *inline_module.borrow_mut() = !el.has_attribute("src")
                && el
                    .get_attribute("type")
                    .is_some_and(|t| t.trim().eq_ignore_ascii_case("module"));
            // Data the browser itself reads names files for others.
            *inline_scanned.borrow_mut() = !el.has_attribute("src")
                && !el.get_attribute("type").is_some_and(|t| {
                    let t = t.trim().to_ascii_lowercase();
                    ["importmap", "speculationrules", "application/ld+json"].contains(&t.as_str())
                });
            Ok(())
        }),
        text!("script", |t| {
            if !*inline_module.borrow() {
                if *inline_scanned.borrow() {
                    script_buf.borrow_mut().push_str(t.as_str());
                    if t.last_in_text_node() {
                        let js = std::mem::take(&mut *script_buf.borrow_mut());
                        cell.borrow_mut().scan_script(&js);
                    }
                }
                return Ok(());
            }
            script_buf.borrow_mut().push_str(t.as_str());
            if t.last_in_text_node() {
                let js = std::mem::take(&mut *script_buf.borrow_mut());
                let dir = base_dir.borrow().clone();
                let new = cell.borrow_mut().rewrite_module(&js, &dir).map_err(fail)?;
                cell.borrow_mut().scan_script(&new);
                t.replace(&new, ContentType::Html);
            } else {
                t.remove();
            }
            Ok(())
        }),
    ];
    if !cell.borrow().options.lenient {
        // Handlers written in attributes, and the `data-src` a script copies
        // into `src` later: neither is a load the walk embeds.
        handlers.push(element!("*", |el| {
            for attr in el.attributes() {
                let name = attr.name();
                if name.starts_with("on") || name.starts_with("data-") {
                    let value = attr
                        .value()
                        .replace("&quot;", "\"")
                        .replace("&#39;", "'")
                        .replace("&amp;", "&");
                    cell.borrow_mut().scan_script(&value);
                }
            }
            Ok(())
        }));
    }
    for (selector, attr, kind) in URL_ATTRS {
        let (attr, kind) = (*attr, *kind);
        let set_attr = &set_attr;
        handlers.push(element!(*selector, move |el| set_attr(el, attr, kind)));
    }

    let settings = handlers.into_iter().fold(
        RewriteStrSettings::new().with_strict(false),
        RewriteStrSettings::append_element_content_handler,
    );
    let out = rewrite_str(html, settings);
    match (out, failure.into_inner()) {
        (_, Some(err)) => Err(err),
        (Ok(out), None) => Ok(out),
        (Err(err), None) => Err(StandaloneError::InvalidSource {
            path: owner.to_owned(),
            message: err.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_collapses_dots_and_rejects_escape() {
        assert_eq!(normalize("a/./b/../c.css").as_deref(), Some("a/c.css"));
        assert_eq!(normalize("../x"), None);
        assert_eq!(normalize("/a//b").as_deref(), Some("a/b"));
    }

    #[test]
    fn classify_references() {
        assert_eq!(classify("#top", "").ok(), Some(Reference::Keep));
        assert_eq!(
            classify("data:image/png;base64,AA", "").ok(),
            Some(Reference::Keep)
        );
        assert_eq!(
            classify("https://cdn.example/x.js", "").ok(),
            Some(Reference::External("https://cdn.example/x.js".to_owned()))
        );
        assert_eq!(
            classify("img/a%20b.png?v=1#f", "pages").ok(),
            Some(Reference::Local {
                path: "pages/img/a b.png".to_owned(),
                fragment: "#f".to_owned()
            })
        );
        assert_eq!(
            classify("/root.css", "pages").ok(),
            Some(Reference::Local {
                path: "root.css".to_owned(),
                fragment: String::new()
            })
        );
        assert!(classify("../../etc/passwd", "a").is_err());
    }

    #[test]
    fn percent_decode_handles_bad_escapes() {
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }
}
