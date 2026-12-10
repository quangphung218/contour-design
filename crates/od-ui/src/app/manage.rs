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

/// Every project's state; `None` when the daemon does not answer, so the
/// caller keeps the states it has: one failed read does not turn every card
/// into "Not started".
pub async fn fetch_statuses() -> Option<BTreeMap<String, Status>> {
    api::get::<StatusResponse>("/api/project-status")
        .await
        .ok()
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
}

/// What a project's status chip says (#568): one of five words for the
/// user, from the seven run states. A plan left open asks for the user as
/// a question does; a run the user stopped says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardState {
    Done,
    Running,
    NeedsYou,
    Failed,
    Stopped,
    NotStarted,
}

impl CardState {
    #[must_use]
    pub fn of(state: RunState) -> Self {
        match state {
            RunState::Succeeded => Self::Done,
            RunState::Running => Self::Running,
            RunState::AwaitingInput | RunState::Incomplete => Self::NeedsYou,
            RunState::Failed => Self::Failed,
            RunState::Canceled => Self::Stopped,
            RunState::NotStarted => Self::NotStarted,
        }
    }

    /// The state of project `id` in `states`; a project with no entry
    /// never ran.
    #[must_use]
    pub fn in_map(states: &BTreeMap<String, Status>, id: &str) -> Self {
        states
            .get(id)
            .map_or(Self::NotStarted, |s| Self::of(s.state))
    }

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Running => "running",
            Self::NeedsYou => "needs-you",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::NotStarted => "not-started",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        t(match self {
            Self::Done => T::CardDone,
            Self::Running => T::StatusRunning,
            Self::NeedsYou => T::CardNeedsYou,
            Self::Failed => T::StatusFailed,
            Self::Stopped => T::StatusCanceled,
            Self::NotStarted => T::StatusNotStarted,
        })
    }

    /// The badge's colour: a neutral fill for the states that ask nothing.
    #[must_use]
    pub fn badge_class(self) -> &'static str {
        match self {
            Self::Done => "badge success",
            Self::Running => "badge accent",
            Self::NeedsYou => "badge warning",
            Self::Failed => "badge danger",
            Self::Stopped | Self::NotStarted => "badge",
        }
    }

    #[must_use]
    pub fn glyph(self) -> Glyph {
        match self {
            Self::Done => Glyph::CheckCircle,
            Self::Running => Glyph::Loader,
            Self::NeedsYou => Glyph::Info,
            Self::Failed => Glyph::Failed,
            Self::Stopped => Glyph::Stop,
            Self::NotStarted => Glyph::Schedule,
        }
    }

    /// The line under the brief on the cover of a project with no page yet.
    #[must_use]
    pub fn cover_line(self) -> &'static str {
        t(match self {
            Self::Done => T::CoverDone,
            Self::Running => T::CoverRunning,
            Self::NeedsYou => T::CoverNeedsYou,
            Self::Failed => T::CoverFailed,
            Self::Stopped => T::CoverStopped,
            Self::NotStarted => T::CoverNotStarted,
        })
    }
}

/// A chip of the Projects filter row (#568): every project, a state, or a
/// type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    State(CardState),
    Tag(Tag),
}

impl Filter {
    /// The chips in their order. The first six are always shown, with a
    /// count of 0 too; the other types only when a project has one.
    pub const CHIPS: [Self; 10] = [
        Self::All,
        Self::State(CardState::Running),
        Self::State(CardState::NeedsYou),
        Self::State(CardState::NotStarted),
        Self::Tag(Tag::Prototype),
        Self::Tag(Tag::Slide),
        Self::Tag(Tag::Motion),
        Self::Tag(Tag::WebClone),
        Self::Tag(Tag::Media),
        Self::Tag(Tag::Other),
    ];
    /// How many of [`Self::CHIPS`] show with no project in them.
    pub const ALWAYS: usize = 6;

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::State(s) => s.id(),
            Self::Tag(tg) => tg.id(),
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::All => t(T::FilterAll),
            Self::State(s) => s.label(),
            Self::Tag(Tag::Prototype) => t(T::FilterPrototypes),
            Self::Tag(Tag::Slide) => t(T::FilterDecks),
            Self::Tag(tg) => tg.label(),
        }
    }

    /// Whether it reads the run states.
    #[must_use]
    pub fn by_state(self) -> bool {
        matches!(self, Self::State(_))
    }

    #[must_use]
    pub fn matches(self, project: &Project, states: &BTreeMap<String, Status>) -> bool {
        match self {
            Self::All => true,
            Self::State(s) => CardState::in_map(states, &project.id) == s,
            Self::Tag(tg) => Tag::of(project) == tg,
        }
    }

    /// The count of every chip of [`Self::CHIPS`], in that order: one pass
    /// over `list`.
    #[must_use]
    pub fn counts(list: &[Project], states: &BTreeMap<String, Status>) -> [usize; 10] {
        let mut out = [0; 10];
        for p in list {
            for (i, f) in Self::CHIPS.iter().enumerate() {
                if f.matches(p, states) {
                    out[i] += 1;
                }
            }
        }
        out
    }

    /// What the empty grid of this chip says to do.
    #[must_use]
    pub fn empty_hint(self) -> &'static str {
        t(match self {
            Self::All => T::NoProjectsMatchHint,
            Self::State(CardState::Running) => T::EmptyRunningHint,
            Self::State(CardState::NeedsYou) => T::EmptyNeedsYouHint,
            Self::State(CardState::NotStarted) => T::EmptyNotStartedHint,
            Self::State(_) | Self::Tag(_) => T::EmptyTypeHint,
        })
    }
}

