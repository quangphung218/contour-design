//! Puts the bridge script (and optionally a `<base href>`) ahead of all
//! author markup, so it runs before any author code.

use lol_html::{HtmlRewriter, Settings, element};
use std::cell::Cell;

/// The accessibility check (`bridges/od-a11y.js`, #527): one function
/// expression, run by the bridge on `od:a11y-check` and by the daemon in
/// Chrome for `od lint` (`Renderer::evaluate_slides`).
pub const A11Y_JS: &str = include_str!("../../../bridges/od-a11y.js");

/// The bridge, inlined into previews (`bridges/od-bridge.js`), with the
/// accessibility check in front of it as a block-scoped const: the bridge
/// reads it, an author script cannot reach or replace it. The e2e
/// `crates/od-ui/e2e/bridge.e2e.mjs` builds the same text.
pub const BRIDGE_JS: &str = concat!(
    "{\nconst odA11yCheck = ",
    include_str!("../../../bridges/od-a11y.js"),
    ";\n",
    include_str!("../../../bridges/od-bridge.js"),
    "}\n"
);

/// The script that keeps a link within the page (`#s2`) in the page under
/// the preview scope's `<base href>` (`bridges/od-anchor.js`): it goes in
/// with that base wherever scripts run.
pub const ANCHOR_JS: &str = include_str!("../../../bridges/od-anchor.js");

/// The compare script (`bridges/od-compare.js`): a version's frame in the
/// Versions compare view reports its scroll and takes the other's (#526).
pub const COMPARE_JS: &str = include_str!("../../../bridges/od-compare.js");

