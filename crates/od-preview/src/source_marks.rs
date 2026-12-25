//! Marks on the elements of a page's source (#704), for a preview load that
//! can be edited. The bridge takes them off before any script of the page
//! runs, so it knows which element of the page is which of the source once
//! the scripts have moved, copied or made some.

use lol_html::html_content::{Element, EndTag};
use lol_html::{ElementContentHandlers, HtmlRewriter, Selector, Settings};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// The attribute that holds an element's number (`bridges/od-bridge.js`).
pub const MARK_ATTR: &str = "data-od-n";
/// Not marked: never edited in the page, or (`html`, `head`, `body`) known
/// to the bridge by their tag.
const UNMARKED_TAGS: [&str; 11] = [
    "html", "head", "body", "script", "style", "template", "noscript", "meta", "link", "title",
    "base",
];
/// What they hold is no element of the page: a template's is copied, and a
/// `noscript`'s is text where scripts run.
const INERT_TAGS: [&str; 2] = ["template", "noscript"];

/// An element that is open where the source is read.
struct Open {
    serial: usize,
    tag: String,
    /// Its number, when it is marked.
    n: Option<usize>,
    /// How many children it has by tag.
    children: HashMap<String, usize>,
}

/// What a marked element is in, in the source.
#[derive(Clone, Copy)]
enum Within {
    Marked(usize),
    Body,
    Head,
    Html,
    Nothing,
}

struct Mark {
    /// The byte after the tag's name.
    at: usize,
    within: Within,
    nth: usize,
    tag: String,
    /// Its `data-od-id`.
    id: Option<String>,
}

#[derive(Default)]
struct Reader {
    serial: usize,
    open: Vec<Open>,
    top: HashMap<String, usize>,
    marks: Vec<Mark>,
    has_html: bool,
    has_body: bool,
    /// The `data-od-id` of `html`, `head` and `body`.
    root_ids: HashMap<String, String>,
}

impl Reader {
    fn start(&mut self, tag: String, at: usize, holds: bool, id: Option<String>) -> usize {
        self.serial += 1;
        self.has_html |= tag == "html";
        self.has_body |= tag == "body";
        if let Some(id) = &id
            && matches!(tag.as_str(), "html" | "head" | "body")
        {
            self.root_ids
                .entry(tag.clone())
                .or_insert_with(|| id.clone());
        }
        let children = match self.open.last_mut() {
            Some(parent) => &mut parent.children,
            None => &mut self.top,
        };
        let nth = children.entry(tag.clone()).or_default();
        *nth += 1;
        let nth = *nth;
        let mut n = None;
        // Its name goes in a selector as it is.
        let plain = tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if plain
            && !UNMARKED_TAGS.contains(&tag.as_str())
            && let Some(within) = self.within()
        {
            n = Some(self.marks.len());
            self.marks.push(Mark {
                at,
                within,
                nth,
                tag: tag.clone(),
                id,
            });
        }
        if holds {
            let (serial, children) = (self.serial, HashMap::new());
            self.open.push(Open {
                serial,
                tag,
                n,
                children,
            });
        }
        self.serial
    }

    fn within(&self) -> Option<Within> {
        if self
            .open
            .iter()
            .any(|o| INERT_TAGS.contains(&o.tag.as_str()))
        {
            return None;
        }
        let tags: Vec<&str> = self.open.iter().map(|o| o.tag.as_str()).collect();
        match tags.as_slice() {
            [] => Some(Within::Nothing),
            ["html"] => Some(Within::Html),
            ["body"] | ["html", "body"] => Some(Within::Body),
            ["head"] | ["html", "head"] => Some(Within::Head),
            _ => self.open.last()?.n.map(Within::Marked),
        }
    }

    /// An end tag closes its element and all left open in it.
    fn end(&mut self, serial: usize) {
        if let Some(i) = self.open.iter().position(|o| o.serial == serial) {
            self.open.truncate(i);
        }
    }

    /// What the bridge starts its path with; None: it has none that is sure.
    fn root(&self, within: Within) -> Option<String> {
        Some(match within {
            Within::Marked(n) => n.to_string(),
            Within::Body => "body".to_owned(),
            Within::Head => "head".to_owned(),
            // The browser makes the body that the source leaves out, and
            // `source_patch` reads the path without it.
            Within::Html | Within::Nothing if !self.has_body => {
                if matches!(within, Within::Nothing) && self.has_html {
                    return None;
                }
                "body".to_owned()
            }
            Within::Html => "html".to_owned(),
            Within::Nothing => return None,
        })
    }

