//! A package's tokens in the formats other tools read, and back (#528):
//! W3C Design Tokens (DTCG) `tokens.json`, a Tailwind v4 `@theme` file, a
//! Tailwind v3 preset and Figma's variables JSON out; DTCG and Figma
//! variables in, as the CSS a package keeps (`tokens_from_modes`).
//!
//! Values stay CSS text: a DTCG `$value` is the CSS value with `var(--x)`
//! written `{group.x}`, the string form Style Dictionary and Tokens Studio
//! read, so a round trip gives back the same CSS. Light and dark: a block
//! whose selector or at-rule names `dark` as a condition that holds
//! (`.dark`, `[data-theme="dark"]`, `@media (prefers-color-scheme: dark)`;
//! not `:root:not(.dark)`) binds the dark mode.

use super::{COMMENT_RE, Token, group_of, is_color};
use regex::{Captures, Regex};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::fmt;
use std::sync::LazyLock;

/// Tokens one import may hold at most.
pub const MAX_TOKENS: usize = 2000;
/// Groups nested deeper are refused.
const MAX_DEPTH: usize = 32;
/// The longest value an import may give a token.
const MAX_VALUE_LEN: usize = 2000;
/// The `$extensions` key under which a DTCG export keeps each token's CSS
/// name, so an import gives back the same names.
const EXT: &str = "dev.contour";
/// The groups [`Token::group`] takes, the first level of a DTCG export.
pub const GROUPS: [&str; 8] = [
    "color", "font", "type", "space", "radius", "shadow", "motion", "other",
];

static DECL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)(--[A-Za-z0-9_-]+)\s*:\s*([^;{}]+)$").expect("static regex"));
static VAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"var\(\s*(--[A-Za-z0-9_-]+)\s*(?:,\s*([^()]*(?:\([^()]*\)[^()]*)*))?\)")
        .expect("static regex")
});
static PURE_VAR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^var\(\s*(--[A-Za-z0-9_-]+)\s*\)$").expect("static regex"));
static REF_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{([^{}]+)\}").expect("static regex"));
static NUMBER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^-?(?:\d+\.?\d*|\.\d+)$").expect("static regex"));
static PX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(-?(?:\d+\.?\d*|\.\d+))px$").expect("static regex"));
static DURATION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:\d+\.?\d*|\.\d+)m?s$").expect("static regex"));
static NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^--[A-Za-z0-9_-]+$").expect("static regex"));

// ------------------------------------------------------------------ modes

/// A package's tokens by mode: `light` (the default) and the `dark`
/// overrides, first binding of each name wins (as in `parse_tokens`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Modes {
    pub light: Vec<Token>,
    pub dark: Vec<Token>,
}

impl Modes {
    fn find<'a>(list: &'a [Token], name: &str) -> Option<&'a Token> {
        list.iter().find(|t| t.name == name)
    }

    /// The value `name` has in a mode: in dark, its dark binding or else its
    /// light one.
    #[must_use]
    pub fn value(&self, name: &str, dark: bool) -> Option<&str> {
        let light = || Self::find(&self.light, name);
        if dark {
            Self::find(&self.dark, name).or_else(light)
        } else {
            light()
        }
        .map(|t| t.value.as_str())
    }

    /// `name`'s value in a mode with every `var()` replaced by what it
    /// resolves to there.
    #[must_use]
    pub fn resolved(&self, name: &str, dark: bool) -> Option<String> {
        self.value(name, dark)
            .map(|v| resolve(v, &|n| self.value(n, dark), 0))
    }

    /// Every token, light ones first, then those bound only in dark.
    fn all(&self) -> impl Iterator<Item = &Token> {
        self.light.iter().chain(
            self.dark
                .iter()
                .filter(|d| Self::find(&self.light, &d.name).is_none()),
        )
    }

    /// Whether any token has a dark binding.
    #[must_use]
    pub fn has_dark(&self) -> bool {
        !self.dark.is_empty()
    }

    fn push(&mut self, dark: bool, name: String, value: String) {
        let list = if dark {
            &mut self.dark
        } else {
            &mut self.light
        };
        if Self::find(list, &name).is_none() {
            list.push(Token {
                group: group_of(&name, &value),
                name,
                value,
            });
        }
    }
}

/// `value` with each `var(--x)` replaced by `look(--x)` resolved in turn,
/// a fallback taken when `--x` is not bound; cycles stop after 16 levels.
fn resolve<'a>(value: &str, look: &dyn Fn(&str) -> Option<&'a str>, depth: u8) -> String {
    if depth > 16 || !value.contains("var(") {
        return value.to_owned();
    }
    VAR_RE
        .replace_all(value, |c: &Captures<'_>| match look(&c[1]) {
            Some(v) => resolve(v, look, depth + 1),
            None => c
                .get(2)
                .map_or_else(|| c[0].to_owned(), |f| resolve(f.as_str(), look, depth + 1)),
        })
        .into_owned()
}

/// Whether a block's selector or at-rule prelude binds the dark mode:
/// `dark` named as a condition that holds (`.dark`, `[data-theme="dark"]`,
/// `@media (prefers-color-scheme: dark)`), never inside `:not(…)`, a
/// media `not (…)` or a media query that starts with `not`.
fn selector_is_dark(prelude: &str) -> bool {
    let p = prelude.trim().to_ascii_lowercase();
    match p.strip_prefix("@media") {
        Some(queries) => queries.split(',').any(|q| {
            let q = q.trim_start();
            !(q.starts_with("not ") || q.starts_with("not(")) && names_dark(q)
        }),
        None => names_dark(&p),
    }
}

/// Whether `text` says `dark` outside each `:not(…)` and `not (…)` group
/// (nested brackets counted).
fn names_dark(text: &str) -> bool {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let word_start = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'-');
        let open = (word_start && b[i..].starts_with(b"not"))
            .then(|| i + 3 + text[i + 3..].len() - text[i + 3..].trim_start().len())
            .filter(|&j| b.get(j) == Some(&b'('));
        let Some(j) = open else {
            out.push(b[i]);
            i += 1;
            continue;
        };
        let mut depth = 0usize;
        i = j;
        while i < b.len() {
            match b[i] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            i += 1;
            if depth == 0 {
                break;
            }
        }
    }
    out.windows(4).any(|w| w == b"dark")
}

/// The custom properties of `css` by mode, comments stripped. Every
/// declaration in a block whose selector or at-rule binds dark
/// ([`selector_is_dark`]) is dark; the rest light, the first binding of a
/// name winning (a later `:root[lang]` or `@media` override does not
/// replace it).
#[must_use]
pub fn parse_modes(css: &str) -> Modes {
    let clean = COMMENT_RE.replace_all(css, "");
    let mut open: Vec<bool> = Vec::new();
    let mut seg = String::new();
    let mut m = Modes::default();
    for ch in clean.chars() {
        match ch {
            '{' => {
                let dark = open.last().copied().unwrap_or(false) || selector_is_dark(&seg);
                open.push(dark);
                seg.clear();
            }
            '}' => {
                open.pop();
                seg.clear();
            }
            ';' => {
                if let Some(c) = DECL_RE.captures(&seg) {
                    let value = c[2].split_whitespace().collect::<Vec<_>>().join(" ");
                    if !value.is_empty() {
                        m.push(
                            open.last().copied().unwrap_or(false),
                            c[1].to_owned(),
                            value,
                        );
                    }
                }
                seg.clear();
            }
            c => seg.push(c),
        }
    }
    m
}

