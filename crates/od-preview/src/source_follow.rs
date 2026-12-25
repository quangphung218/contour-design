//! Which element of a page is which once the app wrote the page: for the
//! changes kept for other elements (a style tried) while one gets new HTML or
//! goes, and for the Undo and Redo of that.
//!
//! What lies outside the HTML written is the same, element by element. In the
//! new HTML that the user typed for an element, an element of before is
//! another one's match only where something says so ([`pair`]). Where nothing
//! does, it is not followed: its style is dropped, and the app says so. A
//! style on the wrong element would be worse.

use crate::source_marks::names;
use crate::source_patch::{
    RAW_TEXT_TAGS, decode_entities, locate, named, normalize, place, whole_span,
};
use lol_html::html_content::{Element, EndTag, TextChunk};
use lol_html::{DocumentContentHandlers, ElementContentHandlers, HtmlRewriter, Selector, Settings};
use od_contracts::{ElementPlace, FollowedName, FollowedPlace, HeldPlace, SourceEdit};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

/// How much of a text the bridge sends (`plainText`), in UTF-16 units.
const PRINT_UNITS: usize = 160;

/// An element of the source, in the order of the start tags.
struct Node {
    /// The bytes of its start tag, and the end of its end tag if it has one.
    start: usize,
    head_end: usize,
    end: Option<usize>,
    tag: String,
    parent: Option<usize>,
    /// How many elements it is with all those in it.
    size: usize,
    attributes: Vec<(String, String)>,
    text: String,
}

impl Node {
    fn attribute(&self, name: &str) -> Option<&str> {
        let own = self.attributes.iter().find(|(n, _)| n == name);
        own.map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    }
}

struct Page<'a> {
    html: &'a str,
    nodes: Vec<Node>,
}

#[derive(Default)]
struct Reader {
    nodes: Vec<Node>,
    open: Vec<usize>,
}

impl<'a> Page<'a> {
    fn read(html: &'a str) -> Option<Self> {
        let reader: Rc<RefCell<Reader>> = Rc::default();
        let (read, texts) = (Rc::clone(&reader), Rc::clone(&reader));
        let elements =
            ElementContentHandlers::default().element(move |el: &mut Element<'_, '_>| {
                let mut reader = read.borrow_mut();
                let at = el.source_location().bytes();
                let holds = el.can_have_content() && !el.is_self_closing();
                let n = reader.nodes.len();
                let node = Node {
                    start: at.start,
                    head_end: at.end,
                    end: (!holds).then_some(at.end),
                    tag: el.tag_name(),
                    parent: reader.open.last().copied(),
                    size: 1,
                    attributes: el
                        .attributes()
                        .iter()
                        .map(|a| (a.name(), decode_entities(&a.value())))
                        .collect(),
                    text: String::new(),
                };
                reader.nodes.push(node);
                let (close, tag) = (Rc::clone(&read), el.tag_name());
                if holds && let Some(handlers) = el.end_tag_handlers() {
                    reader.open.push(n);
                    handlers.push(Box::new(move |end: &mut EndTag<'_>| {
                        let mut reader = close.borrow_mut();
                        // One left open ends with what it is in.
                        if let Some(i) = reader.open.iter().position(|open| *open == n) {
                            reader.open.truncate(i);
                        }
                        let at = end.source_location().bytes();
                        if at.end > at.start && end.name() == tag {
                            reader.nodes[n].end = Some(at.end);
                        }
                        Ok(())
                    }));
                }
                Ok(())
            });
        let texts = DocumentContentHandlers::default().text(move |t: &mut TextChunk<'_>| {
            let Reader { nodes, open } = &mut *texts.borrow_mut();
            let code = |n: &usize| RAW_TEXT_TAGS.contains(&nodes[*n].tag.as_str());
            if !open.iter().any(code) {
                for n in open.iter() {
                    nodes[*n].text.push_str(t.as_str());
                }
            }
            Ok(())
        });
        let all: Selector = "*".parse().ok()?;
        let settings = Settings::new()
            .append_element_content_handler((Cow::Owned(all), elements))
            .append_document_content_handler(texts);
        let mut rewriter = HtmlRewriter::new(settings, |_: &[u8]| {});
        rewriter.write(html.as_bytes()).ok()?;
        rewriter.end().ok()?;
        let mut nodes = std::mem::take(&mut reader.borrow_mut().nodes);
        for n in (0..nodes.len()).rev() {
            nodes[n].text = normalize(&decode_entities(&nodes[n].text));
            if let Some(parent) = nodes[n].parent {
                nodes[parent].size += nodes[n].size;
            }
        }
        Some(Self { html, nodes })
    }

    fn at(&self, start: usize) -> Option<usize> {
        self.nodes.binary_search_by_key(&start, |n| n.start).ok()
    }

    fn head(&self, n: usize) -> &str {
        &self.html[self.nodes[n].start..self.nodes[n].head_end]
    }

    /// Its own source, if its end is sure.
    fn own(&self, n: usize) -> Option<&str> {
        let node = &self.nodes[n];
        node.end.map(|end| &self.html[node.start..end])
    }

    fn children(&self, n: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let (mut at, end) = (n + 1, n + self.nodes[n].size);
        while at < end {
            out.push(at);
            at += self.nodes[at].size;
        }
        out
    }
}

