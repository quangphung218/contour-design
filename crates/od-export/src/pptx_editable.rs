//! Editable PPTX (spec 1.3 "PPTX (editable)"): each slide's laid-out DOM
//! becomes native PowerPoint objects (text boxes with runs, filled or
//! outlined shapes, embedded pictures) instead of one screenshot.
//!
//! The browser side ([`LAYOUT_SCRIPT`], run by the renderer on each shown
//! slide) measures the DOM into a [`SlideLayout`]; [`layouts_to_pptx`]
//! writes the OOXML. Coordinates are CSS pixels relative to the slide box.

use crate::pptx::{
    EMPTY_TREE, NS, R_DOC, SLIDE_WIDTH_EMU, THEME, XML_DECL, escape, rels, slide_height,
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::io::{Cursor, Write};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// One measured slide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlideLayout {
    pub width: f64,
    pub height: f64,
    /// CSS colour of the slide background.
    #[serde(default)]
    pub background: Option<String>,
    /// The page's `lang` (`<html lang>`, or the nearest `[lang]` above the
    /// slide); every run is marked with it, `en-US` when absent.
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub elements: Vec<Element>,
}

/// One side of a CSS border: `None` in [`Element::Shape::sides`] when that
/// side draws nothing (no width, `none`/`hidden`, transparent).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BorderSide {
    pub color: String,
    /// CSS pixels.
    pub width: f64,
}

/// A box in slide pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Element {
    /// A filled and/or outlined rectangle (rounded with `radius`).
    Shape {
        #[serde(flatten)]
        rect: Rect,
        #[serde(default)]
        fill: Option<String>,
        #[serde(default)]
        line: Option<String>,
        #[serde(default, rename = "lineWidth")]
        line_width: f64,
        #[serde(default)]
        radius: f64,
        /// The four border sides, top, right, bottom, left. When given they
        /// replace `line`: four equal sides outline the shape, otherwise
        /// each drawn side is a line of its own.
        #[serde(default)]
        sides: Vec<Option<BorderSide>>,
    },
    /// A text box; `\n` inside a run starts a new paragraph.
    Text {
        #[serde(flatten)]
        rect: Rect,
        #[serde(default)]
        paragraphs: Vec<Paragraph>,
        /// `top`, `middle` or `bottom`.
        #[serde(default)]
        valign: Option<String>,
    },
    /// A picture from a `data:` URL (PNG, JPEG or GIF).
    Image {
        #[serde(flatten)]
        rect: Rect,
        src: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Paragraph {
    /// `left`, `center`, `right` or `justify`.
    #[serde(default)]
    pub align: Option<String>,
    /// Line height as a multiple of the font size.
    #[serde(default, rename = "lineHeight")]
    pub line_height: Option<f64>,
    /// The list marker in front of the paragraph (`<li>`, `::before`).
    #[serde(default)]
    pub bullet: Option<Bullet>,
    #[serde(default)]
    pub runs: Vec<TextRun>,
}

/// A list marker: a character (`•`) or a numbering scheme.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bullet {
    /// The marker of an unordered item.
    #[serde(default)]
    pub char: Option<String>,
    /// OOXML auto-numbering (`arabicPeriod`, `alphaLcPeriod` …) of an
    /// ordered item; wins over `char`.
    #[serde(default)]
    pub scheme: Option<String>,
    /// The number of this item in its list.
    #[serde(default = "first_number")]
    pub start: u32,
    #[serde(default)]
    pub color: Option<String>,
    /// CSS pixels from the box's left edge to the text; the marker hangs in
    /// that space.
    #[serde(default)]
    pub indent: f64,
}

fn first_number() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextRun {
    pub text: String,
    /// CSS pixels.
    #[serde(default = "default_size")]
    pub size: f64,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
    /// A family name, or the CSS `font-family` list as computed; see
    /// [`pick_font`].
    #[serde(default)]
    pub font: Option<String>,
}

fn default_size() -> f64 {
    16.0
}