/// `tokens.css` from imported tokens: every token kept under its name,
/// theme names mapped to the package's as a CSS import does
/// ([`super::tokens_from_css_vars`]), the dark overrides in a
/// `[data-theme="dark"], .dark` block. `None` without background,
/// foreground and accent colours.
#[must_use]
pub fn tokens_from_modes(m: &Modes) -> Option<String> {
    let mut light = super::package_tokens(&m.light, true);
    super::complete_identity(&mut light)?;
    let mut css = super::css_block(":root", &light);
    if m.has_dark() {
        let dark = super::package_tokens(&m.dark, true);
        css.push('\n');
        css.push_str(&super::css_block("[data-theme=\"dark\"],\n.dark", &dark));
    }
    Some(css)
}

// ----------------------------------------------------------------- export

/// A format [`export`] writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// W3C Design Tokens `tokens.json`.
    Dtcg,
    /// A Tailwind v4 CSS file with an `@theme` block.
    TailwindV4,
    /// A Tailwind v3 preset (`tailwind.preset.js`, `theme.extend`).
    TailwindV3,
    /// Figma's REST variables payload (`POST /v1/files/:key/variables`).
    FigmaVariables,
}

impl Format {
    pub const ALL: [Self; 4] = [
        Self::Dtcg,
        Self::TailwindV4,
        Self::TailwindV3,
        Self::FigmaVariables,
    ];

    /// The format named `key` in `?format=` (`dtcg`, `tailwind-v4`…).
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.key() == key)
    }

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Dtcg => "dtcg",
            Self::TailwindV4 => "tailwind-v4",
            Self::TailwindV3 => "tailwind-v3",
            Self::FigmaVariables => "figma-variables",
        }
    }

    /// The file it is saved as.
    #[must_use]
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Dtcg => "tokens.json",
            Self::TailwindV4 => "tailwind.theme.css",
            Self::TailwindV3 => "tailwind.preset.js",
            Self::FigmaVariables => "figma-variables.json",
        }
    }

    #[must_use]
    pub fn mime(self) -> &'static str {
        match self {
            Self::Dtcg | Self::FigmaVariables => "application/json",
            Self::TailwindV4 => "text/css; charset=utf-8",
            Self::TailwindV3 => "text/javascript; charset=utf-8",
        }
    }
}

/// `m` written as `format`; `title` names the design system in comments
/// and descriptions.
#[must_use]
pub fn export(m: &Modes, format: Format, title: &str) -> String {
    match format {
        Format::Dtcg => pretty(&dtcg(m, title)),
        Format::TailwindV4 => tailwind_v4(m, title),
        Format::TailwindV3 => tailwind_v3(m, title),
        Format::FigmaVariables => pretty(&figma(m)),
    }
}

fn pretty(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

/// The group each token is exported under: its own, or `color` for an
/// alias (`--accent-on: var(--bg)`) that resolves to a colour. Taken from
/// the light value, so both modes share one path.
fn export_groups(m: &Modes) -> HashMap<&str, &'static str> {
    m.all()
        .map(|t| {
            let dark = Modes::find(&m.light, &t.name).is_none();
            let resolved = m.resolved(&t.name, dark).unwrap_or_default();
            let group = if t.group == "other" && is_color(&resolved) {
                "color"
            } else {
                t.group
            };
            (t.name.as_str(), group)
        })
        .collect()
}

/// The DTCG `$type` of a token from its resolved value.
fn dtcg_type(name: &str, group: &str, resolved: &str) -> &'static str {
    let v = resolved.trim();
    let n = name.trim_start_matches('-');
    if n.contains("weight") && NUMBER_RE.is_match(v) {
        "fontWeight"
    } else if group == "font" {
        "fontFamily"
    } else if is_color(v) || group == "color" {
        "color"
    } else if DURATION_RE.is_match(v) {
        "duration"
    } else if v.starts_with("cubic-bezier(") || group == "motion" && n.starts_with("ease") {
        "cubicBezier"
    } else if NUMBER_RE.is_match(v) {
        "number"
    } else if group == "shadow" || n.contains("shadow") {
        "shadow"
    } else {
        "dimension"
    }
}

/// `value` with each `var(--x)` of an exported token (no fallback) as the
/// DTCG reference `{group.x}`; DTCG and Figma write references alike.
fn refer(groups: &HashMap<&str, &'static str>, value: &str) -> String {
    VAR_RE
        .replace_all(value, |c: &Captures<'_>| {
            match (c.get(2), groups.get(&c[1])) {
                (None, Some(g)) => format!("{{{g}.{}}}", &c[1][2..]),
                _ => c[0].to_owned(),
            }
        })
        .into_owned()
}

fn dtcg(m: &Modes, title: &str) -> Value {
    let groups = export_groups(m);
    let refer = |v: &str| refer(&groups, v);
    let mut root = Map::new();
    root.insert(
        "$description".to_owned(),
        json!(format!(
            "Design tokens of the Contour design system {title}."
        )),
    );
    for t in m.all() {
        let group = groups.get(t.name.as_str()).copied().unwrap_or("other");
        let light = Modes::find(&m.light, &t.name);
        let dark = Modes::find(&m.dark, &t.name);
        let resolved = m.resolved(&t.name, light.is_none()).unwrap_or_default();
        let mut token = Map::new();
        token.insert(
            "$type".to_owned(),
            json!(dtcg_type(&t.name, group, &resolved)),
        );
        token.insert("$value".to_owned(), json!(refer(&t.value)));
        let mut ext = Map::new();
        ext.insert(EXT.to_owned(), json!({ "name": t.name }));
        if let Some(d) = dark {
            let mut mode = Map::new();
            if let Some(l) = light {
                mode.insert("light".to_owned(), json!(refer(&l.value)));
            }
            mode.insert("dark".to_owned(), json!(refer(&d.value)));
            ext.insert("mode".to_owned(), Value::Object(mode));
        }
        token.insert("$extensions".to_owned(), Value::Object(ext));
        if let Value::Object(g) = root
            .entry(group.to_owned())
            .or_insert_with(|| Value::Object(Map::new()))
        {
            g.insert(t.name[2..].to_owned(), Value::Object(token));
        }
    }
    Value::Object(root)
}

/// The Tailwind v4 theme variable a token becomes, `None` for one with no
/// namespace (it goes in a plain `:root` block).
fn tailwind_name(name: &str, group: &str) -> Option<String> {
    let n = name.trim_start_matches("--");
    let keep = [
        "font-",
        "text-",
        "leading-",
        "tracking-",
        "radius-",
        "shadow-",
        "ease-",
        "container-",
        "spacing-",
        "color-",
    ];
    if keep.iter().any(|p| n.starts_with(p)) {
        Some(format!("--{n}"))
    } else if group == "color" {
        Some(format!("--color-{n}"))
    } else if let Some(rest) = n.strip_prefix("space-") {
        Some(format!("--spacing-{rest}"))
    } else {
        n.strip_prefix("elev-")
            .map(|rest| format!("--shadow-{rest}"))
    }
}

/// Tailwind and shadcn names for the package's identity tokens.
const SEMANTIC: [(&str, &str); 9] = [
    ("--accent", "--color-primary"),
    ("--accent-on", "--color-primary-foreground"),
    ("--bg", "--color-background"),
    ("--fg", "--color-foreground"),
    ("--surface", "--color-card"),
    ("--muted", "--color-muted-foreground"),
    ("--danger", "--color-destructive"),
    ("--font-body", "--font-sans"),
    ("--font-display", "--font-heading"),
];

