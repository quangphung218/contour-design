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

/// Where the slide at place `i` is once slide `from` moved to `to`.
#[must_use]
pub fn moved_place(i: usize, from: usize, to: usize) -> usize {
    if i == from {
        to
    } else if from < to && (from + 1..=to).contains(&i) {
        i - 1
    } else if to < from && (to..from).contains(&i) {
        i + 1
    } else {
        i
    }
}

/// Start offsets of the elements `selector` matches in `html`.
fn starts_of(html: &str, selector: &str) -> Vec<usize> {
    let Ok(sel) = selector.parse::<Selector>() else {
        return Vec::new();
    };
    let found = RefCell::new(Vec::new());
    {
        let handlers = ElementContentHandlers::default().element(|el: &mut Element<'_, '_>| {
            found.borrow_mut().push(el.source_location().bytes().start);
            Ok(())
        });
        let settings = Settings::new().append_element_content_handler((Cow::Owned(sel), handlers));
        let mut rewriter = HtmlRewriter::new(settings, |_: &[u8]| {});
        if rewriter.write(html.as_bytes()).is_err() || rewriter.end().is_err() {
            return Vec::new();
        }
    }
    found.into_inner()
}

/// A selector the bridge made (`html > body:nth-of-type(1) >
/// section:nth-of-type(4) > h1:nth-of-type(1)`) for an element of slide
/// `old` in `before`, naming the same element now that the slide is at
/// place `new` in `after`: its step that names the slide gets the slide's
/// new `:nth-of-type`. Only when that step is sure: the selector up to it
/// names slide `old` alone in `before`, and with the new number slide
/// `new` alone in `after`. `None` when the selector does not go through
/// the slide by number (`[data-od-id=…] > …`) or the step is not sure.
#[must_use]
pub fn moved_selector(
    before: &str,
    after: &str,
    selector: &str,
    old: usize,
    new: usize,
) -> Option<String> {
    let (old_start, _) = *slide_spans(before).ok()?.get(old)?;
    let (new_start, _) = *slide_spans(after).ok()?.get(new)?;
    let steps: Vec<&str> = selector.split(" > ").collect();
    for (j, step) in steps.iter().enumerate() {
        let prefix = steps[..=j].join(" > ");
        if starts_of(before, &prefix) != [old_start] {
            continue;
        }
        let (tag, rest) = step.split_once(":nth-of-type(")?;
        let (n, tail) = rest.split_once(')')?;
        let n: usize = n.parse().ok()?;
        // Slides side by side shift by the places moved; a sibling of the
        // same tag that is no slide (an intro section) between them shifts
        // it one more: the numbers nearest that come first.
        let shift = n + new;
        let guess = shift.checked_sub(old).filter(|g| *g > 0);
        let span = slide_spans(after).ok()?.len() + 2;
        let tries = guess.into_iter().chain(
            (1..=span)
                .flat_map(|d| {
                    [
                        shift.checked_sub(old + d),
                        shift.checked_add(d).and_then(|x| x.checked_sub(old)),
                    ]
                })
                .flatten()
                .filter(|g| *g > 0),
        );
        for moved in tries {
            let mut renamed = steps.clone();
            let step_now = format!("{tag}:nth-of-type({moved}){tail}");
            renamed[j] = &step_now;
            if starts_of(after, &renamed[..=j].join(" > ")) == [new_start] {
                return Some(renamed.join(" > "));
            }
        }
        return None;
    }
    None
}

/// Where each slide of `before` is in `after` (`places[old] == new`), when
/// `after` holds the slides of `before`, each byte for byte, in another
/// order or the same: a write that only reordered them (a move, a restore
/// of the order before it, an agent's turn). `None` when it is no such
/// write: a slide changed, added or gone, two slides alike (which went
/// where cannot be told), no slides, or a source whose slides cannot be
/// told apart.
#[must_use]
pub fn slide_permutation(before: &str, after: &str) -> Option<Vec<usize>> {
    let old = slide_spans(before).ok()?;
    let new = slide_spans(after).ok()?;
    if old.is_empty() || old.len() != new.len() {
        return None;
    }
    let mut at: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (j, &(s, e)) in new.iter().enumerate() {
        if at.insert(&after[s..e], j).is_some() {
            return None;
        }
    }
    let mut taken = vec![false; new.len()];
    let mut places = Vec::with_capacity(old.len());
    for &(s, e) in &old {
        let j = *at.get(&before[s..e])?;
        if std::mem::replace(&mut taken[j], true) {
            return None;
        }
        places.push(j);
    }
    Some(places)
}

