//! What goes by slide place follows a deck's slides (od-server invariant
//! 19). A comment on a slide is a place and a selector on one page, the
//! page it was made on (`od_store::comment_pages`); [`rebase`] finds that
//! slide on another page by its own bytes. The store runs it for every
//! write the daemon sees (a move, a restore, the version after an agent's
//! turn, `od files write`, a source edit), under the history's lock, for
//! a comment made on a page the preview showed before, and for every
//! read (the list, a turn's prompt): a page written without the daemon
//! (an agent's shell, an editor) shows each comment on its slide.
//!
//! The speaker notes kept as JSON in the page are the page's: a restore or
//! a turn writes them with it, a move moves them itself
//! (`od_contracts::speaker_notes::move_json_note`).

use od_contracts::{CommentAttachment, CommentStatus, PreviewComment, SlideAnchor};
use od_preview::slide_order::{followed_selector, slide_spans};
use od_store::{Rebased, SlideFollow, Store};

/// Where `anchor`, picked on slide `anchor.slide` of page `base`, is on
/// page `now`. Its slide is found by its own bytes: the one slide of `now`
/// that reads as it did. `known` (a move: where each slide of `base`
/// went, slides alike told apart by place) is taken instead when it fits
/// both pages. Found, the selector is [`followed_selector`]'s. Not found
/// (the slide changed, or reads as several): [`Rebased::Kept`] when `now`
/// has as many slides, else [`Rebased::Lost`]; so is a page whose slides
/// cannot be told.
#[must_use]
pub fn rebase(base: &str, now: &str, anchor: &SlideAnchor, known: Option<&[usize]>) -> Rebased {
    let (Ok(old), Ok(new)) = (slide_spans(base), slide_spans(now)) else {
        return Rebased::Lost;
    };
    let at = anchor.slide as usize;
    let place = match known {
        Some(known) if known.len() == old.len() && old.len() == new.len() => {
            known.get(at).copied().filter(|&j| j < new.len())
        }
        _ => old.get(at).and_then(|&(s, e)| {
            let slide = &base[s..e];
            let mut alike = new
                .iter()
                .enumerate()
                .filter(|&(_, &(s, e))| &now[s..e] == slide)
                .map(|(j, _)| j);
            match (alike.next(), alike.next()) {
                (Some(j), None) => Some(j),
                _ => None,
            }
        }),
    };
    match place {
        Some(j) => Rebased::Followed(SlideAnchor {
            slide: u32::try_from(j).unwrap_or(anchor.slide),
            selector: followed_selector(base, now, &anchor.selector, at, j),
        }),
        None if old.len() == new.len() => Rebased::Kept,
        None => Rebased::Lost,
    }
}

/// What every write and read that carries comments along passes the store:
/// [`rebase`], and the places a move knows.
#[must_use]
pub fn follow_slides(known: Option<&[usize]>) -> SlideFollow<'_> {
    SlideFollow {
        rebase: &rebase,
        known,
    }
}

/// `anchors` (picked on slides of `before`, kept by no record of the
/// daemon: a comment draft) where they are in `after`, by [`rebase`].
/// One that cannot be found stays as it is.
#[must_use]
pub fn follow_anchors(
    before: &str,
    after: &str,
    known: Option<&[usize]>,
    anchors: &[SlideAnchor],
) -> Vec<SlideAnchor> {
    anchors
        .iter()
        .map(|a| match rebase(before, after, a, known) {
            Rebased::Followed(now) => now,
            Rebased::Kept | Rebased::Lost => a.clone(),
        })
        .collect()
}

/// The comments of a conversation, each open or attached one on a slide
/// where its slide is on the page on disk now (nothing written).
///
/// # Errors
/// Those of [`Store::list_comments`].
pub fn listed_comments(
    s: &Store,
    project_id: &str,
    conversation_id: &str,
) -> od_store::Result<Vec<PreviewComment>> {
    let mut comments = s.list_comments(project_id, conversation_id)?;
    s.comments_on_disk(
        project_id,
        &mut comments,
        |c| matches!(c.status, CommentStatus::Open | CommentStatus::Attached),
        &follow_slides(None),
    )?;
    Ok(comments)
}