#[derive(Debug, thiserror::Error)]
pub enum EditableError {
    #[error("no slides")]
    Empty,
    #[error("slide {0} has no size")]
    BadSize(usize),
    #[error(transparent)]
    Zip(#[from] zip::result::ZipError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// A parsed CSS colour: `RRGGBB` plus alpha in 0..=1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub hex: [u8; 3],
    pub alpha: f64,
}

/// `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb()` and `rgba()`: what the layout
/// script sends, as it turns `oklch()`, `lab()`, `color()` and the rest into
/// `rgb()` in the browser first. `None` for anything else or fully
/// transparent colours.
#[must_use]
pub fn parse_color(css: &str) -> Option<Color> {
    let s = css.trim();
    let color = if let Some(hex) = s.strip_prefix('#') {
        let digits: Vec<u8> = hex
            .chars()
            .map(|c| c.to_digit(16).and_then(|d| u8::try_from(d).ok()))
            .collect::<Option<_>>()?;
        match digits.len() {
            3 => Color {
                hex: [digits[0] * 17, digits[1] * 17, digits[2] * 17],
                alpha: 1.0,
            },
            6 | 8 => {
                let byte = |i: usize| digits[i] * 16 + digits[i + 1];
                Color {
                    hex: [byte(0), byte(2), byte(4)],
                    alpha: if digits.len() == 8 {
                        f64::from(byte(6)) / 255.0
                    } else {
                        1.0
                    },
                }
            }
            _ => return None,
        }
    } else {
        let inner = s
            .strip_prefix("rgba(")
            .or_else(|| s.strip_prefix("rgb("))?
            .strip_suffix(')')?;
        let parts: Vec<&str> = inner
            .split([',', ' ', '/'])
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() < 3 {
            return None;
        }
        let channel = |p: &str| -> Option<u8> {
            let v: f64 = p.parse().ok()?;
            // Clamped to 0..=255 first, so the cast cannot truncate.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Some(v.clamp(0.0, 255.0).round() as u8)
        };
        let alpha = match parts.get(3) {
            Some(a) if a.ends_with('%') => a.trim_end_matches('%').parse::<f64>().ok()? / 100.0,
            Some(a) => a.parse::<f64>().ok()?,
            None => 1.0,
        };
        Color {
            hex: [channel(parts[0])?, channel(parts[1])?, channel(parts[2])?],
            alpha: alpha.clamp(0.0, 1.0),
        }
    };
    (color.alpha > 0.001).then_some(color)
}

fn solid_fill(c: Color) -> String {
    let [r, g, b] = c.hex;
    if c.alpha >= 0.999 {
        format!(r#"<a:solidFill><a:srgbClr val="{r:02X}{g:02X}{b:02X}"/></a:solidFill>"#)
    } else {
        format!(
            r#"<a:solidFill><a:srgbClr val="{r:02X}{g:02X}{b:02X}"><a:alpha val="{}"/></a:srgbClr></a:solidFill>"#,
            pct(c.alpha)
        )
    }
}

/// 0..=1 as OOXML thousandths of a percent.
fn pct(v: f64) -> i64 {
    // Bounded by the clamp.
    #[allow(clippy::cast_possible_truncation)]
    let out = (v.clamp(0.0, 1.0) * 100_000.0).round() as i64;
    out
}

/// Pixel → EMU conversion for one deck.
#[derive(Debug, Clone, Copy)]
struct Scale {
    emu_per_px: f64,
    /// Font points per CSS pixel.
    pt_per_px: f64,
}

impl Scale {
    fn emu(self, px: f64) -> i64 {
        // Slide coordinates are bounded by the slide size (≤ 51 206 400 EMU).
        #[allow(clippy::cast_possible_truncation)]
        let out = (px * self.emu_per_px).round() as i64;
        out
    }

    fn extent(self, px: f64) -> i64 {
        self.emu(px.max(0.0)).max(1)
    }

    /// Hundredths of a point, as `sz` wants; at least 1 pt.
    fn font_size(self, px: f64) -> i64 {
        #[allow(clippy::cast_possible_truncation)]
        let out = (px * self.pt_per_px * 100.0).round() as i64;
        out.clamp(100, 400_000)
    }
}

/// Text safe for XML 1.0 (no control characters) and escaped.
fn xml_text(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\t')
        .collect();
    escape(&clean).replace('\'', "&apos;")
}

fn xfrm(scale: Scale, r: Rect) -> String {
    format!(
        r#"<a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm>"#,
        scale.emu(r.x),
        scale.emu(r.y),
        scale.extent(r.w),
        scale.extent(r.h)
    )
}

fn shape_xml(
    id: usize,
    scale: Scale,
    rect: Rect,
    fill: Option<Color>,
    line: Option<(Color, f64)>,
    radius: f64,
) -> String {
    let short = rect.w.min(rect.h).max(1.0);
    let geom = if radius > 0.5 {
        let adj = (radius / short).min(0.5) * 100_000.0;
        // ≤ 50 000 by the min above.
        #[allow(clippy::cast_possible_truncation)]
        let adj = adj.round() as i64;
        format!(
            r#"<a:prstGeom prst="roundRect"><a:avLst><a:gd name="adj" fmla="val {adj}"/></a:avLst></a:prstGeom>"#
        )
    } else {
        r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#.to_owned()
    };
    let fill = fill.map_or_else(|| "<a:noFill/>".to_owned(), solid_fill);
    let line = match line {
        Some((c, w)) => format!(r#"<a:ln w="{}">{}</a:ln>"#, scale.extent(w), solid_fill(c)),
        None => "<a:ln><a:noFill/></a:ln>".to_owned(),
    };
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="Shape {id}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{}{geom}{fill}{line}</p:spPr></p:sp>"#,
        xfrm(scale, rect)
    )
}

/// Where a border side sits on its box: top, right, bottom, left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Top,
    Right,
    Bottom,
    Left,
}

const SIDES: [Side; 4] = [Side::Top, Side::Right, Side::Bottom, Side::Left];

/// A drawn border: colour and width in CSS pixels.
type Stroke = (Color, f64);

/// How a box's border is drawn: one outline when all four sides are the
/// same, else a line per drawn side (a `border-top` alone must not come out
/// as a closed frame).
fn border_parts(sides: &[Option<BorderSide>]) -> (Option<Stroke>, Vec<(Side, Color, f64)>) {
    let drawn: Vec<Option<Stroke>> = sides
        .iter()
        .take(4)
        .map(|s| {
            let s = s.as_ref()?;
            let c = parse_color(&s.color)?;
            (s.width.is_finite() && s.width > 0.0).then_some((c, s.width))
        })
        .collect();
    let same = |a: &Stroke, b: &Stroke| {
        a.0.hex == b.0.hex && (a.0.alpha - b.0.alpha).abs() < 0.002 && (a.1 - b.1).abs() < 0.01
    };
    if drawn.len() == 4
        && let Some(first) = drawn[0]
        && drawn.iter().all(|d| d.is_some_and(|d| same(&d, &first)))
    {
        return (Some(first), Vec::new());
    }
    let lines = SIDES
        .iter()
        .zip(&drawn)
        .filter_map(|(side, d)| d.map(|(c, w)| (*side, c, w)))
        .collect();
    (None, lines)
}

/// One border side as a straight line through the middle of the side's
/// strip, with flat ends so it stops at the box's corners.
fn line_xml(id: usize, scale: Scale, r: Rect, side: Side, color: Color, width: f64) -> String {
    let half = width / 2.0;
    let (x, y, cx, cy) = match side {
        Side::Top => (r.x, r.y + half, r.w, 0.0),
        Side::Bottom => (r.x, r.y + r.h - half, r.w, 0.0),
        Side::Left => (r.x + half, r.y, 0.0, r.h),
        Side::Right => (r.x + r.w - half, r.y, 0.0, r.h),
    };
    format!(
        r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="{id}" name="Line {id}"/><p:cNvCxnSpPr/><p:nvPr/></p:nvCxnSpPr><p:spPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="line"><a:avLst/></a:prstGeom><a:ln w="{}" cap="flat">{}</a:ln></p:spPr></p:cxnSp>"#,
        scale.emu(x),
        scale.emu(y),
        scale.emu(cx.max(0.0)),
        scale.emu(cy.max(0.0)),
        scale.extent(width),
        solid_fill(color)
    )
}

/// CSS generic families and system-font keywords: no office app has a font
/// by these names, so they are skipped for the first real family.
fn is_generic_family(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(
        n.as_str(),
        "-apple-system"
            | "system-ui"
            | "blinkmacsystemfont"
            | "sans-serif"
            | "serif"
            | "monospace"
            | "cursive"
            | "fantasy"
            | "math"
            | "emoji"
            | "fangsong"
            | "inherit"
            | "initial"
            | "unset"
            | "revert"
    ) || n.starts_with("ui-")
}

/// The first real family of a CSS `font-family` list (quoted or not),
/// skipping generic keywords; `None` leaves the theme font in charge.
#[must_use]
pub fn pick_font(list: &str) -> Option<String> {
    let mut names = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    for c in list.chars() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, ',') => names.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    names.push(current);
    names
        .into_iter()
        .map(|n| n.trim().to_owned())
        .find(|n| !n.is_empty() && !is_generic_family(n))
}

