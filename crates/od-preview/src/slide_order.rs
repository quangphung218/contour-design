//! A deck's slide order in its source (spec 1.2, deck viewer): the slides
//! the bridge counts, found on the source token stream, and one moved to
//! another place with the rest of the file left byte for byte.
//!
//! The bridge (`bridges/od-bridge.js`, `slides()`) takes the elements that
//! match [`SLIDE_SELECTORS`], minus a `.slide` inside a page's carousel
//! (unless named outright) and minus a slide inside another slide. The
//! source has the same elements unless a script makes them; the caller
//! compares the count with the one the preview showed and refuses a move
//! when they differ.

use crate::source_patch::PatchError;
use lol_html::html_content::{Element, EndTag};
use lol_html::{ElementContentHandlers, HtmlRewriter, Selector, Settings};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// What the bridge takes for a slide (`SLIDE_SELECTOR`), one by one.
const SLIDE_SELECTORS: [&str; 3] = ["[data-od-slide]", ".slide", ".reveal .slides > section"];
/// Slides named outright (`EXPLICIT_SLIDE_SELECTOR`): one in a carousel
/// still counts.
const EXPLICIT_SELECTORS: [&str; 2] = ["[data-od-slide]", ".reveal .slides > section"];
/// A page's own carousel (`CAROUSEL_SELECTOR`): its `.slide`s are no deck's.
const CAROUSELS: [&str; 10] = [
    "[aria-roledescription=\"carousel\"]",
    "[aria-roledescription=\"slide\"]",
    ".carousel",
    ".swiper",
    ".slider",
    ".splide",
    ".glide",
    ".slick-slider",
    ".embla",
    ".flickity-slider",
];

/// A slide found in the source: its start tag through its end tag.
#[derive(Debug, Default, Clone, Copy)]
struct Found {
    start: usize,
    end: Option<usize>,
    explicit: bool,
    in_carousel: bool,
}

/// The source after a move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedSlides {
    pub html: String,
    /// A slide that changed place reads `N / M` somewhere (a text of its
    /// own, M the slide count, N its old place): the numbers it shows are
    /// likely wrong now. They are left as they are.
    pub numbering_stale: bool,
}

fn selector(s: &str) -> Result<Selector, PatchError> {
    s.parse::<Selector>()
        .map_err(|e| PatchError::Rewrite(format!("{s}: {e}")))
}

/// Byte spans of the deck's slides in source order.
///
/// # Errors
/// [`PatchError::NoEndTag`] when a slide's end tag is left implied (its
/// bytes cannot be told), or a rewrite error.
pub fn slide_spans(html: &str) -> Result<Vec<(usize, usize)>, PatchError> {
    let found: Rc<RefCell<BTreeMap<usize, Found>>> = Rc::default();
    let mut settings = Settings::new();
    for s in SLIDE_SELECTORS {
        let seen = Rc::clone(&found);
        let explicit = EXPLICIT_SELECTORS.contains(&s);
        let handlers =
            ElementContentHandlers::default().element(move |el: &mut Element<'_, '_>| {
                let start = el.source_location().bytes().start;
                let mut map = seen.borrow_mut();
                let new = !map.contains_key(&start);
                let entry = map.entry(start).or_insert(Found {
                    start,
                    ..Found::default()
                });
                entry.explicit |= explicit;
                drop(map);
                if !new {
                    return Ok(());
                }
                let tag = el.tag_name();
                let close = Rc::clone(&seen);
                if let Some(handlers) = el.end_tag_handlers() {
                    handlers.push(Box::new(move |end: &mut EndTag<'_>| {
                        let at = end.source_location().bytes();
                        // An implied end tag has no bytes of its own.
                        if at.end > at.start
                            && end.name().eq_ignore_ascii_case(&tag)
                            && let Some(f) = close.borrow_mut().get_mut(&start)
                        {
                            f.end.get_or_insert(at.end);
                        }
                        Ok(())
                    }));
                }
                Ok(())
            });
        settings = settings.append_element_content_handler((Cow::Owned(selector(s)?), handlers));
    }
    let mark = |seen: Rc<RefCell<BTreeMap<usize, Found>>>| {
        ElementContentHandlers::default().element(move |el: &mut Element<'_, '_>| {
            let start = el.source_location().bytes().start;
            seen.borrow_mut()
                .entry(start)
                .or_insert(Found {
                    start,
                    ..Found::default()
                })
                .in_carousel = true;
            Ok(())
        })
    };
    for c in CAROUSELS {
        // `el.closest(…)` takes the element itself too.
        for s in [format!("{c} .slide"), format!(".slide{c}")] {
            settings = settings.append_element_content_handler((
                Cow::Owned(selector(&s)?),
                mark(Rc::clone(&found)),
            ));
        }
    }
    let mut rewriter = HtmlRewriter::new(settings, |_: &[u8]| {});
    rewriter.write(html.as_bytes())?;
    rewriter.end()?;
    let found = found.take();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for f in found.into_values() {
        // A `.slide` of a carousel is the page's.
        if f.in_carousel && !f.explicit {
            continue;
        }
        if out.last().is_some_and(|&(_, end)| f.start < end) {
            // Inside the slide before it.
            continue;
        }
        match f.end {
            Some(end) if end <= html.len() => out.push((f.start, end)),
            _ => return Err(PatchError::NoEndTag),
        }
    }
    Ok(out)
}

