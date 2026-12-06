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
//! - else every element before the byte has its end tag in the source
//!   (`<html>` and `<body>` aside), no table part relies on an implied
//!   `<tbody>`/`<tr>`, and no script that runs comes before it in the
//!   body.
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

/// A page's elements, parsed once, to name the element of many bytes.
#[derive(Debug)]
pub struct PageMap {
    els: Vec<El>,
    parents: Vec<Option<usize>>,
    len: usize,
    body_start: usize,
    head: Option<usize>,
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
        Some(Self {
            els,
            parents,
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
        let has_body = els.iter().any(|e| e.tag == "body");
        let mut parts = Vec::new();
        let mut anchored = false;
        let mut at_el = Some(target);
        while let Some(i) = at_el {
            let el = &els[i];
            if let Some(id) = &el.od_id {
                parts.push(format!("[data-od-id={}]", quote_attr(id)));
                anchored = true;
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
        if !anchored {
            // Every element before `at` must end where the source says, and
            // no script in the body may have run before it.
            for e in els.iter().filter(|e| e.start.0 < at) {
                if e.end.is_none() && !e.void && !OPEN_ENDED.contains(&e.tag.as_str()) {
                    return None;
                }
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

    #[test]
    fn a_byte_past_the_page_is_no_element() {
        assert_eq!(selector_at("<p>x</p>", 99), None);
        assert_eq!(selector_at("", 0), None);
    }
}