/// The OOXML language tag for a page `lang`: `vi` → `vi-VN`, `pt-br` →
/// `pt-BR`; `en-US` when absent or not a language tag.
#[must_use]
pub fn ooxml_lang(lang: Option<&str>) -> String {
    const REGIONS: &[(&str, &str)] = &[
        ("ar", "SA"),
        ("cs", "CZ"),
        ("da", "DK"),
        ("de", "DE"),
        ("el", "GR"),
        ("en", "US"),
        ("es", "ES"),
        ("fi", "FI"),
        ("fr", "FR"),
        ("he", "IL"),
        ("hi", "IN"),
        ("hu", "HU"),
        ("id", "ID"),
        ("it", "IT"),
        ("ja", "JP"),
        ("ko", "KR"),
        ("ms", "MY"),
        ("nb", "NO"),
        ("nl", "NL"),
        ("pl", "PL"),
        ("pt", "BR"),
        ("ro", "RO"),
        ("ru", "RU"),
        ("sv", "SE"),
        ("th", "TH"),
        ("tr", "TR"),
        ("uk", "UA"),
        ("vi", "VN"),
        ("zh", "CN"),
    ];
    let fallback = || "en-US".to_owned();
    let Some(tag) = lang.map(str::trim).filter(|t| !t.is_empty()) else {
        return fallback();
    };
    let mut parts = tag.split(['-', '_']);
    let primary = parts.next().unwrap_or_default().to_ascii_lowercase();
    if !(2..=3).contains(&primary.len()) || !primary.bytes().all(|b| b.is_ascii_lowercase()) {
        return fallback();
    }
    let region = parts
        .find(|p| {
            (p.len() == 2 && p.bytes().all(|b| b.is_ascii_alphabetic()))
                || (p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(str::to_ascii_uppercase)
        .or_else(|| {
            REGIONS
                .iter()
                .find(|(l, _)| *l == primary)
                .map(|(_, r)| (*r).to_owned())
        });
    match region {
        Some(r) => format!("{primary}-{r}"),
        None => primary,
    }
}

/// OOXML auto-numbering schemes a [`Bullet`] may name.
const NUMBER_SCHEMES: &[&str] = &[
    "arabicPeriod",
    "arabicParenR",
    "alphaLcPeriod",
    "alphaUcPeriod",
    "alphaLcParenR",
    "alphaUcParenR",
    "romanLcPeriod",
    "romanUcPeriod",
];

/// `<a:pPr>` attributes and leading children for a list item: the text
/// starts `indent` in and the marker hangs before it. Without a marker (a
/// line after a `<br>` inside the item) the text keeps the indent.
fn bullet_xml(scale: Scale, b: &Bullet) -> (String, String) {
    let indent = scale.emu(b.indent.max(0.0));
    let scheme = b.scheme.as_deref().filter(|s| NUMBER_SCHEMES.contains(s));
    let ch = b.char.as_deref().map(str::trim).filter(|c| !c.is_empty());
    if scheme.is_none() && ch.is_none() {
        return (
            format!(r#" marL="{indent}" indent="0""#),
            "<a:buNone/>".to_owned(),
        );
    }
    let mut children = String::new();
    if let Some(c) = b.color.as_deref().and_then(parse_color) {
        let [r, g, b] = c.hex;
        let _ = write!(
            children,
            r#"<a:buClr><a:srgbClr val="{r:02X}{g:02X}{b:02X}"/></a:buClr>"#
        );
    }
    if let Some(s) = scheme {
        let _ = write!(
            children,
            r#"<a:buAutoNum type="{s}" startAt="{}"/>"#,
            b.start.max(1)
        );
    } else if let Some(c) = ch {
        let _ = write!(
            children,
            r#"<a:buFont typeface="Arial"/><a:buChar char="{}"/>"#,
            xml_text(c)
        );
    }
    (format!(r#" marL="{indent}" indent="-{indent}""#), children)
}

/// Splits runs on `\n` into extra paragraphs with the same formatting.
fn split_lines(paragraphs: &[Paragraph]) -> Vec<Paragraph> {
    let mut out = Vec::new();
    for p in paragraphs {
        let mut current = Paragraph {
            align: p.align.clone(),
            line_height: p.line_height,
            bullet: p.bullet.clone(),
            runs: Vec::new(),
        };
        // Lines after the first keep the item's indent, not its marker.
        let rest = p.bullet.as_ref().map(|b| Bullet {
            char: None,
            scheme: None,
            ..b.clone()
        });
        for run in &p.runs {
            let mut pieces = run.text.split('\n').peekable();
            while let Some(piece) = pieces.next() {
                if !piece.is_empty() {
                    current.runs.push(TextRun {
                        text: piece.to_owned(),
                        ..run.clone()
                    });
                }
                if pieces.peek().is_some() {
                    let next = Paragraph {
                        align: p.align.clone(),
                        line_height: p.line_height,
                        bullet: rest.clone(),
                        runs: Vec::new(),
                    };
                    out.push(std::mem::replace(&mut current, next));
                }
            }
        }
        out.push(current);
    }
    out
}

fn run_xml(scale: Scale, run: &TextRun, lang: &str) -> String {
    let mut props = format!(
        r#"<a:rPr lang="{lang}" sz="{}" b="{}" i="{}"{} dirty="0">"#,
        scale.font_size(run.size),
        u8::from(run.bold),
        u8::from(run.italic),
        if run.underline { r#" u="sng""# } else { "" },
    );
    if let Some(c) = run.color.as_deref().and_then(parse_color) {
        props.push_str(&solid_fill(c));
    }
    if let Some(font) = run.font.as_deref().and_then(pick_font) {
        let font = xml_text(&font);
        let _ = write!(
            props,
            r#"<a:latin typeface="{font}"/><a:ea typeface="{font}"/><a:cs typeface="{font}"/>"#
        );
    }
    props.push_str("</a:rPr>");
    format!("<a:r>{props}<a:t>{}</a:t></a:r>", xml_text(&run.text))
}

fn text_xml(
    id: usize,
    scale: Scale,
    rect: Rect,
    paragraphs: &[Paragraph],
    valign: Option<&str>,
    lang: &str,
) -> String {
    let anchor = match valign {
        Some("middle") => "ctr",
        Some("bottom") => "b",
        _ => "t",
    };
    let mut body = String::new();
    for p in split_lines(paragraphs) {
        let algn = match p.align.as_deref() {
            Some("center") => "ctr",
            Some("right" | "end") => "r",
            Some("justify") => "just",
            _ => "l",
        };
        let (list_attrs, list_children) = p
            .bullet
            .as_ref()
            .map(|b| bullet_xml(scale, b))
            .unwrap_or_default();
        let _ = write!(body, r#"<a:p><a:pPr{list_attrs} algn="{algn}">"#);
        if let Some(lh) = p.line_height.filter(|l| *l > 0.0) {
            // PowerPoint's 100 % is about 1.2× the font size.
            // Clamped to 10 %..500 %, so the cast cannot truncate.
            #[allow(clippy::cast_possible_truncation)]
            let val = (lh / 1.2 * 100_000.0).clamp(10_000.0, 500_000.0).round() as i64;
            let _ = write!(body, r#"<a:lnSpc><a:spcPct val="{val}"/></a:lnSpc>"#);
        }
        body.push_str(&list_children);
        body.push_str("</a:pPr>");
        let size = p.runs.first().map_or(default_size(), |r| r.size);
        for run in &p.runs {
            body.push_str(&run_xml(scale, run, lang));
        }
        let _ = write!(
            body,
            r#"<a:endParaRPr lang="{lang}" sz="{}" dirty="0"/></a:p>"#,
            scale.font_size(size)
        );
    }
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="Text {id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr>{}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" anchor="{anchor}"><a:noAutofit/></a:bodyPr><a:lstStyle/>{body}</p:txBody></p:sp>"#,
        xfrm(scale, rect)
    )
}

fn picture_xml(id: usize, scale: Scale, rect: Rect, rid: &str) -> String {
    format!(
        r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="Picture {id}"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#,
        xfrm(scale, rect)
    )
}

/// Decodes a `data:image/{png,jpeg,gif};base64,…` URL to (extension, bytes).
#[must_use]
pub fn decode_data_image(src: &str) -> Option<(&'static str, Vec<u8>)> {
    let rest = src.trim().strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    if !meta.ends_with(";base64") {
        return None;
    }
    let ext = match meta
        .trim_end_matches(";base64")
        .to_ascii_lowercase()
        .as_str()
    {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpeg",
        "image/gif" => "gif",
        _ => return None,
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .ok()?;
    (!bytes.is_empty()).then_some((ext, bytes))
}

struct Media {
    name: String,
    bytes: Vec<u8>,
}

/// One slide's XML plus the pictures it embeds.
fn slide_xml(layout: &SlideLayout, scale: Scale, slide_no: usize) -> (String, Vec<Media>) {
    let mut tree = String::new();
    let mut media = Vec::new();
    let mut id = 2;
    let lang = ooxml_lang(layout.lang.as_deref());
    for el in &layout.elements {
        match el {
            Element::Shape {
                rect,
                fill,
                line,
                line_width,
                radius,
                sides,
            } => {
                let fill = fill.as_deref().and_then(parse_color);
                let (line, edges) = if sides.is_empty() {
                    let line = line
                        .as_deref()
                        .and_then(parse_color)
                        .filter(|_| *line_width > 0.0)
                        .map(|c| (c, *line_width));
                    (line, Vec::new())
                } else {
                    border_parts(sides)
                };
                if fill.is_some() || line.is_some() {
                    tree.push_str(&shape_xml(id, scale, *rect, fill, line, *radius));
                    id += 1;
                }
                for (side, color, width) in edges {
                    tree.push_str(&line_xml(id, scale, *rect, side, color, width));
                    id += 1;
                }
                continue;
            }
            Element::Text {
                rect,
                paragraphs,
                valign,
            } => {
                if paragraphs
                    .iter()
                    .all(|p| p.runs.iter().all(|r| r.text.trim().is_empty()))
                {
                    continue;
                }
                tree.push_str(&text_xml(
                    id,
                    scale,
                    *rect,
                    paragraphs,
                    valign.as_deref(),
                    &lang,
                ));
            }
            Element::Image { rect, src } => {
                let Some((ext, bytes)) = decode_data_image(src) else {
                    continue;
                };
                let rid = format!("rId{}", media.len() + 2);
                media.push(Media {
                    name: format!("slide{slide_no}-image{}.{ext}", media.len() + 1),
                    bytes,
                });
                tree.push_str(&picture_xml(id, scale, *rect, &rid));
            }
        }
        id += 1;
    }
    let bg = layout
        .background
        .as_deref()
        .and_then(parse_color)
        .map(|c| {
            format!(
                "<p:bg><p:bgPr>{}<a:effectLst/></p:bgPr></p:bg>",
                solid_fill(c)
            )
        })
        .unwrap_or_default();
    let xml = format!(
        r#"{XML_DECL}<p:sld {NS}><p:cSld>{bg}<p:spTree>{EMPTY_TREE}{tree}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#
    );
    (xml, media)
}

/// Builds an editable .pptx with one slide per layout. The slide size
/// follows the first layout's aspect ratio.
///
/// # Errors
/// [`EditableError::Empty`], [`EditableError::BadSize`], zip errors.
pub fn layouts_to_pptx(layouts: &[SlideLayout], title: &str) -> Result<Vec<u8>, EditableError> {
    layouts_to_pptx_with_notes(layouts, title, &[])
}

/// [`layouts_to_pptx`] with the deck's speaker notes, one per slide by
/// place (#440): each slide with a note gets a notes page.
///
/// # Errors
/// As [`layouts_to_pptx`].
pub fn layouts_to_pptx_with_notes(
    layouts: &[SlideLayout],
    title: &str,
    notes: &[String],
) -> Result<Vec<u8>, EditableError> {
    let first = layouts.first().ok_or(EditableError::Empty)?;
    for (i, l) in layouts.iter().enumerate() {
        if !(l.width.is_finite() && l.height.is_finite() && l.width >= 1.0 && l.height >= 1.0) {
            return Err(EditableError::BadSize(i + 1));
        }
    }
    // Rounded to whole pixels only to pick the slide aspect ratio.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (w, h) = (first.width.round() as u32, first.height.round() as u32);
    let cx = SLIDE_WIDTH_EMU;
    let cy = slide_height(w, h);
    #[allow(clippy::cast_precision_loss)]
    let emu_per_px = cx as f64 / first.width;
    let scale = Scale {
        emu_per_px,
        pt_per_px: emu_per_px / 12_700.0,
    };
    let n = layouts.len();
    let notes = crate::pptx_notes::per_slide(notes, n);
    // The notes master's rel in the presentation's, after the slides'.
    let notes_rid = format!("rId{}", n + 3);

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut put = |name: &str, body: &[u8], o: SimpleFileOptions| -> Result<(), EditableError> {
        zip.start_file(name, o)?;
        zip.write_all(body)?;
        Ok(())
    };

    let slides: Vec<(String, Vec<Media>)> = layouts
        .iter()
        .enumerate()
        .map(|(i, l)| slide_xml(l, scale, i + 1))
        .collect();

    let mut types = format!(
        r#"{XML_DECL}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpeg" ContentType="image/jpeg"/><Default Extension="gif" ContentType="image/gif"/><Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/><Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/><Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/><Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>"#
    );
    for i in 1..=n {
        let _ = write!(
            types,
            r#"<Override PartName="/ppt/slides/slide{i}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>"#
        );
    }
    if let Some(notes) = &notes {
        types.push_str(&crate::pptx_notes::content_types(notes));
    }
    types.push_str("</Types>");
    put("[Content_Types].xml", types.as_bytes(), opts)?;
    put(
        "_rels/.rels",
        rels(&[
            ("rId1", format!("{R_DOC}/officeDocument"), "ppt/presentation.xml".into()),
            (
                "rId2",
                "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties".into(),
                "docProps/core.xml".into(),
            ),
            ("rId3", format!("{R_DOC}/extended-properties"), "docProps/app.xml".into()),
        ])
        .as_bytes(),
        opts,
    )?;
    put(
        "docProps/core.xml",
        format!(
            r#"{XML_DECL}<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{}</dc:title><dc:creator>Contour</dc:creator></cp:coreProperties>"#,
            xml_text(title)
        )
        .as_bytes(),
        opts,
    )?;
    put(
        "docProps/app.xml",
        format!(
            r#"{XML_DECL}<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>Contour</Application><Slides>{n}</Slides></Properties>"#
        )
        .as_bytes(),
        opts,
    )?;

    let mut presentation = format!(
        r#"{XML_DECL}<p:presentation {NS} saveSubsetFonts="1"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>"#
    );
    if notes.is_some() {
        presentation.push_str(&crate::pptx_notes::master_list(&notes_rid));
    }
    presentation.push_str("<p:sldIdLst>");
    let mut pres_rels: Vec<(String, String, String)> = vec![
        (
            "rId1".into(),
            format!("{R_DOC}/slideMaster"),
            "slideMasters/slideMaster1.xml".into(),
        ),
        (
            "rId2".into(),
            format!("{R_DOC}/theme"),
            "theme/theme1.xml".into(),
        ),
    ];
    for i in 1..=n {
        let rid = format!("rId{}", i + 2);
        let _ = write!(presentation, r#"<p:sldId id="{}" r:id="{rid}"/>"#, 255 + i);
        pres_rels.push((
            rid,
            format!("{R_DOC}/slide"),
            format!("slides/slide{i}.xml"),
        ));
    }
    if notes.is_some() {
        pres_rels.push(crate::pptx_notes::master_rel(&notes_rid));
    }
    let _ = write!(
        presentation,
        r#"</p:sldIdLst><p:sldSz cx="{cx}" cy="{cy}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#
    );
    put("ppt/presentation.xml", presentation.as_bytes(), opts)?;
    let pres_rels: Vec<(&str, String, String)> = pres_rels
        .iter()
        .map(|(id, k, t)| (id.as_str(), k.clone(), t.clone()))
        .collect();
    put(
        "ppt/_rels/presentation.xml.rels",
        rels(&pres_rels).as_bytes(),
        opts,
    )?;
    put(
        "ppt/slideMasters/slideMaster1.xml",
        format!(
            r#"{XML_DECL}<p:sldMaster {NS}><p:cSld><p:spTree>{EMPTY_TREE}</p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#
        )
        .as_bytes(),
        opts,
    )?;
    put(
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        rels(&[
            (
                "rId1",
                format!("{R_DOC}/slideLayout"),
                "../slideLayouts/slideLayout1.xml".into(),
            ),
            (
                "rId2",
                format!("{R_DOC}/theme"),
                "../theme/theme1.xml".into(),
            ),
        ])
        .as_bytes(),
        opts,
    )?;
    put(
        "ppt/slideLayouts/slideLayout1.xml",
        format!(
            r#"{XML_DECL}<p:sldLayout {NS} type="blank" preserve="1"><p:cSld name="Blank"><p:spTree>{EMPTY_TREE}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#
        )
        .as_bytes(),
        opts,
    )?;
    put(
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
        rels(&[(
            "rId1",
            format!("{R_DOC}/slideMaster"),
            "../slideMasters/slideMaster1.xml".into(),
        )])
        .as_bytes(),
        opts,
    )?;
    put("ppt/theme/theme1.xml", THEME.as_bytes(), opts)?;
    for (name, xml) in notes.iter().flat_map(|n| crate::pptx_notes::parts(n)) {
        put(&name, xml.as_bytes(), opts)?;
    }

    for (i, (xml, media)) in slides.iter().enumerate() {
        let i = i + 1;
        put(&format!("ppt/slides/slide{i}.xml"), xml.as_bytes(), opts)?;
        let mut entries: Vec<(String, String, String)> = vec![(
            "rId1".into(),
            format!("{R_DOC}/slideLayout"),
            "../slideLayouts/slideLayout1.xml".into(),
        )];
        for (k, m) in media.iter().enumerate() {
            entries.push((
                format!("rId{}", k + 2),
                format!("{R_DOC}/image"),
                format!("../media/{}", m.name),
            ));
        }
        let notes_rid = format!("rId{}", media.len() + 2);
        entries.extend(
            notes
                .as_deref()
                .and_then(|n| crate::pptx_notes::slide_rel(n, i, &notes_rid)),
        );
        let entries: Vec<(&str, String, String)> = entries
            .iter()
            .map(|(id, k, t)| (id.as_str(), k.clone(), t.clone()))
            .collect();
        put(
            &format!("ppt/slides/_rels/slide{i}.xml.rels"),
            rels(&entries).as_bytes(),
            opts,
        )?;
        for m in media {
            put(&format!("ppt/media/{}", m.name), &m.bytes, stored)?;
        }
    }
    Ok(zip.finish()?.into_inner())
}

/// Page script that measures the slide pinned at the viewport's top-left
/// (after the renderer's "show slide") into a [`SlideLayout`] JSON value.
/// Pictures (`<img>`, inline `<svg>`, `<canvas>`) are re-encoded through a
/// canvas into PNG `data:` URLs; text keeps its runs and styling.
pub const LAYOUT_SCRIPT: &str = include_str!("pptx_layout.js");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        let c = parse_color("rgb(255, 0, 16)").unwrap();
        assert_eq!((c.hex, c.alpha), ([255, 0, 16], 1.0));
        let c = parse_color("rgba(0, 0, 0, 0.5)").unwrap();
        assert!((c.alpha - 0.5).abs() < 1e-9);
        assert_eq!(parse_color("#abc").unwrap().hex, [0xaa, 0xbb, 0xcc]);
        assert_eq!(parse_color("#11223380").unwrap().hex, [0x11, 0x22, 0x33]);
        assert!(parse_color("rgba(0, 0, 0, 0)").is_none());
        assert!(parse_color("transparent").is_none());
        assert!(parse_color("#12").is_none());
        assert_eq!(
            solid_fill(parse_color("rgba(16,32,48,0.25)").unwrap()),
            r#"<a:solidFill><a:srgbClr val="102030"><a:alpha val="25000"/></a:srgbClr></a:solidFill>"#
        );
    }

    #[test]
    fn lines_become_paragraphs() {
        let run = |t: &str| TextRun {
            text: t.into(),
            size: 20.0,
            color: None,
            bold: true,
            italic: false,
            underline: false,
            font: None,
        };
        let out = split_lines(&[Paragraph {
            align: Some("center".into()),
            line_height: None,
            bullet: None,
            runs: vec![run("one\ntwo"), run(" three")],
        }]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].runs.len(), 1);
        assert_eq!(
            out[1]
                .runs
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>(),
            "two three"
        );
        assert!(out[1].runs.iter().all(|r| r.bold));
    }

    #[test]
    fn fonts_skip_generic_names() {
        assert_eq!(
            pick_font(r#"-apple-system, "Inter", sans-serif"#).as_deref(),
            Some("Inter")
        );
        assert_eq!(
            pick_font("BlinkMacSystemFont, 'Segoe UI', Roboto").as_deref(),
            Some("Segoe UI")
        );
        assert_eq!(
            pick_font(r#""Font, With Comma", serif"#).as_deref(),
            Some("Font, With Comma")
        );
        assert_eq!(pick_font("ui-sans-serif, SYSTEM-UI, monospace"), None);
        assert_eq!(pick_font("Inter").as_deref(), Some("Inter"));
        assert_eq!(pick_font(""), None);
    }

    #[test]
    fn page_language_tags() {
        assert_eq!(ooxml_lang(Some("vi")), "vi-VN");
        assert_eq!(ooxml_lang(Some("VI")), "vi-VN");
        assert_eq!(ooxml_lang(Some("pt-br")), "pt-BR");
        assert_eq!(ooxml_lang(Some("zh-Hant-TW")), "zh-TW");
        assert_eq!(ooxml_lang(Some("en_GB")), "en-GB");
        assert_eq!(ooxml_lang(Some("es-419")), "es-419");
        assert_eq!(ooxml_lang(Some("haw")), "haw");
        assert_eq!(ooxml_lang(None), "en-US");
        assert_eq!(ooxml_lang(Some("  ")), "en-US");
        assert_eq!(ooxml_lang(Some("\"><x")), "en-US");
        assert_eq!(ooxml_lang(Some("x")), "en-US");
    }

    #[test]
    fn equal_sides_outline_and_unequal_sides_are_lines() {
        let side = |c: &str, w: f64| {
            Some(BorderSide {
                color: c.into(),
                width: w,
            })
        };
        let (outline, lines) = border_parts(&[
            side("#000", 2.0),
            side("#000", 2.0),
            side("rgb(0,0,0)", 2.0),
            side("#000", 2.0),
        ]);
        assert!(outline.is_some() && lines.is_empty());
        let (outline, lines) = border_parts(&[side("#000", 2.0), None, side("#000", 2.0), None]);
        assert!(outline.is_none());
        assert_eq!(
            lines.iter().map(|l| l.0).collect::<Vec<_>>(),
            [Side::Top, Side::Bottom]
        );
        let (outline, lines) = border_parts(&[
            side("#000", 2.0),
            side("#000", 2.0),
            side("#000", 2.0),
            side("#111", 2.0),
        ]);
        assert!(outline.is_none() && lines.len() == 4);
        let (outline, lines) =
            border_parts(&[side("transparent", 2.0), side("#000", 0.0), None, None]);
        assert!(outline.is_none() && lines.is_empty());
    }

    #[test]
    fn data_images() {
        assert_eq!(
            decode_data_image("data:image/png;base64,AAEC").unwrap(),
            ("png", vec![0, 1, 2])
        );
        assert!(decode_data_image("data:image/svg+xml;base64,AAEC").is_none());
        assert!(decode_data_image("data:image/png,raw").is_none());
        assert!(decode_data_image("https://x/y.png").is_none());
    }

    #[test]
    fn rejects_empty_and_sizeless() {
        assert!(matches!(
            layouts_to_pptx(&[], "x"),
            Err(EditableError::Empty)
        ));
        let bad = SlideLayout {
            width: 0.0,
            height: 10.0,
            background: None,
            lang: None,
            elements: vec![],
        };
        assert!(matches!(
            layouts_to_pptx(&[bad], "x"),
            Err(EditableError::BadSize(1))
        ));
    }
}