/// The number of slides [`slide_spans`] finds.
///
/// # Errors
/// As [`slide_spans`].
pub fn slide_count(html: &str) -> Result<usize, PatchError> {
    slide_spans(html).map(|s| s.len())
}

/// Where slide `i`'s block starts: the white space before its start tag
/// goes with it, so the slides keep their indentation.
fn block_start(html: &str, start: usize) -> usize {
    let before = &html[..start];
    start - (before.len() - before.trim_end().len())
}

/// Moves slide `from` (0-based) to place `to`: the slides between shift by
/// one, every other byte of the file stays.
///
/// # Errors
/// [`PatchError::InvalidEdit`] for a place the deck does not have or no
/// move at all; as [`slide_spans`].
pub fn move_slide(html: &str, from: usize, to: usize) -> Result<MovedSlides, PatchError> {
    let spans = slide_spans(html)?;
    let n = spans.len();
    if from >= n || to >= n {
        return Err(PatchError::InvalidEdit("no slide at that place"));
    }
    if from == to {
        return Err(PatchError::InvalidEdit("the slide is already there"));
    }
    let (start_from, end_from) = spans[from];
    let ws_from = block_start(html, start_from);
    let block = &html[ws_from..end_from];
    let mut out = String::with_capacity(html.len());
    if to < from {
        let ws_to = block_start(html, spans[to].0);
        out.push_str(&html[..ws_to]);
        out.push_str(block);
        out.push_str(&html[ws_to..ws_from]);
        out.push_str(&html[end_from..]);
    } else {
        let end_to = spans[to].1;
        out.push_str(&html[..ws_from]);
        out.push_str(&html[end_from..end_to]);
        out.push_str(block);
        out.push_str(&html[end_to..]);
    }
    // The old place of each slide now at place `j`.
    let mut order: Vec<usize> = (0..n).collect();
    let moved = order.remove(from);
    order.insert(to, moved);
    let numbering_stale = order
        .iter()
        .enumerate()
        .filter(|(j, old)| j != *old)
        .any(|(_, &old)| {
            let (s, e) = spans[old];
            reads_page_number(&html[s..e], old + 1, n)
        });
    Ok(MovedSlides {
        html: out,
        numbering_stale,
    })
}