/// What two elements have in common if they are one.
type Sign<'a> = Option<(&'a str, &'a str)>;
type SignOf = for<'a> fn(&'a Page<'_>, usize) -> Sign<'a>;
/// A sign to pair children by, whether so many old and new ones that have it
/// are enough to tell, and whether only one that went and one that came may be
/// one.
type Way = (SignOf, fn(usize, usize) -> bool, bool);

fn by_od_id<'a>(page: &'a Page<'_>, n: usize) -> Sign<'a> {
    page.nodes[n].attribute("data-od-id").map(|id| (id, ""))
}

fn by_id<'a>(page: &'a Page<'_>, n: usize) -> Sign<'a> {
    page.nodes[n].attribute("id").map(|id| (id, ""))
}

fn by_source<'a>(page: &'a Page<'_>, n: usize) -> Sign<'a> {
    page.own(n).map(|own| (own, ""))
}

fn by_text<'a>(page: &'a Page<'_>, n: usize) -> Sign<'a> {
    let node = &page.nodes[n];
    (!node.text.is_empty()).then_some((&node.tag, &node.text))
}

fn by_start_tag<'a>(page: &'a Page<'_>, n: usize) -> Sign<'a> {
    Some((page.head(n), ""))
}

/// An image has no text: what it shows.
fn by_address<'a>(page: &'a Page<'_>, n: usize) -> Sign<'a> {
    let node = &page.nodes[n];
    let address = node.attribute("src").or_else(|| node.attribute("href"));
    address.map(|address| (node.tag.as_str(), address))
}

/// All but its tag. Not one with no text: two of those say nothing.
fn by_content<'a>(page: &'a Page<'_>, n: usize) -> Sign<'a> {
    let node = &page.nodes[n];
    let inner = &page.html[node.head_end..node.end?];
    let inner = &inner[..inner.rfind("</")?];
    (!node.text.is_empty()).then_some((inner, ""))
}

/// The elements of `was` and what they are in `now`, both in order.
struct Pairs {
    to: Vec<Option<usize>>,
    from: Vec<Option<usize>>,
}

impl Pairs {
    fn new(was: &Page<'_>, now: &Page<'_>) -> Self {
        Self {
            to: vec![None; was.nodes.len()],
            from: vec![None; now.nodes.len()],
        }
    }

    fn set(&mut self, was: usize, now: usize) {
        self.to[was] = Some(now);
        self.from[now] = Some(was);
    }

    fn free(&self, was: usize, now: usize) -> bool {
        self.to[was].is_none() && self.from[now].is_none()
    }
}

