//! The element of a page's source that holds a byte of it, named as the
//! preview bridge names one (`selectorFor` in `bridges/od-bridge.js`:
//! `[data-od-id="…"]` from the nearest anchor, else a `tag:nth-of-type(n)`
//! path from `html`), so "Find in project" can outline a match in the
//! preview (`od:mark`, #529).
//!
//! The browser's DOM is not the source: it adds `<html>`, `<head>`,
//! `<body>` and `<tbody>`, closes what the source leaves open, and runs
//! scripts that add elements. A path from the source then names another
//! element of the DOM, so this answers only when it can be sure, else
//! `None` (no outline rather than a wrong one):
//! - the nearest `data-od-id` holds, whatever came before it;
//! - every element before the byte (inside that anchor, or in the whole
//!   page) has its end tag in the source (`<html>` and `<body>` aside),
//!   and the HTML parser neither closes nor moves it (#563): a block in a
//!   `<p>`, an `<a>` in an `<a>`, a `<form>` in a `<form>`, an element a
//!   table fosters out, an HTML tag in `<svg>`, a stray `</p>`
//!   (`parser_moves`);
//! - no table part on its path relies on an implied `<tbody>`/`<tr>`;
//! - without an anchor, no script that runs comes before it in the body.
//!
//! The bridge checks the element it finds holds the match too (`od:mark`
//! with `text`), so what this misses outlines nothing, not another
//! element.
//!
//! A byte in code (`<script>`, `<style>`) or in the head shows nothing:
//! `None`.

use lol_html::html_content::{Element, EndTag};
use lol_html::{ElementContentHandlers, HtmlRewriter, Settings};
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

/// Elements that are not drawn, or hold code.
const UNSHOWN: [&str; 12] = [
    "html", "head", "body", "script", "style", "template", "noscript", "meta", "link", "title",
    "base", "textarea",
];

/// Tags whose end may be left out (`</html>`, `</body>`) without moving
/// anything in the DOM.
const OPEN_ENDED: [&str; 2] = ["html", "body"];

#[derive(Debug)]
struct El {
    tag: String,
    od_id: Option<String>,
    /// The start tag's bytes.
    start: (usize, usize),
    /// The start of its end tag; `None` for a void element or an end the
    /// source leaves implied.
    end: Option<usize>,
    void: bool,
    /// A script that runs (no `type`, or a JavaScript one).
    runs: bool,
}

impl El {
    /// Whether byte `at` is inside it (its start tag counts).
    fn holds(&self, at: usize, len: usize) -> bool {
        if self.start.0 <= at && at < self.start.1 {
            return true;
        }
        let end = match self.end {
            Some(e) => e,
            None if OPEN_ENDED.contains(&self.tag.as_str()) => len,
            None => return false,
        };
        self.start.0 <= at && at < end.max(self.start.1)
    }

    fn holds_el(&self, other: &El, len: usize) -> bool {
        self.start.0 < other.start.0 && self.holds(other.start.0, len)
    }
}

fn is_script_that_runs(el: &Element<'_, '_>) -> bool {
    match el.get_attribute("type") {
        None => true,
        Some(t) => {
            let t = t.trim().to_ascii_lowercase();
            t.is_empty() || t == "module" || t.contains("javascript") || t.contains("ecmascript")
        }
    }
}

