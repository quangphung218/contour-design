//! Shared pieces of the management screens: run status of a project
//! (`GET /api/project-status`), the type tag, sorting and filters of the
//! project lists, and small `localStorage` helpers.

use super::api;
use super::icons::Glyph;
use crate::i18n::{T, t};
use od_contracts::text_fold::fold;
use od_contracts::{Project, ProjectKind};
use serde::Deserialize;
use std::collections::BTreeMap;

/// A project's run state, as the original's `project.status.value`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RunState {
    NotStarted,
    Running,
    AwaitingInput,
    Incomplete,
    Succeeded,
    Failed,
    Canceled,
}

impl RunState {
    /// Board column order.
    pub const ALL: [Self; 7] = [
        Self::NotStarted,
        Self::Running,
        Self::AwaitingInput,
        Self::Incomplete,
        Self::Succeeded,
        Self::Failed,
        Self::Canceled,
    ];

    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s {
            "running" | "queued" => Self::Running,
            "awaiting_input" => Self::AwaitingInput,
            "incomplete" => Self::Incomplete,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "canceled" => Self::Canceled,
            _ => Self::NotStarted,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotStarted => "not_started",
            Self::Running => "running",
            Self::AwaitingInput => "awaiting_input",
            Self::Incomplete => "incomplete",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        t(match self {
            Self::NotStarted => T::StatusNotStarted,
            Self::Running => T::StatusRunning,
            Self::AwaitingInput => T::StatusAwaitingInput,
            Self::Incomplete => T::StatusIncomplete,
            Self::Succeeded => T::StatusSucceeded,
            Self::Failed => T::StatusFailed,
            Self::Canceled => T::StatusCanceled,
        })
    }

    /// Badge variant: state colours only for real states.
    #[must_use]
    pub fn badge_class(self) -> &'static str {
        match self {
            Self::Running => "badge accent",
            Self::AwaitingInput => "badge warning",
            Self::Succeeded => "badge success",
            Self::Failed => "badge danger",
            // A run that ended with plan items open is not a problem to flag.
            Self::NotStarted | Self::Incomplete | Self::Canceled => "badge outline",
        }
    }
}

/// How long a finished run's "Completed" stays on its card.
pub const COMPLETED_SHOWN_MS: i64 = 60 * 60 * 1000;

/// What a project card shows of a run state, at `now` (ms): only what asks
/// for a look. A run on, a question, a failure always; "Completed" for an
/// hour after the run ended (`at`); never "Not started", "Incomplete" or
/// "Canceled", which say nothing to act on (the board keeps every state).
#[must_use]
pub fn card_badge(state: RunState, at: Option<i64>, now: i64) -> Option<RunState> {
    match state {
        RunState::Running | RunState::AwaitingInput | RunState::Failed => Some(state),
        RunState::Succeeded if at.is_some_and(|t| now - t < COMPLETED_SHOWN_MS) => Some(state),
        _ => None,
    }
}

/// A project's run state and when it last changed (ms), if it ever ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub state: RunState,
    pub at: Option<i64>,
}