/// Pairs the element `a` of `was` with `b` of `now`, the HTML that the user
/// typed in its place, and what is in them:
/// - by a name of its own (`data-od-id`, `id`), by its whole source, or by its
///   tag and text, where that is of one element alone on both sides;
/// - the two themselves, as the one was written over the other, unless it is a
///   box around it ([`wrapped`]);
/// - then in each two that are one, those of their children that lie between
///   the same ones and that nothing else there is like. Only one that came can
///   be one that went, written otherwise: two that changed places are both
///   still there ([`Counts`]).
fn pair(was: &Page<'_>, a: usize, now: &Page<'_>, b: usize, pairs: &mut Pairs) {
    let (old, new) = (a..a + was.nodes[a].size, b..b + now.nodes[b].size);
    for sign in [by_od_id as SignOf, by_id, by_source, by_text] {
        let mut found: HashMap<_, (Vec<usize>, Vec<usize>)> = HashMap::new();
        for n in old.clone() {
            if let Some(sign) = sign(was, n) {
                found.entry(sign).or_default().0.push(n);
            }
        }
        for n in new.clone() {
            if let Some(sign) = sign(now, n) {
                found.entry(sign).or_default().1.push(n);
            }
        }
        for (one, other) in found.into_values() {
            if let ([one], [other]) = (&one[..], &other[..])
                && pairs.free(*one, *other)
            {
                pairs.set(*one, *other);
            }
        }
    }
    if pairs.free(a, b) && !wrapped(was, a, now, b) {
        pairs.set(a, b);
    }
    let mut counts = Counts::new();
    for own in old.clone().filter_map(|n| was.own(n)) {
        counts.entry(own).or_default().0 += 1;
    }
    for own in new.filter_map(|n| now.own(n)) {
        counts.entry(own).or_default().1 += 1;
    }
    // Those that hold others come first.
    for n in old {
        if let Some(at) = pairs.to[n] {
            pair_children(
                was,
                &was.children(n),
                now,
                &now.children(at),
                &counts,
                pairs,
            );
        }
    }
}

/// How many times each source is in the old HTML, and in the new.
type Counts<'a> = HashMap<&'a str, (usize, usize)>;

/// Whether `b`, written over `a`, may be a new box around it: `a` was changed
/// too, so which one it is is not known.
fn wrapped(was: &Page<'_>, a: usize, now: &Page<'_>, b: usize) -> bool {
    let mut inside = b + 1..b + now.nodes[b].size;
    if was.nodes[a].tag == now.nodes[b].tag {
        was.head(a) != now.head(b) && inside.any(|n| now.head(n) == was.head(a))
    } else {
        inside.any(|n| now.nodes[n].tag == was.nodes[a].tag)
    }
}

fn pair_children(
    was: &Page<'_>,
    old: &[usize],
    now: &Page<'_>,
    new: &[usize],
    counts: &Counts<'_>,
    pairs: &mut Pairs,
) {
    let count = |own: Option<&str>| own.and_then(|own| counts.get(own)).copied();
    // One whose end is not sure may be anywhere.
    let went = |n: usize| count(was.own(n)).is_some_and(|(old, new)| old > new);
    let came = |n: usize| count(now.own(n)).is_some_and(|(old, new)| new > old);
    let shape = |page: &Page<'_>, list: &[usize]| -> Vec<String> {
        list.iter().map(|n| page.nodes[*n].tag.clone()).collect()
    };
    // As many, with the same tags: those left as they were are where they were.
    if shape(was, old) == shape(now, new) {
        for (a, b) in old.iter().zip(new) {
            let same = was.own(*a).is_some() && was.own(*a) == now.own(*b);
            if same && pairs.free(*a, *b) {
                pairs.set(*a, *b);
            }
        }
    }
    let one = |n: usize, m: usize| n == 1 && m == 1;
    let as_many = |n: usize, m: usize| n == m;
    let ways: [Way; 5] = [
        // Which of those alike it is makes no difference while none went.
        (by_source, as_many, false),
        (by_text, one, true),
        (by_address, one, true),
        // Only its text is another one, or what is in it.
        (by_start_tag, one, true),
        // Only its tag, and what that says.
        (by_content, one, true),
    ];
    for (sign, enough, changed) in ways {
        let mut found: HashMap<_, (Vec<usize>, Vec<usize>)> = HashMap::new();
        let gaps = (
            gaps(old, new, &pairs.to, |a, b| (a, b)),
            gaps(new, old, &pairs.from, |b, a| (a, b)),
        );
        for (n, gap) in old.iter().zip(gaps.0) {
            if let Some(sign) =
                sign(was, *n).filter(|_| pairs.to[*n].is_none() && (!changed || went(*n)))
            {
                found.entry((gap, sign)).or_default().0.push(*n);
            }
        }
        for (n, gap) in new.iter().zip(gaps.1) {
            if let Some(sign) =
                sign(now, *n).filter(|_| pairs.from[*n].is_none() && (!changed || came(*n)))
            {
                found.entry((gap, sign)).or_default().1.push(*n);
            }
        }
        for (a, b) in found.into_values() {
            if enough(a.len(), b.len()) {
                for (a, b) in a.into_iter().zip(b) {
                    pairs.set(a, b);
                }
            }
        }
    }
}

