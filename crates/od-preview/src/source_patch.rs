//! Writes edits made in the preview back into the HTML source (spec 1.2:
//! inspect, direct text edit). An edit names its element by the bridge's
//! selector (`[data-od-id=…]` or a `tag:nth-of-type()` path from `html`),
//! which `lol_html` matches on the source token stream.
//!
//! The browser's DOM is not the source: it adds implied `<html>`/`<body>`
//! and runs author scripts. So an edit applies only when its selector hits
//! exactly one source element that still has the tag and reads the text
//! the preview showed (`expect_tag`, `expect_text`), and a text edit only
//! when that element is text-only. Anything else is refused rather than
//! guessed.
//!
//! The bridge names an element of the source by its path in the source, also
//! once scripts moved it (`source_marks`). One that is not of the source has
//! a path that ends in [`MADE`] or [`REMADE`].
//!
//! Manual edit adds attribute changes, a replacement for the element's
//! whole HTML and removal. Those two splice the source at the element's
//! exact byte span (start tag to end tag), so the rest stays byte-identical
//! and an element whose end tag the source leaves implied is refused.

use crate::source_follow::follow_written;
use lol_html::html_content::{ContentType, Element, EndTag, TextChunk};
use lol_html::{DocumentContentHandlers, ElementContentHandlers, HtmlRewriter, Selector, Settings};
use od_contracts::{
    ElementPlace, FollowedPlace, HeldPlace, SourceAttribute, SourceEdit, SourceElementResponse,
};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Elements whose text is code, never prose.
pub(crate) const RAW_TEXT_TAGS: [&str; 4] = ["script", "style", "template", "noscript"];
/// Longest selector accepted (the bridge's paths stay far below).
const MAX_SELECTOR_LEN: usize = 2048;
/// Longest attribute value and replacement HTML accepted.
const MAX_ATTR_VALUE: usize = 64 * 1024;
const MAX_OUTER_HTML: usize = 512 * 1024;
/// The attribute edits and comments find elements by; it never changes.
const ANCHOR_ATTR: &str = "data-od-id";
/// Elements that are not drawn on the page.
const UNRENDERED_TAGS: [&str; 10] = [
    "html", "head", "body", "script", "style", "template", "noscript", "meta", "link", "title",
];
/// Ends the bridge's path of an element a script of the page made: no path of
/// the source names it, whatever is there.
const MADE: &str = ":not([data-od-made])";
/// The same for one that a script made where the page had an element of the
/// source, which is gone: it stands for that one if it reads the same and
/// nothing else in the source does.
const REMADE: &str = ":not([data-od-remade])";
/// A style edit's `expect_text` shorter than the element's text must be at
/// least this long to count as its start (the bridge caps what it sends).
const MIN_TEXT_PREFIX: usize = 64;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PatchError {
    #[error("invalid selector {0:?}")]
    InvalidSelector(String),
    #[error("no element in the source matches {0:?} (it may be created by a script)")]
    NotFound(String),
    #[error("{count} elements in the source match {selector:?}")]
    Ambiguous { selector: String, count: usize },
    #[error("only text-only elements can be edited in place")]
    NotTextOnly,
    #[error("the source text changed since the preview loaded (found {found:?})")]
    TextMismatch { found: String },
    #[error("the source element is a <{found}>, the preview's is not")]
    TagMismatch { found: String },
    #[error(
        "the page changed and another element reads the same: which one was meant is not known"
    )]
    Moved,
    #[error("invalid style property {0:?}")]
    InvalidStyle(String),
    #[error("an edit needs a style change, new text, attributes, new HTML or a removal")]
    Empty,
    #[error("invalid attribute {0:?}")]
    InvalidAttribute(String),
    #[error("{0:?} cannot be changed here: edits and comments find the element by it")]
    ProtectedAttribute(String),
    #[error("{0}")]
    InvalidEdit(&'static str),
    #[error("the replacement must be exactly one element ({0})")]
    InvalidHtml(&'static str),
    #[error("the source leaves this element's end tag implied; edit it in the source")]
    NoEndTag,
    #[error("<{0}> cannot be removed")]
    NotRemovable(String),
    #[error("the page's last visible element cannot be removed")]
    LastElement,
    #[error("HTML rewrite failed: {0}")]
    Rewrite(String),
}

impl From<lol_html::errors::RewritingError> for PatchError {
    fn from(e: lol_html::errors::RewritingError) -> Self {
        Self::Rewrite(e.to_string())
    }
}

/// Applies `edits` in order and returns the new source. New HTML and removals
/// at the end of the list go together: each names its element, and the place
/// of it, as in the page before the first edit.
///
/// # Errors
/// The first edit that cannot be placed exactly (see [`PatchError`]).
pub fn apply_edits(html: &str, edits: &[SourceEdit]) -> Result<String, PatchError> {
    try_edits(html, edits).map_err(|(_, e)| e)
}

/// [`apply_edits`], with the place in the list of the edit refused.
///
/// # Errors
/// As [`apply_edits`].
pub fn try_edits(html: &str, edits: &[SourceEdit]) -> Result<String, (usize, PatchError)> {
    let whole = |edit: &SourceEdit| edit.outer_html.is_some() || edit.remove;
    let last = edits.iter().rev().take_while(|e| whole(e)).count();
    let (first, last) = edits.split_at(edits.len() - last);
    let mut out = html.to_owned();
    // The places are the ones the page had before these edits: they are
    // compared with that page, until an edit moves elements in it.
    let mut page = html.to_owned();
    for (i, edit) in first.iter().enumerate() {
        let at = |e| (i, e);
        let next = apply_edit(&out, edit).map_err(at)?;
        check_place(&page, edit).map_err(at)?;
        if whole(edit) {
            page.clone_from(&next);
        }
        out = next;
    }
    // The last in the page goes first: it renames none of those before it.
    let mut order = Vec::new();
    for (i, edit) in last.iter().enumerate() {
        let at = |e| (first.len() + i, e);
        // What it reads as is told before where it is.
        apply_edit(&page, edit).map_err(at)?;
        check_place(&page, edit).map_err(at)?;
        let target = locate(&page, &edit.selector).map_err(at)?;
        let (start, end) = span(&page, &target.selector).map_err(at)?;
        if order.iter().any(|&(s, e, _)| start < e && s < end) {
            return Err(at(PatchError::InvalidEdit(
                "two edits replace one part of the page",
            )));
        }
        order.push((start, end, i));
    }
    order.sort_unstable_by_key(|&(start, ..)| std::cmp::Reverse(start));
    for (.., i) in order {
        out = apply_edit(&out, &last[i]).map_err(|e| (first.len() + i, e))?;
    }
    Ok(out)
}

fn apply_edit(html: &str, edit: &SourceEdit) -> Result<String, PatchError> {
    let whole = edit.outer_html.is_some() || edit.remove;
    let changes = !edit.style.is_empty() || edit.text.is_some() || !edit.attributes.is_empty();
    if !whole && !changes {
        return Err(PatchError::Empty);
    }
    if (whole && changes) || (edit.outer_html.is_some() && edit.remove) {
        return Err(PatchError::InvalidEdit(
            "new HTML or a removal goes alone in its edit",
        ));
    }
    for (prop, value) in &edit.style {
        check_style(prop, value.as_deref())?;
    }
    for (name, value) in &edit.attributes {
        check_attribute(name, value.as_deref())?;
        if name.eq_ignore_ascii_case("style") && !edit.style.is_empty() {
            return Err(PatchError::InvalidEdit(
                "set the style attribute or style properties, not both",
            ));
        }
    }
    // A text edit replaces the whole text, so it must match whole.
    let target = checked_target(
        html,
        &edit.selector,
        edit.expect_tag.as_deref(),
        edit.expect_text.as_deref(),
        edit.text.is_some(),
    )?;
    if edit.text.is_some()
        && (target.descendants > 0 || RAW_TEXT_TAGS.contains(&target.tag.as_str()))
    {
        return Err(PatchError::NotTextOnly);
    }
    if let Some(new) = &edit.outer_html {
        let (start, end) = span(html, &target.selector)?;
        let replacement = one_root(new, anchor_of(html, &target.selector)?.as_deref())?;
        return Ok(format!("{}{replacement}{}", &html[..start], &html[end..]));
    }
    if edit.remove {
        if ["html", "head", "body"].contains(&target.tag.as_str()) {
            return Err(PatchError::NotRemovable(target.tag));
        }
        let (start, end) = span(html, &target.selector)?;
        let out = format!("{}{}", &html[..start], &html[end..]);
        if rendered_count(&out)? == 0 {
            return Err(PatchError::LastElement);
        }
        return Ok(out);
    }
    let out = rewrite(html, &target.selector, edit, target.chunks > 0)?;
    if edit.whole_picture && target.tag == "img" {
        return one_picture(&out, &target.selector);
    }
    Ok(out)
}

/// `html` with nothing beside the `src` of the `<img>` at `selector` that names
/// a picture for it: a browser takes one of the `srcset` first, and before it
/// one of the `<source>`s that stand before it in its `<picture>`.
fn one_picture(html: &str, selector: &str) -> Result<String, PatchError> {
    let (img, _) = start_tag(html, selector)?;
    let sources = RefCell::new(Vec::new());
    let found = RefCell::new(vec![img]);
    let at = |el: &Element<'_, '_>| el.source_location().bytes().start;
    let on = |css: &str, handlers| Ok::<_, PatchError>((Cow::Owned(parse(css)?), handlers));
    let settings = Settings::new()
        .append_element_content_handler(on(
            "picture",
            ElementContentHandlers::default().element(|_: &mut Element<'_, '_>| {
                sources.borrow_mut().clear();
                Ok(())
            }),
        )?)
        .append_element_content_handler(on(
            "picture source",
            ElementContentHandlers::default().element(|el: &mut Element<'_, '_>| {
                sources.borrow_mut().push(at(el));
                Ok(())
            }),
        )?)
        .append_element_content_handler(on(
            "picture img",
            ElementContentHandlers::default().element(|el: &mut Element<'_, '_>| {
                if at(el) == img {
                    found.borrow_mut().extend(sources.borrow().iter());
                }
                Ok(())
            }),
        )?);
    let mut reader = HtmlRewriter::new(settings, |_: &[u8]| {});
    reader.write(html.as_bytes())?;
    reader.end()?;
    let found = found.borrow();
    let mut out = Vec::with_capacity(html.len());
    let settings = Settings::new().append_element_content_handler(on(
        "img, source",
        ElementContentHandlers::default().element(|el: &mut Element<'_, '_>| {
            if found.contains(&at(el)) {
                el.remove_attribute("srcset");
                el.remove_attribute("sizes");
            }
            Ok(())
        }),
    )?);
    let mut rewriter = HtmlRewriter::new(settings, |c: &[u8]| out.extend_from_slice(c));
    rewriter.write(html.as_bytes())?;
    rewriter.end()?;
    String::from_utf8(out).map_err(|e| PatchError::Rewrite(e.to_string()))
}

/// `found`, a text of the source, is the `expected` one. The page sends only
/// the start of a long text, which is enough unless the text itself is
/// written (`whole`).
fn reads_as(found: &str, expected: &str, whole: bool) -> bool {
    let expected = normalize(expected);
    let starts =
        !whole && expected.chars().count() >= MIN_TEXT_PREFIX && found.starts_with(&expected);
    found == expected || starts
}

/// The one source element `selector` names, checked against the tag and
/// text the preview showed. `whole_text`: the text must match whole, not
/// just its start.
fn checked_target(
    html: &str,
    selector: &str,
    expect_tag: Option<&str>,
    expect_text: Option<&str>,
    whole_text: bool,
) -> Result<Target, PatchError> {
    let by_script = || PatchError::NotFound(selector.trim().to_owned());
    if is_made(selector) {
        return Err(by_script());
    }
    let remade = selector.trim().ends_with(REMADE);
    let target = locate(html, selector)?;
    if let Some(expected) = expect_tag
        && !target.tag.eq_ignore_ascii_case(expected.trim())
    {
        return Err(if remade {
            by_script()
        } else {
            PatchError::TagMismatch { found: target.tag }
        });
    }
    if remade {
        let reads_same =
            expect_text.is_some_and(|text| reads_as(&read_text(&target), text, whole_text));
        if !reads_same || has_double(html, &target)? {
            return Err(by_script());
        }
        return Ok(target);
    }
    if let Some(expected) = expect_text {
        let found = read_text(&target);
        if !reads_as(&found, expected, whole_text) {
            return Err(PatchError::TextMismatch { found });
        }
    }
    Ok(target)
}

/// Whether `selector` names an element that a script of the page made.
#[must_use]
pub fn is_made(selector: &str) -> bool {
    selector.trim().ends_with(MADE)
}

/// The text of `target` as the page shows it with no script.
fn read_text(target: &Target) -> String {
    normalize(&decode_entities(&target.text))
}

/// One element as the source has it (manual edit reads it before showing
/// its attributes and HTML). `shown`: `html` is the page the preview shows,
/// so an element that reads otherwise there is still this one, and a script
/// of the page changed its text (#705).
///
/// # Errors
/// As [`apply_edits`] for a selector that does not name exactly one
/// element that still reads as expected; [`PatchError::NoEndTag`].
pub fn read_element(
    html: &str,
    selector: &str,
    expect_tag: Option<&str>,
    expect_text: Option<&str>,
    shown: bool,
) -> Result<SourceElementResponse, PatchError> {
    let (target, text_by_script) =
        match checked_target(html, selector, expect_tag, expect_text, false) {
            Err(PatchError::TextMismatch { .. }) if shown => (
                checked_target(html, selector, expect_tag, None, false)?,
                true,
            ),
            found => (found?, false),
        };
    let (start, end) = span(html, &target.selector)?;
    let attributes = RefCell::new(Vec::new());
    {
        let handlers = ElementContentHandlers::default().element(|el: &mut Element<'_, '_>| {
            *attributes.borrow_mut() = el
                .attributes()
                .iter()
                .map(|a| SourceAttribute {
                    name: a.name(),
                    value: decode_entities(&a.value()),
                })
                .collect();
            Ok(())
        });
        run(html, &target.selector, handlers)?;
    }
    let text_only = target.descendants == 0 && !RAW_TEXT_TAGS.contains(&target.tag.as_str());
    let place = place(html, &target)?;
    Ok(SourceElementResponse {
        place: Some(place),
        text: read_text(&target),
        tag: target.tag,
        attributes: attributes.into_inner(),
        outer_html: html[start..end].to_owned(),
        text_only,
        text_by_script,
    })
}

/// Whether the source check takes text `a` for text `b`: the same, or the
/// same start of a long one.
fn reads_like(a: &str, b: &str) -> bool {
    a == b || {
        let start = |s: &str| s.chars().take(MIN_TEXT_PREFIX).collect::<String>();
        let a = start(a);
        a.chars().count() == MIN_TEXT_PREFIX && a == start(b)
    }
}

/// Byte span of the one element `target` names.
pub(crate) fn whole_span(html: &str, target: &Target) -> Result<(usize, usize), PatchError> {
    match span(html, &target.selector) {
        // Its end is not in the source: all after its start tag counts as
        // after it.
        Err(PatchError::NoEndTag) => start_tag(html, &target.selector),
        found => found,
    }
}

/// Where the one element `target` names is in the source.
pub(crate) fn place(html: &str, target: &Target) -> Result<ElementPlace, PatchError> {
    let (start, end) = whole_span(html, target)?;
    let text = read_text(target);
    let twin = readings(html, &target.tag)?
        .iter()
        .any(|el| el.start != start && reads_like(&el.text(), &text));
    Ok(ElementPlace {
        twin,
        own: ElementPlace::hash(&html[start..end]),
        before: ElementPlace::hash(&html[..start]),
        after: ElementPlace::hash(&html[end..]),
    })
}

/// Where the write that made `after` of `before` left the elements `held`:
/// only those that were still the same ones right before it.
#[must_use]
pub fn follow_places(
    before: &str,
    after: &str,
    edits: &[SourceEdit],
    held: &[HeldPlace],
) -> Vec<FollowedPlace> {
    if held.is_empty() {
        return Vec::new();
    }
    if !in_place(edits) {
        return follow_written(before, after, edits, false, held);
    }
    // Text, styles and attributes move no element.
    let follow = |h: &HeldPlace| {
        let was = place(before, &locate(before, &h.selector).ok()?).ok()?;
        if h.place.own != was.own || !ElementPlace::same_element(Some(&h.place), Some(&was)) {
            return None;
        }
        Some(FollowedPlace {
            selector: h.selector.clone(),
            was: h.place,
            now: h
                .place
                .then(place(after, &locate(after, &h.selector).ok()?).ok()?),
            named: None,
        })
    };
    held.iter().filter_map(follow).collect()
}

/// Whether `edits` change what elements say and look like, and move none:
/// texts, styles and attributes only.
#[must_use]
pub fn in_place(edits: &[SourceEdit]) -> bool {
    !edits.iter().any(|e| e.outer_html.is_some() || e.remove)
}

/// Where a restore that puts the page `after` over `before` leaves the
/// elements `held`: only those still the same ones right before it. `edits`
/// are those of the step it undoes or redoes, as the app says. None is
/// followed unless they do make one page of the other: the two pages alone do
/// not tell a text typed from elements that changed places.
#[must_use]
pub fn follow_restore(
    before: &str,
    after: &str,
    edits: &[SourceEdit],
    held: &[HeldPlace],
) -> Vec<FollowedPlace> {
    let makes = |from: &str, to: &str| apply_edits(from, edits).is_ok_and(|out| out == to);
    if held.is_empty() {
        Vec::new()
    } else if makes(before, after) {
        follow_places(before, after, edits, held)
    } else if !makes(after, before) {
        Vec::new()
    } else if in_place(edits) {
        follow_places(before, after, edits, held)
    } else {
        follow_written(before, after, edits, true, held)
    }
}

/// Byte span of the start tag of the element `selector` matches.
fn start_tag(html: &str, selector: &str) -> Result<(usize, usize), PatchError> {
    let found = Cell::new(None);
    run(
        html,
        selector,
        ElementContentHandlers::default().element(|el: &mut Element<'_, '_>| {
            let at = el.source_location().bytes();
            found.set(Some((at.start, at.end)));
            Ok(())
        }),
    )?;
    found
        .get()
        .ok_or_else(|| PatchError::NotFound(selector.to_owned()))
}

/// An element being read by [`readings`]: its start, its attributes, its text
/// in chunks, and whether its end tag is still to come.
struct Reading {
    start: usize,
    attributes: Vec<(String, String)>,
    chunks: Vec<String>,
    open: bool,
}

impl Reading {
    /// Its text as the page shows it with no script.
    fn text(&self) -> String {
        normalize(&decode_entities(&self.chunks.concat()))
    }
}

/// Each `tag` element, its text without nested code.
fn readings(html: &str, tag: &str) -> Result<Vec<Reading>, PatchError> {
    let all: Rc<RefCell<Vec<Reading>>> = Rc::default();
    {
        let seen = Rc::clone(&all);
        let read = Rc::clone(&all);
        let handlers = ElementContentHandlers::default()
            .element(move |el: &mut Element<'_, '_>| {
                let at = seen.borrow().len();
                let close = Rc::clone(&seen);
                let open = el.end_tag_handlers().is_some_and(|handlers| {
                    handlers.push(Box::new(move |_: &mut EndTag<'_>| {
                        close.borrow_mut()[at].open = false;
                        Ok(())
                    }));
                    true
                });
                seen.borrow_mut().push(Reading {
                    start: el.source_location().bytes().start,
                    attributes: sorted_attributes(el),
                    chunks: Vec::new(),
                    open,
                });
                Ok(())
            })
            .text(move |t: &mut TextChunk<'_>| {
                for el in read.borrow_mut().iter_mut().filter(|el| el.open) {
                    el.chunks.push(t.as_str().to_owned());
                }
                Ok(())
            });
        let mut settings =
            Settings::new().append_element_content_handler((Cow::Owned(parse(tag)?), handlers));
        // Code is no text: its handler sees a chunk right after the one above.
        for code in RAW_TEXT_TAGS {
            let read = Rc::clone(&all);
            let drop_code = ElementContentHandlers::default().text(move |_: &mut TextChunk<'_>| {
                for el in read.borrow_mut().iter_mut().filter(|el| el.open) {
                    el.chunks.pop();
                }
                Ok(())
            });
            let sel = parse(&format!("{tag} {code}"))?;
            settings = settings.append_element_content_handler((Cow::Owned(sel), drop_code));
        }
        let mut rewriter = HtmlRewriter::new(settings, |_: &[u8]| {});
        rewriter.write(html.as_bytes())?;
        rewriter.end()?;
    }
    Ok(all.take())
}