impl Status {
    /// What its card shows now.
    #[must_use]
    pub fn on_card(self) -> Option<RunState> {
        card_badge(self.state, self.at, js_sys::Date::now() as i64)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusEntry {
    value: String,
    #[serde(default)]
    updated_at: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct StatusResponse {
    statuses: BTreeMap<String, StatusEntry>,
}

/// Every project's state; empty when the daemon does not answer.
pub async fn fetch_statuses() -> BTreeMap<String, Status> {
    api::get::<StatusResponse>("/api/project-status")
        .await
        .map(|r| {
            r.statuses
                .into_iter()
                .map(|(id, s)| {
                    let status = Status {
                        state: RunState::parse(&s.value),
                        at: s.updated_at,
                    };
                    (id, status)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The type tag of a card, first match wins (the original's order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    WebClone,
    Slide,
    Motion,
    Media,
    Prototype,
    Other,
}

impl Tag {
    pub const ALL: [Self; 6] = [
        Self::Prototype,
        Self::Slide,
        Self::Motion,
        Self::WebClone,
        Self::Media,
        Self::Other,
    ];

    #[must_use]
    pub fn of(project: &Project) -> Self {
        let meta = project.metadata.as_ref();
        let intent = meta.and_then(|m| m.intent.as_deref());
        if intent == Some("web-clone") {
            return Self::WebClone;
        }
        // The Motion chip's films, not any media (UI-013).
        if intent == Some("motion-design") {
            return Self::Motion;
        }
        match meta.and_then(|m| m.kind) {
            Some(ProjectKind::Deck) => Self::Slide,
            Some(ProjectKind::Image | ProjectKind::Video | ProjectKind::Audio) => Self::Media,
            Some(ProjectKind::Other) => Self::Other,
            _ => Self::Prototype,
        }
    }

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::WebClone => "web-clone",
            Self::Slide => "slide",
            Self::Motion => "motion",
            Self::Media => "media",
            Self::Prototype => "prototype",
            Self::Other => "other",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == s)
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        t(match self {
            Self::WebClone => T::TagWebClone,
            Self::Slide => T::TagSlide,
            Self::Motion => T::ChipMotion,
            Self::Media => T::TagMedia,
            Self::Prototype => T::TagPrototype,
            Self::Other => T::TagOther,
        })
    }

    #[must_use]
    pub fn glyph(self) -> Glyph {
        match self {
            Self::WebClone => Glyph::Globe,
            Self::Slide => Glyph::Deck,
            Self::Motion => Glyph::Film,
            Self::Media => Glyph::FileImage,
            Self::Prototype | Self::Other => Glyph::Prototype,
        }
    }
}

/// Project list order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Newest,
    Oldest,
    Name,
}

impl Sort {
    pub const ALL: [Self; 3] = [Self::Newest, Self::Oldest, Self::Name];

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Newest => "updated-desc",
            Self::Oldest => "updated-asc",
            Self::Name => "name-asc",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.id() == s)
            .unwrap_or(Self::Newest)
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        t(match self {
            Self::Newest => T::SortNewest,
            Self::Oldest => T::SortOldest,
            Self::Name => T::SortName,
        })
    }

    pub fn apply(self, list: &mut [Project]) {
        match self {
            Self::Newest => list.sort_by_key(|a| std::cmp::Reverse(a.updated_at)),
            Self::Oldest => list.sort_by_key(|a| a.updated_at),
            Self::Name => list.sort_by_key(|p| p.name.to_lowercase()),
        }
    }
}

/// `list` narrowed to `tag` (all with `None`) and to names containing
/// `query` (case and diacritics aside: "ngan hang" finds "Ngân hàng",
/// #448), then sorted.
#[must_use]
pub fn filtered(list: &[Project], tag: Option<Tag>, query: &str, sort: Sort) -> Vec<Project> {
    let q = fold(query.trim());
    let mut out: Vec<Project> = list
        .iter()
        .filter(|p| tag.is_none_or(|t| Tag::of(p) == t))
        .filter(|p| q.is_empty() || fold(&p.name).contains(&q))
        .cloned()
        .collect();
    sort.apply(&mut out);
    out
}

pub fn stored(key: &str) -> Option<String> {
    web_sys::window()?
        .local_storage()
        .ok()??
        .get_item(key)
        .ok()?
}

pub fn store(key: &str, value: &str) {
    if let Some(Ok(Some(s))) = web_sys::window().map(|w| w.local_storage()) {
        let _ = s.set_item(key, value);
    }
}

/// Local date and time of epoch milliseconds, in the UI language.
#[must_use]
pub fn local_time(ms: i64) -> String {
    #[allow(clippy::cast_precision_loss)] // epoch ms fit f64 exactly
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms as f64));
    date.to_locale_string(
        crate::i18n::locale().tag(),
        &wasm_bindgen::JsValue::UNDEFINED,
    )
    .into()
}

#[cfg(test)]
mod tests {

    /// A run stopped by quitting reads "Stopped" in the chat; its Home
    /// card says the same, not "Canceled" (QA-122).
    #[test]
    fn a_canceled_run_reads_stopped_like_its_turn() {
        assert_eq!(
            crate::i18n::t(crate::i18n::T::StatusCanceled),
            crate::i18n::t(crate::i18n::T::Stopped)
        );
    }

    use super::*;
    use serde_json::json;