    /// What the bridge calls mark `n` (`sourceSelector`): its path from the
    /// nearest `data-od-id`, or from the root.
    fn name(&self, n: usize) -> Option<String> {
        let mut steps = Vec::new();
        let mut at = self.marks.get(n)?;
        loop {
            if let Some(id) = &at.id {
                steps.push(by_id(id));
                break;
            }
            steps.push(format!("{}:nth-of-type({})", at.tag, at.nth));
            if let Within::Marked(up) = at.within {
                at = self.marks.get(up)?;
                continue;
            }
            let root = self.root(at.within)?;
            if let Some(id) = self.root_ids.get(&root) {
                steps.push(by_id(id));
                break;
            }
            if root != "html" {
                steps.push(format!("{root}:nth-of-type(1)"));
            }
            steps.push(
                self.root_ids
                    .get("html")
                    .map_or("html".to_owned(), |id| by_id(id)),
            );
            break;
        }
        steps.reverse();
        Some(steps.join(" > "))
    }
}

/// The step of the element with the `data-od-id` `id` (the bridge's
/// `quoteAttr`).
fn by_id(id: &str) -> String {
    let id = id.replace('\\', "\\\\").replace('"', "\\\"");
    format!("[data-od-id=\"{id}\"]")
}

/// What the bridge calls each element of `html` it may edit, by the byte its
/// start tag begins at.
pub(crate) fn names(html: &str) -> Option<HashMap<usize, String>> {
    let reader = read(html.as_bytes())?;
    let reader = reader.borrow();
    let named = reader.marks.iter().enumerate().filter_map(|(n, mark)| {
        let start = mark.at - 1 - mark.tag.len();
        Some((start, reader.name(n)?))
    });
    Some(named.collect())
}

fn read(html: &[u8]) -> Option<Rc<RefCell<Reader>>> {
    let reader = Rc::new(RefCell::new(Reader::default()));
    let read = Rc::clone(&reader);
    let handlers = ElementContentHandlers::default().element(move |el: &mut Element<'_, '_>| {
        let tag = el.tag_name();
        let at = el.source_location().bytes().start + 1 + tag.len();
        let id = el
            .get_attribute("data-od-id")
            .map(|id| html_escape::decode_html_entities(&id).into_owned());
        let serial = read.borrow_mut().start(tag, at, el.can_have_content(), id);
        if let Some(handlers) = el.end_tag_handlers() {
            let read = Rc::clone(&read);
            handlers.push(Box::new(move |_: &mut EndTag<'_>| {
                read.borrow_mut().end(serial);
                Ok(())
            }));
        }
        Ok(())
    });
    let all: Selector = "*".parse().ok()?;
    let settings = Settings::new().append_element_content_handler((Cow::Owned(all), handlers));
    let mut rewriter = HtmlRewriter::new(settings, |_: &[u8]| {});
    rewriter.write(html).ok()?;
    rewriter.end().ok()?;
    Some(reader)
}

