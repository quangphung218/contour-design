//! Which element of the shown page is meant, in edit mode.
//!
//! The selector the bridge gives an element changes while the page is open:
//! a script that draws the element again gives it another (#704). So the
//! bridge sends a key with it, the same for as long as it is that element,
//! and [`ElementName`]s are equal by their keys alone. The selector is what
//! the daemon and the bridge find the element by: it goes out, and nothing
//! here compares it. What the app keeps for an element (a draft, a style
//! tried, a text not written) holds a name, never a selector.

use od_contracts::{ElementPlace, FollowedPlace, HeldPlace, SourceEdit};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// The bridge's key of an element (`editKey`). Opaque.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ElementKey(String);

/// An element of the page as edit mode names it. On the wire: `selector`
/// and `element`, its key.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(from = "Sent")]
pub struct ElementName {
    #[serde(rename = "element")]
    key: ElementKey,
    selector: String,
}

/// An [`ElementName`] as it comes: a selector alone is its own key.
#[derive(Deserialize)]
struct Sent {
    selector: String,
    #[serde(default)]
    element: Option<ElementKey>,
}

impl From<Sent> for ElementName {
    fn from(s: Sent) -> Self {
        Self::keyed(&s.selector, s.element)
    }
}

impl PartialEq for ElementName {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for ElementName {}

impl PartialOrd for ElementName {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ElementName {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key.cmp(&other.key)
    }
}

impl ElementName {
    /// The element at `selector` in the source, which no script has touched:
    /// Find's.
    #[must_use]
    pub fn of_source(selector: &str) -> Self {
        Self::keyed(selector, None)
    }

    /// The element the bridge found at `selector`, by the key it sent; with
    /// none, the selector is the key.
    #[must_use]
    pub fn keyed(selector: &str, key: Option<ElementKey>) -> Self {
        Self {
            key: key.unwrap_or_else(|| ElementKey(selector.to_owned())),
            selector: selector.to_owned(),
        }
    }

    /// The selector to send to the daemon or the bridge. Only for that: ask
    /// `==` whether two are the same element.
    #[must_use]
    pub fn to_send(&self) -> String {
        self.selector.clone()
    }

    /// The selector for the user to read, without the mark that says a
    /// script made the element.
    #[must_use]
    pub fn shown(&self) -> &str {
        self.selector
            .split(":not([data-od-")
            .next()
            .unwrap_or_default()
    }

    /// The same element is found by another selector now.
    #[must_use]
    pub fn renamed(&self, now: &Self) -> bool {
        self == now && self.selector != now.selector
    }

    /// Whether it is named by its own `data-od-id`, which a script that
    /// rewrites the text does not move.
    #[must_use]
    pub fn anchored(&self) -> bool {
        self.selector
            .rsplit(" > ")
            .next()
            .is_some_and(|last| last.starts_with("[data-od-id="))
    }

    /// Whether `inner` is in it, as far as their keys say.
    #[must_use]
    pub fn holds(&self, inner: &Self) -> bool {
        inner
            .key
            .0
            .strip_prefix(&self.key.0)
            .is_some_and(|rest| rest.starts_with(" > "))
    }
}

/// An edit of the source and the element it is of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementEdit {
    pub el: ElementName,
    /// Its `selector` is `el`'s from [`Self::new`] on.
    pub edit: SourceEdit,
}

impl ElementEdit {
    #[must_use]
    pub fn new(el: ElementName, edit: SourceEdit) -> Self {
        let selector = el.to_send();
        Self {
            el,
            edit: SourceEdit { selector, ..edit },
        }
    }

    /// The edits as the daemon takes them.
    #[must_use]
    pub fn to_send(edits: &[Self]) -> Vec<SourceEdit> {
        edits.iter().map(|e| e.edit.clone()).collect()
    }
}

/// An element that a write or a restore left at `now`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub el: ElementName,
    pub was: ElementPlace,
    pub now: ElementPlace,
}

/// The elements that changes not written are kept for, with their places:
/// sent with a write, which answers where it leaves them.
#[derive(Debug, Clone, Default)]
pub struct Held(Vec<(ElementName, ElementPlace)>);

