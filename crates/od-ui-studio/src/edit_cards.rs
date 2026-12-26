//! "This card / All 3" (#696): equal cards that stand next to each other
//! change together. Which ones are equal says the page (`Inspected::cards`),
//! which of them can be written says the source: only those count, and each
//! goes with a place of its own, as the element picked does.

use super::api;
use super::bridge;
use super::focus::{group_keys, roving};
use super::manual_edit::not_in_source;
use super::preview_tools::place_request;
use super::studio::StudioCtx;
use crate::element_name::{ElementName, Moved};
use crate::i18n::{T, t, tf};
use crate::manual_model as mm;
use crate::preview_bridge::{self as pb, Inspected};
use leptos::prelude::*;
use od_contracts::{ElementPlace, SourceElementResponse};

/// A card beside the one picked, as the source has it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Known {
    pub el: ElementName,
    pub place: ElementPlace,
    /// A script of the page changes its text (#705).
    pub scripted: bool,
}

/// The cards of the element picked, kept in `Manual`.
#[derive(Clone, Copy)]
pub struct Cards {
    /// "All" is chosen: a change goes to each of them.
    all: RwSignal<bool>,
    known: RwSignal<Vec<Known>>,
    /// The source that was asked, and for which cards.
    asked: StoredValue<(String, Vec<ElementName>)>,
    /// Number of the latest read; older answers are dropped.
    seq: StoredValue<u32>,
    /// The number of the last change made on several at once.
    presses: StoredValue<u32>,
}

impl Cards {
    pub fn new() -> Self {
        Self {
            all: RwSignal::new(false),
            known: RwSignal::new(Vec::new()),
            asked: StoredValue::default(),
            seq: StoredValue::new(0),
            presses: StoredValue::new(0),
        }
    }

    /// Another element is picked, or none: its cards are not these.
    pub(super) fn forget(self) {
        self.seq.update_value(|n| *n = n.wrapping_add(1));
        self.asked.set_value(Default::default());
        if self.all.get_untracked() {
            self.all.set(false);
        }
        if self.known.with_untracked(|k| !k.is_empty()) {
            self.known.set(Vec::new());
        }
    }

    /// Where the source has the card `el`.
    pub(super) fn known(self, el: &ElementName) -> Option<Known> {
        self.known
            .with_untracked(|k| k.iter().find(|k| k.el == *el).cloned())
    }

    pub(super) fn held(self) -> Vec<(ElementName, Option<ElementPlace>)> {
        self.known
            .with_untracked(|k| k.iter().map(|k| (k.el.clone(), Some(k.place))).collect())
    }

    /// The app wrote the file: the cards are where `moves` says.
    pub(super) fn follow(self, moves: &[Moved]) {
        let mut now = self.known.get_untracked();
        now.retain_mut(|k| {
            let mut place = Some(k.place);
            mm::follow_place(moves, &mut k.el, &mut place);
            place.map(|place| k.place = place).is_some()
        });
        self.set_known(now);
    }

    fn set_known(self, now: Vec<Known>) {
        if self.known.with_untracked(|was| *was != now) {
            self.known.set(now);
        }
    }

    /// The number of a change that goes to several cards.
    pub(super) fn press(self) -> u32 {
        self.presses.update_value(|n| *n = n.wrapping_add(1).max(1));
        self.presses.get_value()
    }
}

impl StudioCtx {
    /// The cards beside `el`, the element picked, that can change with it, as
    /// the page names them now. Tracks what it reads.
    fn cards_beside(self, el: &ElementName) -> Vec<ElementName> {
        let known = self.tools.manual.cards.known.get();
        self.tools.inspected.with(|i| {
            let Some(i) = i.as_ref().filter(|i| i.el == *el && !i.missing) else {
                return Vec::new();
            };
            let beside = i.cards.iter().map(|c| &c.el).filter(|c| **c != i.el);
            beside
                .filter(|c| known.iter().any(|k| k.el == **c))
                .cloned()
                .collect()
        })
    }

    /// What a change of `el`, the element picked, goes to: `el` first, then
    /// the other cards while "All" is chosen. Tracks what it reads.
    pub(super) fn targets(self, el: &ElementName) -> Vec<ElementName> {
        let mut out = vec![el.clone()];
        if self.tools.manual.cards.all.get() {
            out.extend(self.cards_beside(el));
        }
        out
    }