/// `(theme, plain)` lines of one mode: resolved values, theme variables
/// and the semantic names, then the tokens with no namespace.
fn tailwind_lines(
    m: &Modes,
    groups: &HashMap<&str, &'static str>,
    dark: bool,
) -> (Vec<String>, Vec<String>) {
    let mut theme: Vec<(String, String)> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    let names: Vec<&Token> = if dark {
        m.dark.iter().collect()
    } else {
        m.all().collect()
    };
    for t in names {
        let in_light = Modes::find(&m.light, &t.name).is_some();
        let v = m.resolved(&t.name, dark || !in_light).unwrap_or_default();
        let group = groups.get(t.name.as_str()).copied().unwrap_or("other");
        match tailwind_name(&t.name, group) {
            Some(n) if !theme.iter().any(|(k, _)| *k == n) => theme.push((n, v)),
            Some(_) => {}
            None => plain.push(format!("  {}: {v};", t.name)),
        }
    }
    for (from, to) in SEMANTIC {
        let bound = if dark {
            Modes::find(&m.dark, from).is_some()
        } else {
            m.value(from, false).is_some()
        };
        if bound && !theme.iter().any(|(k, _)| k == to) {
            theme.push((to.to_owned(), m.resolved(from, dark).unwrap_or_default()));
        }
    }
    (
        theme
            .into_iter()
            .map(|(n, v)| format!("  {n}: {v};"))
            .collect(),
        plain,
    )
}

fn tailwind_v4(m: &Modes, title: &str) -> String {
    let groups = export_groups(m);
    let (theme, plain) = tailwind_lines(m, &groups, false);
    let mut out = format!(
        "/* Tailwind CSS v4 theme of the Contour design system {}.\n * \
         Import it after Tailwind: @import \"tailwindcss\"; @import \"./tailwind.theme.css\";\n * \
         Colours become bg-*, text-*, border-* (bg-primary is the accent). */\n\n\
         @theme {{\n{}\n}}\n",
        title.replace("*/", "* /"),
        theme.join("\n")
    );
    if !plain.is_empty() {
        out.push_str(&format!("\n:root {{\n{}\n}}\n", plain.join("\n")));
    }
    if m.has_dark() {
        let (theme, plain) = tailwind_lines(m, &groups, true);
        let lines: Vec<String> = theme.into_iter().chain(plain).collect();
        out.push_str(&format!(
            "\n.dark,\n[data-theme=\"dark\"] {{\n{}\n}}\n",
            lines.join("\n")
        ));
    }
    out
}

fn tailwind_v3(m: &Modes, title: &str) -> String {
    let groups = export_groups(m);
    let mut extend: Map<String, Value> = Map::new();
    let mut put = |key: &str, name: &str, value: String| {
        if let Value::Object(o) = extend
            .entry(key.to_owned())
            .or_insert_with(|| Value::Object(Map::new()))
        {
            o.entry(name.to_owned()).or_insert(Value::String(value));
        }
    };
    for t in m.all() {
        let in_light = Modes::find(&m.light, &t.name).is_some();
        let v = m.resolved(&t.name, !in_light).unwrap_or_default();
        let n = t.name.trim_start_matches("--");
        let group = groups.get(t.name.as_str()).copied().unwrap_or("other");
        let strip = |p: &str| n.strip_prefix(p).unwrap_or(n).to_owned();
        let (key, name) = if group == "color" {
            ("colors", n.to_owned())
        } else if n.starts_with("font-weight") {
            ("fontWeight", strip("font-weight-"))
        } else if group == "font" {
            ("fontFamily", strip("font-"))
        } else if n.starts_with("text-") {
            ("fontSize", strip("text-"))
        } else if n.starts_with("leading-") {
            ("lineHeight", strip("leading-"))
        } else if n.starts_with("tracking-") {
            ("letterSpacing", strip("tracking-"))
        } else if n.starts_with("space-") {
            ("spacing", strip("space-"))
        } else if n.starts_with("container-") {
            ("maxWidth", strip("container-"))
        } else if n == "radius" {
            ("borderRadius", "DEFAULT".to_owned())
        } else if n.starts_with("radius-") {
            ("borderRadius", strip("radius-"))
        } else if n.starts_with("elev-") || n.starts_with("shadow-") {
            ("boxShadow", strip("elev-").replace("shadow-", ""))
        } else if n.starts_with("ease-") {
            ("transitionTimingFunction", strip("ease-"))
        } else if DURATION_RE.is_match(&v) {
            ("transitionDuration", n.to_owned())
        } else {
            continue;
        };
        put(key, &name, v);
    }
    for (from, to) in SEMANTIC {
        if m.value(from, false).is_some() {
            let v = m.resolved(from, false).unwrap_or_default();
            match to.strip_prefix("--color-") {
                Some(c) => put("colors", c, v),
                None => put("fontFamily", to.trim_start_matches("--font-"), v),
            }
        }
    }
    let body =
        serde_json::to_string_pretty(&json!({ "theme": { "extend": extend } })).unwrap_or_default();
    let dark = if m.has_dark() {
        "\n * Dark mode values are not in a v3 preset: take them from the DTCG or\n * \
         Tailwind v4 export."
    } else {
        ""
    };
    format!(
        "/** Tailwind CSS v3 preset of the Contour design system {}.\n * \
         Use it in tailwind.config.js: presets: [require(\"./tailwind.preset.js\")]{dark}\n */\n\
         module.exports = {body};\n",
        title.replace("*/", "* /"),
    )
}

/// An sRGB colour as Figma's `{r, g, b, a}` (0–1), from hex, `rgb()`,
/// `hsl()` or a few names; `None` for other colour syntax (`oklch`,
/// `color-mix`), which goes to Figma as a string.
fn rgba(value: &str) -> Option<[f64; 4]> {
    let v = value.trim().to_ascii_lowercase();
    match v.as_str() {
        "white" => return Some([1.0, 1.0, 1.0, 1.0]),
        "black" => return Some([0.0, 0.0, 0.0, 1.0]),
        "transparent" => return Some([0.0, 0.0, 0.0, 0.0]),
        _ => {}
    }
    if let Some(h) = v.strip_prefix('#') {
        let h: String = match h.len() {
            3 | 4 => h.chars().flat_map(|c| [c, c]).collect(),
            6 | 8 => h.to_owned(),
            _ => return None,
        };
        let byte = |i: usize| {
            u8::from_str_radix(h.get(i..i + 2)?, 16)
                .ok()
                .map(|b| f64::from(b) / 255.0)
        };
        let a = if h.len() == 8 { byte(6)? } else { 1.0 };
        return Some([byte(0)?, byte(2)?, byte(4)?, a]);
    }
    let (func, args) = v.split_once('(')?;
    let args = args.strip_suffix(')')?;
    let parts: Vec<&str> = args
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let num = |p: &str, scale: f64| -> Option<f64> {
        match p.strip_suffix('%') {
            Some(n) => n.parse::<f64>().ok().map(|n| n / 100.0),
            None => p.parse::<f64>().ok().map(|n| n / scale),
        }
    };
    let alpha = match parts.get(3) {
        Some(a) => num(a, 1.0)?,
        None => 1.0,
    };
    let clamp = |x: f64| x.clamp(0.0, 1.0);
    match func.trim() {
        "rgb" | "rgba" => Some([
            clamp(num(parts[0], 255.0)?),
            clamp(num(parts[1], 255.0)?),
            clamp(num(parts[2], 255.0)?),
            clamp(alpha),
        ]),
        "hsl" | "hsla" => {
            let h = parts[0].trim_end_matches("deg").parse::<f64>().ok()?;
            let s = clamp(num(parts[1], 100.0)?);
            let l = clamp(num(parts[2], 100.0)?);
            let k = |n: f64| (n + h / 30.0).rem_euclid(12.0);
            let a = s * l.min(1.0 - l);
            let f = |n: f64| l - a * (k(n) - 3.0).min(9.0 - k(n)).clamp(-1.0, 1.0);
            Some([clamp(f(0.0)), clamp(f(8.0)), clamp(f(4.0)), clamp(alpha)])
        }
        _ => None,
    }
}

/// `n` as JSON, whole numbers without a fraction (`8`, not `8.0`).
fn json_number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        #[allow(clippy::cast_possible_truncation)] // whole and in range
        let i = n as i64;
        json!(i)
    } else {
        json!(n)
    }
}