impl Held {
    /// Those of `list` whose place is known, each place once.
    #[must_use]
    pub fn of(list: Vec<(ElementName, Option<ElementPlace>)>) -> Self {
        let mut out = Vec::new();
        for (el, place) in list {
            let Some(place) = place else { continue };
            if !out.contains(&(el.clone(), place)) {
                out.push((el, place));
            }
        }
        Self(out)
    }

    #[must_use]
    pub fn to_send(&self) -> Vec<HeldPlace> {
        let places = self.0.iter().map(|(el, place)| HeldPlace {
            selector: el.to_send(),
            place: *place,
        });
        places.collect()
    }

    /// The daemon's answer, which names each element as it was sent: a
    /// script may have renamed one since.
    #[must_use]
    pub fn moved(&self, followed: &[FollowedPlace]) -> Vec<Moved> {
        let found = followed.iter().filter_map(|f| {
            let sent = self
                .0
                .iter()
                .find(|(el, place)| el.selector == f.selector && *place == f.was)?;
            Some(Moved {
                el: sent.0.clone(),
                was: f.was,
                now: f.now,
            })
        });
        found.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn named(selector: &str, element: &str) -> ElementName {
        serde_json::from_value(json!({ "selector": selector, "element": element })).unwrap()
    }

    /// #704: a script drew the element again: another selector, the same
    /// element. And one selector is of two elements in turn.
    #[test]
    fn two_names_are_of_one_element_by_the_key_alone() {
        let (was, now) = (
            named("[data-od-id=\"b\"]", "[data-od-id=\"b\"]"),
            named(
                "html > p:nth-of-type(1):not([data-od-remade])",
                "[data-od-id=\"b\"]",
            ),
        );
        assert_eq!(was, now);
        assert_eq!(was.cmp(&now), Ordering::Equal);
        assert!(was.renamed(&now) && !was.renamed(&was));
        assert_eq!(now.shown(), "html > p:nth-of-type(1)");
        assert_ne!(named("p", "a"), named("p", "b"));
        assert!(!named("p", "a").renamed(&named("q", "b")));
        assert!(was.anchored() && !now.anchored(), "as the daemon reads it");
        let inner = named("html > i:not([data-od-remade])", "[data-od-id=\"b\"] > i");
        assert!(was.holds(&inner) && now.holds(&inner));
        assert!(!inner.holds(&now) && !was.holds(&now));
    }

    #[test]
    fn a_name_goes_out_as_it_came() {
        let el = named("p:not([data-od-remade])", "p");
        assert_eq!(
            serde_json::to_value(&el).unwrap(),
            json!({ "selector": "p:not([data-od-remade])", "element": "p" })
        );
        let alone: ElementName = serde_json::from_value(json!({ "selector": "h1" })).unwrap();
        assert_eq!(alone, ElementName::of_source("h1"));
    }

    /// The answer names an element as it was sent; what is kept for it is
    /// found by its key, whatever it is called by then.
    #[test]
    fn an_answer_moves_the_element_it_was_sent_for() {
        let at = |own| ElementPlace {
            own,
            ..ElementPlace::default()
        };
        let sent = named("[data-od-id=\"b\"]", "[data-od-id=\"b\"]");
        let held = Held::of(vec![
            (sent.clone(), Some(at(1))),
            (named("p:not([data-od-remade])", "p"), None),
            (sent, Some(at(1))),
        ]);
        assert_eq!(held.to_send().len(), 1, "each once, with a place known");
        let answer = |selector: &str, was| FollowedPlace {
            selector: selector.into(),
            was: at(was),
            now: at(9),
        };
        let moved = held.moved(&[
            answer("[data-od-id=\"b\"]", 1),
            answer("[data-od-id=\"b\"]", 2),
            answer("p", 1),
        ]);
        assert_eq!(moved.len(), 1, "{moved:?}");
        let now = named("html > p:not([data-od-remade])", "[data-od-id=\"b\"]");
        assert_eq!((&moved[0].el, moved[0].now), (&now, at(9)));
    }
}