/// For each of `list`, which ones come before it of those that are in `other`
/// too, as one number that is the same on both sides. `order` puts the old one
/// of two first.
fn gaps(
    list: &[usize],
    other: &[usize],
    to: &[Option<usize>],
    order: fn(usize, usize) -> (usize, usize),
) -> Vec<u64> {
    let mut before = 0_u64;
    let mut out = Vec::with_capacity(list.len());
    for n in list {
        out.push(before);
        if let Some(at) = to[*n].filter(|at| other.binary_search(at).is_ok()) {
            let mut hash = DefaultHasher::new();
            order(*n, at).hash(&mut hash);
            before = before.wrapping_add(hash.finish());
        }
    }
    out
}

/// What each element of `was` is in `now`, the page that `edits` made of it.
/// None: not known of any.
fn follow(was: &Page<'_>, now: &Page<'_>, edits: &[SourceEdit]) -> Option<Pairs> {
    let whole = |e: &SourceEdit| e.outer_html.is_some() || e.remove;
    let mut written = Vec::new();
    let mut last = false;
    for edit in edits {
        if !whole(edit) {
            // Its paths would be those of a page between the two.
            if last {
                return None;
            }
            continue;
        }
        last = true;
        let target = locate(was.html, &edit.selector).ok()?;
        let at = was.at(whole_span(was.html, &target).ok()?.0)?;
        let new = match &edit.outer_html {
            Some(html) => Page::read(html)?.nodes.len(),
            None => 0,
        };
        written.push((at, new));
    }
    written.sort_unstable();
    let mut pairs = Pairs::new(was, now);
    let (mut a, mut b) = (0, 0);
    // What is not written is the same, one by one.
    let same = |to: usize, a: &mut usize, b: &mut usize, pairs: &mut Pairs| {
        while *a < to {
            if was.nodes[*a].tag != now.nodes.get(*b)?.tag {
                return None;
            }
            pairs.set(*a, *b);
            *a += 1;
            *b += 1;
        }
        Some(())
    };
    let mut typed = Vec::new();
    for (at, new) in written {
        if at < a {
            return None;
        }
        same(at, &mut a, &mut b, &mut pairs)?;
        if new > 0 {
            if now.nodes.get(b)?.size != new {
                return None;
            }
            typed.push((a, b));
        }
        a += was.nodes[a].size;
        b += new;
    }
    same(was.nodes.len(), &mut a, &mut b, &mut pairs)?;
    if b != now.nodes.len() {
        return None;
    }
    for (a, b) in typed {
        pair(was, a, now, b, &mut pairs);
    }
    Some(pairs)
}

/// The start of `text` as the bridge sends it.
fn print(text: &str) -> String {
    let mut units = 0;
    text.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= PRINT_UNITS
        })
        .collect()
}