fn elements(html: &str) -> Option<Vec<El>> {
    let found: Rc<RefCell<Vec<El>>> = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&found);
    let handlers = ElementContentHandlers::default().element(move |el: &mut Element<'_, '_>| {
        let at = el.source_location().bytes();
        let tag = el.tag_name().to_ascii_lowercase();
        let void = !el.can_have_content() || el.is_self_closing();
        let i = {
            let mut list = seen.borrow_mut();
            list.push(El {
                runs: tag == "script" && is_script_that_runs(el),
                od_id: el.get_attribute("data-od-id"),
                tag: tag.clone(),
                start: (at.start, at.end),
                end: None,
                void,
            });
            list.len() - 1
        };
        if !void && let Some(handlers) = el.end_tag_handlers() {
            let list = Rc::clone(&seen);
            handlers.push(Box::new(move |end: &mut EndTag<'_>| {
                let at = end.source_location().bytes();
                // An implied end tag has no bytes of its own: the handler
                // then runs on the parent's end tag (or none).
                if at.end > at.start && end.name().eq_ignore_ascii_case(&tag) {
                    list.borrow_mut()[i].end = Some(at.start);
                }
                Ok(())
            }));
        }
        Ok(())
    });
    let selector = "*".parse().ok()?;
    let settings = Settings::new().append_element_content_handler((Cow::Owned(selector), handlers));
    let mut rewriter = HtmlRewriter::new(settings, |_: &[u8]| {});
    rewriter.write(html.as_bytes()).ok()?;
    rewriter.end().ok()?;
    Rc::try_unwrap(found).ok().map(RefCell::into_inner)
}

fn quote_attr(v: &str) -> String {
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Whether the DOM would put a table part elsewhere than the source does
/// (an implied `<tbody>` or `<tr>`).
fn table_part_moves(tag: &str, parent: Option<&str>) -> bool {
    match tag {
        "tr" => !matches!(parent, Some("tbody" | "thead" | "tfoot")),
        "td" | "th" => parent != Some("tr"),
        "tbody" | "thead" | "tfoot" | "caption" | "colgroup" => parent != Some("table"),
        _ => false,
    }
}

/// Start tags that close an open `<p>` (HTML "in body" insertion mode:
/// "close a p element"). `table` does so only in no-quirks mode; it is
/// here either way, to be on the safe side.
const CLOSES_P: [&str; 41] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "header",
    "hgroup",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "search",
    "section",
    "summary",
    "ul",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "pre",
    "listing",
    "form",
    "plaintext",
    "table",
    "hr",
    "xmp",
    "li",
    "dd",
    "dt",
];

const HEADINGS: [&str; 6] = ["h1", "h2", "h3", "h4", "h5", "h6"];

/// Table parts whose children the parser checks ("in table" insertion
/// mode and the ones after it): any other element is fostered out, before
/// the table.
const TABLE_PARENTS: [&str; 5] = ["table", "tbody", "thead", "tfoot", "tr"];

/// What stays in a table part. `input` stays only when hidden, and a
/// `form` is emptied: both count as moved.
const IN_TABLE: [&str; 12] = [
    "caption", "colgroup", "col", "tbody", "thead", "tfoot", "tr", "td", "th", "script", "style",
    "template",
];

/// What the head keeps; any other element closes it and opens the body.
const IN_HEAD: [&str; 11] = [
    "base", "basefont", "bgsound", "link", "meta", "noframes", "script", "style", "template",
    "title", "noscript",
];

/// HTML start tags that end `<svg>` or `<math>` content ("breaks out" of
/// foreign content).
const BREAKS_FOREIGN: [&str; 45] = [
    "b",
    "big",
    "blockquote",
    "body",
    "br",
    "center",
    "code",
    "dd",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "hr",
    "i",
    "img",
    "li",
    "listing",
    "menu",
    "meta",
    "nobr",
    "ol",
    "p",
    "pre",
    "ruby",
    "s",
    "small",
    "span",
    "strong",
    "strike",
    "sub",
    "sup",
    "table",
    "tt",
    "u",
    "ul",
    "var",
    "font",
];

/// Elements of `<svg>` and `<math>` that hold HTML again.
const HTML_IN_FOREIGN: [&str; 9] = [
    "foreignobject",
    "desc",
    "title",
    "mi",
    "mo",
    "mn",
    "ms",
    "mtext",
    "annotation-xml",
];

/// A page's elements, parsed once, to name the element of many bytes.
#[derive(Debug)]
pub struct PageMap {
    els: Vec<El>,
    parents: Vec<Option<usize>>,
    /// Whether the HTML parser closes or moves each element, so that the
    /// DOM no longer nests or counts it as the source does (#563).
    moved: Vec<bool>,
    /// Where an end tag with no element to end makes one (`</p>`, `</br>`).
    stray_ends: Vec<usize>,
    len: usize,
    body_start: usize,
    head: Option<usize>,
}