/// What a resolved value is in Figma, and its value there.
fn figma_value(name: &str, resolved: &str) -> (&'static str, Value) {
    if let Some([r, g, b, a]) = rgba(resolved) {
        return ("COLOR", json!({ "r": r, "g": g, "b": b, "a": a }));
    }
    if let Some(c) = PX_RE.captures(resolved.trim())
        && let Ok(n) = c[1].parse::<f64>()
    {
        return ("FLOAT", json_number(n));
    }
    if name.contains("weight")
        && let Ok(n) = resolved.trim().parse::<f64>()
    {
        return ("FLOAT", json_number(n));
    }
    ("STRING", json!(resolved))
}

fn figma(m: &Modes) -> Value {
    let groups = export_groups(m);
    let dark = m.has_dark();
    let id = |name: &str| format!("var{name}");
    // A token whose own value only names another is Semantic.
    let alias_of = |raw: &str| {
        PURE_VAR_RE
            .captures(raw)
            .map(|c| c[1].to_owned())
            .filter(|n| groups.contains_key(n.as_str()))
    };
    let mut kinds: HashMap<&str, &'static str> = HashMap::new();
    for t in m.all() {
        let only_dark = Modes::find(&m.light, &t.name).is_none();
        let modes = [Some(only_dark), dark.then_some(true)];
        let found: Vec<&'static str> = modes
            .into_iter()
            .flatten()
            .map(|d| figma_value(&t.name, &m.resolved(&t.name, d).unwrap_or_default()).0)
            .collect();
        let kind = if found.windows(2).all(|w| w[0] == w[1]) {
            found.first().copied().unwrap_or("STRING")
        } else {
            "STRING"
        };
        kinds.insert(t.name.as_str(), kind);
    }
    let mut collections = Vec::new();
    let mut modes = Vec::new();
    let mut variables = Vec::new();
    let mut values = Vec::new();
    for (key, title) in [("primitives", "Primitives"), ("semantic", "Semantic")] {
        let members: Vec<&Token> = m
            .all()
            .filter(|t| alias_of(&t.value).is_some() == (key == "semantic"))
            .collect();
        if members.is_empty() {
            continue;
        }
        let light_mode = format!("{key}:light");
        let dark_mode = format!("{key}:dark");
        collections.push(json!({
            "action": "CREATE", "id": key, "name": title, "initialModeId": light_mode,
        }));
        modes.push(json!({
            "action": "UPDATE", "id": light_mode, "name": "Light", "variableCollectionId": key,
        }));
        if dark {
            modes.push(json!({
                "action": "CREATE", "id": dark_mode, "name": "Dark", "variableCollectionId": key,
            }));
        }
        for t in members {
            let kind = kinds.get(t.name.as_str()).copied().unwrap_or("STRING");
            let group = groups.get(t.name.as_str()).copied().unwrap_or("other");
            variables.push(json!({
                "action": "CREATE",
                "id": id(&t.name),
                "name": format!("{group}/{}", &t.name[2..]),
                "variableCollectionId": key,
                "resolvedType": kind,
                "codeSyntax": { "WEB": format!("var({})", t.name) },
            }));
            let only_dark = Modes::find(&m.light, &t.name).is_none();
            let mut each = vec![(light_mode.clone(), only_dark)];
            if dark {
                each.push((dark_mode.clone(), true));
            }
            for (mode, in_dark) in each {
                let raw = m.value(&t.name, in_dark).unwrap_or_default();
                let value = match alias_of(raw) {
                    Some(target) if kinds.get(target.as_str()) == Some(&kind) => {
                        json!({ "type": "VARIABLE_ALIAS", "id": id(&target) })
                    }
                    // A string that names tokens (a shadow on a colour)
                    // keeps the references, so they follow the token and its
                    // mode after an import (#569); one with a fallback is
                    // written resolved.
                    _ if kind == "STRING"
                        && raw.contains("var(")
                        && !refer(&groups, raw).contains("var(") =>
                    {
                        json!(refer(&groups, raw))
                    }
                    _ => {
                        let resolved = m.resolved(&t.name, in_dark).unwrap_or_default();
                        match figma_value(&t.name, &resolved) {
                            (k, v) if k == kind => v,
                            _ => json!(resolved),
                        }
                    }
                };
                values.push(json!({ "variableId": id(&t.name), "modeId": mode, "value": value }));
            }
        }
    }
    json!({
        "variableCollections": collections,
        "variableModes": modes,
        "variables": variables,
        "variableModeValues": values,
    })
}

// ----------------------------------------------------------------- import

/// Why an imported token file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    /// Not a token file of that format (not an object, no token in it,
    /// groups nested too deep).
    NotTokens,
    /// More than [`MAX_TOKENS`] tokens.
    TooMany { max: usize },
    /// A token whose name gives no CSS name, or the same one as another.
    BadName { name: String },
    /// A token whose value cannot be written in CSS (a `;`, a brace, an
    /// unknown reference, too long).
    BadValue { name: String },
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotTokens => f.write_str("the JSON holds no design tokens in this format"),
            Self::TooMany { max } => write!(f, "more than {max} tokens"),
            Self::BadName { name } => write!(f, "the token name {name} cannot be used"),
            Self::BadValue { name } => write!(f, "the value of token {name} cannot be used"),
        }
    }
}

impl std::error::Error for ImportError {}

/// The CSS name of a token at `path`: `color.primary` is `--primary` (a
/// theme name the import maps), any other path its segments joined with
/// `-` (`radius.md` is `--radius-md`); letters and digits kept, anything
/// else as `-`.
fn css_name(path: &[&str]) -> Option<String> {
    let segs: &[&str] = if path.len() == 2 && path[0].eq_ignore_ascii_case("color") {
        &path[1..]
    } else {
        path
    };
    let mut slug = String::new();
    for c in segs.join("-").chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    (!slug.is_empty()).then(|| format!("--{slug}"))
}

/// Whether `value` can stand as one CSS declaration's value.
fn safe_value(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_VALUE_LEN
        && !value.contains(['{', '}', ';', '<', '>', '\\', '\n', '\r'])
        && !value.contains("/*")
        && !value.contains("*/")
}

/// One token read from a file before its value is checked.
struct Raw {
    name: String,
    light: Option<String>,
    dark: Option<String>,
}

/// Modes from `raws`, every value checked.
fn modes_of(raws: Vec<Raw>) -> Result<Modes, ImportError> {
    if raws.is_empty() {
        return Err(ImportError::NotTokens);
    }
    let mut m = Modes::default();
    for r in raws {
        for (dark, v) in [(false, r.light), (true, r.dark)] {
            if let Some(v) = v {
                let v = v.split_whitespace().collect::<Vec<_>>().join(" ");
                if !safe_value(&v) {
                    return Err(ImportError::BadValue { name: r.name });
                }
                m.push(dark, r.name.clone(), v);
            }
        }
    }
    Ok(m)
}

/// Keeps `name` for one more token, refusing a name already taken.
fn claim(
    names: &mut Vec<String>,
    name: Option<String>,
    shown: &str,
) -> Result<String, ImportError> {
    match name {
        Some(n) if NAME_RE.is_match(&n) && !names.contains(&n) => {
            names.push(n.clone());
            Ok(n)
        }
        _ => Err(ImportError::BadName {
            name: shown.chars().take(80).collect(),
        }),
    }
}

fn number_text(n: &serde_json::Number) -> String {
    n.to_string()
}