    fn project(name: &str, updated: i64, meta: serde_json::Value) -> Project {
        serde_json::from_value(json!({
            "id": name, "name": name, "skillId": null, "designSystemId": null,
            "metadata": meta, "createdAt": 1, "updatedAt": updated
        }))
        .unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn tags_follow_the_original_precedence() {
        assert_eq!(
            Tag::of(&project("a", 1, json!({"kind": "deck"}))),
            Tag::Slide
        );
        // A project made as a live artifact before they were removed
        // (decision #15) is tagged by its kind, like any other.
        assert_eq!(
            Tag::of(&project(
                "a",
                1,
                json!({"kind": "deck", "intent": "live-artifact"})
            )),
            Tag::Slide
        );
        assert_eq!(
            Tag::of(&project(
                "a",
                1,
                json!({"kind": "prototype", "intent": "live-artifact"})
            )),
            Tag::Prototype
        );
        assert_eq!(Tag::parse("live-artifact"), None);
        assert_eq!(
            Tag::of(&project("a", 1, json!({"kind": "video"}))),
            Tag::Media
        );
        // A Motion film is labelled Motion, not Media (UI-013).
        assert_eq!(
            Tag::of(&project(
                "a",
                1,
                json!({"kind": "video", "intent": "motion-design"})
            )),
            Tag::Motion
        );
        assert_eq!(Tag::Motion.id(), "motion");
        assert_eq!(Tag::parse("motion"), Some(Tag::Motion));
        assert_eq!(
            Tag::of(&project("a", 1, json!({"intent": "web-clone"}))),
            Tag::WebClone
        );
        assert_eq!(Tag::of(&project("a", 1, json!(null))), Tag::Prototype);
    }

    #[test]
    fn the_name_filter_sets_accents_and_case_aside() {
        let list = vec![
            project("Thiết kế trang chủ ngân hàng", 2, json!({})),
            project("Tea shop", 1, json!({})),
        ];
        for q in ["ngan hang", "NGÂN HÀNG", "Ngân", "thiet ke"] {
            let hits = filtered(&list, None, q, Sort::Newest);
            assert_eq!(hits.len(), 1, "{q}");
            assert_eq!(hits[0].updated_at, 2, "{q}");
        }
        assert!(filtered(&list, None, "ngan hanh", Sort::Newest).is_empty());
    }

    #[test]
    fn filter_and_sort() {
        let list = vec![
            project("Tea shop", 3, json!({"kind": "prototype"})),
            project("pitch", 1, json!({"kind": "deck"})),
            project("Bakery", 2, json!({"kind": "prototype"})),
        ];
        let names = |v: Vec<Project>| v.into_iter().map(|p| p.name).collect::<Vec<_>>();
        assert_eq!(
            names(filtered(&list, None, "", Sort::Newest)),
            ["Tea shop", "Bakery", "pitch"]
        );
        assert_eq!(
            names(filtered(&list, None, "", Sort::Oldest)),
            ["pitch", "Bakery", "Tea shop"]
        );
        assert_eq!(
            names(filtered(&list, None, "", Sort::Name)),
            ["Bakery", "pitch", "Tea shop"]
        );
        assert_eq!(
            names(filtered(&list, Some(Tag::Slide), "", Sort::Name)),
            ["pitch"]
        );
        assert_eq!(
            names(filtered(&list, None, "TEA", Sort::Name)),
            ["Tea shop"]
        );
        assert_eq!(RunState::parse("queued"), RunState::Running);
        assert_eq!(RunState::parse("?"), RunState::NotStarted);
    }

    #[test]
    fn a_card_shows_a_state_only_when_it_asks_for_a_look() {
        let now = 10 * COMPLETED_SHOWN_MS;
        let just = Some(now - 60_000);
        let long_ago = Some(now - COMPLETED_SHOWN_MS);
        for s in [RunState::Running, RunState::AwaitingInput, RunState::Failed] {
            assert_eq!(card_badge(s, long_ago, now), Some(s), "{s:?}");
            assert_eq!(card_badge(s, None, now), Some(s), "{s:?}");
        }
        assert_eq!(
            card_badge(RunState::Succeeded, just, now),
            Some(RunState::Succeeded)
        );
        assert_eq!(card_badge(RunState::Succeeded, long_ago, now), None);
        assert_eq!(card_badge(RunState::Succeeded, None, now), None);
        for s in [
            RunState::NotStarted,
            RunState::Incomplete,
            RunState::Canceled,
        ] {
            assert_eq!(card_badge(s, just, now), None, "{s:?}");
        }
    }
}