/// Where `edits`, which hold new HTML or a removal, left the elements `held`:
/// `edits` made `now` of `was`, or with `back` they made `was` of `now`. Only
/// those that were still the same ones before it.
pub(crate) fn follow_written(
    was: &str,
    now: &str,
    edits: &[SourceEdit],
    back: bool,
    held: &[HeldPlace],
) -> Vec<FollowedPlace> {
    let all = || {
        let (was, now) = (Page::read(was)?, Page::read(now)?);
        let to = if back {
            follow(&now, &was, edits)?.from
        } else {
            follow(&was, &now, edits)?.to
        };
        let names = names(now.html)?;
        let one = |h: &HeldPlace| {
            let target = locate(was.html, &h.selector).ok()?;
            let here = place(was.html, &target).ok()?;
            let same =
                h.place.own == here.own && ElementPlace::same_element(Some(&h.place), Some(&here));
            if !same && !named(&h.selector) {
                return None;
            }
            let at = to[was.at(whole_span(was.html, &target).ok()?.0)?]?;
            let node = &now.nodes[at];
            let start_of = |selector: &str| {
                let target = locate(now.html, selector).ok()?;
                Some((whole_span(now.html, &target).ok()?.0, target))
            };
            // `body` has no name but its path, nor has one a script made.
            let old = || Some(h.selector.as_str());
            let own = names.get(&node.start).map(String::as_str);
            let marked = h.selector.contains(":not([data-od-");
            let selector = if marked { old() } else { own.or_else(old) }?;
            let (start, target) = start_of(selector)?;
            (start == node.start).then_some(())?;
            Some(FollowedPlace {
                selector: h.selector.clone(),
                was: h.place,
                now: h.place.then(place(now.html, &target).ok()?),
                named: Some(FollowedName {
                    selector: selector.to_owned(),
                    tag: node.tag.clone(),
                    text: print(&node.text),
                }),
            })
        };
        Some(held.iter().filter_map(one).collect())
    };
    all().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source_patch::{apply_edits, follow_places, follow_restore, read_element};
    use std::collections::BTreeMap;

    const BODY: &str = "html > body:nth-of-type(1)";

    fn typed(selector: &str, html: Option<&str>) -> SourceEdit {
        SourceEdit {
            selector: format!("{BODY} > {selector}"),
            outer_html: html.map(str::to_owned),
            remove: html.is_none(),
            ..SourceEdit::default()
        }
    }

    fn held(page: &str, selector: &str) -> HeldPlace {
        let el = read_element(page, selector, None, None, false).unwrap();
        HeldPlace {
            selector: selector.to_owned(),
            place: el.place.unwrap(),
        }
    }

    /// The start tag of what the style of the element with the start tag
    /// `styled` is on once `edits` made another page of `page`, then once
    /// that is undone and redone. Empty: on none.
    fn goes(page: &str, styled: &str, edits: &[SourceEdit]) -> [String; 3] {
        let after = apply_edits(page, edits).unwrap();
        let start = page.find(styled).unwrap();
        let name = names(page).unwrap()[&start].clone();
        let mut held = vec![held(page, &name)];
        let mut out = [const { String::new() }; 3];
        for (step, now) in [&after, page, &after].into_iter().enumerate() {
            let was = if step == 1 { &after } else { page };
            let followed = if step == 0 {
                follow_places(was, now, edits, &held)
            } else {
                follow_restore(was, now, edits, &held)
            };
            let [f] = &followed[..] else { break };
            let named = f.named.as_ref().unwrap();
            let el = read_element(now, &named.selector, None, None, false).unwrap();
            assert_eq!((&el.tag, &el.text), (&named.tag, &named.text));
            assert_eq!(el.place.unwrap().own, f.now.own);
            let head = el.outer_html.find('>').unwrap();
            el.outer_html[..=head].clone_into(&mut out[step]);
            let start = names(now).unwrap();
            assert!(start.values().any(|name| *name == named.selector));
            held = vec![HeldPlace {
                selector: named.selector.clone(),
                place: f.now,
            }];
        }
        out
    }

    const PAGE: &str = "<html><body><h1 id=\"t\">Tea</h1><p>One</p><p>Two</p>\
        <div class=\"card\"><h2>Green tea</h2><p class=\"leaf\">Fresh</p><ul><li>A</li><li>B</li></ul>\
        <img src=\"a.png\"></div><p>Three</p></body></html>";
    const CARD: &str = "div:nth-of-type(1)";

    /// Each place of the style (on the element with the new HTML, in it,
    /// around it, beside it), and each kind of new HTML. `None`: the style
    /// goes, as nothing says where its element is.
    #[test]
    fn a_style_goes_with_its_element_or_nowhere() {
        let card = |inner: &str| format!("<div class=\"card\">{inner}</div>");
        let rest = "<p class=\"leaf\">Fresh</p><ul><li>A</li><li>B</li></ul><img src=\"a.png\">";
        let h2 = "<h2>Green tea</h2>";
        let h1 = "h1:nth-of-type(1)";
        let title = &format!("{CARD} > h2:nth-of-type(1)");
        let list = &format!("{CARD} > ul:nth-of-type(1)");
        for (what, styled, at, html, now) in [
            // On it.
            (
                "text",
                "<h1",
                h1,
                "<h1 id=\"t\">Shop</h1>".to_owned(),
                Some("<h1 id=\"t\">"),
            ),
            (
                "class",
                "<h1",
                h1,
                "<h1 id=\"t\" class=\"x\">Tea</h1>".into(),
                Some("<h1 id=\"t\" class=\"x\">"),
            ),
            (
                "a child",
                "<h1",
                h1,
                "<h1 id=\"t\">Tea <b>x</b></h1>".into(),
                Some("<h1 id=\"t\">"),
            ),
            (
                "tag",
                "<h1",
                h1,
                "<h2 id=\"t\">Tea</h2>".into(),
                Some("<h2 id=\"t\">"),
            ),
            (
                "all of it",
                "<h2",
                title,
                "<h3 class=\"x\">Black</h3>".into(),
                Some("<h3 class=\"x\">"),
            ),
            (
                "a box around it",
                "<div",
                CARD,
                format!("<div>{}</div>", card(&format!("{h2}{rest}"))),
                Some("<div class=\"card\">"),
            ),
            (
                "a box, and its text",
                "<div",
                CARD,
                format!("<div>{}</div>", card(rest)),
                None,
            ),
            (
                "another box, and its text",
                "<h2",
                title,
                "<div><h2>Black</h2></div>".into(),
                None,
            ),
            // In it.
            (
                "text in it",
                "<h2",
                CARD,
                card(&format!("<h2>Black tea</h2>{rest}")),
                Some("<h2>"),
            ),
            (
                "class in it",
                "<p class",
                CARD,
                card(&format!("{h2}{}", rest.replace("leaf", "big"))),
                Some("<p class=\"big\">"),
            ),
            (
                "a class around it",
                "<h2",
                CARD,
                format!("<div class=\"x\">{h2}{rest}</div>"),
                Some("<h2>"),
            ),
            (
                "a tag around it",
                "<p class",
                CARD,
                format!("<section><p>New</p>{h2}{rest}</section>"),
                Some("<p class=\"leaf\">"),
            ),
            (
                "its tag, in it",
                "<h2",
                CARD,
                card(&format!("<h3>Green tea</h3>{rest}")),
                Some("<h3>"),
            ),
            (
                "one before it",
                "<h2",
                CARD,
                card(&format!("<h2>New</h2>{h2}{rest}")),
                Some("<h2>"),
            ),
            ("one beside it gone", "<h2", CARD, card(h2), Some("<h2>")),
            (
                "the text of the one before",
                "<li>B",
                list,
                "<ul><li>Z</li><li>B</li></ul>".into(),
                Some("<li>"),
            ),
            (
                "an image",
                "<img",
                CARD,
                card(&format!(
                    "{h2}{}",
                    rest.replace("\"a.png\"", "\"a.png\" class=\"x\"")
                )),
                Some("<img src=\"a.png\" class=\"x\">"),
            ),
            (
                "a new box around one in it",
                "<h2",
                CARD,
                card(&format!("<div>{h2}</div>{rest}")),
                Some("<h2>"),
            ),
            ("it goes", "<h2", CARD, card(rest), None),
            (
                "it goes, one like it comes at the end",
                "<li>A",
                list,
                "<ul><li>B</li><li>C</li></ul>".into(),
                None,
            ),
            (
                "it goes, the others too",
                "<li>A",
                list,
                "<ul><li>C</li></ul>".into(),
                None,
            ),
            (
                "text and class",
                "<p class",
                CARD,
                card(&format!("{h2}<p>Dry</p>")),
                None,
            ),
            (
                "two texts of a list",
                "<li>A",
                list,
                "<ul><li>C</li><li>D</li></ul>".into(),
                None,
            ),
            // Around it.
            (
                "text inside",
                "<div",
                title,
                "<h2>Black tea</h2>".into(),
                Some("<div class=\"card\">"),
            ),
            (
                "tag inside",
                "<div",
                title,
                "<h3>Green tea</h3>".into(),
                Some("<div class=\"card\">"),
            ),
            (
                "a child inside",
                "<ul",
                list.as_str(),
                "<ul><li>A</li></ul>".into(),
                Some("<ul>"),
            ),
            // Beside it.
            (
                "tag of one before",
                "<p>Two",
                "p:nth-of-type(1)",
                "<div>One</div>".into(),
                Some("<p>"),
            ),
            (
                "a tag like its own",
                "<h2",
                h1,
                "<h2>Tea</h2>".into(),
                Some("<h2>"),
            ),
        ] {
            let edits = [typed(at, Some(&html))];
            let [saved, undone, redone] = goes(PAGE, styled, &edits);
            assert_eq!(saved, now.unwrap_or_default(), "{what}");
            if now.is_some() {
                assert!(
                    undone.starts_with(styled.split('>').next().unwrap()),
                    "{what}, undone: {undone}"
                );
                assert_eq!(redone, saved, "{what}, redone");
            }
        }
        // One that goes takes its place along.
        for (styled, at, now) in [
            ("<p>Two", "p:nth-of-type(1)", "<p>"),
            ("<p>One", "p:nth-of-type(1)", ""),
            ("<div", title, "<div class=\"card\">"),
            ("<li>B", CARD, ""),
        ] {
            assert_eq!(goes(PAGE, styled, &[typed(at, None)])[0], now, "{at} went");
        }
    }

    /// Several changes in one Save: styles and attributes first, then the
    /// HTML of two elements, each by the names of before.
    #[test]
    fn a_save_of_several_changes_takes_the_others_along() {
        let style = SourceEdit {
            selector: format!("{BODY} > p:nth-of-type(3)"),
            style: BTreeMap::from([("color".into(), Some("red".into()))]),
            ..SourceEdit::default()
        };
        let edits = [
            style.clone(),
            typed(CARD, Some("<p>Card <b>gone</b></p>")),
            typed("p:nth-of-type(1)", Some("<div>One</div>")),
        ];
        assert_eq!(goes(PAGE, "<p>Two", &edits), ["<p>", "<p>", "<p>"]);
        assert_eq!(
            goes(PAGE, "<p>Three", &edits)[0],
            "<p style=\"color: red\">"
        );
        assert_eq!(goes(PAGE, "<h2", &edits)[0], "");
        // Written after the HTML, a path is of a page that is not known here.
        assert_eq!(
            follow_places(PAGE, PAGE, &[edits[1].clone(), style], &[held(PAGE, BODY)]),
            []
        );
    }

    /// Alike ones: which of them it is, only while as many are there.
    #[test]
    fn one_of_several_alike_is_not_guessed() {
        let list = |items: &[&str]| -> String {
            let items: String = items.iter().map(|i| format!("<li>{i}</li>")).collect();
            format!("<ul>{items}</ul>")
        };
        let page = format!("<html><body>{}</body></html>", list(&["T", "T", "T"]));
        let second = held(
            &page,
            &format!("{BODY} > ul:nth-of-type(1) > li:nth-of-type(2)"),
        );
        for (items, now) in [
            (&["T", "T", "T"][..], Some(2)),
            (&["T", "Black", "T"], Some(2)),
            (&["New", "T", "T", "T"], Some(3)),
            (&["Black", "T", "T"], Some(2)),
            (&["T", "T"], None),
            (&["T", "T", "T", "T"], None),
            (&["T"], None),
        ] {
            let html = list(items).replace("<ul>", "<ul class=\"x\">");
            let edits = [typed("ul:nth-of-type(1)", Some(&html))];
            let after = apply_edits(&page, &edits).unwrap();
            let followed = follow_places(&page, &after, &edits, std::slice::from_ref(&second));
            let name = followed.first().map(|f| f.named.clone().unwrap().selector);
            let want = now.map(|n| format!("{BODY} > ul:nth-of-type(1) > li:nth-of-type({n})"));
            assert_eq!(name, want, "{items:?}");
        }
    }

    /// A name that ends with what a script did is the page's own: it goes on
    /// as it is, and only while it still names that element.
    #[test]
    fn a_name_of_a_script_goes_on_as_it_is_or_nowhere() {
        let page = "<html><body><p>One</p><p>Two</p><p>Three</p></body></html>";
        let at = format!("{BODY} > p:nth-of-type(2)");
        let remade = format!("{at}:not([data-od-remade])");
        let second = HeldPlace {
            selector: remade.clone(),
            ..held(page, &at)
        };
        for (gone, now) in [(3, Some(&remade)), (1, None)] {
            let edits = [typed(&format!("p:nth-of-type({gone})"), None)];
            let after = apply_edits(page, &edits).unwrap();
            let followed = follow_places(page, &after, &edits, std::slice::from_ref(&second));
            let name = followed
                .first()
                .map(|f| &f.named.as_ref().unwrap().selector);
            assert_eq!(name, now, "the paragraph {gone} went");
        }
    }

    /// The names of the bridge: from the nearest `data-od-id`, and what it
    /// sends of a long text.
    #[test]
    fn an_element_is_named_and_read_as_the_bridge_does() {
        let long = "\u{1f375}".repeat(100);
        let page = format!(
            "<body><section data-od-id=\"a\"><p>x &amp;\n y</p><p>{long}<script>s</script></p></section></body>"
        );
        let edits = [typed(
            "section:nth-of-type(1) > p:nth-of-type(1)",
            Some("<div>x</div>"),
        )];
        let after = apply_edits(&page, &edits).unwrap();
        let of = |selector: &str| {
            let held = [held(&page, selector)];
            follow_places(&page, &after, &edits, &held)[0]
                .named
                .clone()
                .unwrap()
        };
        let second = of("[data-od-id=\"a\"] > p:nth-of-type(2)");
        assert_eq!(second.selector, "[data-od-id=\"a\"] > p:nth-of-type(1)");
        assert_eq!(second.text.encode_utf16().count(), 160);
        assert_eq!(of("[data-od-id=\"a\"]").selector, "[data-od-id=\"a\"]");
        assert_eq!(of(BODY).selector, BODY);
    }

    /// Pages made up at random, and one change of the HTML of an element: the
    /// style is on the element it was on, or on one with the same source.
    #[test]
    fn one_change_never_takes_a_style_to_another_element() {
        let mut seed = 7_u32;
        let mut below = move |of: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % of
        };
        // (tag, text, attribute, its own number)
        type One = (&'static str, &'static str, &'static str, usize);
        let html = |list: &[One]| -> String {
            list.iter()
                .map(|(tag, text, at, _)| format!("<{tag}{at}>{text}</{tag}>"))
                .collect()
        };
        let (mut kept, mut gone) = (0, 0);
        for round in 0..4000 {
            let mut one = |n: usize| -> One {
                (
                    ["p", "p", "b"][below(3)],
                    ["T", "T", "U", "V"][below(4)],
                    ["", "", " class=\"x\""][below(3)],
                    n,
                )
            };
            let old: Vec<One> = (0..5).map(&mut one).collect();
            let mut new = old.clone();
            let extra = one(9);
            let at = below(5);
            match below(6) {
                0 => _ = new.remove(at),
                1 => new.insert(at, extra),
                2 => new[at].1 = extra.1,
                3 => new[at].2 = extra.2,
                4 => new[at].0 = extra.0,
                _ => new.swap(at, (at + 1) % 5),
            }
            let page = format!("<html><body><div>{}</div></body></html>", html(&old));
            let edits = [typed(CARD, Some(&format!("<div>{}</div>", html(&new))))];
            let after = apply_edits(&page, &edits).unwrap();
            let (was, now) = (Page::read(&page).unwrap(), Page::read(&after).unwrap());
            let pairs = follow(&was, &now, &edits).unwrap();
            // `html`, `body` and `div` come first.
            for (n, one) in old.iter().enumerate() {
                let Some(to) = pairs.to[n + 3] else {
                    gone += 1;
                    continue;
                };
                kept += 1;
                let to = new[to - 3];
                let alike = (to.0, to.1, to.2) == (one.0, one.1, one.2);
                assert!(
                    to.3 == one.3 || alike,
                    "round {round}: {one:?} went to {to:?}\n{old:?}\n{new:?}"
                );
            }
        }
        assert!(kept > 15_000 && gone < 4_000, "{kept} kept, {gone} gone");
    }
}