/// A DTCG `$value` as CSS text; `None` for a composite with no CSS form
/// here (typography, gradient, transition).
fn dtcg_css(v: &Value) -> Option<String> {
    Some(match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => number_text(n),
        Value::Array(items) => {
            if items.iter().all(Value::is_number) && items.len() == 4 {
                let n: Vec<String> = items.iter().filter_map(dtcg_css).collect();
                format!("cubic-bezier({})", n.join(", "))
            } else if items.iter().all(Value::is_string) {
                let names: Vec<String> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|f| {
                        if f.contains(' ') && !f.starts_with(['"', '\'']) {
                            format!("\"{f}\"")
                        } else {
                            f.to_owned()
                        }
                    })
                    .collect();
                names.join(", ")
            } else {
                let parts: Vec<String> = items.iter().map(dtcg_css).collect::<Option<_>>()?;
                parts.join(", ")
            }
        }
        Value::Object(o) => {
            if let Some(hex) = o.get("hex").and_then(Value::as_str) {
                return Some(hex.to_owned());
            }
            if let (Some(space), Some(Value::Array(c))) = (
                o.get("colorSpace").and_then(Value::as_str),
                o.get("components"),
            ) {
                let c: Vec<String> = c.iter().map(dtcg_css).collect::<Option<_>>()?;
                let alpha = o
                    .get("alpha")
                    .and_then(dtcg_css)
                    .map_or_else(String::new, |a| format!(" / {a}"));
                return Some(match space {
                    "oklch" | "oklab" | "lab" | "lch" | "hsl" | "hwb" => {
                        format!("{space}({}{alpha})", c.join(" "))
                    }
                    _ => format!("color({space} {}{alpha})", c.join(" ")),
                });
            }
            if let (Some(value), Some(unit)) =
                (o.get("value"), o.get("unit").and_then(Value::as_str))
            {
                return Some(format!("{}{unit}", dtcg_css(value)?));
            }
            if o.contains_key("offsetX") || o.contains_key("blur") {
                let part = |k: &str| o.get(k).and_then(dtcg_css);
                let mut s: Vec<String> = Vec::new();
                if o.get("inset").and_then(Value::as_bool) == Some(true) {
                    s.push("inset".to_owned());
                }
                for k in ["offsetX", "offsetY", "blur", "spread", "color"] {
                    s.extend(part(k));
                }
                return Some(s.join(" "));
            }
            if o.contains_key("width") && o.contains_key("style") {
                let part = |k: &str| o.get(k).and_then(dtcg_css).unwrap_or_default();
                return Some(format!(
                    "{} {} {}",
                    part("width"),
                    part("style"),
                    part("color")
                ));
            }
            return None;
        }
        Value::Bool(_) | Value::Null => return None,
    })
}

/// Tokens of a DTCG file (`$value` leaves under groups; `$extensions.mode`
/// with `light`/`dark` for two modes; `{a.b}` references) by mode.
///
/// # Errors
/// [`ImportError`]: not DTCG, too many tokens, a name or value that CSS
/// cannot take, a reference to no token.
pub fn import_dtcg(json: &Value) -> Result<Modes, ImportError> {
    struct Leaf<'a> {
        path: Vec<&'a str>,
        node: &'a Map<String, Value>,
    }
    fn walk<'a>(
        node: &'a Map<String, Value>,
        path: &mut Vec<&'a str>,
        out: &mut Vec<Leaf<'a>>,
    ) -> Result<(), ImportError> {
        if path.len() > MAX_DEPTH {
            return Err(ImportError::NotTokens);
        }
        if node.contains_key("$value") {
            if out.len() >= MAX_TOKENS {
                return Err(ImportError::TooMany { max: MAX_TOKENS });
            }
            out.push(Leaf {
                path: path.clone(),
                node,
            });
            return Ok(());
        }
        for (k, child) in node {
            if let (false, Value::Object(o)) = (k.starts_with('$'), child) {
                path.push(k);
                walk(o, path, out)?;
                path.pop();
            }
        }
        Ok(())
    }
    let root = json.as_object().ok_or(ImportError::NotTokens)?;
    let mut leaves = Vec::new();
    walk(root, &mut Vec::new(), &mut leaves)?;
    let mut names = Vec::new();
    let mut by_path: HashMap<String, String> = HashMap::new();
    for l in &leaves {
        let shown = l.path.join(".");
        // The name an export kept, else one from the path.
        let kept = l
            .node
            .get("$extensions")
            .and_then(|e| e.get(EXT))
            .and_then(|c| c.get("name"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let name = claim(&mut names, kept.or_else(|| css_name(&l.path)), &shown)?;
        by_path.insert(shown, name);
    }
    let css = |v: &Value, name: &str| -> Result<Option<String>, ImportError> {
        let Some(text) = dtcg_css(v) else {
            return Ok(None);
        };
        let mut unknown = false;
        let out = REF_RE.replace_all(&text, |c: &Captures<'_>| match by_path.get(c[1].trim()) {
            Some(n) => format!("var({n})"),
            None => {
                unknown = true;
                c[0].to_owned()
            }
        });
        if unknown {
            return Err(ImportError::BadValue {
                name: name.to_owned(),
            });
        }
        Ok(Some(out.into_owned()))
    };
    let mut raws = Vec::new();
    for (l, name) in leaves.iter().zip(names) {
        let value = css(&l.node["$value"], &name)?;
        let mode = l
            .node
            .get("$extensions")
            .and_then(|e| e.get("mode"))
            .and_then(Value::as_object);
        let pick = |want: &str| -> Result<Option<String>, ImportError> {
            match mode.and_then(|m| m.iter().find(|(k, _)| k.eq_ignore_ascii_case(want))) {
                Some((_, v)) => css(v, &name),
                None => Ok(None),
            }
        };
        let (light, dark) = match mode {
            Some(_) => (pick("light")?, pick("dark")?),
            None => (value.clone(), None),
        };
        // A mode object without a light entry: the token is dark only,
        // unless it has no dark entry either.
        let light = match (&light, &dark, mode) {
            (None, None, Some(_)) => value,
            _ => light,
        };
        if light.is_some() || dark.is_some() {
            raws.push(Raw { name, light, dark });
        }
    }
    modes_of(raws)
}

/// A Figma variable before its values are read.
struct FigmaVar<'a> {
    name: String,
    /// Its Figma name as a DTCG path (`color/border` as `color.border`),
    /// what a reference in a string names.
    path: String,
    kind: &'a str,
    /// `(dark, value)` of each mode taken.
    values: Vec<(bool, &'a Value)>,
}

/// Whether a mode called `name` is dark, light (`Some(false)`) or neither;
/// the collection's first mode is light unless it says dark.
fn mode_kind(name: &str, first: bool) -> Option<bool> {
    let n = name.to_ascii_lowercase();
    if n.contains("dark") {
        Some(true)
    } else if first || n.contains("light") {
        Some(false)
    } else {
        None
    }
}

/// The CSS name of a Figma variable: its Web code syntax `var(--x)`, else
/// its name (`color/accent`) as a path.
fn figma_name(v: &Map<String, Value>) -> Option<String> {
    let web = v
        .get("codeSyntax")
        .and_then(|c| c.get("WEB"))
        .and_then(Value::as_str);
    if let Some(c) = web.and_then(|w| PURE_VAR_RE.captures(w.trim())) {
        return Some(c[1].to_owned());
    }
    let name = v.get("name").and_then(Value::as_str)?;
    let path: Vec<&str> = name.split('/').map(str::trim).collect();
    css_name(&path)
}