/// Whether a text of `slide` (its source) is `page / count` exactly, with
/// leading zeros or not (`04 / 05`, `4/5`).
fn reads_page_number(slide: &str, page: usize, count: usize) -> bool {
    slide.split('<').any(|part| {
        let text = part.split_once('>').map_or("", |(_, t)| t).trim();
        let Some((a, b)) = text.split_once('/') else {
            return false;
        };
        let number = |s: &str| {
            let s = s.trim();
            (!s.is_empty() && s.len() <= 4 && s.bytes().all(|c| c.is_ascii_digit()))
                .then(|| s.parse::<usize>().ok())
                .flatten()
        };
        number(a) == Some(page) && number(b) == Some(count)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deck(n: usize) -> String {
        let slides: Vec<String> = (1..=n)
            .map(|i| format!("  <section class=\"slide\"><h1>S{i}</h1><p class=\"n\">0{i} / 0{n}</p></section>"))
            .collect();
        format!(
            "<!doctype html><html><body>\n<main>\n{}\n</main>\n<script>var s=1;</script></body></html>",
            slides.join("\n")
        )
    }

    fn titles(html: &str) -> Vec<String> {
        slide_spans(html)
            .unwrap()
            .into_iter()
            .map(|(s, e)| {
                let h = &html[s..e];
                let a = h.find("<h1>").unwrap() + 4;
                let b = h.find("</h1>").unwrap();
                h[a..b].to_owned()
            })
            .collect()
    }

    #[test]
    fn slide_four_moved_up_to_two_shifts_two_and_three_down() {
        let html = deck(5);
        let moved = move_slide(&html, 3, 1).unwrap();
        assert_eq!(titles(&moved.html), ["S1", "S4", "S2", "S3", "S5"]);
        // Nothing else changed: the same bytes, in another order.
        assert_eq!(moved.html.len(), html.len());
        assert!(
            moved
                .html
                .ends_with("\n</main>\n<script>var s=1;</script></body></html>")
        );
        assert!(
            moved
                .html
                .contains("<main>\n  <section class=\"slide\"><h1>S1</h1>")
        );
        assert!(
            moved
                .html
                .contains("</section>\n  <section class=\"slide\"><h1>S4</h1>")
        );
        assert!(moved.numbering_stale, "slide 4 still reads 04 / 05");
    }

    #[test]
    fn a_slide_moves_down_and_to_either_end() {
        let html = deck(5);
        assert_eq!(
            titles(&move_slide(&html, 1, 3).unwrap().html),
            ["S1", "S3", "S4", "S2", "S5"]
        );
        assert_eq!(
            titles(&move_slide(&html, 0, 4).unwrap().html),
            ["S2", "S3", "S4", "S5", "S1"]
        );
        assert_eq!(
            titles(&move_slide(&html, 4, 0).unwrap().html),
            ["S5", "S1", "S2", "S3", "S4"]
        );
        // Moved back, the file is as it was.
        let there = move_slide(&html, 4, 0).unwrap().html;
        assert_eq!(move_slide(&there, 0, 4).unwrap().html, html);
    }

    #[test]
    fn a_place_the_deck_lacks_or_no_move_is_refused() {
        let html = deck(3);
        assert!(matches!(
            move_slide(&html, 3, 0),
            Err(PatchError::InvalidEdit(_))
        ));
        assert!(matches!(
            move_slide(&html, 0, 3),
            Err(PatchError::InvalidEdit(_))
        ));
        assert!(matches!(
            move_slide(&html, 1, 1),
            Err(PatchError::InvalidEdit(_))
        ));
    }

    #[test]
    fn slides_are_counted_as_the_bridge_counts_them() {
        // A slide inside a slide is part of it; a carousel's `.slide`s are
        // the page's; a slide named outright counts anywhere.
        let html = "<body><div class=\"slide\"><div class=\"slide\">in</div></div>\
            <div class=\"carousel\"><div class=\"slide\">c1</div><div class=\"slide\">c2</div></div>\
            <div class=\"swiper\"><div class=\"slide\" data-od-slide>named</div></div>\
            <section class=\"slide\">last</section></body>";
        let spans = slide_spans(html).unwrap();
        let texts: Vec<&str> = spans.iter().map(|&(s, e)| &html[s..e]).collect();
        assert_eq!(spans.len(), 3, "{texts:?}");
        assert!(texts[0].starts_with("<div class=\"slide\"><div class=\"slide\">in</div></div>"));
        assert_eq!(texts[1], "<div class=\"slide\" data-od-slide>named</div>");
        assert_eq!(texts[2], "<section class=\"slide\">last</section>");
        let reveal = "<div class=\"reveal\"><div class=\"slides\"><section>a</section><section>b</section></div></div>";
        assert_eq!(slide_count(reveal).unwrap(), 2);
    }

    #[test]
    fn a_slide_whose_end_tag_is_implied_is_refused() {
        let html =
            "<body><section class=\"slide\">one<section class=\"slide\">two</section></body>";
        // The outer one never closes on its own.
        assert!(matches!(slide_spans(html), Err(PatchError::NoEndTag)));
        // A `<p>` the next one closes: no end tag of its own.
        let p = "<div><p class=\"slide\">a<p class=\"slide\">b</p></div>";
        assert!(
            matches!(slide_spans(p), Err(PatchError::NoEndTag)),
            "{:?}",
            slide_spans(p)
        );
        let li = "<ul><li class=\"slide\">a<li class=\"slide\">b</ul>";
        assert!(matches!(move_slide(li, 0, 1), Err(PatchError::NoEndTag)));
    }

    #[test]
    fn numbers_are_stale_only_when_a_moved_slide_shows_its_old_place() {
        let plain =
            "<body><section class=\"slide\">a</section><section class=\"slide\">b</section></body>";
        assert!(!move_slide(plain, 0, 1).unwrap().numbering_stale);
        // A number that is not a page number (another count) is no sign.
        let other = "<body><section class=\"slide\">1 / 4 cups</section><section class=\"slide\">b</section></body>";
        assert!(!move_slide(other, 0, 1).unwrap().numbering_stale);
        let numbered = "<body><section class=\"slide\"><span> 1/2 </span></section><section class=\"slide\">b</section></body>";
        assert!(move_slide(numbered, 0, 1).unwrap().numbering_stale);
        // A slide that stays where it was reads its own number, still right.
        let stays = "<body><section class=\"slide\">a</section><section class=\"slide\">b</section>\
            <section class=\"slide\">3 / 3</section></body>";
        assert!(!move_slide(stays, 0, 1).unwrap().numbering_stale);
        assert!(reads_page_number("<p>04 / 05</p>", 4, 5));
        assert!(!reads_page_number("<p>04 / 05</p>", 2, 5));
    }
}