fn sorted_attributes(el: &Element<'_, '_>) -> Vec<(String, String)> {
    let mut out: Vec<_> = (el.attributes().iter())
        .map(|a| (a.name(), decode_entities(&a.value())))
        .collect();
    out.sort();
    out
}

/// Whether another element of the source has the start tag of `target` and
/// reads the same: then nothing says which of them a script made again. The
/// bridge names one so only when its start tag is the one of `target`.
fn has_double(html: &str, target: &Target) -> Result<bool, PatchError> {
    let (start, _) = whole_span(html, target)?;
    let text = read_text(target);
    let all = readings(html, &target.tag)?;
    let Some(own) = all.iter().find(|el| el.start == start) else {
        return Ok(true);
    };
    Ok(all.iter().any(|el| {
        el.start != start && el.attributes == own.attributes && reads_like(&el.text(), &text)
    }))
}

/// Whether `selector` names its element by its own `data-od-id`: that name
/// says which one it is, wherever it is.
pub(crate) fn named(selector: &str) -> bool {
    selector
        .rsplit(" > ")
        .next()
        .is_some_and(|last| last.trim_start().starts_with("[data-od-id="))
}

/// The element `edit` was started on is the one its selector names now
/// ([`ElementPlace`]). Every write goes through here. New HTML holds all that
/// was in the element, so it is written only over the source it was made
/// from, whatever tells the element: its text does not say that an image, an
/// attribute or the end of a long text changed.
fn check_place(html: &str, edit: &SourceEdit) -> Result<(), PatchError> {
    let over = edit.expect_place.filter(|_| edit.outer_html.is_some());
    if over.is_none() && named(&edit.selector) {
        return Ok(());
    }
    let now = place(html, &locate(html, &edit.selector)?)?;
    if over.is_some_and(|was| was.own != now.own) {
        return Err(PatchError::Moved);
    }
    if named(&edit.selector) {
        return Ok(());
    }
    // With no text to tell it by (a script changes it), its own source does.
    let own = edit.expect_text.is_some() || edit.expect_place.is_none_or(|was| was.own == now.own);
    if own && ElementPlace::same_element(edit.expect_place.as_ref(), Some(&now)) {
        Ok(())
    } else {
        Err(PatchError::Moved)
    }
}

/// Runs `handlers` on the elements `selector` matches, output dropped.
fn run(html: &str, selector: &str, handlers: ElementContentHandlers<'_>) -> Result<(), PatchError> {
    let settings =
        Settings::new().append_element_content_handler((Cow::Owned(parse(selector)?), handlers));
    let mut rewriter = HtmlRewriter::new(settings, |_: &[u8]| {});
    rewriter.write(html.as_bytes())?;
    rewriter.end()?;
    Ok(())
}

/// Start of an element and, once its end tag is seen, its end.
type Span = (usize, Option<usize>);