/// The starts of `</name` in `html`, `name` in lower case.
fn end_tags(html: &str, name: &str) -> Vec<usize> {
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = html[from..].find("</").map(|i| from + i) {
        let after = i + 2 + name.len();
        if bytes.len() >= after
            && bytes[i + 2..after].eq_ignore_ascii_case(name.as_bytes())
            && bytes
                .get(after)
                .is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
        {
            out.push(i);
        }
        from = i + 2;
    }
    out
}

/// Whether the HTML parser closes or moves element `i` (#563): the DOM
/// then holds it elsewhere, or ends an element the source still has open.
fn parser_moves(els: &[El], parents: &[Option<usize>], has_body: bool, i: usize) -> bool {
    let tag = els[i].tag.as_str();
    let parent = parents[i].map(|p| els[p].tag.as_str());
    let ancestors =
        || std::iter::successors(parents[i], |&p| parents[p]).map(|p| els[p].tag.as_str());
    let under = |name: &str| ancestors().any(|a| a == name);
    // Closed by a start tag inside it.
    if CLOSES_P.contains(&tag) && under("p") {
        return true;
    }
    if matches!(tag, "a" | "form" | "button" | "nobr") && under(tag) {
        return true;
    }
    if tag == "li" {
        for a in ancestors() {
            match a {
                "li" => return true,
                "ul" | "ol" | "menu" => break,
                _ => {}
            }
        }
    }
    if matches!(tag, "dd" | "dt") {
        for a in ancestors() {
            match a {
                "dd" | "dt" => return true,
                "dl" => break,
                _ => {}
            }
        }
    }
    if HEADINGS.contains(&tag) && parent.is_some_and(|p| HEADINGS.contains(&p)) {
        return true;
    }
    if matches!(tag, "option" | "optgroup") && matches!(parent, Some("option" | "optgroup")) {
        return true;
    }
    // Fostered out of a table, or out of a column group.
    if parent.is_some_and(|p| TABLE_PARENTS.contains(&p)) && !IN_TABLE.contains(&tag) {
        return true;
    }
    if parent == Some("colgroup") && !matches!(tag, "col" | "template") {
        return true;
    }
    // The head ends at the first element it does not keep; before a
    // `<body>` of the source, the parser opens its own.
    if parent == Some("head") && !IN_HEAD.contains(&tag) {
        return true;
    }
    if has_body
        && matches!(parent, None | Some("html"))
        && !matches!(tag, "html" | "head" | "body")
        && !IN_HEAD.contains(&tag)
    {
        return true;
    }
    // An HTML tag ends the svg or math it is in.
    if BREAKS_FOREIGN.contains(&tag) {
        for a in ancestors() {
            if HTML_IN_FOREIGN.contains(&a) {
                break;
            }
            if matches!(a, "svg" | "math") {
                return true;
            }
        }
    }
    false
}

impl PageMap {
    /// `None` when `html` cannot be parsed.
    #[must_use]
    pub fn new(html: &str) -> Option<Self> {
        let els = elements(html)?;
        let len = html.len();
        // The parent of each element: the innermost one open at its start.
        let mut parents = Vec::with_capacity(els.len());
        let mut open: Vec<usize> = Vec::new();
        for (i, el) in els.iter().enumerate() {
            while open.last().is_some_and(|&p| !els[p].holds_el(el, len)) {
                open.pop();
            }
            parents.push(open.last().copied());
            open.push(i);
        }
        let body_start = els
            .iter()
            .find(|e| e.tag == "body")
            .map_or(0, |b| b.start.0);
        let head = els.iter().position(|e| e.tag == "head");
        let has_body = els.iter().any(|e| e.tag == "body");
        let moved = (0..els.len())
            .map(|i| parser_moves(&els, &parents, has_body, i))
            .collect();
        // A `</p>` that ends no `<p>` makes an empty one; a `</br>` is a
        // `<br>`.
        let mut stray_ends: Vec<usize> = end_tags(html, "p")
            .into_iter()
            .filter(|&at| !els.iter().any(|e| e.tag == "p" && e.end == Some(at)))
            .collect();
        stray_ends.extend(end_tags(html, "br"));
        Some(Self {
            els,
            parents,
            moved,
            stray_ends,
            len,
            body_start,
            head,
        })
    }