/// `html` with a mark on each start tag that can be edited; every other byte
/// stays. None when it cannot be parsed for sure: its elements cannot be
/// read from the source either.
///
/// A mark is the element's number, what it is in (a number, or `body`,
/// `head`, `html`), and which one of its tag it is there. The bridge makes
/// the element's path of these, not of the page: where a tag is left open,
/// the browser puts what follows elsewhere than `source_patch` reads it (a
/// `<p>` ends at a `<div>`), and the same path names another element.
#[must_use]
pub fn mark_elements(html: &[u8]) -> Option<Vec<u8>> {
    let reader = read(html)?;
    let reader = reader.borrow();
    let mut out = Vec::with_capacity(html.len() + reader.marks.len() * (MARK_ATTR.len() + 24));
    let mut from = 0;
    for (n, mark) in reader.marks.iter().enumerate() {
        let Some(root) = reader.root(mark.within) else {
            continue;
        };
        // Right after the tag's name, as the page has it.
        out.extend_from_slice(html.get(from..mark.at)?);
        let (nth, tag) = (mark.nth, &mark.tag);
        out.extend_from_slice(format!(" {MARK_ATTR}=\"{n} {root} {tag} {nth}\"").as_bytes());
        from = mark.at;
    }
    out.extend_from_slice(html.get(from..)?);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source_patch::candidates;

    fn marked(html: &str) -> String {
        String::from_utf8(mark_elements(html.as_bytes()).unwrap()).unwrap()
    }

    #[test]
    fn every_element_that_can_be_edited_gets_its_mark() {
        assert_eq!(
            marked(
                "<!doctype html><HTML lang=vi><body class=a><DIV\nid=x><img src=a.png/><p>Trà</DIV></body>"
            ),
            "<!doctype html><HTML lang=vi><body class=a><DIV data-od-n=\"0 body div 1\"\nid=x>\
             <img data-od-n=\"1 0 img 1\" src=a.png/><p data-od-n=\"2 0 p 1\">Trà</DIV></body>"
        );
    }

    #[test]
    fn code_and_templates_are_left_as_they_are() {
        for html in [
            "<script>x = '<p>made</p>'</script>",
            "<style>p > b {}</style>",
            "<!-- <p>gone</p> -->",
            "<template><li><b>row</b></li><template><i>in</i></template><u>on</u></template>",
            "<noscript><img src=a.png></noscript>",
        ] {
            assert_eq!(
                marked(&format!("{html}<h1>T</h1>")),
                format!("{html}<h1 data-od-n=\"0 body h1 1\">T</h1>")
            );
        }
        assert_eq!(
            marked("<textarea><p></textarea><b>x</b>"),
            "<textarea data-od-n=\"0 body textarea 1\"><p></textarea><b data-od-n=\"1 body b 1\">x</b>"
        );
    }

    /// The path of each mark, as the bridge makes it.
    fn paths(html: &str) -> Vec<String> {
        let marked = marked(html);
        let marks: Vec<Vec<&str>> = marked
            .split(&format!("{MARK_ATTR}=\""))
            .skip(1)
            .map(|m| m.split('"').next().unwrap().split(' ').collect())
            .collect();
        let mut out = Vec::new();
        for mark in &marks {
            let mut parts = Vec::new();
            let mut at = mark;
            loop {
                parts.push(format!("{}:nth-of-type({})", at[2], at[3]));
                match at[1] {
                    "html" => break,
                    root @ ("body" | "head") => {
                        parts.push(format!("{root}:nth-of-type(1)"));
                        break;
                    }
                    n => at = marks.iter().find(|m| m[0] == n).unwrap(),
                }
            }
            parts.push("html".to_owned());
            parts.reverse();
            out.push(parts.join(" > "));
        }
        out
    }

    /// The path in a mark names its own element, however the page is
    /// written: `x` numbers the start tags here.
    fn each_path_is_its_own(html: &str) {
        let mut numbered = String::new();
        let mut n = 0;
        let mut parts = html.split('@');
        numbered.push_str(parts.next().unwrap());
        for part in parts {
            numbered.push_str(&format!(" x=\"{n}\"{part}"));
            n += 1;
        }
        let paths = paths(&numbered);
        assert_eq!(paths.len(), n, "{numbered}");
        for (n, path) in paths.iter().enumerate() {
            let found = named_by(&numbered, path);
            // With no `<body>` a path of a few steps may match more: then
            // `source_patch` refuses it.
            let sure = html.contains("<body>");
            assert!(
                found == [n.to_string()] || (!sure && found.is_empty()),
                "{path} of {numbered}: {found:?}"
            );
        }
    }

    /// The `x` of what `source_patch` finds by `path`: its first form that
    /// matches one element.
    fn named_by(html: &str, path: &str) -> Vec<String> {
        for form in candidates(html, path).unwrap() {
            let found = Rc::new(RefCell::new(Vec::new()));
            let seen = Rc::clone(&found);
            let handlers =
                ElementContentHandlers::default().element(move |el: &mut Element<'_, '_>| {
                    seen.borrow_mut()
                        .push(el.get_attribute("x").unwrap_or_default());
                    Ok(())
                });
            let settings = Settings::new()
                .append_element_content_handler((Cow::Owned(form.parse().unwrap()), handlers));
            let mut rewriter = HtmlRewriter::new(settings, |_: &[u8]| {});
            rewriter.write(html.as_bytes()).unwrap();
            rewriter.end().unwrap();
            let found = found.take();
            if found.len() == 1 {
                return found;
            }
        }
        Vec::new()
    }

    #[test]
    fn the_path_in_a_mark_names_its_own_element() {
        for html in [
            "<html><body><p@>One<div@>Two</div><div@>Three</div></p><div@>Four</div><p@>Five</p></body></html>",
            "<body><p@>One<ul@><li@>A<li@>B</ul><p@>Two<ul@><li@>C</ul></body>",
            "<html><head><title>T</title></head><div@>A</div><div@>B</div></html>",
            "<h1@>A</h1><h1@>B</h1>",
            "<table@><tr@><td@>1<td@>2<tr@><td@>3</table><p@>x</p>",
            "<body><b@><p@>x</b>y</p><p@>z</p></body>",
            "<html><body><div@>A</div></body><div@>B</div></html>",
            "<body><svg@><g@><path@ d=''/><path@ d=''/></g><path@ d=''/></svg><br@><br@><p@>x</p></body>",
            "<body></b><div@></i><p@>x</div></p><p@>y</body>",
        ] {
            each_path_is_its_own(html);
        }
        // An image of a drawing, not the old name of `<img>`.
        each_path_is_its_own(
            "<body><svg@><image@ href=a.png /><image@ href=b.png></image></svg></body>",
        );
        // The second would be named as the first.
        let after = marked("<html><p>A</p></html><p>B</p>");
        assert_eq!(after.matches(MARK_ATTR).count(), 1);
        assert!(after.ends_with("</html><p>B</p>"));
        // After the end of the page nothing is sure.
        assert!(!marked("<html><body></body></html><p>x</p>").contains(MARK_ATTR));
    }

    /// Every element of HTML and SVG (and the wrong case of its name): with
    /// no script, a mark's path is the place in the page, which names the
    /// element as before the marks (#704). Those with no mark are never drawn.
    #[test]
    fn every_tag_keeps_the_name_it_has_in_the_page() {
        let html = "a abbr acronym address area article aside audio b bdi bdo big blockquote \
            br button canvas center cite code data datalist del details dfn dialog dir div dl \
            dt dd em embed fieldset figcaption figure font footer form h1 h2 h3 h4 h5 h6 \
            header hgroup hr i iframe img input ins kbd label legend li main map mark marquee \
            math menu meter nav nobr object ol optgroup option output p param picture pre \
            progress q rp rt ruby s samp search section select slot small source span strike \
            strong sub summary sup svg table textarea time track tt u ul var video wbr x-tea \
            caption col colgroup tbody td tfoot th thead tr";
        let svg = "a animate animateMotion animateTransform circle clipPath defs desc ellipse \
            feBlend feColorMatrix feFlood feGaussianBlur feImage feMerge feMergeNode feOffset \
            filter foreignObject g image line linearGradient marker mask metadata mpath path \
            pattern polygon polyline radialGradient rect set stop svg switch symbol text \
            textPath tspan use view";
        let own = |open: &str, tags: &str, close: &str, at: &str| {
            for tag in tags.split_whitespace() {
                let page = format!(
                    "<html><body>{open}<{tag} x=0></{tag}><{tag} x=1>{close}</body></html>"
                );
                let paths = paths(&page);
                for n in 0..2 {
                    let name = tag.to_lowercase();
                    let want = format!(
                        "html > body:nth-of-type(1) > {at}{name}:nth-of-type({})",
                        n + 1
                    );
                    // The second is in the first where that has no end tag.
                    let path = paths.iter().rev().nth(1 - n).unwrap();
                    assert_eq!(path, &want, "{page}");
                    assert_eq!(named_by(&page, path), [n.to_string()], "{page}");
                }
            }
        };
        own("", html, "", "");
        own("<svg>", svg, "</svg>", "svg:nth-of-type(1) > ");
        for tag in UNMARKED_TAGS {
            assert!(
                !format!(" {html} {svg} ").contains(&format!(" {tag} ")),
                "{tag}"
            );
        }
    }

    /// Tags opened and closed in any order.
    #[test]
    fn any_page_gives_each_element_its_own_path() {
        let tags = ["p", "div", "ul", "li", "b", "br", "table", "tr", "td"];
        let mut seed = 1u32;
        let mut next = |of: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % of
        };
        for page in 0..400 {
            let mut html = ["", "<body>", "<html><head></head><body>"][page % 3].to_owned();
            for _ in 0..next(30) {
                let tag = tags[next(tags.len())];
                html.push_str(&if next(5) < 3 {
                    format!("<{tag}@>")
                } else {
                    format!("</{tag}>")
                });
            }
            each_path_is_its_own(&html);
        }
    }
}