/// Byte span of the one element `selector` matches: its start tag through
/// its end tag (the start tag alone for a void element).
fn span(html: &str, selector: &str) -> Result<(usize, usize), PatchError> {
    let found: Rc<Cell<Option<Span>>> = Rc::new(Cell::new(None));
    let seen = Rc::clone(&found);
    let handlers = ElementContentHandlers::default().element(move |el: &mut Element<'_, '_>| {
        let start = el.source_location().bytes();
        if !el.can_have_content() || el.is_self_closing() {
            seen.set(Some((start.start, Some(start.end))));
            return Ok(());
        }
        seen.set(Some((start.start, None)));
        let close = Rc::clone(&seen);
        let tag = el.tag_name();
        if let Some(handlers) = el.end_tag_handlers() {
            handlers.push(Box::new(move |end: &mut EndTag<'_>| {
                let at = end.source_location().bytes();
                // An implied end tag has no bytes of its own: the handler
                // then runs on the parent's end tag (or none).
                if let Some((s, None)) = close.get()
                    && at.end > at.start
                    && end.name().eq_ignore_ascii_case(&tag)
                {
                    close.set(Some((s, Some(at.end))));
                }
                Ok(())
            }));
        }
        Ok(())
    });
    run(html, selector, handlers)?;
    match found.get() {
        Some((start, Some(end))) if end <= html.len() => Ok((start, end)),
        Some(_) => Err(PatchError::NoEndTag),
        None => Err(PatchError::NotFound(selector.to_owned())),
    }
}

/// The element's `data-od-id`, if it has one.
fn anchor_of(html: &str, selector: &str) -> Result<Option<String>, PatchError> {
    let anchor = RefCell::new(None);
    run(
        html,
        selector,
        ElementContentHandlers::default().element(|el: &mut Element<'_, '_>| {
            *anchor.borrow_mut() = el.get_attribute(ANCHOR_ATTR);
            Ok(())
        }),
    )?;
    Ok(anchor.into_inner())
}

/// `html` when it is exactly one element (comments and whitespace around
/// it allowed) that closes; the old element's `data-od-id` goes on the new
/// root when it has none, so edits and comments still find it.
fn one_root(html: &str, anchor: Option<&str>) -> Result<String, PatchError> {
    if html.len() > MAX_OUTER_HTML {
        return Err(PatchError::InvalidHtml("too long"));
    }
    let depth = Rc::new(Cell::new(0usize));
    let roots = Cell::new(0usize);
    let stray_text = Cell::new(false);
    let mut out = Vec::with_capacity(html.len() + 32);
    {
        let level = Rc::clone(&depth);
        let handlers = ElementContentHandlers::default().element(|el: &mut Element<'_, '_>| {
            if level.get() == 0 {
                roots.set(roots.get() + 1);
                if roots.get() == 1
                    && let Some(id) = anchor
                    && el.get_attribute(ANCHOR_ATTR).is_none()
                {
                    el.set_attribute(ANCHOR_ATTR, id)?;
                }
            }
            if el.can_have_content() && !el.is_self_closing() {
                level.set(level.get() + 1);
                let up = Rc::clone(&level);
                if let Some(handlers) = el.end_tag_handlers() {
                    handlers.push(Box::new(move |_: &mut EndTag<'_>| {
                        up.set(up.get().saturating_sub(1));
                        Ok(())
                    }));
                }
            }
            Ok(())
        });
        let text_depth = Rc::clone(&depth);
        let stray = &stray_text;
        let text = DocumentContentHandlers::default().text(move |t: &mut TextChunk<'_>| {
            if text_depth.get() == 0 && !t.as_str().trim().is_empty() {
                stray.set(true);
            }
            Ok(())
        });
        let settings = Settings::new()
            .append_element_content_handler((Cow::Owned(parse("*")?), handlers))
            .append_document_content_handler(text);
        let mut rewriter = HtmlRewriter::new(settings, |c: &[u8]| out.extend_from_slice(c));
        rewriter.write(html.as_bytes())?;
        rewriter.end()?;
    }
    match roots.get() {
        0 => return Err(PatchError::InvalidHtml("no element")),
        1 => {}
        _ => return Err(PatchError::InvalidHtml("several elements")),
    }
    if stray_text.get() {
        return Err(PatchError::InvalidHtml("text outside the element"));
    }
    if depth.get() != 0 {
        return Err(PatchError::InvalidHtml("an element is not closed"));
    }
    String::from_utf8(out).map_err(|e| PatchError::Rewrite(e.to_string()))
}

/// How many drawn elements the page has (outside `<head>`).
fn rendered_count(html: &str) -> Result<usize, PatchError> {
    let in_head = Rc::new(Cell::new(false));
    let count = Cell::new(0usize);
    {
        let head = Rc::clone(&in_head);
        let head_handlers =
            ElementContentHandlers::default().element(move |el: &mut Element<'_, '_>| {
                head.set(true);
                let out = Rc::clone(&head);
                if let Some(handlers) = el.end_tag_handlers() {
                    handlers.push(Box::new(move |_: &mut EndTag<'_>| {
                        out.set(false);
                        Ok(())
                    }));
                }
                Ok(())
            });
        let all = ElementContentHandlers::default().element(|el: &mut Element<'_, '_>| {
            if !in_head.get() && !UNRENDERED_TAGS.contains(&el.tag_name().as_str()) {
                count.set(count.get() + 1);
            }
            Ok(())
        });
        let settings = Settings::new()
            .append_element_content_handler((Cow::Owned(parse("head")?), head_handlers))
            .append_element_content_handler((Cow::Owned(parse("*")?), all));
        let mut rewriter = HtmlRewriter::new(settings, |_: &[u8]| {});
        rewriter.write(html.as_bytes())?;
        rewriter.end()?;
    }
    Ok(count.get())
}

/// Attribute names as the HTML parser reads them (no quotes, `=`, `>` or
/// spaces); `data-od-id` never changes; values have a size cap.
fn check_attribute(name: &str, value: Option<&str>) -> Result<(), PatchError> {
    let ok_name = name.len() <= 128
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_' || b == b':')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'.' | b'-'));
    if !ok_name || value.is_some_and(|v| v.len() > MAX_ATTR_VALUE) {
        return Err(PatchError::InvalidAttribute(name.to_owned()));
    }
    if name.eq_ignore_ascii_case(ANCHOR_ATTR) {
        return Err(PatchError::ProtectedAttribute(name.to_owned()));
    }
    Ok(())
}

/// The one source element an edit addresses.
#[derive(Debug)]
pub(crate) struct Target {
    selector: String,
    tag: String,
    descendants: usize,
    /// Raw (entity-encoded) text inside the element, without the code of
    /// nested `script`/`style`/… elements.
    text: String,
    /// Text chunks seen inside the element, code included.
    chunks: usize,
}

fn parse(selector: &str) -> Result<Selector, PatchError> {
    selector
        .parse()
        .map_err(|_| PatchError::InvalidSelector(selector.to_owned()))
}

/// The bridge's selector, then the same path without the parts the browser
/// implied: `html >`, then `head`/`body` right under it, each dropped only
/// when the source has no such element (`<html>` without `<body>` keeps
/// `html >`).
pub(crate) fn candidates(html: &str, selector: &str) -> Result<Vec<String>, PatchError> {
    let mut out = vec![selector.to_owned()];
    let Some(rest) = selector.strip_prefix("html > ") else {
        return Ok(out);
    };
    let has_html = has_element(html, "html")?;
    if !has_html {
        out.push(rest.to_owned());
    }
    for (tag, implied) in [
        ("body", "body:nth-of-type(1) > "),
        ("head", "head:nth-of-type(1) > "),
    ] {
        if let Some(r) = rest.strip_prefix(implied)
            && !has_element(html, tag)?
        {
            out.push(if has_html {
                format!("html > {r}")
            } else {
                r.to_owned()
            });
        }
    }
    Ok(out)
}

fn has_element(html: &str, tag: &str) -> Result<bool, PatchError> {
    Ok(scan(html, tag)?.matches > 0)
}

pub(crate) fn locate(html: &str, selector: &str) -> Result<Target, PatchError> {
    let selector = selector.trim();
    if selector.is_empty() || selector.len() > MAX_SELECTOR_LEN {
        return Err(PatchError::InvalidSelector(selector.to_owned()));
    }
    let mut ambiguous = None;
    for candidate in candidates(html, selector)? {
        let scan = scan(html, &candidate)?;
        match scan.matches {
            1 => return Ok(scan.target),
            0 => {}
            count => {
                ambiguous.get_or_insert(PatchError::Ambiguous {
                    selector: selector.to_owned(),
                    count,
                });
            }
        }
    }
    Err(ambiguous.unwrap_or_else(|| PatchError::NotFound(selector.to_owned())))
}

struct Scan {
    matches: usize,
    target: Target,
}

fn scan(html: &str, selector: &str) -> Result<Scan, PatchError> {
    let sel = parse(selector)?;
    let inner = parse(&format!("{selector} *"))?;
    let matches = Cell::new(0usize);
    let descendants = Cell::new(0usize);
    let tag = RefCell::new(String::new());
    // Text chunks of the target, and which of them are code: the handler of
    // a nested raw-text element sees a chunk right after the target's.
    let chunks = RefCell::new(Vec::<(String, bool)>::new());
    {
        let handlers = ElementContentHandlers::default()
            .element(|el: &mut Element<'_, '_>| {
                if matches.get() == 0 {
                    *tag.borrow_mut() = el.tag_name();
                }
                matches.set(matches.get() + 1);
                Ok(())
            })
            .text(|t: &mut TextChunk<'_>| {
                if matches.get() == 1 {
                    chunks.borrow_mut().push((t.as_str().to_owned(), false));
                }
                Ok(())
            });
        let raw = || {
            ElementContentHandlers::default().text(|_: &mut TextChunk<'_>| {
                if matches.get() == 1
                    && let Some(last) = chunks.borrow_mut().last_mut()
                {
                    last.1 = true;
                }
                Ok(())
            })
        };
        let nested = ElementContentHandlers::default().element(|_: &mut Element<'_, '_>| {
            if matches.get() == 1 {
                descendants.set(descendants.get() + 1);
            }
            Ok(())
        });
        let mut settings = Settings::new()
            .append_element_content_handler((Cow::Owned(sel), handlers))
            .append_element_content_handler((Cow::Owned(inner), nested));
        for code in RAW_TEXT_TAGS {
            let sel = parse(&format!("{selector} {code}"))?;
            settings = settings.append_element_content_handler((Cow::Owned(sel), raw()));
        }
        let mut rewriter = HtmlRewriter::new(settings, |_: &[u8]| {});
        rewriter.write(html.as_bytes())?;
        rewriter.end()?;
    }
    let chunks = chunks.into_inner();
    Ok(Scan {
        matches: matches.get(),
        target: Target {
            selector: selector.to_owned(),
            tag: tag.into_inner(),
            descendants: descendants.get(),
            chunks: chunks.len(),
            text: chunks
                .into_iter()
                .filter_map(|(t, code)| (!code).then_some(t))
                .collect(),
        },
    })
}

/// `has_text`: whether the target holds any text chunk (else new text is
/// prepended).
fn rewrite(
    html: &str,
    selector: &str,
    edit: &SourceEdit,
    has_text: bool,
) -> Result<String, PatchError> {
    let sel = parse(selector)?;
    let mut out = Vec::with_capacity(html.len() + 64);
    {
        // New text takes the place of the first text chunk; the others go.
        // Comments inside the element stay where they were.
        let first = Cell::new(true);
        let handlers = ElementContentHandlers::default()
            .element(|el: &mut Element<'_, '_>| {
                if !edit.style.is_empty() {
                    let current = el.get_attribute("style").unwrap_or_default();
                    let merged = merge_style(&current, edit);
                    if merged.is_empty() {
                        el.remove_attribute("style");
                    } else {
                        el.set_attribute("style", &merged)?;
                    }
                }
                for (name, value) in &edit.attributes {
                    match value {
                        Some(v) => el.set_attribute(name, v)?,
                        None => el.remove_attribute(name),
                    }
                }
                if let Some(text) = &edit.text
                    && !has_text
                {
                    el.prepend(text, ContentType::Text);
                }
                Ok(())
            })
            .text(|chunk: &mut TextChunk<'_>| {
                if let Some(text) = &edit.text {
                    if first.replace(false) {
                        chunk.replace(text, ContentType::Text);
                    } else {
                        chunk.remove();
                    }
                }
                Ok(())
            });
        let settings = Settings::new().append_element_content_handler((Cow::Owned(sel), handlers));
        let mut rewriter = HtmlRewriter::new(settings, |c: &[u8]| out.extend_from_slice(c));
        rewriter.write(html.as_bytes())?;
        rewriter.end()?;
    }
    String::from_utf8(out).map_err(|e| PatchError::Rewrite(e.to_string()))
}

