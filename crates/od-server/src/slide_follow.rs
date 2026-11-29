//! What goes by slide place follows a deck's slides reordered by a write:
//! a move, a restore (of the order before a move), an agent's turn, an
//! `od files write`, an edit in the preview. One rule for all of them:
//! when the page written holds the slides of the page before, each byte
//! for byte, in another order ([`slide_permutation`]), the open or
//! attached comments of the file get the place and selector of their
//! slide by that same order. Any other write leaves them as they are.
//!
//! The speaker notes kept as JSON in the page are the page's: a restore or
//! a turn writes them with it, a move moves them itself
//! (`od_contracts::speaker_notes::move_json_note`).

use od_contracts::SlideAnchor;
use od_preview::slide_order::{followed_selector, slide_permutation};
use od_store::Store;
use std::cell::OnceCell;

/// The places of a reorder from `before` to `after`, when it is one and
/// moves a slide (not the order as it was): `known` when the write knows
/// them (a move: slides alike are told apart by place), else found from
/// the pages ([`slide_permutation`]).
fn reorder(before: &str, after: &str, known: Option<&[usize]>) -> Option<Vec<usize>> {
    let places = match known {
        Some(known) => known.to_vec(),
        None if before == after => return None,
        None => slide_permutation(before, after)?,
    };
    places
        .iter()
        .enumerate()
        .any(|(i, &j)| i != j)
        .then_some(places)
}

/// Carries the open or attached comments of `file_path` along when
/// `after`, written over `before`, only reordered its slides (`known`: the
/// places, when the write knows them; see [`reorder`]). After the page is
/// written: one that cannot follow is logged, not a failed write
/// (od-store invariant 5). Returns how many changed.
pub fn follow_slide_order(
    s: &Store,
    project_id: &str,
    file_path: &str,
    before: &str,
    after: &str,
    known: Option<&[usize]>,
) -> usize {
    // Parsed only for a file with a comment on a slide.
    let places: OnceCell<Option<Vec<usize>>> = OnceCell::new();
    let followed = s.move_comment_slides(project_id, file_path, |slide, selector| {
        let places = places
            .get_or_init(|| reorder(before, after, known))
            .as_ref()?;
        let old = slide as usize;
        let new = *places.get(old)?;
        (new != old).then(|| {
            (
                u32::try_from(new).unwrap_or(slide),
                followed_selector(before, after, selector, old, new),
            )
        })
    });
    match followed {
        Ok(n) => n,
        Err(err) => {
            tracing::warn!(file = %file_path, error = %err, "the comments of reordered slides cannot follow them");
            0
        }
    }
}

/// [`follow_slide_order`] after a write that may not be a page (`before`
/// `None`: there was none, or it is not text).
pub fn follow_write(
    s: &Store,
    project_id: &str,
    file_path: &str,
    before: Option<&str>,
    after: &[u8],
) {
    if let (Some(before), Ok(after)) = (before, std::str::from_utf8(after)) {
        follow_slide_order(s, project_id, file_path, before, after, None);
    }
}

/// `anchors` (picked on slides of `before`, kept by no record of the
/// daemon: a comment draft) where they are in `after`, by the same rule.
#[must_use]
pub fn follow_anchors(
    before: &str,
    after: &str,
    known: Option<&[usize]>,
    anchors: &[SlideAnchor],
) -> Vec<SlideAnchor> {
    let places = if anchors.is_empty() {
        None
    } else {
        reorder(before, after, known)
    };
    anchors
        .iter()
        .map(|a| {
            let old = a.slide as usize;
            match places.as_ref().and_then(|p| p.get(old)).copied() {
                Some(new) if new != old => SlideAnchor {
                    slide: u32::try_from(new).unwrap_or(a.slide),
                    selector: followed_selector(before, after, &a.selector, old, new),
                },
                _ => a.clone(),
            }
        })
        .collect()
}