/// Tokens of a Figma variables file by mode: the payload of
/// `POST /v1/files/:key/variables` (what [`export`] writes), or the answer
/// of `GET /v1/files/:key/variables/local` (with or without its `meta`).
///
/// # Errors
/// [`ImportError`]: neither shape, too many variables, a name or value
/// that CSS cannot take, an alias to no variable.
pub fn import_figma_variables(json: &Value) -> Result<Modes, ImportError> {
    let root = json.get("meta").unwrap_or(json);
    let root = root.as_object().ok_or(ImportError::NotTokens)?;
    let mut ids: Vec<(&str, FigmaVar<'_>)> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    if let Some(Value::Array(list)) = root.get("variableModeValues") {
        // POST payload: collections, modes, variables, values by mode.
        let mut mode_dark: HashMap<&str, Option<bool>> = HashMap::new();
        let mut initial: Vec<&str> = Vec::new();
        for c in root
            .get("variableCollections")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(m) = c.get("initialModeId").and_then(Value::as_str) {
                initial.push(m);
                mode_dark.insert(m, Some(false));
            }
        }
        for m in root
            .get("variableModes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let (Some(id), Some(name)) = (
                m.get("id").and_then(Value::as_str),
                m.get("name").and_then(Value::as_str),
            ) {
                mode_dark.insert(id, mode_kind(name, initial.contains(&id)));
            }
        }
        for v in root
            .get("variables")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(o) = v.as_object() else { continue };
            let Some(id) = o.get("id").and_then(Value::as_str) else {
                continue;
            };
            if ids.len() >= MAX_TOKENS {
                return Err(ImportError::TooMany { max: MAX_TOKENS });
            }
            let shown = o.get("name").and_then(Value::as_str).unwrap_or(id);
            let name = claim(&mut names, figma_name(o), shown)?;
            let kind = o
                .get("resolvedType")
                .and_then(Value::as_str)
                .unwrap_or("STRING");
            ids.push((
                id,
                FigmaVar {
                    name,
                    path: shown.replace('/', "."),
                    kind,
                    values: Vec::new(),
                },
            ));
        }
        for mv in list {
            let (Some(var), Some(mode), Some(value)) = (
                mv.get("variableId").and_then(Value::as_str),
                mv.get("modeId").and_then(Value::as_str),
                mv.get("value"),
            ) else {
                continue;
            };
            let dark = mode_dark.get(mode).copied().flatten();
            if let (Some(dark), Some((_, fv))) = (dark, ids.iter_mut().find(|(i, _)| *i == var)) {
                fv.values.push((dark, value));
            }
        }
    } else if let Some(Value::Object(vars)) = root.get("variables") {
        // GET answer: collections and variables by id, values by mode id.
        let collections = root.get("variableCollections").and_then(Value::as_object);
        let mode_of = |collection: &str, mode: &str| -> Option<bool> {
            let c = collections?.get(collection)?;
            let first = c
                .get("defaultModeId")
                .and_then(Value::as_str)
                .is_some_and(|d| d == mode);
            let name = c
                .get("modes")?
                .as_array()?
                .iter()
                .find(|m| m.get("modeId").and_then(Value::as_str) == Some(mode))?
                .get("name")?
                .as_str()?;
            mode_kind(name, first)
        };
        for (id, v) in vars {
            let Some(o) = v.as_object() else { continue };
            if ids.len() >= MAX_TOKENS {
                return Err(ImportError::TooMany { max: MAX_TOKENS });
            }
            let shown = o.get("name").and_then(Value::as_str).unwrap_or(id);
            let name = claim(&mut names, figma_name(o), shown)?;
            let kind = o
                .get("resolvedType")
                .and_then(Value::as_str)
                .unwrap_or("STRING");
            let collection = o
                .get("variableCollectionId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let mut values = Vec::new();
            for (mode, value) in o
                .get("valuesByMode")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                if let Some(dark) = mode_of(collection, mode) {
                    values.push((dark, value));
                }
            }
            ids.push((
                id.as_str(),
                FigmaVar {
                    name,
                    path: shown.replace('/', "."),
                    kind,
                    values,
                },
            ));
        }
    } else {
        return Err(ImportError::NotTokens);
    }
    let name_of: HashMap<&str, &str> = ids.iter().map(|(i, v)| (*i, v.name.as_str())).collect();
    let by_path: HashMap<&str, &str> = ids
        .iter()
        .map(|(_, v)| (v.path.as_str(), v.name.as_str()))
        .collect();
    let mut raws = Vec::new();
    for (_, v) in &ids {
        let mut raw = Raw {
            name: v.name.clone(),
            light: None,
            dark: None,
        };
        for (dark, value) in &v.values {
            let css = figma_css(v, value, &name_of, &by_path)?;
            let slot = if *dark { &mut raw.dark } else { &mut raw.light };
            if slot.is_none() {
                *slot = css;
            }
        }
        // A dark value equal to the light one is no override.
        if raw.dark.is_some() && raw.dark == raw.light {
            raw.dark = None;
        }
        if raw.light.is_some() || raw.dark.is_some() {
            raws.push(raw);
        }
    }
    modes_of(raws)
}