    /// The selector of the element holding byte `at`, as the preview
    /// bridge would name it; `None` when the source cannot say it surely
    /// (see the module).
    #[must_use]
    pub fn selector_at(&self, at: usize) -> Option<String> {
        let (els, len) = (&self.els, self.len);
        if at >= len {
            return None;
        }
        // The innermost element holding `at`, then up by parents.
        let target = (0..els.len()).rev().find(|&i| els[i].holds(at, len))?;
        if UNSHOWN.contains(&els[target].tag.as_str()) {
            return None;
        }
        // Text right in a table part is fostered out, before the table.
        let in_start_tag = els[target].start.0 <= at && at < els[target].start.1;
        if !in_start_tag
            && (TABLE_PARENTS.contains(&els[target].tag.as_str()) || els[target].tag == "colgroup")
        {
            return None;
        }
        let has_body = els.iter().any(|e| e.tag == "body");
        let mut parts = Vec::new();
        let mut anchor = None;
        let mut anchored = false;
        let mut at_el = Some(target);
        while let Some(i) = at_el {
            let el = &els[i];
            if let Some(id) = &el.od_id {
                parts.push(format!("[data-od-id={}]", quote_attr(id)));
                anchored = true;
                anchor = Some(i);
                break;
            }
            let parent = self.parents[i];
            let parent_tag = parent.map(|p| els[p].tag.as_str());
            match el.tag.as_str() {
                "html" => break,
                "head" => return None,
                "body" => {
                    parts.push("body:nth-of-type(1)".to_owned());
                    break;
                }
                _ => {}
            }
            if table_part_moves(&el.tag, parent_tag) {
                return None;
            }
            // A table part before it that the parser wraps (a `<td>` right
            // in a `<tbody>` gets a `<tr>`) adds an element to the DOM
            // beside it, maybe of its kind (#570).
            if (0..i)
                .any(|s| self.parents[s] == parent && table_part_moves(&els[s].tag, parent_tag))
            {
                return None;
            }
            let nth = (0..i)
                .filter(|&s| els[s].tag == el.tag && self.parents[s] == parent)
                .count()
                + 1;
            parts.push(format!("{}:nth-of-type({nth})", el.tag));
            // At the top of a source with no `<body>`, the DOM puts it in
            // the body it makes.
            if matches!(parent_tag, None | Some("html")) {
                if has_body {
                    // An element outside the source's `<body>`.
                    return None;
                }
                parts.push("body:nth-of-type(1)".to_owned());
                break;
            }
            at_el = parent;
        }
        // What the path counts from: the anchor's inside, or the whole page.
        let counted = |e: &El| anchor.is_none_or(|a| els[a].holds_el(e, len));
        // Every element before `at` must end where the source says, and the
        // parser must not close or move it (#563).
        for (i, e) in els.iter().enumerate().filter(|(_, e)| e.start.0 <= at) {
            if !counted(e) {
                continue;
            }
            if e.start.0 < at && e.end.is_none() && !e.void && !OPEN_ENDED.contains(&e.tag.as_str())
            {
                return None;
            }
            if self.moved[i] {
                return None;
            }
        }
        let from = anchor.map_or(0, |a| els[a].start.1);
        if self.stray_ends.iter().any(|&s| from <= s && s < at) {
            return None;
        }
        if !anchored {
            // No script in the body may have run before it.
            for e in els.iter().filter(|e| e.start.0 < at) {
                let in_head = self.head.is_some_and(|h| els[h].holds_el(e, len));
                if e.runs && e.start.0 >= self.body_start && !in_head {
                    return None;
                }
            }
            parts.push("html".to_owned());
        }
        parts.reverse();
        Some(parts.join(" > "))
    }
}