/// Whether `selector` names one element in `html`, inside slide `slide`.
fn names_one_in_slide(html: &str, selector: &str, slide: usize) -> bool {
    let Some(&(start, end)) = slide_spans(html)
        .ok()
        .and_then(|s| s.get(slide).copied())
        .as_ref()
    else {
        return false;
    };
    matches!(starts_of(html, selector).as_slice(), [one] if (start..end).contains(one))
}

/// The selector of a comment made on slide `old` of `before`, now that
/// the slide is at place `new` of `after`: [`moved_selector`] when its step
/// through the slide is sure; the selector as it is when it still names
/// one element of that slide (`[data-od-id=…] > …`), or did not name one
/// in `before` either. Otherwise empty: a selector that named the slide by
/// its place would name an element of another slide now, and one that
/// names nothing shows its comment's anchor lost, to be picked again.
#[must_use]
pub fn followed_selector(
    before: &str,
    after: &str,
    selector: &str,
    old: usize,
    new: usize,
) -> String {
    if let Some(moved) = moved_selector(before, after, selector, old, new) {
        return moved;
    }
    if names_one_in_slide(after, selector, new) || !names_one_in_slide(before, selector, old) {
        return selector.to_owned();
    }
    String::new()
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
    fn every_place_follows_the_move() {
        let order = |from, to| (0..5).map(|i| moved_place(i, from, to)).collect::<Vec<_>>();
        assert_eq!(order(3, 1), [0, 2, 3, 1, 4]);
        assert_eq!(order(1, 3), [0, 3, 1, 2, 4]);
        assert_eq!(order(0, 4), [4, 0, 1, 2, 3]);
    }

    #[test]
    fn a_selector_through_a_moved_slide_names_the_same_element() {
        let before = "<html><body><header>h</header>\
            <section class=\"slide\"><h1>A</h1></section>\
            <section class=\"intro\">not a slide</section>\
            <section class=\"slide\"><h1>B</h1></section>\
            <section class=\"slide\"><h1>C</h1></section></body></html>";
        let after = move_slide(before, 2, 0).unwrap().html;
        let h1 = |n| {
            format!("html > body:nth-of-type(1) > section:nth-of-type({n}) > h1:nth-of-type(1)")
        };
        // C (slide 3, the 4th section) is the 1st section now, A the 2nd,
        // the intro the 3rd and B (3rd before) the 4th.
        assert_eq!(moved_selector(before, &after, &h1(4), 2, 0), Some(h1(1)));
        assert_eq!(moved_selector(before, &after, &h1(1), 0, 1), Some(h1(2)));
        assert_eq!(moved_selector(before, &after, &h1(3), 1, 2), Some(h1(4)));
        // A selector that names no slide of `before` is left alone.
        assert_eq!(
            moved_selector(before, &after, &h1(2), 0, 1),
            None,
            "the intro"
        );
        // Slides side by side: the number shifts with the place.
        let deck = deck(5);
        let moved = move_slide(&deck, 3, 1).unwrap().html;
        let sec = |n| {
            format!(
                "html > body:nth-of-type(1) > main:nth-of-type(1) > section:nth-of-type({n}) > h1:nth-of-type(1)"
            )
        };
        assert_eq!(moved_selector(&deck, &moved, &sec(4), 3, 1), Some(sec(2)));
        assert_eq!(moved_selector(&deck, &moved, &sec(2), 1, 2), Some(sec(3)));
        // A selector by anchor does not name the slide by number.
        assert_eq!(
            moved_selector(&deck, &moved, "[data-od-id=\"t\"]", 3, 1),
            None
        );
    }

    #[test]
    fn a_write_that_only_reorders_the_slides_gives_where_each_went() {
        let deck = deck(5);
        let moved = move_slide(&deck, 3, 1).unwrap().html;
        assert_eq!(slide_permutation(&deck, &moved), Some(vec![0, 2, 3, 1, 4]));
        // Back again: the move undone.
        assert_eq!(slide_permutation(&moved, &deck), Some(vec![0, 3, 1, 2, 4]));
        assert_eq!(slide_permutation(&deck, &deck), Some(vec![0, 1, 2, 3, 4]));
        // Every other byte may change (white space, the notes, a script).
        let elsewhere = moved
            .replace("var s=1;", "var s=2;")
            .replace("\n  <section", "<section");
        assert_eq!(
            slide_permutation(&deck, &elsewhere),
            Some(vec![0, 2, 3, 1, 4])
        );
        // A slide changed, added or gone: no reorder.
        let changed = moved.replace("<h1>S2</h1>", "<h1>S2!</h1>");
        assert_eq!(slide_permutation(&deck, &changed), None);
        assert_eq!(slide_permutation(&deck, &deck_of(&[1, 2, 3, 4])), None);
        assert_eq!(slide_permutation(&deck_of(&[1, 2, 3, 4]), &deck), None);
        // Two slides alike: which went where cannot be told.
        assert_eq!(
            slide_permutation(&deck_of(&[1, 1, 2]), &deck_of(&[1, 2, 1])),
            None
        );
        assert_eq!(
            slide_permutation(&deck_of(&[1, 2, 3]), &deck_of(&[1, 1, 2])),
            None
        );
        assert_eq!(
            slide_permutation(&deck_of(&[1, 1, 2]), &deck_of(&[1, 2, 3])),
            None,
            "two slides of before on one of after"
        );
        // No slides: no deck.
        assert_eq!(slide_permutation("<p>a</p>", "<p>a</p>"), None);
    }

    /// [`deck`] with slides numbered `order` (1-based), out of 5.
    fn deck_of(order: &[usize]) -> String {
        let slides: Vec<String> = order
            .iter()
            .map(|i| {
                format!(
                    "  <section class=\"slide\"><h1>S{i}</h1><p class=\"n\">0{i} / 05</p></section>"
                )
            })
            .collect();
        format!(
            "<!doctype html><html><body>\n<main>\n{}\n</main>\n<script>var s=1;</script></body></html>",
            slides.join("\n")
        )
    }

    #[test]
    fn a_selector_that_cannot_follow_its_slide_names_no_other_one() {
        // Ten sections that are no slides between slides 2 and 3: further
        // than the numbers `moved_selector` tries.
        let gaps = "<section class=\"gap\">gap</section>".repeat(10);
        let before = format!(
            "<html><body>\
            <section class=\"slide\"><h1>A</h1></section>\
            <section class=\"slide\"><h1 data-od-id=\"b\">B</h1></section>{gaps}\
            <section class=\"slide\"><h1>C</h1></section></body></html>"
        );
        let before = before.as_str();
        let after = move_slide(before, 0, 2).unwrap().html;
        let h1 = |n| {
            format!("html > body:nth-of-type(1) > section:nth-of-type({n}) > h1:nth-of-type(1)")
        };
        assert_eq!(moved_selector(before, &after, &h1(1), 0, 2), None);
        // `h1(1)` reads B now: dropped, not kept.
        assert_eq!(followed_selector(before, &after, &h1(1), 0, 2), "");
        // Each slide in a wrapper: the slide moved goes into the first
        // wrapper, and its step there is sure.
        let wrapped = "<html><body>\
            <div class=\"w\"><section class=\"slide\"><h1>A</h1></section></div>\
            <div class=\"w\"><section class=\"slide\"><h1>B</h1></section></div>\
            <div class=\"w\"><section class=\"slide\"><h1>C</h1></section></div></body></html>";
        let moved = move_slide(wrapped, 2, 0).unwrap().html;
        let w = |d, n| {
            format!(
                "html > body:nth-of-type(1) > div:nth-of-type({d}) > section:nth-of-type({n}) > h1:nth-of-type(1)"
            )
        };
        assert_eq!(followed_selector(wrapped, &moved, &w(1, 1), 0, 1), w(1, 2));
        // C's wrapper is empty now: its old selector names nothing, and
        // no step names it again.
        assert_eq!(followed_selector(wrapped, &moved, &w(3, 1), 2, 0), "");
        // One that names no place still names its element: kept.
        let by_id = "[data-od-id=\"b\"]";
        assert_eq!(followed_selector(before, &after, by_id, 1, 0), by_id);
        // One that named nothing of its slide before is no worse: kept.
        assert_eq!(followed_selector(before, &after, "h2", 0, 2), "h2");
        // A sure step is taken.
        let deck = deck(5);
        let moved = move_slide(&deck, 3, 1).unwrap().html;
        let sec = |n| {
            format!(
                "html > body:nth-of-type(1) > main:nth-of-type(1) > section:nth-of-type({n}) > h1:nth-of-type(1)"
            )
        };
        assert_eq!(followed_selector(&deck, &moved, &sec(4), 3, 1), sec(2));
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
