//! Marks on the elements of a page's source (#704), for a preview load that
//! can be edited. The bridge takes them off before any script of the page
//! runs, so it knows which element of the page is which of the source once
//! the scripts have moved, copied or made some.

use lol_html::html_content::{Element, EndTag};
use lol_html::{ElementContentHandlers, HtmlRewriter, Selector, Settings};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The attribute that holds an element's number (`bridges/od-bridge.js`).
pub const MARK_ATTR: &str = "data-od-n";
/// Not marked: never edited in the page, or (`html`, `head`, `body`) known
/// to the bridge by their tag.
const UNMARKED_TAGS: [&str; 11] = [
    "html", "head", "body", "script", "style", "template", "noscript", "meta", "link", "title",
    "base",
];

/// `html` with a number on each start tag, in source order; every other
/// byte stays. None when it cannot be parsed for sure: its elements cannot
/// be read from the source either.
///
/// What a `<template>` holds has no mark: the page shows copies of it.
#[must_use]
pub fn mark_elements(html: &[u8]) -> Option<Vec<u8>> {
    let at: RefCell<Vec<usize>> = RefCell::default();
    let templates = Rc::new(Cell::new(0usize));
    let handlers = ElementContentHandlers::default().element(|el: &mut Element<'_, '_>| {
        let tag = el.tag_name();
        if templates.get() == 0 && !UNMARKED_TAGS.contains(&tag.as_str()) {
            let start = el.source_location().bytes().start;
            at.borrow_mut().push(start + 1 + tag.len());
        }
        if tag == "template" {
            let close = Rc::clone(&templates);
            if let Some(handlers) = el.end_tag_handlers() {
                handlers.push(Box::new(move |_: &mut EndTag<'_>| {
                    close.set(close.get().saturating_sub(1));
                    Ok(())
                }));
                templates.set(templates.get() + 1);
            }
        }
        Ok(())
    });
    let all: Selector = "*".parse().ok()?;
    let settings = Settings::new().append_element_content_handler((Cow::Owned(all), handlers));
    let mut rewriter = HtmlRewriter::new(settings, |_: &[u8]| {});
    rewriter.write(html).ok()?;
    rewriter.end().ok()?;
    let at = at.into_inner();
    let mut out = Vec::with_capacity(html.len() + at.len() * (MARK_ATTR.len() + 10));
    let mut from = 0;
    for (n, to) in at.into_iter().enumerate() {
        // Right after the tag's name, as the page has it.
        out.extend_from_slice(html.get(from..to)?);
        out.extend_from_slice(format!(" {MARK_ATTR}=\"{n}\"").as_bytes());
        from = to;
    }
    out.extend_from_slice(html.get(from..)?);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(html: &str) -> String {
        String::from_utf8(mark_elements(html.as_bytes()).unwrap()).unwrap()
    }

    #[test]
    fn every_element_that_can_be_edited_gets_its_number() {
        assert_eq!(
            marked(
                "<!doctype html><HTML lang=vi><body class=a><DIV\nid=x><img src=a.png/><p>Trà</DIV></body>"
            ),
            "<!doctype html><HTML lang=vi><body class=a><DIV data-od-n=\"0\"\nid=x>\
             <img data-od-n=\"1\" src=a.png/><p data-od-n=\"2\">Trà</DIV></body>"
        );
    }

    #[test]
    fn code_and_templates_are_left_as_they_are() {
        for html in [
            "<script>x = '<p>made</p>'</script>",
            "<style>p > b {}</style>",
            "<!-- <p>gone</p> -->",
            "<template><li><b>row</b></li><template><i>in</i></template><u>on</u></template>",
        ] {
            assert_eq!(
                marked(&format!("{html}<h1>T</h1>")),
                format!("{html}<h1 data-od-n=\"0\">T</h1>")
            );
        }
        assert_eq!(
            marked("<textarea><p></textarea><b>x</b>"),
            "<textarea data-od-n=\"0\"><p></textarea><b data-od-n=\"1\">x</b>"
        );
    }
}