/// HTML above this size is served untouched (streamed, Range-capable).
pub const MAX_INJECT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum InjectError {
    #[error("HTML is {0} bytes; bridge injection is limited to {MAX_INJECT_BYTES}")]
    TooLarge(usize),
    #[error("HTML rewrite failed: {0}")]
    Rewrite(#[from] lol_html::errors::RewritingError),
}

fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// Whether the author already set a `<base href>`; theirs must win.
fn has_authored_base(html: &[u8]) -> Result<bool, InjectError> {
    let found = Cell::new(false);
    let mut scan = HtmlRewriter::new(
        Settings::new().append_element_content_handler(element!("base[href]", |_el| {
            found.set(true);
            Ok(())
        })),
        |_: &[u8]| {},
    );
    scan.write(html)?;
    scan.end()?;
    Ok(found.get())
}

/// Whether `bytes` hold the text `<base` followed by what may end a tag
/// name, in any case. Every `<base href>` element does, so a page without
/// it has none: the answer when [`has_authored_base`] cannot parse a page.
/// Text that only looks like one (in a comment or a script) says yes.
fn mentions_base(bytes: &[u8]) -> bool {
    bytes.windows(6).any(|w| {
        w[..5].eq_ignore_ascii_case(b"<base")
            && matches!(w[5], b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
    })
}

/// [`has_authored_base`], or [`mentions_base`] when the page cannot be
/// parsed (a parsing ambiguity): a page that may have one keeps its own.
fn may_have_authored_base(html: &[u8]) -> bool {
    has_authored_base(html).unwrap_or_else(|_| mentions_base(html))
}

/// `<base href>` into the preview scope, as the bridge's payload starts.
fn base_tag(href: &str) -> String {
    format!("<base href=\"{}\" data-od-preview-base>", escape_attr(href))
}

/// [`base_tag`] and the script that keeps the page's own links (`#s2`) in
/// the page ([`ANCHOR_JS`]), for a page whose scripts run.
fn live_base_tag(href: &str) -> String {
    let mut out = base_tag(href);
    out.push_str("<script data-od-anchor>");
    out.push_str(ANCHOR_JS);
    out.push_str("</script>");
    out
}

/// `html` with only the `<base href>` [`base_tag`] gives, where the bridge
/// would go (see [`prolog_end`]), for a page whose scripts do not run (a
/// cover, `still=1`). A page with a `<base href>` of its own, or one it
/// may have, comes as it is. No size limit: the caller holds the page.
#[must_use]
pub fn inject_base(html: &[u8], base_href: &str) -> Vec<u8> {
    if may_have_authored_base(html) {
        return html.to_vec();
    }
    inject_base_at(html, &base_tag(base_href))
}

/// [`inject_base`] for a page whose scripts run but that has no bridge
/// (the bridge could not go in): the `<base>` comes with [`ANCHOR_JS`],
/// as in the bridge's payload, so a click on `#s2` stays in the page.
#[must_use]
pub fn inject_live_base(html: &[u8], base_href: &str) -> Vec<u8> {
    if may_have_authored_base(html) {
        return html.to_vec();
    }
    inject_base_at(html, &live_base_tag(base_href))
}

/// Bytes of a page's start that [`BaseScan::head`] keeps: where the
/// `<base>` goes is found in them. A prolog (doctype and comments) longer
/// than this puts it before the rest of the prolog, still ahead of every
/// author element.
pub const SCAN_HEAD_BYTES: usize = 64 * 1024;

/// A rewriter that only looks: its output goes nowhere.
type Scanner = HtmlRewriter<'static, fn(&[u8])>;

/// [`inject_live_base`] for a page read in pieces (one over
/// [`MAX_INJECT_BYTES`], streamed, never held whole): feed it with
/// [`write`](Self::write), then [`splice`](Self::splice) says what goes
/// before the rest of the file.
pub struct BaseScan {
    rewriter: Option<Scanner>,
    found: std::rc::Rc<Cell<bool>>,
    /// The page could not be parsed: [`mentions_base`] decides.
    unparsed: bool,
    mentioned: bool,
    /// The last bytes fed, so a `<base` cut between two pieces is seen.
    carry: Vec<u8>,
    head: Vec<u8>,
}

impl Default for BaseScan {
    fn default() -> Self {
        Self::new()
    }
}

impl BaseScan {
    #[must_use]
    pub fn new() -> Self {
        let found = std::rc::Rc::new(Cell::new(false));
        let seen = std::rc::Rc::clone(&found);
        let sink: fn(&[u8]) = |_| {};
        let rewriter = HtmlRewriter::new(
            Settings::new().append_element_content_handler(element!("base[href]", move |_el| {
                seen.set(true);
                Ok(())
            })),
            sink,
        );
        Self {
            rewriter: Some(rewriter),
            found,
            unparsed: false,
            mentioned: false,
            carry: Vec::new(),
            head: Vec::new(),
        }
    }

    /// The next piece of the page.
    pub fn write(&mut self, chunk: &[u8]) {
        if self.head.len() < SCAN_HEAD_BYTES {
            let room = SCAN_HEAD_BYTES - self.head.len();
            self.head.extend_from_slice(&chunk[..chunk.len().min(room)]);
        }
        if !self.mentioned {
            let mut window = std::mem::take(&mut self.carry);
            window.extend_from_slice(chunk);
            self.mentioned = mentions_base(&window);
            let keep = window.len().saturating_sub(5);
            self.carry = window.split_off(keep);
        }
        if let Some(rewriter) = self.rewriter.as_mut()
            && rewriter.write(chunk).is_err()
        {
            self.rewriter = None;
            self.unparsed = true;
        }
    }

    /// Whether the page fed may have a `<base href>` of its own.
    fn authored(&mut self) -> bool {
        if let Some(rewriter) = self.rewriter.take()
            && rewriter.end().is_err()
        {
            self.unparsed = true;
        }
        if self.unparsed {
            self.mentioned
        } else {
            self.found.get()
        }
    }

    /// The page's first bytes (at most [`SCAN_HEAD_BYTES`]), with the
    /// `<base>` of `base_href` and [`ANCHOR_JS`] in them unless the page
    /// may have its own base. The rest of the page follows them as it is.
    #[must_use]
    pub fn splice(mut self, base_href: &str) -> Vec<u8> {
        if self.authored() {
            return self.head;
        }
        inject_base_at(&self.head, &live_base_tag(base_href))
    }

    /// How many of the page's first bytes [`splice`](Self::splice) stands for.
    #[must_use]
    pub fn head_len(&self) -> usize {
        self.head.len()
    }
}

/// `head` with `tag` where the bridge would go.
fn inject_base_at(head: &[u8], tag: &str) -> Vec<u8> {
    let at = prolog_end(head);
    let mut out = Vec::with_capacity(head.len() + tag.len());
    out.extend_from_slice(&head[..at]);
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(&head[at..]);
    out
}

/// `marked`: the page's elements carry their numbers
/// ([`crate::source_marks`]), which the bridge takes off.
fn payload(base_href: Option<&str>, edit_key: Option<&str>, marked: bool) -> String {
    let mut out = String::with_capacity(BRIDGE_JS.len() + ANCHOR_JS.len() + 128);
    if let Some(href) = base_href {
        out.push_str(&live_base_tag(href));
    }
    match edit_key {
        // The bridge reads and removes it before any author script runs.
        Some(key) => {
            out.push_str("<script data-od-bridge data-od-key=\"");
            out.push_str(&escape_attr(key));
            out.push_str(if marked { "\" data-od-marks>" } else { "\">" });
        }
        None => out.push_str("<script data-od-bridge>"),
    }
    out.push_str(BRIDGE_JS);
    out.push_str("</script>");
    out
}

/// Byte offset of the first token that can be author markup: past a BOM and
/// any whitespace, comments (`<!--…-->`, `<!…>`, `<?…>`) and doctype, none
/// of which can run script. Splicing the bridge here puts it ahead of every
/// author element, in whatever context they open (`<svg>`, `<template>`, an
/// `<iframe onload>`), without dropping the page into quirks mode.
fn prolog_end(html: &[u8]) -> usize {
    let mut at = if html.starts_with(b"\xEF\xBB\xBF") {
        3
    } else {
        0
    };
    loop {
        while html.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        let rest = &html[at..];
        let len = if rest.starts_with(b"<!--") {
            comment_len(rest)
        } else if rest.starts_with(b"<!") || rest.starts_with(b"<?") {
            // Doctype and bogus comments both end at the first `>`.
            rest.iter().position(|&b| b == b'>').map(|i| i + 1)
        } else {
            return at;
        };
        match len {
            Some(len) => at += len,
            // Unclosed: the rest is one comment; nothing after it runs.
            None => return at,
        }
    }
}

/// Length of the comment `rest` opens, ended as the HTML tokenizer ends it:
/// `<!-->`, `<!--->`, else the first `-->` or `--!>`.
fn comment_len(rest: &[u8]) -> Option<usize> {
    // One pass over the `>`s: searching the rest of the file for each closer
    // separately made a run of short comments quadratic. The `--` of `<!--`
    // may close it too (`<!-->`, `<!--->`), but not as `--!>`.
    (4..rest.len())
        .filter(|&i| rest[i] == b'>')
        .find(|&i| &rest[i - 2..i] == b"--" || (i >= 7 && &rest[i - 3..i] == b"--!"))
        .map(|i| i + 1)
}

/// Inserts the bridge (and `<base href>` when given and the author has none)
/// ahead of all author markup, right after the leading doctype and comments
/// (see [`prolog_end`]). The parser opens `<head>` for it; the author's own
/// `<html>`/`<head>` tags after it still apply.
///
/// # Errors
/// [`InjectError::TooLarge`] above [`MAX_INJECT_BYTES`]; rewrite errors.
pub fn inject_bridge(html: &[u8], base_href: Option<&str>) -> Result<Vec<u8>, InjectError> {
    inject_bridge_keyed(html, base_href, None)
}

/// [`inject_bridge`], handing the bridge an edit key (see [`crate::edit_key`]).
///
/// # Errors
/// As [`inject_bridge`].
pub fn inject_bridge_keyed(
    html: &[u8],
    base_href: Option<&str>,
    edit_key: Option<&str>,
) -> Result<Vec<u8>, InjectError> {
    if html.len() > MAX_INJECT_BYTES {
        return Err(InjectError::TooLarge(html.len()));
    }
    let base_href = match base_href {
        Some(href) if !has_authored_base(html)? => Some(href),
        _ => None,
    };
    // Only a load that can be edited needs to know its source.
    let marked = edit_key.and_then(|_| crate::source_marks::mark_elements(html));
    let html = marked.as_deref().unwrap_or(html);
    let payload = payload(base_href, edit_key, marked.is_some());
    let at = prolog_end(html);
    let mut out = Vec::with_capacity(html.len() + payload.len());
    out.extend_from_slice(&html[..at]);
    out.extend_from_slice(payload.as_bytes());
    out.extend_from_slice(&html[at..]);
    Ok(out)
}

/// [`inject_bridge`] with the compare script right after the bridge, for
/// a version shown in the Versions compare view (#526). No edit key: the
/// frame edits nothing.
///
/// # Errors
/// As [`inject_bridge`].
pub fn inject_compare(html: &[u8]) -> Result<Vec<u8>, InjectError> {
    if html.len() > MAX_INJECT_BYTES {
        return Err(InjectError::TooLarge(html.len()));
    }
    let mut payload = payload(None, None, false);
    payload.push_str("<script data-od-compare>");
    payload.push_str(COMPARE_JS);
    payload.push_str("</script>");
    let at = prolog_end(html);
    let mut out = Vec::with_capacity(html.len() + payload.len());
    out.extend_from_slice(&html[..at]);
    out.extend_from_slice(payload.as_bytes());
    out.extend_from_slice(&html[at..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn injected(html: &str, base: Option<&str>) -> String {
        String::from_utf8(inject_bridge(html.as_bytes(), base).unwrap()).unwrap()
    }

    fn bridge_at(out: &str) -> usize {
        out.find("<script data-od-bridge>").expect("bridge present")
    }

    #[test]
    fn bridge_has_no_script_terminator() {
        assert!(!BRIDGE_JS.to_ascii_lowercase().contains("</script"));
        assert!(!COMPARE_JS.to_ascii_lowercase().contains("</script"));
        assert!(!A11Y_JS.to_ascii_lowercase().contains("</script"));
        assert!(!ANCHOR_JS.to_ascii_lowercase().contains("</script"));
    }

    /// `crates/od-ui/e2e/bridge.e2e.mjs` builds the bridge it tests by this
    /// recipe: the check as a block-scoped const in front of the bridge.
    #[test]
    fn the_bridge_carries_the_accessibility_check_in_a_block() {
        let bridge = include_str!("../../../bridges/od-bridge.js");
        assert_eq!(
            BRIDGE_JS,
            format!("{{\nconst odA11yCheck = {A11Y_JS};\n{bridge}}}\n")
        );
        assert!(
            A11Y_JS.trim_end().ends_with("})"),
            "one function expression"
        );
        // Its words reach the host as the page decodes them: a page in
        // another charset (or none, served without one) garbled `×` (e2e).
        assert!(A11Y_JS.is_ascii(), "write non-ASCII as \\u escapes");
    }

    #[test]
    fn the_compare_script_follows_the_bridge_ahead_of_the_author() {
        let html =
            "<!doctype html><html><head><script>window.a=1</script></head><body></body></html>";
        let out = String::from_utf8(inject_compare(html.as_bytes()).unwrap()).unwrap();
        assert!(
            out.starts_with("<!doctype html><script data-od-bridge>"),
            "{out}"
        );
        let bridge = bridge_at(&out);
        let compare = out
            .find("<script data-od-compare>")
            .expect("compare present");
        let author = out.find("<script>window.a").unwrap();
        assert!(bridge < compare && compare < author);
        assert!(!out.contains("data-od-key=\""), "no edit key");
        let big = vec![b' '; MAX_INJECT_BYTES + 1];
        assert!(matches!(
            inject_compare(&big),
            Err(InjectError::TooLarge(_))
        ));
    }

    #[test]
    fn goes_first_in_head_before_author_scripts() {
        let out = injected(
            "<!doctype html><html><head><meta charset=utf-8><script>window.a=1</script></head><body></body></html>",
            None,
        );
        let bridge = bridge_at(&out);
        assert!(bridge < out.find("<meta").unwrap());
        assert!(bridge < out.find("<script>window.a").unwrap());
        assert_eq!(out.matches("<script data-od-bridge>").count(), 1);
    }

    #[test]
    fn script_before_head_still_runs_after_bridge() {
        let out = injected("<html><script>first()</script><head></head></html>", None);
        assert!(bridge_at(&out) < out.find("first()").unwrap());
    }

    #[test]
    fn body_only_and_fragment_documents() {
        let out = injected("<body><p>x</p><script>s()</script></body>", None);
        assert!(out.starts_with("<script data-od-bridge>"));

        let out = injected("<!DOCTYPE html>\n<p>plain</p>", None);
        assert!(out.starts_with("<!DOCTYPE html>\n<script data-od-bridge>"));

        let out = injected("<div>frag</div><script>s()</script>", None);
        assert!(out.starts_with("<script data-od-bridge>"));
    }

    /// P1-2: elements that run code (or hide a `<script>`) before the first
    /// author script, with no `<head>` to anchor on.
    #[test]
    fn goes_before_any_author_markup() {
        for (html, prolog) in [
            ("<iframe onload=x()></iframe><script>s()</script>", ""),
            (
                "<!doctype html><svg><script>s()</script></svg>",
                "<!doctype html>",
            ),
            ("<math><script>s()</script></math>", ""),
            ("<template><script>s()</script></template>", ""),
            ("<noscript><script>s()</script></noscript>", ""),
            (
                "\u{feff} <!-- c -->\n<!DOCTYPE html><!--d--><p>",
                "\u{feff} <!-- c -->\n<!DOCTYPE html><!--d-->",
            ),
            ("<?xml version=\"1.0\"?><svg>", "<?xml version=\"1.0\"?>"),
            ("<!doctype html \"x>y\"><p>", "<!doctype html \"x>"),
        ] {
            let out = injected(html, None);
            assert!(
                out.starts_with(&format!("{prolog}<script data-od-bridge>")),
                "{html}: {out:.80}"
            );
        }
    }

    #[test]
    fn comments_end_where_the_tokenizer_ends_them() {
        for (html, prolog) in [
            ("<!--><p>", "<!-->"),
            ("<!---><p>", "<!--->"),
            ("<!----><p>", "<!---->"),
            ("<!-- a --!><p>", "<!-- a --!>"),
            ("<!----!><p>", "<!----!>"),
            // Not closed: `--!>` cannot reuse the opening dashes.
            ("<!--!><p>-->x", "<!--!><p>-->"),
            ("<!---!><p>-->x", "<!---!><p>-->"),
            ("<!-- -- > --><p>", "<!-- -- > -->"),
            // Unclosed: everything is comment, so the bridge goes before it.
            ("<!-- <p>", ""),
        ] {
            let out = injected(html, None);
            assert!(
                out.starts_with(&format!("{prolog}<script data-od-bridge>")),
                "{html}: {out:.80}"
            );
        }
    }

    #[test]
    fn many_short_comments_scan_in_linear_time() {
        // Each comment used to search the rest of the file for both closers:
        // 400 KB of `<!---->` took 5 s (release) on the request path.
        for unit in ["<!---->", "<!----!>"] {
            let html = format!("{}<p>", unit.repeat(200_000 / unit.len()));
            let started = std::time::Instant::now();
            assert_eq!(prolog_end(html.as_bytes()), html.len() - 3, "{unit}");
            assert!(
                started.elapsed() < std::time::Duration::from_secs(1),
                "{unit}: {:?}",
                started.elapsed()
            );
        }
    }

    #[test]
    fn script_text_mentioning_head_is_not_a_head() {
        let out = injected(
            "<!doctype html><script>var s = '<head>';</script><head></head>",
            None,
        );
        assert!(bridge_at(&out) < out.find("var s").unwrap());
        assert_eq!(out.matches("<script data-od-bridge>").count(), 1);
    }

    #[test]
    fn base_added_unless_authored() {
        let out = injected(
            "<head><title>t</title></head>",
            Some("/api/projects/p/preview/s/a&b/"),
        );
        assert!(
            out.contains("<base href=\"/api/projects/p/preview/s/a&amp;b/\" data-od-preview-base>")
        );
        assert!(out.find("<base").unwrap() < bridge_at(&out));

        let out = injected("<head><base href=\"https://x/\"></head>", Some("/p/"));
        assert!(!out.contains("data-od-preview-base"));
        assert!(out.contains("data-od-bridge"));
    }

    #[test]
    fn edit_key_rides_on_the_bridge_tag() {
        let out =
            String::from_utf8(inject_bridge_keyed(b"<head></head>", None, Some("k\"1")).unwrap())
                .unwrap();
        assert!(
            out.starts_with("<script data-od-bridge data-od-key=\"k&quot;1\" data-od-marks>"),
            "{out:.80}"
        );
    }

    #[test]
    fn rejects_oversized_html() {
        let big = vec![b' '; MAX_INJECT_BYTES + 1];
        assert!(matches!(
            inject_bridge(&big, None),
            Err(InjectError::TooLarge(n)) if n == MAX_INJECT_BYTES + 1
        ));
        let edge = vec![b' '; MAX_INJECT_BYTES];
        assert!(inject_bridge(&edge, None).is_ok());
    }

    /// A page lol_html cannot parse (a parsing ambiguity in strict mode).
    const AMBIGUOUS: &str = "<select><xmp><script>\"use strict\";</script></select>";

    fn based(html: &str) -> String {
        String::from_utf8(inject_base(html.as_bytes(), "/api/projects/p/preview/s/")).unwrap()
    }

    /// A page without the bridge (a cover, a page the bridge could not go
    /// in) gets the `<base>` alone, where the bridge would go.
    #[test]
    fn the_base_alone_goes_ahead_of_the_author() {
        let out =
            based("<!doctype html><html><head><link rel=stylesheet href=a.css></head></html>");
        assert_eq!(
            out,
            "<!doctype html><base href=\"/api/projects/p/preview/s/\" data-od-preview-base>\
             <html><head><link rel=stylesheet href=a.css></head></html>"
        );
        assert!(!out.contains("data-od-bridge"));
        let big = "x".repeat(MAX_INJECT_BYTES + 1);
        assert!(based(&big).starts_with("<base href="), "no size limit");
    }

    /// The author's `<base href>` wins, as with the bridge; a page that
    /// cannot be parsed keeps one it may have, and gets ours otherwise.
    #[test]
    fn an_authored_base_stays_even_when_the_page_cannot_be_parsed() {
        assert!(has_authored_base(AMBIGUOUS.as_bytes()).is_err());
        for page in [
            "<head><base href=\"assets/\"></head><p>x",
            "<head><BASE\nhref=assets/></head>",
            &format!("{AMBIGUOUS}<base href=assets/>"),
        ] {
            assert_eq!(based(page), page);
        }
        assert!(based(AMBIGUOUS).starts_with("<base href=\"/api/"));
        // `<base target>` sets no URL, but text that looks like a base is
        // counted only for a page that cannot be parsed.
        assert!(based("<head><base target=_blank></head>").starts_with("<base href="));
        assert!(based("<!-- <base href=x> --><p>").contains("data-od-preview-base"));
        assert!(mentions_base(b"<!-- <base href=x> -->"));
        assert!(!mentions_base(b"<basefont><bases>"));
    }

    fn scanned(html: &[u8], piece: usize) -> (Vec<u8>, usize) {
        let mut scan = BaseScan::new();
        for chunk in html.chunks(piece) {
            scan.write(chunk);
        }
        let len = scan.head_len();
        (scan.splice("/b/"), len)
    }

    /// A page read in pieces gets what [`inject_live_base`] gives the whole,
    /// whatever the size of the pieces.
    #[test]
    fn a_page_read_in_pieces_gets_the_base_the_whole_page_gets() {
        let tail = "y".repeat(SCAN_HEAD_BYTES * 2);
        let pages = [
            format!("<!doctype html><html><head></head><body>{tail}</body></html>"),
            format!("<!doctype html><p>{tail}<base href=\"assets/\">"),
            format!("{AMBIGUOUS}{tail}"),
            format!("{AMBIGUOUS}{tail}<BaSe href=x>"),
            "<p>short</p>".to_owned(),
        ];
        for page in &pages {
            let whole = String::from_utf8(inject_live_base(page.as_bytes(), "/b/")).unwrap();
            for piece in [1, 3, 5, 6, 4096, SCAN_HEAD_BYTES + 7] {
                if piece < 64 && page.len() > 4096 {
                    continue;
                }
                let (head, len) = scanned(page.as_bytes(), piece);
                assert_eq!(len, page.len().min(SCAN_HEAD_BYTES));
                let mut out = head;
                out.extend_from_slice(&page.as_bytes()[len..]);
                assert_eq!(String::from_utf8(out).unwrap(), whole, "piece {piece}");
            }
        }
        // `<base` cut between two pieces is still seen.
        let page = format!("{AMBIGUOUS}<ba");
        let mut scan = BaseScan::new();
        scan.write(page.as_bytes());
        scan.write(b"se href=x>");
        assert!(scan.authored());
    }

    /// Where our `<base>` goes into a page whose scripts run, the script
    /// that keeps its `#…` links in the page goes right after it (#646):
    /// with the bridge, without it, read whole or in pieces. A still page
    /// runs no script and gets the base alone; a page with its own base
    /// and a bridged page without a base get neither.
    #[test]
    fn the_anchor_script_goes_in_with_the_base_where_scripts_run() {
        let page = "<!doctype html><html><head></head><body><a href=\"#s2\">2</a></body></html>";
        let tag = format!(
            "<base href=\"/b/\" data-od-preview-base><script data-od-anchor>{ANCHOR_JS}</script>"
        );
        let bridged = injected(page, Some("/b/"));
        assert!(
            bridged.starts_with(&format!("<!doctype html>{tag}<script data-od-bridge>")),
            "{bridged:.200}"
        );
        let alone = String::from_utf8(inject_live_base(page.as_bytes(), "/b/")).unwrap();
        assert_eq!(alone, format!("<!doctype html>{tag}{}", &page[15..]));
        let (head, len) = scanned(page.as_bytes(), 7);
        assert_eq!(len, page.len());
        assert_eq!(String::from_utf8(head).unwrap(), alone);
        for out in [
            String::from_utf8(inject_base(page.as_bytes(), "/b/")).unwrap(),
            injected(page, None),
            injected("<head><base href=\"x/\"></head>", Some("/b/")),
            String::from_utf8(inject_live_base(b"<head><base href=\"x/\"></head>", "/b/")).unwrap(),
        ] {
            assert!(!out.contains("data-od-anchor"), "{out:.200}");
        }
    }
}