    /// Asks the source where the cards beside `shown`, the element picked, are:
    /// once for each source that the page shows.
    pub(super) fn read_cards(self, file: String, shown: &Inspected) {
        let cards = self.tools.manual.cards;
        let beside: Vec<_> = shown
            .cards
            .iter()
            .filter(|c| c.el != shown.el)
            .map(|c| (c.el.clone(), c.tag.clone(), c.text.clone()))
            .collect();
        let names: Vec<ElementName> = beside.iter().map(|c| c.0.clone()).collect();
        let ask = (self.tools.page_tag(), names);
        if cards.asked.with_value(|was| *was == ask) || (ask.1.is_empty() && ask.0.is_empty()) {
            return;
        }
        let page = ask.0.clone();
        cards.asked.set_value(ask);
        cards.seq.update_value(|n| *n = n.wrapping_add(1));
        let seq = cards.seq.get_value();
        let path = format!("{}/source-element", self.base());
        self.tasks.spawn(async move {
            let mut found = Vec::new();
            for (el, tag, text) in beside {
                let Some(text) = self.tools.source_print(&file, &el, &text) else {
                    return;
                };
                let req = place_request(&page, &file, &el, &tag, &text);
                let read = api::post::<_, SourceElementResponse>(&path, &req).await;
                if cards.seq.try_get_value() != Some(seq) {
                    return;
                }
                match read {
                    Ok(SourceElementResponse {
                        place: Some(place),
                        text_by_script: scripted,
                        ..
                    }) => found.push(Known {
                        el,
                        place,
                        scripted,
                    }),
                    Err(e) if not_in_source(&e) => {}
                    // Not told: what was known of it stays.
                    _ => found.extend(cards.known(&el)),
                }
            }
            if self.tools.shown_page().as_ref() == Some(&page) {
                cards.set_known(found);
            } else {
                // Written meanwhile: what was read is of the source before.
                cards.asked.set_value(Default::default());
                if let Some(shown) = self.tools.inspected.get_untracked()
                    && self.tools.manual.in_fields(true, &shown.el)
                {
                    self.read_cards(file, &shown);
                }
            }
        });
    }

    /// Tells the page which cards change with the one picked.
    pub(super) fn mark_cards(self) {
        let picked = self.tools.manual.selected.get_untracked();
        let others = picked.map(|el| untrack(|| self.targets(&el)).split_off(1));
        bridge::post_main(&pb::mark_cards(&others.unwrap_or_default()));
    }
}

/// The page outlines the cards that change together.
pub(super) fn show_cards(ctx: StudioCtx) {
    let others = Memo::new(move |_| {
        let picked = ctx.tools.manual.selected.get();
        picked.map_or_else(Vec::new, |el| ctx.targets(&el).split_off(1))
    });
    Effect::new(move |before: Option<bool>| {
        let some = others.with(|o| !o.is_empty());
        if some || before == Some(true) {
            ctx.mark_cards();
        }
        some
    });
}

/// "This card / All 3" of `el`, the card picked: nothing where no other card
/// beside it can be written.
pub(super) fn cards_switch(ctx: StudioCtx, el: ElementName) -> impl IntoView {
    let m = ctx.tools.manual;
    let all = m.cards.all;
    let count = {
        let el = el.clone();
        Memo::new(move |_| ctx.cards_beside(&el).len() + 1)
    };
    let choose = move |to: bool| {
        if all.get_untracked() == to {
            return;
        }
        m.preview.end();
        if !to {
            // The page keeps its own value of these: no change, and nothing
            // would say so.
            ctx.drop_unfollowed(Some(&el));
        }
        all.set(to);
    };
    let choose = StoredValue::new_local(choose);
    // `tiny`: the number alone, for the smallest strip; a screen reader still
    // reads the words.
    let one = move |to: bool, testid: &'static str, wide: String, narrow: String, tiny: String| {
        let on = move || all.get() == to;
        let title = wide.clone();
        view! {
            <button class="seg" role="radio" title=title data-testid=testid aria-checked=move || on().to_string() tabindex=move || roving(on())
                class:active=on on:click=move |_| choose.with_value(|c| c(to))>
                <span class="strip-wide">{wide}</span><span class="strip-narrow">{narrow}</span><span class="strip-tiny" aria-hidden="true">{tiny}</span>
            </button>
        }
    };
    let shown = Memo::new(move |_| Some(count.get()).filter(|n| *n > 1));
    move || {
        shown.get().map(|n| {
            let n = n.to_string();
            view! {
                <div class="segmented small strip-cards" role="radiogroup" aria-label=t(T::ElCard) data-testid="manual-cards" data-count=n.clone()
                    on:keydown=move |ev| group_keys(&ev, true)>
                    {one(false, "manual-cards-one", t(T::EditThisCard).to_owned(), t(T::EditOneCard).to_owned(), "1".to_owned())}
                    {one(true, "manual-cards-all", tf(T::EditAllCards, &[&n]), tf(T::EditAllShort, &[&n]), n.clone())}
                </div>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(own: u64) -> ElementPlace {
        ElementPlace {
            own,
            before: own + 100,
            after: own + 200,
            twin: false,
        }
    }

    fn known(selector: &str, own: u64) -> Known {
        Known {
            el: ElementName::of_source(selector),
            place: place(own),
            scripted: false,
        }
    }

    /// The app's own write: each card goes on with its place of now, and one
    /// that no answer names keeps the one it had (its write is refused then).
    #[test]
    fn the_cards_go_where_a_write_of_the_app_left_them() {
        let owner = Owner::new();
        owner.set();
        let cards = Cards::new();
        cards.set_known(vec![known("a", 1), known("b", 2)]);
        cards.follow(&[Moved {
            el: ElementName::of_source("a"),
            was: place(1),
            now: place(7),
            to: None,
        }]);
        let held = cards.held();
        assert_eq!(held[0].1, Some(place(7)));
        assert_eq!(held[1].1, Some(place(2)));
        // Another element is picked.
        cards.all.set(true);
        cards.forget();
        assert!(cards.held().is_empty() && !cards.all.get_untracked());
    }

    #[test]
    fn each_press_has_a_number_of_its_own() {
        let owner = Owner::new();
        owner.set();
        let cards = Cards::new();
        let (a, b) = (cards.press(), cards.press());
        assert!(a != b && a != 0 && b != 0);
    }
}