/// The comments a turn sends (`sent`, as the app listed them), each kept
/// one on a slide at the place and selector of its slide on the page on
/// disk now: the agent reads the page on disk.
///
/// # Errors
/// Those of [`Store::list_comments`].
pub fn sent_on_disk(
    s: &Store,
    project_id: &str,
    conversation_id: &str,
    sent: &[CommentAttachment],
) -> od_store::Result<Vec<CommentAttachment>> {
    if sent.iter().all(|c| c.slide_index.is_none()) {
        return Ok(sent.to_vec());
    }
    let mut kept = s.list_comments(project_id, conversation_id)?;
    let ids: Vec<&str> = sent.iter().filter_map(|c| c.id.as_deref()).collect();
    s.comments_on_disk(
        project_id,
        &mut kept,
        |c| ids.contains(&c.id.as_str()),
        &follow_slides(None),
    )?;
    Ok(sent
        .iter()
        .map(|c| {
            let now = kept
                .iter()
                .find(|k| Some(k.id.as_str()) == c.id.as_deref() && k.slide_index.is_some());
            match now {
                Some(k) => CommentAttachment {
                    slide_index: k.slide_index,
                    selector: k.selector.clone(),
                    ..c.clone()
                },
                None => c.clone(),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slide(t: &str) -> String {
        format!("<section class=\"slide\"><h1>{t}</h1></section>")
    }

    fn page(titles: &[&str]) -> String {
        let slides: Vec<String> = titles.iter().map(|t| slide(t)).collect();
        format!(
            "<!doctype html><html><body>\n{}\n</body></html>",
            slides.join("\n")
        )
    }

    fn h1(n: usize) -> String {
        format!("html > body:nth-of-type(1) > section:nth-of-type({n}) > h1:nth-of-type(1)")
    }

    fn on(slide: u32) -> SlideAnchor {
        SlideAnchor {
            slide,
            selector: h1(slide as usize + 1),
        }
    }

    fn followed(slide: u32) -> Rebased {
        Rebased::Followed(on(slide))
    }

    #[test]
    fn a_slide_reordered_is_found_by_its_bytes() {
        let base = page(&["S1", "S2", "S3", "S4", "S5"]);
        let now = page(&["S1", "S4", "S2", "S3", "S5"]);
        assert_eq!(rebase(&base, &now, &on(3), None), followed(1));
        assert_eq!(rebase(&base, &now, &on(1), None), followed(2));
        assert_eq!(rebase(&base, &now, &on(4), None), followed(4));
        // The same page: where it was.
        assert_eq!(rebase(&base, &base, &on(2), None), followed(2));
    }

    #[test]
    fn another_slide_changed_and_reordered_leaves_this_one_found() {
        let base = page(&["S1", "S2", "S3", "S4", "S5"]);
        let now = page(&["S1", "S4", "S2 new", "S3", "S5"]);
        assert_eq!(rebase(&base, &now, &on(3), None), followed(1));
        // A slide added before it, or one gone: found still.
        let added = page(&["S0", "S1", "S2", "S3", "S4", "S5"]);
        assert_eq!(rebase(&base, &added, &on(3), None), followed(4));
        let gone = page(&["S1", "S3", "S4", "S5"]);
        assert_eq!(rebase(&base, &gone, &on(3), None), followed(2));
    }

    #[test]
    fn its_own_slide_changed_is_kept_or_lost() {
        let base = page(&["S1", "S2", "S3"]);
        let changed = page(&["S1", "S2 new", "S3"]);
        assert_eq!(rebase(&base, &changed, &on(1), None), Rebased::Kept);
        // Changed and a slide added: where it is cannot be told.
        let more = page(&["S0", "S1", "S2 new", "S3"]);
        assert_eq!(rebase(&base, &more, &on(1), None), Rebased::Lost);
        // A place the page before never had.
        assert_eq!(rebase(&base, &more, &on(7), None), Rebased::Lost);
        assert_eq!(rebase(&base, &changed, &on(7), None), Rebased::Kept);
    }

    #[test]
    fn slides_alike_follow_only_the_places_a_move_knows() {
        let base = page(&["D", "D", "S3", "S4"]);
        let now = page(&["D", "S4", "D", "S3"]);
        // On a divider: which one is which cannot be told from the pages.
        assert_eq!(rebase(&base, &now, &on(1), None), Rebased::Kept);
        // S4 reads as one slide: found.
        assert_eq!(rebase(&base, &now, &on(3), None), followed(1));
        // The move from 3 to 1 knows its places.
        let known = [0, 2, 3, 1];
        assert_eq!(rebase(&base, &now, &on(1), Some(&known)), followed(2));
        // Places of another page (another count) are not taken.
        assert_eq!(rebase(&base, &now, &on(3), Some(&[0, 1, 2])), followed(1));
    }

    #[test]
    fn a_selector_through_a_wrapper_follows_or_is_emptied() {
        let wrapped = |titles: &[&str]| {
            let slides: String = titles.iter().map(|t| slide(t)).collect();
            format!("<!doctype html><html><body><main>{slides}</main></body></html>")
        };
        let h = |n: usize| {
            format!(
                "html > body:nth-of-type(1) > main:nth-of-type(1) > section:nth-of-type({n}) > h1:nth-of-type(1)"
            )
        };
        let base = wrapped(&["S1", "S2", "S3"]);
        let now = wrapped(&["S3", "S1", "S2"]);
        let anchor = SlideAnchor {
            slide: 2,
            selector: h(3),
        };
        assert_eq!(
            rebase(&base, &now, &anchor, None),
            Rebased::Followed(SlideAnchor {
                slide: 0,
                selector: h(1)
            })
        );
    }

    #[test]
    fn a_page_whose_slides_cannot_be_told_is_lost() {
        let base = page(&["S1", "S2"]);
        let broken =
            "<body><section class=\"slide\">one<section class=\"slide\">two</section></body>";
        assert_eq!(rebase(&base, broken, &on(0), None), Rebased::Lost);
        assert_eq!(rebase(broken, &base, &on(0), None), Rebased::Lost);
    }
}