/// Property names are CSS identifiers; values cannot end the declaration
/// or the attribute, or open a comment that swallows what follows.
fn check_style(prop: &str, value: Option<&str>) -> Result<(), PatchError> {
    let name = prop.strip_prefix("--").unwrap_or(prop);
    let ok_name = !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    let ok_value = value.is_none_or(|v| {
        v.len() <= 512
            && !v.contains([';', '{', '}', '<', '>', '\n', '\r'])
            && !v.contains("/*")
            && !v.contains("*/")
    });
    if ok_name && ok_value {
        Ok(())
    } else {
        Err(PatchError::InvalidStyle(prop.to_owned()))
    }
}

/// Splits an inline style into `(prop, value)` pairs. Semicolons inside
/// parentheses or quotes (`url(a;b)`) stay in the value.
fn declarations(style: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let (mut depth, mut quote) = (0u32, None::<char>);
    let mut start = 0;
    let mut push = |chunk: &str| {
        if let Some((p, v)) = chunk.split_once(':') {
            let (p, v) = (p.trim(), v.trim());
            if !p.is_empty() {
                out.push((p.to_owned(), v.to_owned()));
            }
        }
    };
    for (i, c) in style.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, ';') if depth == 0 => {
                push(&style[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    push(&style[start..]);
    out
}

/// The properties that the shorthand `prop` sets on its sides, as far as the
/// app writes both.
fn sides(prop: &str) -> &'static [&'static str] {
    match prop {
        "padding" => &[
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ],
        "margin" => &["margin-top", "margin-right", "margin-bottom", "margin-left"],
        "border-radius" => &[
            "border-top-left-radius",
            "border-top-right-radius",
            "border-bottom-right-radius",
            "border-bottom-left-radius",
        ],
        _ => &[],
    }
}

/// Whether the declaration `short` also sets `prop`: `padding` sets
/// `padding-top`, `background` sets `background-color`.
fn covers(short: &str, prop: &str) -> bool {
    sides(short).contains(&prop)
        || (short == "background" && matches!(prop, "background-color" | "background-image"))
        || (short == "font"
            && matches!(
                prop,
                "font-family" | "font-size" | "font-weight" | "line-height"
            ))
}

/// The element's inline style with `edit.style` applied: set properties
/// replace earlier ones in place (or go last), `None` removes them. It reads
/// as the page does once the same are set there: all sides set at once take
/// the place of single ones, and one side set after all of them wins.
fn merge_style(current: &str, edit: &SourceEdit) -> String {
    let mut decls = declarations(current);
    for (prop, value) in &edit.style {
        let key = prop.to_ascii_lowercase();
        let is = |p: &str, name: &str| p.eq_ignore_ascii_case(name);
        let Some(value) = value else {
            decls.retain(|(p, _)| !is(p, &key));
            continue;
        };
        decls.retain(|(p, _)| !sides(&key).iter().any(|side| is(p, side)));
        let over = |p: &str| covers(&p.to_ascii_lowercase(), &key);
        let at = decls.iter().position(|(p, _)| is(p, &key));
        let short = decls.iter().rposition(|(p, _)| over(p));
        let mut value = value.clone();
        // In the page a side set alone is out of its shorthand, and so of the
        // priority that one has.
        let strong = |v: &str| v.to_ascii_lowercase().ends_with("!important");
        if let Some(i) = short
            && strong(&decls[i].1)
            && !strong(&value)
        {
            value.push_str(" !important");
        }
        match at.filter(|at| short.is_none_or(|short| short < *at)) {
            Some(i) => {
                decls[i].1 = value;
                let mut n = 0;
                decls.retain(|(p, _)| {
                    n += 1;
                    n <= i + 1 || !is(p, &key)
                });
            }
            None => {
                decls.retain(|(p, _)| !is(p, &key));
                decls.push((key, value));
            }
        }
    }
    decls
        .iter()
        .map(|(p, v)| format!("{p}: {v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

pub(crate) fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Decodes the source text's character references (every HTML5 named
/// one, and numeric ones), so it compares with what the browser rendered.
pub(crate) fn decode_entities(s: &str) -> String {
    html_escape::decode_html_entities(s).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn read_place(html: &str, path: &str) -> ElementPlace {
        read_element(html, path, None, None, false)
            .unwrap()
            .place
            .unwrap()
    }

    /// #666: tag and text do not tell two elements that read the same.
    #[test]
    fn a_read_says_whether_an_element_has_a_twin() {
        let html = "<body><p>10 USD</p><div>\n  <p class=\"x\">10\n USD<style>p{}</style></p></div>\
                    <p>12 USD</p><img src=a><img src=b></body>";
        let twin = |path: &str| read_place(html, path).twin;
        assert!(twin("body > p:nth-of-type(1)"));
        assert!(twin("div > p"), "the text says, not the rest");
        assert!(!twin("body > p:nth-of-type(2)"));
        assert!(twin("img:nth-of-type(2)"), "no text to tell by");
        let long = "x".repeat(70);
        let html = format!("<p>{long} one</p><p>{long} two</p>");
        assert!(
            read_place(&html, "p:nth-of-type(1)").twin,
            "told by a start"
        );
    }

    /// #666: whatever is written, it goes to the element the change was
    /// started on, or nowhere.
    #[test]
    fn a_write_never_lands_on_a_twin() {
        let card = |n: u32| format!("<section><h2>Card {n}</h2><p>10 USD</p></section>");
        let page = |cards: &[u32]| {
            let all: String = cards.iter().map(|n| card(*n)).collect();
            let far = "far ".repeat(100);
            format!("<html><body>{all}<footer>{far}End</footer></body></html>")
        };
        let path = "html > body:nth-of-type(1) > section:nth-of-type(2) > p:nth-of-type(1)";
        let place = read_place(&page(&[1, 2, 3, 4]), path);
        let edits = |place: Option<ElementPlace>| {
            let base = SourceEdit {
                selector: path.into(),
                expect_tag: Some("p".into()),
                expect_text: Some("10 USD".into()),
                expect_place: place,
                ..SourceEdit::default()
            };
            [
                SourceEdit {
                    text: Some("30 USD".into()),
                    ..base.clone()
                },
                SourceEdit {
                    style: BTreeMap::from([("color".into(), Some("red".into()))]),
                    ..base.clone()
                },
                SourceEdit {
                    attributes: BTreeMap::from([("class".into(), Some("x".into()))]),
                    ..base.clone()
                },
                SourceEdit {
                    outer_html: Some("<p>new</p>".into()),
                    ..base.clone()
                },
                SourceEdit {
                    remove: true,
                    ..base
                },
            ]
        };
        for (cards, what) in [
            (&[0, 1, 2, 3, 4][..], "one added above"),
            (&[2, 3, 4], "one removed above"),
            (&[1, 3, 4], "it went"),
            (&[0, 1, 2, 3], "one added above, one removed below"),
        ] {
            for edit in edits(Some(place)) {
                assert_eq!(
                    apply_edits(&page(cards), std::slice::from_ref(&edit)),
                    Err(PatchError::Moved),
                    "{what}: {edit:?}"
                );
            }
        }
        for edit in edits(None) {
            assert_eq!(
                apply_edits(&page(&[1, 2, 3]), &[edit]),
                Err(PatchError::Moved),
                "its place is not known"
            );
        }
        // Still it: a card added below, an attribute or a text elsewhere.
        for html in [
            page(&[1, 2, 3, 4, 5]),
            page(&[1, 2, 3, 4]).replace("Card 1", "First card"),
        ] {
            for edit in edits(Some(place)) {
                let out = apply_edits(&html, &[edit]).unwrap();
                assert!(out.contains(&card(3)) && !out.contains(&card(2)), "{out}");
            }
        }
    }

    /// #675 review 3: elements alike next to each other. All before the one
    /// that goes, or that gets a new one before it, stays as it was.
    #[test]
    fn a_write_never_lands_on_the_next_one() {
        for (tag, start, end) in [
            ("a", "<a href=\"", ".html\">Learn more</a>"),
            ("img", "<img src=\"", ".png\">"),
        ] {
            let one = |n: &u32| format!("{start}{n}{end}");
            let page = |list: &[u32]| {
                let all: String = list.iter().map(one).collect();
                format!("<html><body><p>{all}</p></body></html>")
            };
            let path =
                format!("html > body:nth-of-type(1) > p:nth-of-type(1) > {tag}:nth-of-type(2)");
            let edit = SourceEdit {
                expect_place: Some(read_place(&page(&[1, 2, 3, 4]), &path)),
                ..style_edit(&path, &[("color", Some("red"))])
            };
            for (list, what) in [
                (&[1, 3, 4][..], "it went"),
                (&[1, 9, 2, 3, 4], "one added right before it"),
                (&[1, 3, 2, 4], "changed places with the next"),
                (&[2, 1, 3, 4], "changed places with the one before"),
                (&[9, 1, 3, 4], "one added, itself gone"),
            ] {
                assert_eq!(
                    apply_edits(&page(list), std::slice::from_ref(&edit)),
                    Err(PatchError::Moved),
                    "{tag}: {what}"
                );
            }
            for list in [&[1, 2, 3, 4, 5][..], &[1, 2], &[1, 2, 9, 3, 4]] {
                let out = apply_edits(&page(list), std::slice::from_ref(&edit)).unwrap();
                let at = out.find(" style=").unwrap();
                assert!(out[..at].contains(&format!("{start}2.")), "{out}");
                assert!(!out[at..].contains(&format!("{start}2.")), "{out}");
                assert!(!out[..at].contains(&format!("{start}3.")), "{out}");
            }
        }
    }

    /// The app's own writes, one before and one after a style tried, before
    /// the page loads again (#675 review 3).
    #[test]
    fn the_apps_own_writes_take_the_held_places_along() {
        let html = "<html><body><h2>One</h2><p>10 USD</p><h2>Two</h2><p>10 USD</p>\
                    <h2>Three</h2><p>10 USD</p></body></html>";
        let at = |tag: &str, n: u32| format!("html > body:nth-of-type(1) > {tag}:nth-of-type({n})");
        let price = at("p", 2);
        let text = |n: u32, new: &str| text_edit(&at("h2", n), new, None);
        let mut page = html.to_owned();
        let mut held = HeldPlace {
            selector: price.clone(),
            place: read_place(html, &price),
        };
        for edit in [text(2, "Second"), text(3, "Third")] {
            let edits = [edit];
            let out = apply_edits(&page, &edits).unwrap();
            let followed = follow_places(&page, &out, &edits, std::slice::from_ref(&held));
            assert_eq!(followed[0].was, held.place);
            held.place = followed[0].now;
            page = out;
        }
        assert_eq!(held.place, read_place(&page, &price));
        let follow = |edit: SourceEdit, selector: &str, place: ElementPlace| {
            let edits = [edit];
            let out = apply_edits(&page, &edits).unwrap();
            let selector = selector.to_owned();
            let held = [HeldPlace { selector, place }];
            let followed = follow_places(&page, &out, &edits, &held).pop()?;
            Some(followed.named.map_or(followed.selector, |n| n.selector))
        };
        let named = |edit: SourceEdit| SourceEdit {
            expect_place: Some(read_place(&page, &edit.selector)),
            ..edit
        };
        // Not one that was another before the write already.
        let other = read_place(&page, &at("p", 1));
        assert_eq!(follow(text(1, "First"), &price, other), None);
        // After a removal or another tag its path names another one.
        assert_eq!(
            follow(named(whole(&at("p", 1), None)), &price, held.place),
            Some(at("p", 1))
        );
        let new = |html| named(whole(&at("p", 1), Some(html)));
        assert_eq!(
            follow(new("<div>10 USD</div>"), &price, held.place),
            Some(at("p", 1))
        );
        assert_eq!(
            follow(new("<p>1 <b>USD</b></p>"), &price, held.place),
            Some(price.clone())
        );
        // One of those alike in the new HTML went: which one is not known.
        let body = "html > body:nth-of-type(1)";
        let edit = whole(body, Some("<body><p>10 USD</p><p>10 USD</p></body>"));
        assert_eq!(follow(edit, &price, held.place), None);
    }

    /// A style tried after two texts were typed, then both undone and redone
    /// before the page loads again: no single step knew of it.
    #[test]
    fn undos_and_redos_take_the_held_places_along() {
        let html = "<html><body><h2>One</h2><p>10 USD</p><h2>Two</h2><p>10 USD</p>\
                    <h2>Three</h2><p>10 USD</p></body></html>";
        let at = |tag: &str, n: u32| format!("html > body:nth-of-type(1) > {tag}:nth-of-type({n})");
        let price = at("p", 2);
        let mut steps = [
            vec![text_edit(&at("h2", 2), "Second", None)],
            vec![text_edit(&at("h2", 3), "Third", None)],
            // On both sides at once, and on the element itself.
            [1, 3]
                .map(|n| style_edit(&at("h2", n), &[("color", Some("red"))]))
                .to_vec(),
            vec![text_edit(&price, "12 USD", None)],
        ];
        let mut pages = vec![html.to_owned()];
        for edits in &mut steps {
            for e in edits.iter_mut() {
                e.expect_place = Some(read_place(pages.last().unwrap(), &e.selector));
            }
            pages.push(apply_edits(pages.last().unwrap(), edits).unwrap());
        }
        let hold = |page: &str| HeldPlace {
            selector: price.clone(),
            place: read_place(page, &price),
        };
        let back = (0..steps.len()).rev().map(|n| (n + 1, n, &steps[n]));
        let again = (0..steps.len()).map(|n| (n, n + 1, &steps[n]));
        let mut held = hold(pages.last().unwrap());
        for (from, to, edits) in back.chain(again) {
            let held_now = std::slice::from_ref(&held);
            let followed = follow_restore(&pages[from], &pages[to], edits, held_now);
            assert_eq!(followed.len(), 1, "from {from} to {to}");
            assert_eq!(followed[0].was, held.place);
            held.place = followed[0].now;
            assert!(ElementPlace::same_element(
                Some(&held.place),
                Some(&read_place(&pages[to], &price))
            ));
        }
        // No edits said, or not those of this step.
        let last = [hold(&pages[4])];
        for edits in [&[][..], &steps[0]] {
            assert_eq!(follow_restore(&pages[4], &pages[3], edits, &last), []);
        }
        // Another element before the restore already.
        let other = [HeldPlace {
            selector: price.clone(),
            place: read_place(&pages[2], &at("p", 1)),
        }];
        assert_eq!(follow_restore(&pages[2], &pages[1], &steps[1], &other), []);
    }

    /// An undo that takes out, puts back or swaps elements names each by its
    /// own path, and none if the app does not say what the step wrote.
    #[test]
    fn a_restore_that_moved_elements_follows_each_or_none() {
        let card = |n: &u32| format!("<section><h2>Card {n}</h2><p>10 USD</p></section>");
        let page = |list: &[u32]| {
            let all: String = list.iter().map(card).collect();
            format!("<html><body>{all}</body></html>")
        };
        let body = "html > body:nth-of-type(1)";
        let price = format!("{body} > section:nth-of-type(2) > p:nth-of-type(1)");
        let names = |followed: &[FollowedPlace]| -> Vec<String> {
            let named = followed.iter().filter_map(|f| f.named.clone());
            named.map(|n| n.selector).collect()
        };
        let was = page(&[1, 2, 3, 4]);
        let held = [HeldPlace {
            selector: price.clone(),
            place: read_place(&was, &price),
        }];
        for list in [
            &[2, 3, 4][..],
            &[1, 3, 4],
            &[1, 2, 3],
            &[1, 9, 2, 3, 4],
            &[1, 2, 3, 4, 5],
            &[1, 3, 2, 4],
            &[2, 1, 3, 4],
        ] {
            let now = page(list);
            // As the panel's HTML field writes it.
            let html = now.replace("<html>", "").replace("</html>", "");
            let edits = [SourceEdit {
                expect_place: Some(read_place(&was, body)),
                ..whole(body, Some(&html))
            }];
            assert_eq!(apply_edits(&was, &edits).as_ref(), Ok(&now));
            assert_eq!(follow_restore(&was, &now, &[], &held), [], "{list:?}");
            let at = list.iter().position(|n| *n == 2).map(|i| i + 1);
            let want = at.map(|n| format!("{body} > section:nth-of-type({n}) > p:nth-of-type(1)"));
            assert_eq!(
                names(&follow_restore(&was, &now, &edits, &held)),
                Vec::from_iter(want)
            );
        }
        // New HTML of another element, undone or redone.
        let first = format!("{body} > section:nth-of-type(1)");
        let edits = [whole(&first, Some("<section><h2>New</h2></section>"))];
        let now = apply_edits(&was, &edits).unwrap();
        for (from, to) in [(&was, &now), (&now, &was)] {
            let held = [HeldPlace {
                selector: price.clone(),
                place: read_place(from, &price),
            }];
            let followed = follow_restore(from, to, &edits, &held);
            assert_eq!(names(&followed), [price.as_str()]);
        }
    }

    /// An element of a made-up page: `mark` is in its attribute, one of its
    /// own each.
    #[derive(Clone)]
    struct Node {
        tag: &'static str,
        mark: u32,
        title: u32,
        text: &'static str,
        kids: Vec<Node>,
    }

    impl Node {
        fn html(&self) -> String {
            let Self {
                tag,
                mark,
                title,
                text,
                ..
            } = self;
            let kids: String = self.kids.iter().map(Self::html).collect();
            match *tag {
                "img" => format!("<img src=\"m{mark}.\" title=\"{title}\">"),
                "a" => format!("<a href=\"m{mark}.\" title=\"{title}\">{text}</a>"),
                _ => format!("<{tag} class=\"m{mark}.\" title=\"{title}\">{text}{kids}</{tag}>"),
            }
        }

        /// The element at `path`, each step the place among its siblings.
        fn at(&mut self, path: &[usize]) -> &mut Self {
            path.iter().fold(self, |n, i| &mut n.kids[*i])
        }

        /// The paths of all elements below this one.
        fn paths(&self) -> Vec<Vec<usize>> {
            let below = |(i, kid): (usize, &Self)| {
                let deep = kid.paths().into_iter().map(move |p| [vec![i], p].concat());
                std::iter::once(vec![i]).chain(deep).collect::<Vec<_>>()
            };
            self.kids.iter().enumerate().flat_map(below).collect()
        }

        /// The bridge's path of the element at `path`.
        fn selector(&self, path: &[usize]) -> String {
            let mut out = "html > body:nth-of-type(1)".to_owned();
            let mut n = self;
            for i in path {
                let tag = n.kids[*i].tag;
                let nth = n.kids[..=*i].iter().filter(|k| k.tag == tag).count();
                out += &format!(" > {tag}:nth-of-type({nth})");
                n = &n.kids[*i];
            }
            out
        }
    }

    /// Numbers from a fixed seed (xorshift), and marks never used before.
    struct Dice(u64, u32);

    impl Dice {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from((self.0 >> 20) % n as u64).unwrap()
        }

        fn new_mark(&mut self) -> u32 {
            self.1 += 1;
            self.1
        }

        fn node(&mut self, depth: usize) -> Node {
            let tag =
                ["a", "img", "li", "div", "a", "img"][self.below(if depth == 0 { 6 } else { 4 })];
            let leaf = matches!(tag, "a" | "img") || depth > 2;
            let kids = if leaf { 0 } else { self.below(4) };
            Node {
                tag,
                mark: self.new_mark(),
                title: 0,
                text: if kids == 0 && tag != "img" {
                    "Learn more"
                } else {
                    ""
                },
                kids: (0..kids).map(|_| self.node(depth + 1)).collect(),
            }
        }

        fn pick(&mut self, page: &Node) -> Option<Vec<usize>> {
            let paths = page.paths();
            (!paths.is_empty()).then(|| paths[self.below(paths.len())].clone())
        }

        /// What an agent does to the page: deletes, adds, changes places,
        /// a text, an attribute.
        fn change(&mut self, page: &mut Node) {
            let Some(path) = self.pick(page) else { return };
            let (at, parent) = path.split_last().unwrap();
            match self.below(6) {
                0 => _ = page.at(parent).kids.remove(*at),
                1 => {
                    let new = self.node(1);
                    page.at(parent).kids.insert(at + self.below(2), new);
                }
                2 => {
                    let kids = &mut page.at(parent).kids;
                    let other = if self.below(2) == 0 {
                        (at + 1) % kids.len()
                    } else {
                        self.below(kids.len())
                    };
                    kids.swap(*at, other);
                }
                3 => {
                    let n = page.at(&path);
                    if !n.text.is_empty() {
                        n.text = ["Learn more", "Read on"][self.below(2)];
                    }
                }
                4 => page.at(&path).title = self.new_mark(),
                _ => page.at(&path).mark = self.new_mark(),
            }
        }
    }

    /// #675 review 3: whatever happens to the file between the start of a
    /// change and its write, the write lands on the element it was started
    /// on, or is refused. Pages of elements that read the same, next to and
    /// inside each other, each with a mark of its own.
    #[test]
    fn a_write_lands_on_its_own_element_or_nowhere() {
        const ROUNDS: usize = 4000;
        let mut dice = Dice(0x6d5a_56da_2521_3d6d, 0);
        let (mut written, mut refused) = (0, 0);
        for round in 0..ROUNDS {
            let kids = (0..=dice.below(5) + 1).map(|_| dice.node(0)).collect();
            let mut page = Node {
                tag: "body",
                mark: 0,
                title: 0,
                text: "",
                kids,
            };
            let source = |page: &Node| format!("<html>{}</html>", page.html());
            let path = dice.pick(&page).unwrap();
            let mut selector = page.selector(&path);
            let mark = page.at(&path).mark;
            let start = source(&page);
            let el = read_element(&start, &selector, None, None, false).unwrap();
            let mut place = el.place.unwrap();
            if !place.twin {
                continue;
            }
            for _ in 0..=dice.below(3) {
                if dice.below(4) > 0 {
                    dice.change(&mut page);
                    continue;
                }
                // A write of the app itself, elsewhere.
                let Some(other) = dice.pick(&page) else {
                    continue;
                };
                let html = source(&page);
                let at = page.selector(&other);
                let el = read_element(&html, &at, None, None, false).unwrap();
                let removes = dice.below(3) == 0;
                if !removes && (!el.text_only || el.tag == "img") {
                    continue;
                }
                let edits = [SourceEdit {
                    selector: at,
                    expect_place: el.place,
                    text: (!removes).then(|| "Read on".into()),
                    remove: removes,
                    ..SourceEdit::default()
                }];
                let Ok(out) = apply_edits(&html, &edits) else {
                    continue;
                };
                if removes {
                    let (at, parent) = other.split_last().unwrap();
                    page.at(parent).kids.remove(*at);
                } else {
                    page.at(&other).text = "Read on";
                }
                assert_eq!(out, source(&page), "round {round}");
                let held = [HeldPlace {
                    selector: selector.clone(),
                    place,
                }];
                let followed = if dice.below(2) == 0 {
                    follow_places(&html, &out, &edits, &held)
                } else {
                    follow_restore(&html, &out, &edits, &held)
                };
                if let [f] = &followed[..] {
                    place = f.now;
                    if let Some(named) = &f.named {
                        selector.clone_from(&named.selector);
                    }
                }
            }
            let text = el.text_only && el.tag != "img";
            let edit = SourceEdit {
                selector: selector.clone(),
                expect_tag: Some(el.tag.clone()),
                expect_text: Some(el.text.clone()),
                expect_place: Some(place),
                text: text.then(|| "TYPED".into()),
                style: if text {
                    BTreeMap::new()
                } else {
                    style(&[("color", Some("red"))])
                },
                ..SourceEdit::default()
            };
            let end = source(&page);
            let Ok(out) = apply_edits(&end, &[edit]) else {
                refused += 1;
                continue;
            };
            written += 1;
            let hit = out.find(if text { "TYPED" } else { "color: red" }).unwrap();
            let own = &out[out[..hit].rfind('<').unwrap()..hit];
            assert!(
                own.contains(&format!("\"m{mark}.\"")),
                "round {round}: a change of m{mark} ({selector}) went to {own}\nstart {start}\nend {end}"
            );
        }
        assert!(
            written > 500 && refused > 500,
            "{written} written, {refused} refused"
        );
    }

    /// Styles tried on several cards go in one write: the ones before do
    /// not make the next one's place another.
    #[test]
    fn edits_of_one_write_are_placed_on_the_page_before_them() {
        let html = "<p>10 USD</p><p>10 USD</p><p>10 USD</p>";
        let edits: Vec<SourceEdit> = [1, 3, 2]
            .iter()
            .map(|n| {
                let path = format!("p:nth-of-type({n})");
                SourceEdit {
                    expect_place: Some(read_place(html, &path)),
                    ..style_edit(&path, &[("color", Some("red"))])
                }
            })
            .collect();
        let out = apply_edits(html, &edits).unwrap();
        assert_eq!(out.matches("color: red").count(), 3, "{out}");
    }

    const PAGE: &str = "<!doctype html><html><head><title>T</title></head><body>\
<h1 id=\"title\" style=\"color: red; margin: 0\">Tea &amp; cake</h1>\
<p>One</p><p>Two <b>bold</b></p>\
<section data-od-id=\"hero\"><h2>Hero</h2></section>\
<script>var s = '<p>x</p>';</script></body></html>";

    fn style(pairs: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
            .collect()
    }

    fn style_edit(selector: &str, pairs: &[(&str, Option<&str>)]) -> SourceEdit {
        SourceEdit {
            selector: selector.to_owned(),
            style: style(pairs),
            ..SourceEdit::default()
        }
    }

    fn text_edit(selector: &str, text: &str, expect: Option<&str>) -> SourceEdit {
        SourceEdit {
            selector: selector.to_owned(),
            text: Some(text.to_owned()),
            expect_text: expect.map(str::to_owned),
            ..SourceEdit::default()
        }
    }

    const H1: &str = "html > body:nth-of-type(1) > h1:nth-of-type(1)";

    #[test]
    fn sets_replaces_and_removes_inline_style() {
        let out = apply_edits(
            PAGE,
            &[style_edit(
                H1,
                &[
                    ("color", Some("#0a7d3b")),
                    ("margin", None),
                    ("font-size", Some("40px")),
                ],
            )],
        )
        .unwrap();
        assert!(
            out.contains("<h1 id=\"title\" style=\"color: #0a7d3b; font-size: 40px\">"),
            "{out}"
        );
        // Everything else is byte-identical.
        assert_eq!(
            out.replace("color: #0a7d3b; font-size: 40px", "color: red; margin: 0"),
            PAGE
        );
        let cleared = apply_edits(
            PAGE,
            &[style_edit(H1, &[("color", None), ("margin", None)])],
        )
        .unwrap();
        assert!(cleared.contains("<h1 id=\"title\">"));
    }

    /// #696: one Save writes the HTML of several elements, beside styles. Each
    /// is the one it was in the page before, and a refusal says which.
    #[test]
    fn the_html_of_several_elements_goes_in_one_write() {
        let page = "<body><p>same</p><p>x</p><p>same</p><h1>T</h1></body>";
        let p = |n: usize| format!("html > body:nth-of-type(1) > p:nth-of-type({n})");
        let html = |n: usize, new: &str| SourceEdit {
            selector: p(n),
            expect_tag: Some("p".into()),
            expect_text: Some(if n == 2 { "x" } else { "same" }.into()),
            expect_place: Some(read_place(page, &p(n))),
            outer_html: Some(new.into()),
            ..SourceEdit::default()
        };
        // The first one is no `<p>` any more: the others keep their names. One
        // like another, with a change on each side of it, is still known.
        let edits = [
            style_edit(
                "html > body:nth-of-type(1) > h1:nth-of-type(1)",
                &[("color", Some("red"))],
            ),
            html(1, "<h2>one</h2>"),
            html(3, "<p>three</p>"),
        ];
        assert_eq!(
            apply_edits(page, &edits).unwrap(),
            "<body><h2>one</h2><p>x</p><p>three</p><h1 style=\"color: red\">T</h1></body>"
        );
        let refused = [html(1, "<h2>one</h2>"), html(3, "<p>a</p><p>b</p>")];
        assert!(matches!(
            try_edits(page, &refused),
            Err((1, PatchError::InvalidHtml(_)))
        ));
        assert!(matches!(
            try_edits(page, &[html(2, "<p>a</p>"), html(2, "<p>b</p>")]),
            Err((1, PatchError::InvalidEdit(_)))
        ));
        assert!(matches!(
            try_edits(
                page,
                &[
                    style_edit("h1", &[("color", Some("red"))]),
                    style_edit("h6", &[("color", Some("red"))])
                ]
            ),
            Err((1, PatchError::NotFound(_)))
        ));
    }

    /// #696: the space below a section, and the space on all sides of a box.
    /// What is written reads as what the page shows.
    #[test]
    fn a_side_and_all_sides_are_written_as_the_page_reads_them() {
        for (was, set, want) in [
            // One side, over all of them, wherever it was.
            (
                "padding: 28px 0 72px",
                ("padding-bottom", "40px"),
                "padding: 28px 0 72px; padding-bottom: 40px",
            ),
            (
                "padding-bottom: 5px; padding: 10px",
                ("padding-bottom", "40px"),
                "padding: 10px; padding-bottom: 40px",
            ),
            (
                "padding: 10px !important",
                ("padding-top", "4px"),
                "padding: 10px !important; padding-top: 4px !important",
            ),
            (
                "background: url(a.png)",
                ("background-color", "red"),
                "background: url(a.png); background-color: red",
            ),
            // The gradient goes for a colour (#696), over a shorthand too.
            (
                "background-image: none; background: linear-gradient(red, blue) !important",
                ("background-image", "none"),
                "background: linear-gradient(red, blue) !important; background-image: none !important",
            ),
            // All sides, over single ones.
            (
                "padding: 1px; padding-bottom: 72px; color: red",
                ("padding", "20px"),
                "padding: 20px; color: red",
            ),
            (
                "border-top-left-radius: 3px",
                ("border-radius", "8px"),
                "border-radius: 8px",
            ),
            (
                "margin-top: 3px",
                ("padding", "8px"),
                "margin-top: 3px; padding: 8px",
            ),
        ] {
            let html = format!("<p style=\"{was}\">x</p>");
            let out = apply_edits(&html, &[style_edit("p", &[(set.0, Some(set.1))])]).unwrap();
            assert_eq!(out, format!("<p style=\"{want}\">x</p>"), "{was} + {set:?}");
        }
        // Both in one save: the side was set after all of them.
        let both = style_edit(
            "p",
            &[("padding-bottom", Some("9px")), ("padding", Some("20px"))],
        );
        assert_eq!(
            apply_edits("<p>x</p>", &[both]).unwrap(),
            "<p style=\"padding: 20px; padding-bottom: 9px\">x</p>"
        );
    }

    /// #696: a cell of a table whose source leaves `<tbody>` out. The bridge
    /// names it by the source, so its path holds none either.
    #[test]
    fn a_cell_of_a_table_with_no_tbody_is_written() {
        let page = "<body><table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table></body>";
        let cell = "html > body:nth-of-type(1) > table:nth-of-type(1) > tr:nth-of-type(1) > td:nth-of-type(2)";
        let mut edit = style_edit(cell, &[("background-color", Some("#ffeecc"))]);
        edit.expect_tag = Some("td".into());
        edit.expect_text = Some("b".into());
        edit.expect_place = Some(read_place(page, cell));
        assert_eq!(
            apply_edits(page, &[edit]).unwrap(),
            page.replace("<td>b", "<td style=\"background-color: #ffeecc\">b")
        );
    }

    #[test]
    fn edits_text_of_text_only_elements() {
        let out = apply_edits(
            PAGE,
            &[text_edit(H1, "Tea <& biscuits>", Some("Tea & cake"))],
        )
        .unwrap();
        assert!(out.contains(">Tea &lt;&amp; biscuits&gt;</h1>"), "{out}");
        // The second <p> holds markup: refused, not flattened.
        let p2 = "html > body:nth-of-type(1) > p:nth-of-type(2)";
        assert_eq!(
            apply_edits(PAGE, &[text_edit(p2, "x", None)]),
            Err(PatchError::NotTextOnly)
        );
        let script = "html > body:nth-of-type(1) > script:nth-of-type(1)";
        assert_eq!(
            apply_edits(PAGE, &[text_edit(script, "alert(1)", None)]),
            Err(PatchError::NotTextOnly)
        );
    }

    #[test]
    fn text_edit_refused_when_source_moved_on() {
        let err = apply_edits(PAGE, &[text_edit(H1, "New", Some("Old title"))]).unwrap_err();
        assert_eq!(
            err,
            PatchError::TextMismatch {
                found: "Tea & cake".into()
            }
        );
        // Whitespace differences are not a change.
        assert!(apply_edits(PAGE, &[text_edit(H1, "New", Some("  Tea &\n cake "))]).is_ok());
    }

    #[test]
    fn data_od_id_paths_and_implied_html_body() {
        let out = apply_edits(
            PAGE,
            &[style_edit(
                "[data-od-id=\"hero\"] > h2:nth-of-type(1)",
                &[("color", Some("blue"))],
            )],
        )
        .unwrap();
        assert!(out.contains("<h2 style=\"color: blue\">Hero</h2>"));
        // A fragment: the browser adds html and body, the source has neither.
        let frag = "<h1>Hi</h1><p>a</p>";
        let out = apply_edits(frag, &[text_edit(H1, "Hello", Some("Hi"))]).unwrap();
        assert_eq!(out, "<h1>Hello</h1><p>a</p>");
    }

    #[test]
    fn refuses_missing_ambiguous_and_bad_input() {
        assert!(matches!(
            apply_edits(
                PAGE,
                &[style_edit(
                    "html > body:nth-of-type(1) > h3:nth-of-type(1)",
                    &[("color", Some("red"))]
                )]
            ),
            Err(PatchError::NotFound(_))
        ));
        // The relaxed `p:nth-of-type(1)` hits a first <p> in each parent:
        // two matches, so nothing is guessed.
        let nested = "<div><p>a</p></div><div><p>b</p></div>";
        assert!(matches!(
            apply_edits(
                nested,
                &[text_edit(
                    "html > body:nth-of-type(1) > p:nth-of-type(1)",
                    "x",
                    None
                )]
            ),
            Err(PatchError::Ambiguous { count: 2, .. })
        ));
        let twice = "<p class=a>x</p><p class=a>y</p>";
        assert!(matches!(
            apply_edits(twice, &[text_edit("p.a", "z", None)]),
            Err(PatchError::Ambiguous { count: 2, .. })
        ));
        assert!(matches!(
            apply_edits(PAGE, &[style_edit("h1[", &[("color", Some("red"))])]),
            Err(PatchError::InvalidSelector(_))
        ));
        for (prop, value) in [
            ("color", "red; background: url(x)"),
            ("color", "red\" onclick=\"x"),
            ("col or", "red"),
            ("1x", "red"),
        ] {
            let quoted = value.contains('"');
            let res = apply_edits(PAGE, &[style_edit(H1, &[(prop, Some(value))])]);
            if quoted {
                // Quotes are escaped by the rewriter; they never break out.
                let out = res.unwrap();
                assert!(out.contains("color: red&quot; onclick=&quot;x"), "{out}");
            } else {
                assert_eq!(res, Err(PatchError::InvalidStyle(prop.into())), "{prop}");
            }
        }
        assert_eq!(
            apply_edits(
                PAGE,
                &[SourceEdit {
                    selector: H1.into(),
                    ..SourceEdit::default()
                }]
            ),
            Err(PatchError::Empty)
        );
    }

    fn styled(selector: &str, expect: &str) -> SourceEdit {
        SourceEdit {
            expect_text: Some(expect.to_owned()),
            ..style_edit(selector, &[("color", Some("red"))])
        }
    }

    #[test]
    fn style_edit_refused_when_the_element_reads_differently() {
        // A script prepended a <div>, so the browser's second <div> is the
        // source's first: the path lands on #b, the text says #a.
        let scripted = "<body><script>document.body.prepend(document.createElement('div'))\
</script><div id=\"a\">A</div><div id=\"b\">B</div></body>";
        let div2 = "html > body:nth-of-type(1) > div:nth-of-type(2)";
        assert_eq!(
            apply_edits(scripted, &[styled(div2, "A")]),
            Err(PatchError::TextMismatch { found: "B".into() })
        );
        // `<p>` does not close in the source scan, so B and C nest in A.
        let unclosed = "<p>A<p>B</p><p>C</p>";
        let p2 = "html > body:nth-of-type(1) > p:nth-of-type(2)";
        assert!(matches!(
            apply_edits(unclosed, &[styled(p2, "B")]),
            Err(PatchError::TextMismatch { .. })
        ));
        // The right element still takes the style.
        let out = apply_edits(PAGE, &[styled(H1, "Tea & cake")]).unwrap();
        assert!(
            out.contains("<h1 id=\"title\" style=\"color: red; margin: 0\">"),
            "{out}"
        );
    }

    #[test]
    fn style_edit_checks_tag_and_reads_text_without_code() {
        let edit = SourceEdit {
            expect_tag: Some("h2".into()),
            ..style_edit(H1, &[("color", Some("red"))])
        };
        assert_eq!(
            apply_edits(PAGE, &[edit]),
            Err(PatchError::TagMismatch { found: "h1".into() })
        );
        // The section's text leaves out its script, as the bridge does.
        let page = "<section><h2>Hi</h2><script>let x = 1;</script><p>there</p></section>";
        let section = "html > body:nth-of-type(1) > section:nth-of-type(1)";
        assert_eq!(
            apply_edits(page, &[styled(section, "Hithere")]).map(|_| ()),
            Ok(())
        );
        // A long text may be sent capped; a short start is not enough.
        let long = format!("<p>{}</p>", "word ".repeat(40));
        let p1 = "html > body:nth-of-type(1) > p:nth-of-type(1)";
        assert!(apply_edits(&long, &[styled(p1, &"word ".repeat(16))]).is_ok());
        assert!(matches!(
            apply_edits(&long, &[styled(p1, "word word")]),
            Err(PatchError::TextMismatch { .. })
        ));
        // A text edit replaces the whole text: its start is not enough.
        assert!(matches!(
            apply_edits(&long, &[text_edit(p1, "x", Some(&"word ".repeat(16)))]),
            Err(PatchError::TextMismatch { .. })
        ));
    }

    #[test]
    fn implied_parents_are_dropped_only_when_the_source_lacks_them() {
        // The source has <html> and <body>; a script made the body's first
        // <p>. The relaxed `p:nth-of-type(1)` would hit the nested one.
        let edit = style_edit(
            "html > body:nth-of-type(1) > p:nth-of-type(1)",
            &[("color", Some("red"))],
        );
        for page in [
            "<html><body><div><p>B</p></div></body></html>",
            "<html><div><p>B</p></div></html>",
            "<body><div><p>B</p></div></body>",
        ] {
            assert!(
                matches!(
                    apply_edits(page, std::slice::from_ref(&edit)),
                    Err(PatchError::NotFound(_))
                ),
                "{page}"
            );
        }
    }

    #[test]
    fn html_without_body_still_takes_edits() {
        // `<body>` may be left out of a document that has `<html>`.
        let page = "<html><head><title>T</title></head><p>Hi</p></html>";
        let p1 = "html > body:nth-of-type(1) > p:nth-of-type(1)";
        assert_eq!(
            apply_edits(page, &[styled(p1, "Hi")]),
            Ok("<html><head><title>T</title></head><p style=\"color: red\">Hi</p></html>".into())
        );
        let title = "html > head:nth-of-type(1) > title:nth-of-type(1)";
        let headless = "<html><title>T</title><body><p>Hi</p></body></html>";
        assert!(apply_edits(headless, &[text_edit(title, "U", Some("T"))]).is_ok());
    }

    #[test]
    fn text_edit_keeps_comments() {
        let page = "<p>Hi <!-- keep me --> there</p><p><!-- only --></p>";
        let p1 = "html > body:nth-of-type(1) > p:nth-of-type(1)";
        assert_eq!(
            apply_edits(page, &[text_edit(p1, "Hello", Some("Hi there"))]),
            Ok("<p>Hello<!-- keep me --></p><p><!-- only --></p>".into())
        );
        let p2 = "html > body:nth-of-type(1) > p:nth-of-type(2)";
        assert_eq!(
            apply_edits(page, &[text_edit(p2, "New", Some(""))]),
            Ok("<p>Hi <!-- keep me --> there</p><p>New<!-- only --></p>".into())
        );
    }

    #[test]
    fn style_parsing_keeps_parens_and_quotes() {
        assert_eq!(
            declarations("background: url(\"a;b.png\"); font-family: 'A;B', serif;"),
            [
                ("background".to_owned(), "url(\"a;b.png\")".to_owned()),
                ("font-family".to_owned(), "'A;B', serif".to_owned()),
            ]
        );
        let edit = style_edit("x", &[("COLOR", Some("blue"))]);
        assert_eq!(
            merge_style("color: red; Color: green", &edit),
            "color: blue"
        );
        assert_eq!(
            merge_style("", &style_edit("x", &[("--accent", Some("#c96442"))])),
            "--accent: #c96442"
        );
    }

    #[test]
    fn typographic_entities_and_comment_openers() {
        // The browser shows every named entity decoded.
        let page = "<p>A &mdash; B&rsquo;s &hellip;</p>";
        let p1 = "html > body:nth-of-type(1) > p:nth-of-type(1)";
        assert_eq!(
            apply_edits(
                page,
                &[text_edit(p1, "C", Some("A \u{2014} B\u{2019}s \u{2026}"))]
            ),
            Ok("<p>C</p>".to_owned())
        );
        // A comment opener in a value would swallow the declarations after it.
        for value in ["blue /*", "red */ x"] {
            assert_eq!(
                apply_edits(PAGE, &[style_edit(H1, &[("color", Some(value))])]),
                Err(PatchError::InvalidStyle("color".into())),
                "{value}"
            );
        }
    }

    fn attrs(pairs: &[(&str, Option<&str>)]) -> SourceEdit {
        SourceEdit {
            selector: H1.into(),
            attributes: style(pairs),
            ..SourceEdit::default()
        }
    }

    /// The picture set is the one that shows: no other is named for it.
    #[test]
    fn a_picture_set_takes_the_place_of_all_the_others() {
        let html = concat!(
            "<picture><source srcset=\"other.webp\"><img src=\"o.png\" srcset=\"o2.png 2x\"></picture>",
            "<picture><source media=\"(min-width: 9px)\" srcset=\"a.webp\" sizes=\"9px\"><source srcset=\"a.avif\">",
            "<img data-od-id=\"a\" src=\"a.png\" srcset=\"a2.png 2x\" sizes=\"9px\"></picture>",
            "<img src=\"b.png\" srcset=\"b2.png 2x\">",
        );
        let edit = |selector: &str, whole| SourceEdit {
            selector: selector.into(),
            attributes: style(&[("src", Some("new.png"))]),
            whole_picture: whole,
            ..SourceEdit::default()
        };
        let named = "[data-od-id=\"a\"]";
        let out = apply_edits(html, &[edit(named, true)]).unwrap();
        assert_eq!(
            out,
            html.replace(" srcset=\"a.webp\" sizes=\"9px\"", "")
                .replace(" srcset=\"a.avif\"", "")
                .replace(
                    "src=\"a.png\" srcset=\"a2.png 2x\" sizes=\"9px\"",
                    "src=\"new.png\""
                )
        );
        // Typed in the attributes, the others are the user's.
        let out = apply_edits(html, &[edit(named, false)]).unwrap();
        assert_eq!(out, html.replace("a.png", "new.png"));
        // In no `<picture>`, after two of them.
        let page = format!("<html><body>{html}</body></html>");
        let mut alone = edit("html > body:nth-of-type(1) > img:nth-of-type(1)", true);
        alone.expect_place = Some(place(&page, &locate(&page, &alone.selector).unwrap()).unwrap());
        let out = apply_edits(&page, &[alone]).unwrap();
        assert_eq!(
            out,
            page.replace("src=\"b.png\" srcset=\"b2.png 2x\"", "src=\"new.png\"")
        );
    }

    #[test]
    fn sets_and_removes_attributes() {
        let out = apply_edits(
            PAGE,
            &[attrs(&[
                ("id", None),
                ("title", Some("A \"quote\"")),
                ("data-x", Some("1")),
            ])],
        )
        .unwrap();
        assert!(
            out.contains(
                "<h1 style=\"color: red; margin: 0\" data-x=\"1\" title=\"A &quot;quote&quot;\">"
            ),
            "{out}"
        );
        for bad in ["", "a b", "x\"y", "1a", "a>b"] {
            assert_eq!(
                apply_edits(PAGE, &[attrs(&[(bad, Some("v"))])]),
                Err(PatchError::InvalidAttribute(bad.into())),
                "{bad:?}"
            );
        }
        // The anchor of edits and comments never changes, set or removed.
        for value in [Some("other"), None] {
            assert_eq!(
                apply_edits(PAGE, &[attrs(&[("data-od-id", value)])]),
                Err(PatchError::ProtectedAttribute("data-od-id".into()))
            );
        }
        let both = SourceEdit {
            style: style(&[("color", Some("blue"))]),
            ..attrs(&[("style", Some("x: y"))])
        };
        assert!(matches!(
            apply_edits(PAGE, &[both]),
            Err(PatchError::InvalidEdit(_))
        ));
        // A link: new text and href in one edit.
        let link = "<p><a href=\"/a\">Go</a></p>";
        let a = "html > body:nth-of-type(1) > p:nth-of-type(1) > a:nth-of-type(1)";
        let out = apply_edits(
            link,
            &[SourceEdit {
                selector: a.into(),
                text: Some("Next".into()),
                expect_text: Some("Go".into()),
                attributes: style(&[("href", Some("/b"))]),
                ..SourceEdit::default()
            }],
        )
        .unwrap();
        assert_eq!(out, "<p><a href=\"/b\">Next</a></p>");
    }

    fn whole(selector: &str, html: Option<&str>) -> SourceEdit {
        SourceEdit {
            selector: selector.into(),
            outer_html: html.map(str::to_owned),
            remove: html.is_none(),
            ..SourceEdit::default()
        }
    }

    const HERO: &str = "[data-od-id=\"hero\"]";

    #[test]
    fn replaces_an_elements_html_byte_exactly() {
        let out = apply_edits(
            PAGE,
            &[whole(HERO, Some("<div class=\"x\"><h3>New</h3></div>"))],
        )
        .unwrap();
        assert_eq!(
            out,
            PAGE.replace(
                "<section data-od-id=\"hero\"><h2>Hero</h2></section>",
                "<div class=\"x\" data-od-id=\"hero\"><h3>New</h3></div>"
            ),
            "the anchor moves to the new root; the rest stays byte for byte"
        );
        // A root that brings its own anchor keeps it; comments around are fine.
        let own = apply_edits(
            PAGE,
            &[whole(HERO, Some(" <!-- c --><p data-od-id=\"p1\">P</p>\n"))],
        )
        .unwrap();
        assert!(
            own.contains("<!-- c --><p data-od-id=\"p1\">P</p>"),
            "{own}"
        );
        for (html, why) in [
            ("<p>a</p><p>b</p>", "several elements"),
            ("just text", "no element"),
            ("<p>a</p> tail", "text outside the element"),
            ("<div><p>a</p>", "an element is not closed"),
        ] {
            assert_eq!(
                apply_edits(PAGE, &[whole(HERO, Some(html))]),
                Err(PatchError::InvalidHtml(why)),
                "{html}"
            );
        }
        // Void elements have no end tag to look for.
        let img = "<p><img src=\"a.png\" alt=\"A\"><br></p>";
        let sel = "html > body:nth-of-type(1) > p:nth-of-type(1) > img:nth-of-type(1)";
        assert_eq!(
            apply_edits(img, &[whole(sel, Some("<img src=\"b.png\">"))]),
            Ok("<p><img src=\"b.png\"><br></p>".into())
        );
        // An implied end tag gives no span to replace.
        let open = "<ul><li>One<li>Two</ul>";
        let li = "html > body:nth-of-type(1) > ul:nth-of-type(1) > li:nth-of-type(1)";
        assert_eq!(
            apply_edits(open, &[whole(li, Some("<li>X</li>"))]),
            Err(PatchError::NoEndTag)
        );
        // New HTML goes alone.
        let mixed = SourceEdit {
            text: Some("x".into()),
            ..whole(HERO, Some("<p>x</p>"))
        };
        assert!(matches!(
            apply_edits(PAGE, &[mixed]),
            Err(PatchError::InvalidEdit(_))
        ));
    }

    #[test]
    fn removes_elements_but_never_the_last_one() {
        let out = apply_edits(PAGE, &[whole(HERO, None)]).unwrap();
        assert_eq!(
            out,
            PAGE.replace("<section data-od-id=\"hero\"><h2>Hero</h2></section>", "")
        );
        let body = "html > body:nth-of-type(1)";
        assert_eq!(
            apply_edits(PAGE, &[whole(body, None)]),
            Err(PatchError::NotRemovable("body".into()))
        );
        let one = "<!doctype html><html><head><title>T</title></head><body><main>M</main><script>1</script></body></html>";
        let main = "html > body:nth-of-type(1) > main:nth-of-type(1)";
        assert_eq!(
            apply_edits(one, &[whole(main, None)]),
            Err(PatchError::LastElement)
        );
        // Removal checks the element as the preview showed it.
        let edit = SourceEdit {
            expect_tag: Some("div".into()),
            ..whole(HERO, None)
        };
        assert!(matches!(
            apply_edits(PAGE, &[edit]),
            Err(PatchError::TagMismatch { .. })
        ));
    }

    #[test]
    fn reads_one_element_from_the_source() {
        let el = read_element(PAGE, H1, Some("h1"), Some("Tea & cake"), false).unwrap();
        assert_eq!(el.tag, "h1");
        assert_eq!(
            el.attributes,
            [
                SourceAttribute {
                    name: "id".into(),
                    value: "title".into()
                },
                SourceAttribute {
                    name: "style".into(),
                    value: "color: red; margin: 0".into()
                },
            ]
        );
        assert_eq!(
            el.outer_html,
            "<h1 id=\"title\" style=\"color: red; margin: 0\">Tea &amp; cake</h1>"
        );
        assert_eq!(el.text, "Tea & cake");
        assert!(el.text_only);
        let hero = read_element(PAGE, HERO, None, None, false).unwrap();
        assert_eq!(
            hero.outer_html,
            "<section data-od-id=\"hero\"><h2>Hero</h2></section>"
        );
        assert!(!hero.text_only);
        assert!(matches!(
            read_element(PAGE, H1, None, Some("Other"), false),
            Err(PatchError::TextMismatch { .. })
        ));
    }

    #[test]
    fn entities_decode_for_comparison() {
        assert_eq!(
            decode_entities("a &amp; b &#x41;&#66; &lt;&nbsp;&bogus; &"),
            "a & b AB <\u{a0}&bogus; &"
        );
    }

    /// #704: a path the bridge marks as a script's names nothing of the
    /// source, though an element there has that path, tag and text.
    #[test]
    fn an_element_a_script_made_is_never_written() {
        let page = "<body><div><b>Sen</b><button>Buy</button></div>\
            <div><b>Tea</b><button>Buy</button></div><p>Only</p></body>";
        let at = |step: &str, end: &str| format!("html > body:nth-of-type(1) > {step}{end}");
        let button = "div:nth-of-type(1) > button:nth-of-type(1)";
        let only = "p:nth-of-type(1)";
        let refused = |selector: &str, tag: &str, text: Option<&str>| {
            let missing = PatchError::NotFound(selector.to_owned());
            let read = read_element(page, selector, Some(tag), text, true);
            assert_eq!(read, Err(missing), "{selector} {text:?}");
            for (style, new) in [(None, Some("New")), (Some("red"), None)] {
                let edit = SourceEdit {
                    selector: selector.to_owned(),
                    style: style
                        .map(|v| ("color".to_owned(), Some(v.to_owned())))
                        .into_iter()
                        .collect(),
                    text: new.map(str::to_owned),
                    expect_tag: Some(tag.to_owned()),
                    expect_text: text.map(str::to_owned),
                    ..SourceEdit::default()
                };
                let wrote = apply_edits(page, &[edit]);
                assert_eq!(wrote, Err(PatchError::NotFound(selector.to_owned())));
            }
        };
        refused(&at(button, MADE), "button", Some("Buy"));
        refused(&at(only, MADE), "p", Some("Only"));
        // Made where one of the source was: only when it can be no other.
        refused(&at(button, REMADE), "button", Some("Buy"));
        refused(&at(only, REMADE), "p", Some("Other"));
        refused(&at(only, REMADE), "h2", Some("Only"));
        refused(&at(only, REMADE), "p", None);
        // One of two that read the same: told by the whole start tag.
        let ids = page.replacen("<button>", "<button data-od-id=\"b1\">", 1);
        let first = read_element(&ids, &at(button, REMADE), Some("button"), Some("Buy"), true);
        assert!(first.unwrap().place.unwrap().twin);
        let both = ids.replacen("<button>", "<button data-od-id='b&#49;'>", 1);
        let first = read_element(
            &both,
            &at(button, REMADE),
            Some("button"),
            Some("Buy"),
            true,
        );
        assert!(matches!(first, Err(PatchError::NotFound(_))));
        // The page sends the start of a long text.
        let long = "Green tea ".repeat(20);
        let start = long.chars().take(160).collect::<String>();
        let paragraph = page.replace("Only", long.trim());
        let read =
            |text: &str| read_element(&paragraph, &at(only, REMADE), Some("p"), Some(text), true);
        assert!(read(&start).is_ok());
        assert!(read(&start.replace("Green", "Black")).is_err());
        let el = read_element(page, &at(only, REMADE), Some("p"), Some("Only"), true).unwrap();
        assert!(!el.text_by_script);
        let edit = text_edit(&at(only, REMADE), "New", Some("Only"));
        assert!(apply_edits(page, &[edit]).unwrap().contains("<p>New</p>"));
    }

    /// #705: the page shown is this file, so an element that reads otherwise
    /// there is this one, changed by a script. Its style is written while its
    /// own source stays the same.
    #[test]
    fn an_element_whose_text_a_script_changes_takes_a_style() {
        let page = "<body><p>0</p><p>0</p></body>";
        let at = "html > body:nth-of-type(1) > p:nth-of-type(2)";
        let first = "html > body:nth-of-type(1) > p:nth-of-type(1)";
        let read = |shown| read_element(page, at, Some("p"), Some("1.250"), shown);
        assert!(matches!(read(false), Err(PatchError::TextMismatch { .. })));
        let el = read(true).unwrap();
        assert!(el.text_by_script && el.text == "0");
        let tag = read_element(page, at, Some("h1"), Some("1.250"), true);
        assert!(matches!(tag, Err(PatchError::TagMismatch { .. })));
        let edit = SourceEdit {
            expect_tag: Some("p".to_owned()),
            expect_place: el.place,
            ..style_edit(at, &[("color", Some("red"))])
        };
        let styled = apply_edits(page, std::slice::from_ref(&edit)).unwrap();
        assert_eq!(styled, "<body><p>0</p><p style=\"color: red\">0</p></body>");
        // One that no other ever read like, changed by an agent meanwhile.
        let alone = SourceEdit {
            expect_place: read_element("<body><p>0</p></body>", first, Some("p"), Some("9"), true)
                .unwrap()
                .place,
            ..style_edit(first, &[("color", Some("red"))])
        };
        assert_eq!(
            apply_edits("<body><p>7</p></body>", &[alone]),
            Err(PatchError::Moved)
        );
        // A write elsewhere takes its place along, but not one that another
        // element took by then.
        let before = "<body><h1>Tea</h1><p>0</p></body>";
        let path = "html > body:nth-of-type(1) > p:nth-of-type(1)";
        let title = style_edit(
            "html > body:nth-of-type(1) > h1:nth-of-type(1)",
            &[("color", Some("red"))],
        );
        let after = apply_edits(before, std::slice::from_ref(&title)).unwrap();
        let place = read_element(before, path, None, None, true)
            .unwrap()
            .place
            .unwrap();
        let held = |place| HeldPlace {
            selector: path.to_owned(),
            place,
        };
        let gone = ElementPlace {
            own: place.own ^ 1,
            ..place
        };
        let followed = follow_places(before, &after, &[title], &[held(place), held(gone)]);
        assert_eq!(followed.iter().map(|f| f.was).collect::<Vec<_>>(), [place]);
        // Another element there, also one that no other reads like.
        for other in [
            "<body><p>0</p><p>9</p></body>",
            "<body><p>0</p><p class=a>0</p></body>",
        ] {
            assert_eq!(
                apply_edits(other, std::slice::from_ref(&edit)),
                Err(PatchError::Moved)
            );
        }
    }

    /// New HTML holds all that was in the element: it is written only over
    /// the source it was made from. Alone, or with another one that reads
    /// the same; by its path, or by its `data-od-id`.
    #[test]
    fn new_html_is_written_only_over_the_source_it_was_made_from() {
        let long = "We pick our green tea by hand in the early morning and dry it slowly.";
        assert!(long.chars().count() >= MIN_TEXT_PREFIX);
        let card = |a: &str, b: &str| {
            format!(r#"<div{a}><p>{long}</p><img src="cup.png"><b class="n">Fresh</b>{b}</div>"#)
        };
        for (id, twin) in [("", false), ("", true), (r#" data-od-id="c""#, false)] {
            let page = |card: &str| {
                let other = if twin {
                    format!("{card}\n")
                } else {
                    String::new()
                };
                format!("<html><body>{card}\n{other}<p>End</p></body></html>")
            };
            let made_from = page(&card(id, ""));
            let path = if id.is_empty() {
                "html > body:nth-of-type(1) > div:nth-of-type(1)"
            } else {
                r#"[data-od-id="c"]"#
            };
            let el = read_element(&made_from, path, None, None, false).unwrap();
            let place = el.place.unwrap();
            assert_eq!(place.own, ElementPlace::hash(&el.outer_html));
            assert_eq!(place.twin, twin);
            let edit = SourceEdit {
                selector: path.into(),
                expect_tag: Some("div".into()),
                expect_text: Some(el.text),
                expect_place: Some(place),
                outer_html: Some(card(r#" class="big""#, "")),
                ..SourceEdit::default()
            };
            let write = |page: &str| apply_edits(page, std::slice::from_ref(&edit));
            assert!(write(&made_from).unwrap().contains(r#"class="big""#));
            for (from, to) in [
                (r#"<img src="cup.png">"#, ""),
                (r#"src="cup.png""#, r#"src="new.png""#),
                (r#"class="n""#, r#"class="n big""#),
                (r#"class="n""#, r#"class="n" style="color: red""#),
                ("Fresh</b>", "Fresh, picked today</b>"),
                ("slowly.</p>", "slowly. Come and taste it.</p>"),
                ("<div", r#"<div title="x""#),
            ] {
                let now = made_from.replacen(from, to, 1);
                assert_ne!(now, made_from);
                let refused = matches!(
                    write(&now),
                    Err(PatchError::Moved | PatchError::TextMismatch { .. })
                );
                assert!(refused, "{id} {twin}: {to}");
            }
            // What is around it may change.
            let around = made_from.replace("End", "The end");
            assert!(write(&around).unwrap().contains(r#"class="big""#));
        }
    }
}