/// [`PageMap::selector_at`] for one byte.
#[must_use]
pub fn selector_at(html: &str, at: usize) -> Option<String> {
    PageMap::new(html)?.selector_at(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(html: &str, needle: &str) -> Option<String> {
        selector_at(html, html.find(needle).expect(needle))
    }

    #[test]
    fn a_text_names_its_closest_element_as_the_bridge_does() {
        let page = "<!doctype html><html><head><title>Bank</title><style>p{}</style></head>\
                    <body><h1>Ngân hàng</h1><p>one</p><section><p>two</p><p>lorem</p></section></body></html>";
        assert_eq!(
            at(page, "Ngân").as_deref(),
            Some("html > body:nth-of-type(1) > h1:nth-of-type(1)")
        );
        assert_eq!(
            at(page, "lorem").as_deref(),
            Some("html > body:nth-of-type(1) > section:nth-of-type(1) > p:nth-of-type(2)")
        );
        // A match in a start tag (a class name) is that element's.
        let classed = "<body><div class=\"hero lorem\"><p>x</p></div></body>";
        assert_eq!(
            at(classed, "lorem").as_deref(),
            Some("html > body:nth-of-type(1) > div:nth-of-type(1)")
        );
    }

    #[test]
    fn the_nearest_anchor_names_it_whatever_came_before() {
        let page = "<body><script>document.body.prepend(document.createElement('p'))</script>\
                    <div data-od-id=\"hero\"><p>a</p><p>lorem</p></div></body>";
        assert_eq!(
            at(page, "lorem").as_deref(),
            Some("[data-od-id=\"hero\"] > p:nth-of-type(2)")
        );
        let quoted = "<div data-od-id='a\"b'>lorem</div>";
        assert_eq!(
            at(quoted, "lorem").as_deref(),
            Some("[data-od-id=\"a\\\"b\"]")
        );
    }

    #[test]
    fn a_source_with_no_html_or_body_gets_the_ones_the_dom_adds() {
        assert_eq!(
            at("<h1>x</h1><p>lorem</p>", "lorem").as_deref(),
            Some("html > body:nth-of-type(1) > p:nth-of-type(1)")
        );
        assert_eq!(
            at("<html><p>a</p><p>lorem</p></html>", "lorem").as_deref(),
            Some("html > body:nth-of-type(1) > p:nth-of-type(2)")
        );
    }

    #[test]
    fn code_and_the_head_show_nothing() {
        let page = "<html><head><title>lorem</title></head><body><script>var lorem</script>\
                    <style>.lorem{}</style></body></html>";
        assert_eq!(at(page, "lorem<"), None, "title");
        assert_eq!(at(page, "var lorem"), None, "script");
        assert_eq!(at(page, ".lorem"), None, "style");
        assert_eq!(
            at("<body>lorem</body>", "lorem"),
            None,
            "text of the body itself"
        );
    }

    #[test]
    fn a_dom_the_source_cannot_say_names_nothing() {
        // The browser puts a <tbody> between the table and its rows.
        let table = "<body><table><tr><td>lorem</td></tr></table></body>";
        assert_eq!(at(table, "lorem"), None);
        let with_body = "<body><table><tbody><tr><td>lorem</td></tr></tbody></table></body>";
        assert_eq!(
            at(with_body, "lorem").as_deref(),
            Some(
                "html > body:nth-of-type(1) > table:nth-of-type(1) > tbody:nth-of-type(1) > \
                 tr:nth-of-type(1) > td:nth-of-type(1)"
            )
        );
        // A script before it may have added elements.
        let script = "<body><script>render()</script><p>lorem</p></body>";
        assert_eq!(at(script, "lorem"), None);
        // A script after it, a data block, or one in the head moves nothing.
        let after = "<head><script>x()</script></head><body><p>lorem</p>\
                     <script type=\"application/json\">{}</script><script>y()</script></body>";
        assert_eq!(
            at(after, "lorem").as_deref(),
            Some("html > body:nth-of-type(1) > p:nth-of-type(1)")
        );
        // An end the source leaves implied before it.
        let open = "<body><ul><li>a<li>lorem</ul></body>";
        assert_eq!(at(open, "lorem"), None);
        let open_p = "<body><p>a<p>lorem</body>";
        assert_eq!(at(open_p, "lorem"), None);
    }

    /// An element after `</body>`: the DOM moves it to the end of the
    /// body, where its place among the body's children is not the source's.
    #[test]
    fn an_element_outside_the_sources_body_names_nothing() {
        let page = "<html><head></head><body><p>alpha</p></body><p>lorem</p></html>";
        assert_eq!(at(page, "lorem"), None);
        assert_eq!(
            at(page, "alpha").as_deref(),
            Some("html > body:nth-of-type(1) > p:nth-of-type(1)")
        );
    }

    /// #563: the HTML parser closes or moves an element the source holds
    /// whole, so the source's count names another element of the DOM.
    #[test]
    fn an_element_the_parser_closes_or_moves_names_nothing() {
        // A block start tag closes the open <p>: the badge comes out of it,
        // and the price is the DOM's second div.
        let pricing = "<!doctype html><html><body><section><h2>Pro plan</h2>\n\
                       <p class=\"lead\"><div>New</div></p>\n\
                       <div>49 USD per month</div><p>Cancel any time.</p></section></body></html>";
        assert_eq!(at(pricing, "49 USD"), None, "div after a div in a p");
        assert_eq!(at(pricing, "Cancel"), None, "p after the p the parser made");
        assert_eq!(at(pricing, "New"), None, "the div moved out of the p");
        // Before the move, the source is the DOM.
        assert_eq!(
            at(pricing, "Pro plan").as_deref(),
            Some("html > body:nth-of-type(1) > section:nth-of-type(1) > h2:nth-of-type(1)")
        );
        // Foster parenting: a div in a table part goes before the table.
        let table = "<body><table><tbody><tr><td>a</td></tr><div>moved</div></tbody></table>\
                     <div>lorem</div></body>";
        assert_eq!(at(table, "lorem"), None, "div after a table that held one");
        assert_eq!(at(table, "moved"), None, "the fostered div");
        // A part the parser wraps before the element (review of #570):
        // the DOM has one more `<tr>`, or `<tbody>`, before it.
        let cell_first =
            "<body><table><tbody><td>a</td><tr><td>Buy</td></tr></tbody></table></body>";
        assert_eq!(
            at(cell_first, "Buy"),
            None,
            "a td right in a tbody gets a tr"
        );
        let row_first =
            "<body><table><tr><td>a</td></tr><tbody><tr><td>Buy</td></tr></tbody></table></body>";
        assert_eq!(
            at(row_first, "Buy"),
            None,
            "a tr right in a table gets a tbody"
        );
        // What follows the table, or another table, is where the source says.
        let after = "<body><table><tr><td>a</td></tr></table><p>lorem</p></body>";
        assert_eq!(
            at(after, "lorem").as_deref(),
            Some("html > body:nth-of-type(1) > p:nth-of-type(1)")
        );
        let anchored = "<body><div data-od-id=\"x\"><table><tr><td>a</td></tr></table><p>lorem</p></div></body>";
        assert_eq!(
            at(anchored, "lorem").as_deref(),
            Some("[data-od-id=\"x\"] > p:nth-of-type(1)")
        );
        let text_in_row = "<body><table><tbody><tr>lorem<td>a</td></tr></tbody></table></body>";
        assert_eq!(
            at(text_in_row, "lorem"),
            None,
            "text in a row goes before the table"
        );
        // An <a> in an <a> closes the outer one.
        let links = "<body><p><a href=\"/a\">one <a href=\"/b\">two</a></a></p><a href=\"/c\">lorem</a></body>";
        assert_eq!(at(links, "two"), None);
        assert_eq!(at(links, "lorem"), None);
        // A <form> in a <form> is dropped.
        let forms = "<body><form><form><input></form></form><form><p>lorem</p></form></body>";
        assert_eq!(at(forms, "lorem"), None);
        // Each kind the spec closes or moves.
        for (page, why) in [
            (
                "<body><li>a<div><li>b</li></div></li><li>lorem</li></body>",
                "li in li",
            ),
            (
                "<body><dl><dt>a<dd>b</dd></dt><dd>lorem</dd></dl></body>",
                "dd in dt",
            ),
            (
                "<body><h1>a<h2>b</h2></h1><h2>lorem</h2></body>",
                "heading in heading",
            ),
            (
                "<body><button>a<button>b</button></button><button>lorem</button></body>",
                "button in button",
            ),
            (
                "<body><table><tr><td>a</td></tr></table><table><thead><p>x</p></thead></table><p>lorem</p></body>",
                "p in thead",
            ),
            (
                "<body><table><colgroup><div>x</div></colgroup></table><div>lorem</div></body>",
                "div in colgroup",
            ),
            (
                "<html><head><div>x</div></head><body><div>lorem</div></body></html>",
                "div in head",
            ),
            (
                "<html><head></head><p>x</p><body><p>lorem</p></body></html>",
                "p before body",
            ),
            (
                "<body><svg><p>x</p></svg><p>lorem</p></body>",
                "html in svg",
            ),
            (
                "<body><math><div>x</div></math><div>lorem</div></body>",
                "html in math",
            ),
            (
                "<body><section><h2>x</h2></p><p>lorem</p></section></body>",
                "stray </p>",
            ),
            ("<body><p>a</p></br><br><p>lorem</p></body>", "stray </br>"),
            (
                "<body><b><p>x</b>y</p><p>lorem</p></body>",
                "misnested end tags",
            ),
            (
                "<body><select><option>a<option>b</option></option><option>lorem</option></select></body>",
                "option in option",
            ),
        ] {
            assert_eq!(at(page, "lorem"), None, "{why}");
        }
        // What stays: a block in a button in a p is still the source's, but
        // the check is on the safe side; a table's own parts and an svg's
        // shapes move nothing.
        let ok = "<body><table><caption>c</caption><colgroup><col></colgroup><thead><tr><th>h</th></tr></thead>\
                  <tbody><tr><td>a</td></tr></tbody></table><svg><foreignObject><div>x</div></foreignObject>\
                  <circle r=\"1\"></circle></svg><p>lorem</p></body>";
        assert_eq!(
            at(ok, "lorem").as_deref(),
            Some("html > body:nth-of-type(1) > p:nth-of-type(1)")
        );
        // A move after the byte leaves it where the source says.
        let later = "<body><p>lorem</p><p><div>x</div></p></body>";
        assert_eq!(
            at(later, "lorem").as_deref(),
            Some("html > body:nth-of-type(1) > p:nth-of-type(1)")
        );
    }

    /// Under an anchor, what the parser moves before the byte counts too,
    /// and so does the anchor itself as an ancestor.
    #[test]
    fn a_move_under_the_anchor_names_nothing() {
        let page =
            "<body><div data-od-id=\"card\"><p><div>New</div></p><div>lorem</div></div></body>";
        assert_eq!(at(page, "lorem"), None);
        let anchor_p = "<body><p data-od-id=\"x\"><div>lorem</div></p></body>";
        assert_eq!(at(anchor_p, "lorem"), None);
        let fine =
            "<body><p><div>x</div></p><div data-od-id=\"card\"><p>a</p><p>lorem</p></div></body>";
        assert_eq!(
            at(fine, "lorem").as_deref(),
            Some("[data-od-id=\"card\"] > p:nth-of-type(2)")
        );
    }

    #[test]
    fn a_byte_past_the_page_is_no_element() {
        assert_eq!(selector_at("<p>x</p>", 99), None);
        assert_eq!(selector_at("", 0), None);
    }
}