/// One Figma value as CSS text: an alias as `var()`, a colour as hex, a
/// number in px (unitless for a weight), a string as it is but for each
/// reference `{group.name}` to a variable of the file, as `var()`.
fn figma_css(
    v: &FigmaVar<'_>,
    value: &Value,
    name_of: &HashMap<&str, &str>,
    by_path: &HashMap<&str, &str>,
) -> Result<Option<String>, ImportError> {
    let bad = || ImportError::BadValue {
        name: v.name.clone(),
    };
    if value.get("type").and_then(Value::as_str) == Some("VARIABLE_ALIAS") {
        let id = value.get("id").and_then(Value::as_str).ok_or_else(bad)?;
        let target = name_of.get(id).ok_or_else(bad)?;
        return Ok(Some(format!("var({target})")));
    }
    Ok(match (v.kind, value) {
        ("COLOR", Value::Object(c)) => {
            let ch = |k: &str| c.get(k).and_then(Value::as_f64);
            let byte = |x: f64| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0..=255
                let b = (x.clamp(0.0, 1.0) * 255.0).round() as u8;
                b
            };
            let (r, g, b) = (
                ch("r").ok_or_else(bad)?,
                ch("g").ok_or_else(bad)?,
                ch("b").ok_or_else(bad)?,
            );
            let a = ch("a").unwrap_or(1.0);
            let mut hex = format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b));
            if byte(a) != 255 {
                hex.push_str(&format!("{:02x}", byte(a)));
            }
            Some(hex)
        }
        ("FLOAT", Value::Number(n)) => {
            if v.name.contains("weight") {
                Some(number_text(n))
            } else {
                Some(format!("{}px", number_text(n)))
            }
        }
        // A reference to no variable stays, and the value is refused.
        (_, Value::String(s)) => Some(
            REF_RE
                .replace_all(s, |c: &Captures<'_>| {
                    by_path
                        .get(c[1].trim())
                        .map_or_else(|| c[0].to_owned(), |n| format!("var({n})"))
                })
                .into_owned(),
        ),
        (_, Value::Number(n)) => Some(number_text(n)),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KUMO: &str = ":root { --bg: #fff; --fg: #111; --accent: #0055ff; --fg-2: #333; \
        --accent-on: var(--bg); --space-2: 8px; --font-body: Inter, sans-serif; } \
        [data-theme=\"dark\"], [data-mode=\"dark\"] { --bg: #000; --fg: #eee; --fg-2: var(--fg); } \
        @media (prefers-reduced-motion: reduce) { :root { --motion-fast: 0ms; } }";

    #[test]
    fn modes_split_light_and_dark_and_resolve() {
        let m = parse_modes(KUMO);
        assert_eq!(m.value("--bg", false), Some("#fff"));
        assert_eq!(m.value("--bg", true), Some("#000"));
        assert_eq!(
            m.value("--accent", true),
            Some("#0055ff"),
            "dark falls back"
        );
        assert_eq!(m.resolved("--accent-on", true).as_deref(), Some("#000"));
        assert_eq!(m.resolved("--fg-2", true).as_deref(), Some("#eee"));
        assert_eq!(m.dark.len(), 3);
        // The reduced-motion block is not dark: its token is light.
        assert_eq!(m.value("--motion-fast", false), Some("0ms"));
    }

    /// `dark` binds the dark mode only as a condition that holds: inside
    /// `:not(…)` or a negated media query it is the light mode's selector.
    #[test]
    fn a_selector_that_rules_dark_out_is_light() {
        let m = parse_modes(
            ":root:not(.dark) { --bg: #fff; --fg: #000; --accent: #f00; } .dark { --bg: #000; }",
        );
        assert_eq!(m.value("--bg", false), Some("#fff"));
        assert_eq!(m.value("--bg", true), Some("#000"));
        assert_eq!(m.value("--accent", false), Some("#f00"));
        assert_eq!(m.dark.len(), 1);
        for light in [
            "html:not([data-theme=\"dark\"])",
            ":root:where(:not(.dark))",
            ":root:not(.theme-a, .dark)",
            "@media not (prefers-color-scheme: dark)",
            "@media not all and (prefers-color-scheme: dark)",
            "@media (not (prefers-color-scheme: dark))",
            "@media (prefers-color-scheme: light)",
        ] {
            assert!(!selector_is_dark(light), "{light}");
            let m = parse_modes(&format!("{light} {{ --bg: #fff; }}"));
            assert_eq!(m.value("--bg", false), Some("#fff"), "{light}");
            assert!(m.dark.is_empty(), "{light}");
        }
        for dark in [
            ".dark",
            "[data-theme=\"dark\"]",
            "[data-theme=dark] :root",
            ".theme-dark",
            // A class named so is taken as the dark mode's, as before.
            ".btn-dark",
            "@media (prefers-color-scheme: dark)",
            "@media (prefers-color-scheme:dark) and (not (prefers-contrast: more))",
            "@media print, (prefers-color-scheme: dark)",
            ":root:not(.light).dark",
            "html:not(.x) .dark",
        ] {
            assert!(selector_is_dark(dark), "{dark}");
        }
    }

    #[test]
    fn modes_match_parse_tokens_without_dark() {
        let css =
            ":root { --a: 1px; /* --b: 2; */ --c: var(--a); } :root[lang=\"ja\"] { --a: 3px; }";
        let m = parse_modes(css);
        assert_eq!(m.light, super::super::parse_tokens(css));
        assert!(m.dark.is_empty());
    }

    #[test]
    fn resolve_stops_on_a_cycle() {
        let m = parse_modes(":root { --a: var(--b); --b: var(--a); --c: var(--x, 4px); }");
        assert!(m.resolved("--a", false).unwrap().contains("var("));
        assert_eq!(m.resolved("--c", false).as_deref(), Some("4px"));
    }

    #[test]
    fn dtcg_writes_references_types_and_modes() {
        let v = dtcg(&parse_modes(KUMO), "Kumo");
        assert_eq!(v["color"]["bg"]["$type"], "color");
        assert_eq!(v["color"]["bg"]["$value"], "#fff");
        assert_eq!(v["color"]["bg"]["$extensions"]["mode"]["dark"], "#000");
        assert_eq!(v["color"]["accent-on"]["$value"], "{color.bg}");
        assert_eq!(
            v["color"]["fg-2"]["$extensions"]["mode"]["dark"],
            "{color.fg}"
        );
        assert_eq!(v["space"]["space-2"]["$type"], "dimension");
        assert_eq!(v["font"]["font-body"]["$type"], "fontFamily");
        assert!(v["color"]["accent"]["$extensions"].get("mode").is_none());
        assert_eq!(
            v["space"]["space-2"]["$extensions"][EXT]["name"],
            "--space-2"
        );
    }

    #[test]
    fn dtcg_round_trips() {
        let m = parse_modes(KUMO);
        let back = import_dtcg(&dtcg(&m, "Kumo")).unwrap();
        for t in m.all() {
            for dark in [false, true] {
                assert_eq!(
                    back.resolved(&t.name, dark),
                    m.resolved(&t.name, dark),
                    "{}",
                    t.name
                );
            }
        }
    }

    #[test]
    fn dtcg_reads_object_values_and_foreign_paths() {
        let v = json!({
            "brand": { "primary": { "$type": "color", "$value": { "colorSpace": "srgb", "components": [1, 0, 0], "hex": "#ff0000" } } },
            "color": { "background": { "$value": "#ffffff" }, "text": { "$value": "{brand.primary}" } },
            "size": { "gap": { "$value": { "value": 4, "unit": "px" } } },
            "shadow": { "card": { "$value": { "offsetX": "0px", "offsetY": "1px", "blur": "2px", "spread": "0px", "color": "#0003" } } },
            "font": { "body": { "$value": ["Inter Tight", "sans-serif"] } },
            "ease": { "out": { "$value": [0.2, 0, 0, 1] } }
        });
        let m = import_dtcg(&v).unwrap();
        assert_eq!(m.value("--brand-primary", false), Some("#ff0000"));
        assert_eq!(m.value("--background", false), Some("#ffffff"));
        assert_eq!(m.value("--text", false), Some("var(--brand-primary)"));
        assert_eq!(m.value("--size-gap", false), Some("4px"));
        assert_eq!(
            m.value("--shadow-card", false),
            Some("0px 1px 2px 0px #0003")
        );
        assert_eq!(
            m.value("--font-body", false),
            Some("\"Inter Tight\", sans-serif")
        );
        assert_eq!(
            m.value("--ease-out", false),
            Some("cubic-bezier(0.2, 0, 0, 1)")
        );
    }

    #[test]
    fn dtcg_refuses_what_css_cannot_take() {
        let not = [
            json!([1, 2]),
            json!("x"),
            json!({}),
            json!({ "a": { "b": 1 } }),
        ];
        for v in not {
            assert_eq!(import_dtcg(&v), Err(ImportError::NotTokens), "{v}");
        }
        let mut deep = json!({ "$value": "#fff" });
        for _ in 0..40 {
            deep = json!({ "g": deep });
        }
        assert_eq!(import_dtcg(&deep), Err(ImportError::NotTokens));
        let many: Map<String, Value> = (0..=MAX_TOKENS)
            .map(|i| (format!("t{i}"), json!({ "$value": "1px" })))
            .collect();
        assert_eq!(
            import_dtcg(&Value::Object(many)),
            Err(ImportError::TooMany { max: MAX_TOKENS })
        );
        for bad in [
            "red; } body { display: none",
            "</style><script>",
            "a /* b",
            "{nope.ref}",
            "x\\\\61",
        ] {
            let v = json!({ "color": { "x": { "$value": bad } } });
            assert_eq!(
                import_dtcg(&v),
                Err(ImportError::BadValue {
                    name: "--x".to_owned()
                }),
                "{bad}"
            );
        }
        let clash = json!({ "a b": { "$value": "1" }, "a-b": { "$value": "2" } });
        assert!(matches!(
            import_dtcg(&clash),
            Err(ImportError::BadName { .. })
        ));
        let kept = json!({ "c": { "$value": "1", "$extensions": { EXT: { "name": "--a; b" } } } });
        assert!(matches!(
            import_dtcg(&kept),
            Err(ImportError::BadName { .. })
        ));
        let empty = json!({ "%%": { "$value": "1" } });
        assert!(matches!(
            import_dtcg(&empty),
            Err(ImportError::BadName { .. })
        ));
    }

    #[test]
    fn tailwind_v4_binds_primary_to_the_accent() {
        let css = tailwind_v4(&parse_modes(KUMO), "Kumo");
        assert!(css.contains("@theme {"), "{css}");
        assert!(css.contains("  --color-primary: #0055ff;"), "{css}");
        assert!(css.contains("  --color-accent-on: #fff;"), "{css}");
        assert!(css.contains("  --spacing-2: 8px;"), "{css}");
        assert!(css.contains("  --font-sans: Inter, sans-serif;"), "{css}");
        assert!(css.contains(".dark,\n[data-theme=\"dark\"] {\n"), "{css}");
        assert!(css.contains("  --color-background: #000;"), "{css}");
        assert!(!css.contains("var("), "values are resolved: {css}");
    }

    #[test]
    fn tailwind_v3_is_a_preset() {
        let js = tailwind_v3(&parse_modes(KUMO), "Kumo");
        assert!(js.contains("module.exports = {"), "{js}");
        let body = js
            .split_once("module.exports = ")
            .unwrap()
            .1
            .trim_end()
            .trim_end_matches(';');
        let v: Value = serde_json::from_str(body).unwrap();
        assert_eq!(v["theme"]["extend"]["colors"]["primary"], "#0055ff");
        assert_eq!(v["theme"]["extend"]["spacing"]["2"], "8px");
        assert_eq!(
            v["theme"]["extend"]["fontFamily"]["body"],
            "Inter, sans-serif"
        );
    }

    #[test]
    fn figma_has_both_modes_and_aliases() {
        let v = figma(&parse_modes(KUMO));
        let modes: Vec<&str> = v["variableModes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        assert_eq!(modes, ["Light", "Dark", "Light", "Dark"]);
        let accent_on = v["variableModeValues"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["variableId"] == "var--accent-on")
            .unwrap();
        assert_eq!(accent_on["value"]["type"], "VARIABLE_ALIAS");
        assert_eq!(accent_on["value"]["id"], "var--bg");
        let back = import_figma_variables(&v).unwrap();
        assert_eq!(back.value("--bg", true), Some("#000000"));
        assert_eq!(back.value("--space-2", false), Some("8px"));
        assert_eq!(back.value("--accent-on", false), Some("var(--bg)"));
        let light_only = figma(&parse_modes(":root { --bg: #fff; }"));
        assert_eq!(light_only["variableModes"].as_array().unwrap().len(), 1);
    }

    /// #569: a string that names tokens keeps the references through
    /// Figma, in both modes; one with a fallback goes resolved, and a
    /// reference to no variable of the file is refused.
    #[test]
    fn figma_strings_keep_their_token_references() {
        let css = ":root { --border: #d2d2d7; --space-2: 8px; \
            --elev-ring: 0 0 0 1px var(--border); \
            --elev-gap: 0 0 0 var(--gap, 4px) var(--border); } \
            [data-theme=\"dark\"] { --border: #333; }";
        let v = figma(&parse_modes(css));
        let values = |id: &str| -> Vec<Value> {
            v["variableModeValues"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|x| x["variableId"] == id)
                .map(|x| x["value"].clone())
                .collect()
        };
        let ring = json!("0 0 0 1px {color.border}");
        assert_eq!(values("var--elev-ring"), [ring.clone(), ring]);
        assert_eq!(
            values("var--elev-gap"),
            [json!("0 0 0 4px #d2d2d7"), json!("0 0 0 4px #333")]
        );
        let back = import_figma_variables(&v).unwrap();
        assert_eq!(
            back.value("--elev-ring", false),
            Some("0 0 0 1px var(--border)")
        );
        assert_eq!(
            back.resolved("--elev-ring", true).as_deref(),
            Some("0 0 0 1px #333333")
        );
        let mut lost = v.clone();
        for x in lost["variableModeValues"].as_array_mut().unwrap() {
            if x["variableId"] == "var--elev-ring" {
                x["value"] = json!("0 0 0 1px {color.gone}");
            }
        }
        assert_eq!(
            import_figma_variables(&lost),
            Err(ImportError::BadValue {
                name: "--elev-ring".to_owned()
            })
        );
    }

    /// The answer of `GET /v1/files/:key/variables/local` reads too: modes
    /// by name, aliases by id, a Web code syntax as the CSS name.
    #[test]
    fn figma_reads_the_local_variables_answer() {
        let v = json!({ "status": 200, "meta": {
            "variableCollections": { "c1": { "name": "Theme", "defaultModeId": "m1",
                "modes": [{ "modeId": "m1", "name": "Mode 1" }, { "modeId": "m2", "name": "Dark" }] } },
            "variables": {
                "v1": { "name": "Brand/Accent", "resolvedType": "COLOR", "variableCollectionId": "c1",
                    "valuesByMode": { "m1": { "r": 1, "g": 0, "b": 0, "a": 1 }, "m2": { "r": 0, "g": 0, "b": 1, "a": 0.5 } } },
                "v2": { "name": "Link", "resolvedType": "COLOR", "variableCollectionId": "c1",
                    "codeSyntax": { "WEB": "var(--link)" },
                    "valuesByMode": { "m1": { "type": "VARIABLE_ALIAS", "id": "v1" } } },
                "v3": { "name": "radius/md", "resolvedType": "FLOAT", "variableCollectionId": "c1",
                    "valuesByMode": { "m1": 8 } }
            } } });
        let m = import_figma_variables(&v).unwrap();
        assert_eq!(m.value("--Brand-Accent", false), Some("#ff0000"));
        assert_eq!(m.value("--Brand-Accent", true), Some("#0000ff80"));
        assert_eq!(m.value("--link", false), Some("var(--Brand-Accent)"));
        assert_eq!(m.value("--radius-md", false), Some("8px"));
    }

    #[test]
    fn figma_refuses_what_css_cannot_take() {
        let post = |vars: Vec<Value>, values: Vec<Value>| {
            json!({
                "variableCollections": [{ "id": "c", "name": "C", "initialModeId": "m" }],
                "variableModes": [],
                "variables": vars,
                "variableModeValues": values,
            })
        };
        let many: Vec<Value> = (0..=MAX_TOKENS)
            .map(|i| json!({ "id": format!("v{i}"), "name": format!("t{i}"), "resolvedType": "STRING" }))
            .collect();
        assert_eq!(
            import_figma_variables(&post(many, vec![])),
            Err(ImportError::TooMany { max: MAX_TOKENS })
        );
        let many: Map<String, Value> = (0..=MAX_TOKENS)
            .map(|i| {
                (
                    format!("v{i}"),
                    json!({ "name": format!("t{i}"), "resolvedType": "STRING" }),
                )
            })
            .collect();
        assert_eq!(
            import_figma_variables(&json!({ "variables": many })),
            Err(ImportError::TooMany { max: MAX_TOKENS })
        );
        let alias = post(
            vec![json!({ "id": "a", "name": "a", "resolvedType": "COLOR" })],
            vec![
                json!({ "variableId": "a", "modeId": "m", "value": { "type": "VARIABLE_ALIAS", "id": "nope" } }),
            ],
        );
        assert_eq!(
            import_figma_variables(&alias),
            Err(ImportError::BadValue {
                name: "--a".to_owned()
            })
        );
        let script = post(
            vec![json!({ "id": "a", "name": "a", "resolvedType": "STRING" })],
            vec![json!({ "variableId": "a", "modeId": "m", "value": "x</style><script>" })],
        );
        assert!(matches!(
            import_figma_variables(&script),
            Err(ImportError::BadValue { .. })
        ));
        assert_eq!(
            import_figma_variables(&json!([])),
            Err(ImportError::NotTokens)
        );
        assert_eq!(
            import_figma_variables(&json!({ "a": 1 })),
            Err(ImportError::NotTokens)
        );
    }

    #[test]
    fn rgba_reads_hex_rgb_and_hsl() {
        assert_eq!(rgba("#fff"), Some([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(
            rgba("#00000080").map(|c| (c[3] * 255.0).round()),
            Some(128.0)
        );
        assert_eq!(rgba("rgb(255 0 0 / 50%)"), Some([1.0, 0.0, 0.0, 0.5]));
        assert_eq!(rgba("rgba(0, 0, 255, 0.5)"), Some([0.0, 0.0, 1.0, 0.5]));
        let red = rgba("hsl(0 100% 50%)").unwrap();
        assert!(
            (red[0] - 1.0).abs() < 1e-9 && red[1].abs() < 1e-9,
            "{red:?}"
        );
        assert_eq!(rgba("oklch(60% 0.2 260)"), None);
        assert_eq!(rgba("#12"), None);
    }
}