/// `list` with the projects opened last first, in the order of `opened`
/// (`/api/recently-viewed`, latest first); the others after them, in the
/// order they had.
pub fn by_last_opened(list: &mut [Project], opened: &[String]) {
    list.sort_by_key(|p| {
        opened
            .iter()
            .position(|id| id == &p.id)
            .unwrap_or(usize::MAX)
    });
}

/// The words a project's cover shows when it has no page yet: the brief it
/// was made from while that waits to be sent, else its name (made from the
/// brief's first line, `intent::project_name`), else `None`.
#[must_use]
pub fn brief_of(project: &Project) -> Option<String> {
    project
        .pending_prompt
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .or_else(|| Some(project.name.trim()).filter(|n| !n.is_empty()))
        .map(str::to_owned)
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
    /// The projects opened last first ([`by_last_opened`]); the others
    /// newest first.
    LastOpened,
    Oldest,
    Name,
}

impl Sort {
    pub const ALL: [Self; 4] = [Self::Newest, Self::LastOpened, Self::Oldest, Self::Name];

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Newest => "updated-desc",
            Self::LastOpened => "opened-desc",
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
            Self::LastOpened => T::SortLastOpened,
            Self::Oldest => T::SortOldest,
            Self::Name => T::SortName,
        })
    }

    /// Sorts `list`; [`Self::LastOpened`] sorts newest first here, the
    /// caller then applies [`by_last_opened`] with the views it has.
    pub fn apply(self, list: &mut [Project]) {
        match self {
            Self::Newest | Self::LastOpened => {
                list.sort_by_key(|a| std::cmp::Reverse(a.updated_at))
            }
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

    /// Every run state lands on one of the five chips of #568 (Stopped for
    /// a canceled run); "Needs you" takes a question and an open plan.
    #[test]
    fn every_run_state_has_one_card_chip() {
        let cases = [
            ("succeeded", CardState::Done),
            ("running", CardState::Running),
            ("queued", CardState::Running),
            ("awaiting_input", CardState::NeedsYou),
            ("incomplete", CardState::NeedsYou),
            ("failed", CardState::Failed),
            ("canceled", CardState::Stopped),
            ("not_started", CardState::NotStarted),
            ("anything else", CardState::NotStarted),
        ];
        for (value, chip) in cases {
            assert_eq!(CardState::of(RunState::parse(value)), chip, "{value}");
        }
        // A project the daemon lists no state for never ran.
        assert_eq!(
            CardState::in_map(&BTreeMap::new(), "x"),
            CardState::NotStarted
        );
    }

    fn states(pairs: &[(&str, &str)]) -> BTreeMap<String, Status> {
        pairs
            .iter()
            .map(|(id, v)| {
                let status = Status {
                    state: RunState::parse(v),
                    at: None,
                };
                ((*id).to_owned(), status)
            })
            .collect()
    }

    /// The chips count every project, a chip with none counts 0, and each
    /// chip lists exactly the projects it counts.
    #[test]
    fn the_chips_count_what_they_list() {
        let list = vec![
            project("tea", 1, json!({"kind": "prototype"})),
            project("deck", 2, json!({"kind": "deck"})),
            project("plan", 3, json!({"kind": "prototype"})),
            project("new", 4, json!({"kind": "prototype"})),
        ];
        let st = states(&[
            ("tea", "awaiting_input"),
            ("plan", "incomplete"),
            ("deck", "succeeded"),
        ]);
        let counts = Filter::counts(&list, &st);
        let by_id: BTreeMap<_, _> = Filter::CHIPS
            .iter()
            .zip(counts)
            .map(|(f, n)| (f.id(), n))
            .collect();
        assert_eq!(by_id["all"], 4);
        assert_eq!(by_id["running"], 0);
        assert_eq!(by_id["needs-you"], 2);
        assert_eq!(by_id["not-started"], 1);
        assert_eq!(by_id["prototype"], 3);
        assert_eq!(by_id["slide"], 1);
        assert_eq!(by_id["motion"], 0);
        for (f, n) in Filter::CHIPS.iter().zip(counts) {
            let listed = list.iter().filter(|p| f.matches(p, &st)).count();
            assert_eq!(listed, n, "{}", f.id());
        }
        let ids = Filter::CHIPS.map(Filter::id);
        let unique: std::collections::BTreeSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "chip ids are unique");
    }

    #[test]
    fn last_opened_puts_the_opened_projects_first_in_their_order() {
        let mut list = vec![
            project("c", 3, json!({})),
            project("b", 2, json!({})),
            project("a", 1, json!({})),
        ];
        Sort::LastOpened.apply(&mut list);
        by_last_opened(&mut list, &["a".to_owned(), "b".to_owned()]);
        let names: Vec<_> = list.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
        assert_eq!(Sort::parse("opened-desc"), Sort::LastOpened);
    }

    /// The cover's words: the brief while it waits, else the name; blank
    /// ones count as none.
    #[test]
    fn a_cover_shows_the_brief_then_the_name() {
        let mut p = project("Tea shop", 1, json!({}));
        assert_eq!(brief_of(&p).as_deref(), Some("Tea shop"));
        p.pending_prompt = Some("  A landing page for a tea shop  ".to_owned());
        assert_eq!(
            brief_of(&p).as_deref(),
            Some("A landing page for a tea shop")
        );
        p.pending_prompt = Some("   ".to_owned());
        assert_eq!(brief_of(&p).as_deref(), Some("Tea shop"));
        p.name = " ".to_owned();
        assert_eq!(brief_of(&p), None);
    }
}
