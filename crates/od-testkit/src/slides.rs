//! What a comment on a slide should do, told by slide names: the rule of
//! od-server invariant 19 (`slide_follow::rebase`, `od_store::comment_pages`)
//! written again over pages that are lists of names, so a property can hold
//! the real code (HTML, history, SQLite, HTTP) against it.
//!
//! A page is the names of its slides in order; two slides of one name read
//! byte for byte alike. A comment stands on a page (the one it was made on,
//! or the last one a write moved it to) at a place there.

use proptest::prelude::*;

/// A page: the names of its slides, in order.
pub type Page = Vec<char>;

/// Where a place on one page is on another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// Its slide is there, at this place.
    Followed(usize),
    /// Not found, and the page has as many slides: the place stays.
    Kept,
    /// Not found, and the slide count changed.
    Lost,
}

/// Where slide `at` of `base` is on `now`: the one slide of `now` named as
/// it is; `known` (a move's places) instead when it fits both pages.
#[must_use]
pub fn rebase(base: &[char], now: &[char], at: usize, known: Option<&[usize]>) -> Found {
    let place = match known {
        Some(k) if k.len() == base.len() && base.len() == now.len() => {
            k.get(at).copied().filter(|&j| j < now.len())
        }
        _ => base.get(at).and_then(|name| {
            let mut alike = (0..now.len()).filter(|&j| now[j] == *name);
            match (alike.next(), alike.next()) {
                (Some(j), None) => Some(j),
                _ => None,
            }
        }),
    };
    match place {
        Some(j) => Found::Followed(j),
        None if base.len() == now.len() => Found::Kept,
        None => Found::Lost,
    }
}

/// A comment on a slide: the page it stands on and its place there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pinned {
    pub page: Page,
    pub slide: usize,
}

/// Where a place on `base`, lost on `now`, shows: rebased onto `shown`
/// (the page the user sees) when that is another page, then from there.
fn retried(
    base: &[char],
    shown: &[char],
    now: &[char],
    at: usize,
    known: Option<&[usize]>,
) -> Option<usize> {
    let on_shown = match rebase(base, shown, at, None) {
        Found::Followed(j) => j,
        Found::Kept | Found::Lost => at,
    };
    match rebase(shown, now, on_shown, known) {
        Found::Followed(j) => Some(j),
        // Kept from the page it shows on: where it shows there.
        Found::Kept => Some(on_shown),
        Found::Lost => None,
    }
}

/// `c` after a write the daemon sees put `now` over `before` (`known`: the
/// places of a move of `before`).
#[must_use]
pub fn after_write(c: &Pinned, before: &[char], now: &[char], known: Option<&[usize]>) -> Pinned {
    if c.page == now {
        return c.clone();
    }
    let on = |page: &[char]| known.filter(|_| page == before);
    let at = |slide| Pinned {
        page: now.to_vec(),
        slide,
    };
    match rebase(&c.page, now, c.slide, on(&c.page)) {
        Found::Followed(j) => at(j),
        Found::Kept => at(c.slide),
        Found::Lost if c.page != before => {
            retried(&c.page, before, now, c.slide, known).map_or_else(|| c.clone(), at)
        }
        Found::Lost => c.clone(),
    }
}

/// Where `c` shows on `disk` when read (nothing written): `current` is the
/// page the daemon recorded last (the history's current one).
#[must_use]
pub fn shown_on(c: &Pinned, disk: &[char], current: &[char]) -> usize {
    if c.page == disk {
        return c.slide;
    }
    match rebase(&c.page, disk, c.slide, None) {
        Found::Followed(j) => j,
        Found::Kept => c.slide,
        Found::Lost if c.page != current => {
            retried(&c.page, current, disk, c.slide, None).unwrap_or(c.slide)
        }
        Found::Lost => c.slide,
    }
}

/// A new comment on slide `slide` of `picked` (the page the preview
/// showed), kept while `disk` is on disk.
#[must_use]
pub fn placed(picked: &[char], disk: &[char], slide: usize) -> Pinned {
    let on = |page: &[char], slide| Pinned {
        page: page.to_vec(),
        slide,
    };
    if picked == disk {
        return on(disk, slide);
    }
    match rebase(picked, disk, slide, None) {
        Found::Followed(j) => on(disk, j),
        Found::Kept => on(disk, slide),
        Found::Lost => on(picked, slide),
    }
}

/// `page` with slide `from` moved to place `to`.
#[must_use]
pub fn moved(page: &[char], from: usize, to: usize) -> Page {
    let mut out = page.to_vec();
    let s = out.remove(from);
    out.insert(to, s);
    out
}

/// Where each slide of an `n`-slide page went when `from` moved to `to`.
#[must_use]
pub fn move_places(n: usize, from: usize, to: usize) -> Vec<usize> {
    (0..n)
        .map(|i| {
            if i == from {
                to
            } else if from < to && (from + 1..=to).contains(&i) {
                i - 1
            } else if to < from && (to..from).contains(&i) {
                i + 1
            } else {
                i
            }
        })
        .collect()
}

/// A slide name: mostly one of its own, now and then `D` (a divider: two
/// slides of one deck read alike).
pub fn name() -> impl Strategy<Value = char> {
    prop_oneof![9 => prop::char::range('A', 'Z').prop_filter("D is the divider", |c| *c != 'D'), 1 => Just('D')]
}

/// A deck of 1 to `max` slides.
pub fn deck(max: usize) -> impl Strategy<Value = Page> {
    prop::collection::vec(name(), 1..=max)
}

/// A change of a page, by places taken modulo its length.
#[derive(Debug, Clone, Copy)]
pub enum Edit {
    Move { from: usize, to: usize },
    Insert { at: usize, name: char },
    Delete { at: usize },
    Replace { at: usize, name: char },
}

impl Edit {
    /// `page` changed; `None` when it does not change it (a move in place,
    /// the last slide deleted).
    #[must_use]
    pub fn apply(self, page: &[char]) -> Option<Page> {
        let n = page.len();
        let mut out = page.to_vec();
        match self {
            Self::Move { from, to } => {
                let (from, to) = (from % n, to % n);
                return (from != to).then(|| moved(page, from, to));
            }
            Self::Insert { at, name } => out.insert(at % (n + 1), name),
            Self::Delete { at } if n > 1 => {
                out.remove(at % n);
            }
            Self::Delete { .. } => return None,
            Self::Replace { at, name } => out[at % n] = name,
        }
        (out != page).then_some(out)
    }
}

/// Any [`Edit`].
pub fn edit() -> impl Strategy<Value = Edit> {
    prop_oneof![
        (0..16_usize, 0..16_usize).prop_map(|(from, to)| Edit::Move { from, to }),
        (0..16_usize, name()).prop_map(|(at, name)| Edit::Insert { at, name }),
        (0..16_usize).prop_map(|at| Edit::Delete { at }),
        (0..16_usize, name()).prop_map(|(at, name)| Edit::Replace { at, name }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slide_is_followed_by_its_name_or_by_the_places_a_move_knows() {
        let base = ['A', 'D', 'D', 'B'];
        let now = moved(&base, 3, 0);
        assert_eq!(now, ['B', 'A', 'D', 'D']);
        assert_eq!(rebase(&base, &now, 3, None), Found::Followed(0));
        assert_eq!(rebase(&base, &now, 1, None), Found::Kept);
        let k = move_places(4, 3, 0);
        assert_eq!(rebase(&base, &now, 1, Some(&k)), Found::Followed(2));
        assert_eq!(rebase(&base, &['A', 'B'], 1, None), Found::Lost);
    }

    #[test]
    fn a_comment_lost_from_its_page_is_kept_where_it_shows() {
        // On C of ABC; reordered outside to CABE; C dropped by a write of
        // four slides: kept at place 0, where it showed.
        let c = Pinned {
            page: vec!['A', 'B', 'C'],
            slide: 2,
        };
        let before = ['C', 'A', 'B', 'E'];
        let now = ['F', 'A', 'B', 'E'];
        assert_eq!(after_write(&c, &before, &now, None).slide, 0);
        assert_eq!(shown_on(&c, &now, &before), 0);
    }
}
