//! Compare a turn (#599): the page before (A) and after (B) one agent
//! turn, side by side, and keep one. Read from the turn's checkpoint
//! (`GET /api/runs/{id}/checkpoint/file`), so opening it writes nothing.
//! Each frame loads its page from `frameUrl` (#602), with the files the
//! page loads as that side has them. Tabs, frames, overlay, linked
//! scrolling and the Source tab (`…/checkpoint/diff`) are Version
//! compare's (`compare_frames`).
//!
//! Keeping the side the project stands on writes nothing either; keeping
//! the other one is the turn's own Undo (A) or Redo (B), with every rule
//! of #525: a file changed since is never written over, and is named
//! before the write.
//!
//! A and B can be any two points of the project's turns (#602), picked
//! above the frames from `…/checkpoint/points`. Then the files come from
//! `…/checkpoint/compare`, each side reads `…/checkpoint/file?point=` and
//! the Source tab `…/checkpoint/diff?from=&to=`. Keep of a side of any
//! other pair puts the project at that point as a new turn
//! (`POST …/keep?point=`), after its plan (`GET …/checkpoint/keep?point=`)
//! names the files it would leave, with why.

use super::api;
use super::compare_frames::{
    CompareFrame, Fit, LineDiff, Linked, ModeBar, Modes, SlideNav, SourceDiff, View,
};
use super::icons::Glyph;
use super::lib_ui::Modal;
use super::studio::StudioCtx;
use super::tasks::{Tasks, live};
use super::undo_turn::{Way, reason_text, refusal};
use crate::i18n::{T, t};
use leptos::prelude::*;
use od_contracts::{
    ChangeKind, CheckpointChange, CheckpointState, ErrorCode, KeepAnswer, KeepPointPlan,
    PointUnavailable, PointsCompare, SideStatus, SkippedFile, TurnCheckpoint, TurnDiffResponse,
    TurnPointInfo, TurnPoints, TurnSide, TurnSideFile, point_id,
};
use std::collections::HashMap;

/// The first `n` words of a prompt, `…` after when it has more.
#[must_use]
pub fn first_words(text: &str, n: usize) -> String {
    let mut words = text.split_whitespace();
    let head: Vec<&str> = words.by_ref().take(n).collect();
    let mut out = head.join(" ");
    if words.next().is_some() {
        out.push('…');
    }
    out
}

/// One item of the chat, as [`chat_turns`] reads it.
pub enum Said<'a> {
    User(&'a str),
    Turn(Option<&'a str>),
}

/// The turns of the chat shown, by run: its number (from 1, every agent
/// turn counted in chat order) and the prompt before it.
#[must_use]
pub fn chat_turns<'a>(
    items: impl IntoIterator<Item = Said<'a>>,
) -> HashMap<String, (usize, String)> {
    let mut out = HashMap::new();
    let mut prompt = "";
    let mut n = 0;
    for item in items {
        match item {
            Said::User(text) => prompt = text,
            Said::Turn(run) => {
                n += 1;
                if let Some(run) = run {
                    out.insert(run.to_owned(), (n, prompt.to_owned()));
                }
            }
        }
    }
    out
}

/// How a point reads in the A and B lists: this turn's own as "Before
/// this turn"; one of the chat shown by its number and its prompt's first
/// words; any other by when it ran (`when`).
#[must_use]
pub fn point_label(
    p: &TurnPointInfo,
    this_run: &str,
    turn: Option<&(usize, String)>,
    when: impl FnOnce(i64) -> String,
) -> String {
    let before = p.side == TurnSide::Before;
    if p.run_id == this_run {
        return t(if before {
            T::PointBeforeThis
        } else {
            T::PointAfterThis
        })
        .to_owned();
    }
    match turn {
        Some((n, prompt)) => {
            let head = crate::i18n::tf(
                if before {
                    T::PointBeforeTurn
                } else {
                    T::PointAfterTurn
                },
                &[&n.to_string()],
            );
            let words = first_words(prompt, 8);
            if words.is_empty() {
                head
            } else {
                format!("{head} · {words}")
            }
        }
        None => crate::i18n::tf(
            if before {
                T::PointBeforeOther
            } else {
                T::PointAfterOther
            },
            &[&when(p.started_at)],
        ),
    }
}

/// The one line a point that cannot be shown says why.
#[must_use]
pub fn unavailable_text(why: PointUnavailable) -> &'static str {
    t(match why {
        PointUnavailable::Running => T::PointRunning,
        PointUnavailable::Slow => T::PointSlow,
        PointUnavailable::TooLarge => T::PointTooLarge,
        PointUnavailable::TooMany => T::PointTooMany,
        PointUnavailable::Interrupted => T::PointInterrupted,
        PointUnavailable::Error => T::PointError,
        PointUnavailable::NoManifest => T::PointNoManifest,
        PointUnavailable::Gone => T::PointGone,
    })
}

/// The points the lists offer, newest first: one that shows what the
/// point after it shows (no file changed between) is left out, but never
/// this turn's own two.
#[must_use]
pub fn listed_points<'a>(points: &'a [TurnPointInfo], this_run: &str) -> Vec<&'a TurnPointInfo> {
    points
        .iter()
        .filter(|p| !p.same_as_older || p.run_id == this_run)
        .collect()
}

/// Whether `id` may be picked as A or B: a point listed that can be shown,
/// or one of this turn's own two (their compare reads the turn's own
/// sides, whatever the point list says).
#[must_use]
pub fn pickable(points: &[TurnPointInfo], this_run: &str, id: &str) -> bool {
    id == point_id(this_run, TurnSide::Before)
        || id == point_id(this_run, TurnSide::After)
        || listed_points(points, this_run)
            .iter()
            .any(|p| p.id == id && p.unavailable.is_none())
}

/// The files two points differ by, as the turn's own list has them.
#[must_use]
pub fn point_changes(c: &PointsCompare) -> Vec<CheckpointChange> {
    c.changes
        .iter()
        .map(|c| CheckpointChange {
            path: c.path.clone(),
            kind: c.kind,
            app_written: false,
            too_large: c.too_large,
            changed_since: false,
            missing_blob: false,
        })
        .collect()
}

/// The pages a turn changed: its HTML files with bytes kept.
#[must_use]
pub fn changed_pages(changes: &[CheckpointChange]) -> Vec<String> {
    changes
        .iter()
        .filter(|c| !c.too_large && is_page(&c.path))
        .map(|c| c.path.clone())
        .collect()
}

fn is_page(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".html") || lower.ends_with(".htm")
}

fn is_image(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg"]
        .iter()
        .any(|e| lower.ends_with(e))
}

/// The page Compare opens on (#599 c2): the one shown in the preview when
/// the turn changed it, else the first page it changed. A turn that
/// changed no page but what pages load (a stylesheet, an image) opens on
/// the page shown (#602), each side with the files as that side has them;
/// none when no page is shown.
#[must_use]
pub fn default_page(changes: &[CheckpointChange], shown: Option<&str>) -> Option<String> {
    if !changes.iter().any(|c| is_page(&c.path)) {
        return shown.filter(|s| is_page(s)).map(str::to_owned);
    }
    let pages = changed_pages(changes);
    // The name as shown first: a turn that renamed a page in case only
    // (`A.html` → `a.html`) changed both names.
    shown
        .and_then(|s| {
            let key = od_contracts::name_key(s);
            pages
                .iter()
                .find(|p| p.as_str() == s)
                .or_else(|| pages.iter().find(|p| od_contracts::name_key(p) == key))
                .cloned()
        })
        .or_else(|| pages.into_iter().next())
}

/// Which side a project stands on: B once the turn is done, A once undone.
/// `None` while it goes either way (or has no checkpoint): nothing to keep.
#[must_use]
pub fn standing(state: CheckpointState) -> Option<usize> {
    match state {
        CheckpointState::Done => Some(1),
        CheckpointState::Undone => Some(0),
        _ => None,
    }
}

/// What a refused keep says: the turn's Undo (A) or Redo (B) refused, in
/// the words of the Undo dialog's own (#596: a redo says redo).
fn keep_refusal(side: usize, e: &api::HttpError) -> String {
    refusal(if side == 0 { Way::Undo } else { Way::Redo }, e)
}

/// What a refused keep of a point says (#602): a run going says to wait
/// for it; a reason the daemon gives for the keep, in the user's words;
/// any other failure as the app says it. `None` for `same`: the project
/// is the point already, nothing to say.
#[must_use]
pub fn keep_point_refusal(e: &api::HttpError) -> Option<String> {
    let reason = (e.code == Some(ErrorCode::TurnNotUndoable))
        .then(|| e.params.get("reason").map(String::as_str))
        .flatten();
    let cause = match reason {
        Some("same") => return None,
        Some("running") => return Some(t(T::WaitForAgent).to_owned()),
        Some("point") => T::PointGone,
        Some("slow" | "too_large" | "too_many" | "error") => T::ErrKeepUnreadable,
        Some("changed_since" | "skipped") => T::ErrKeepAllLeft,
        Some(_) => T::ErrKeepNotPossible,
        None => return Some(api::failure(T::KeepPointFailed, e)),
    };
    Some(crate::i18n::tf(T::KeepPointFailed, &[t(cause)]))
}

/// What Keep of a point does once its plan is read: nothing to write when
/// the project is the point already; the files it would leave named and
/// asked about first; else the keep itself.
#[derive(Debug, PartialEq, Eq)]
pub enum PlanStep {
    /// The project is the point already: nothing to write.
    Done,
    /// Every file it would write is left: nothing to keep, the files named.
    AllLeft(Vec<SkippedFile>),
    /// Some files are left: named, and the keep asked about.
    Ask(Vec<SkippedFile>),
    /// Nothing left: keep.
    Write,
}

#[must_use]
pub fn plan_step(plan: KeepPointPlan) -> PlanStep {
    match (plan.writes.is_empty(), plan.left.is_empty()) {
        (true, true) => PlanStep::Done,
        (true, false) => PlanStep::AllLeft(plan.left),
        (false, false) => PlanStep::Ask(plan.left),
        (false, true) => PlanStep::Write,
    }
}

/// The files a keep of a point left that its plan did not name: those
/// changed between the question and the keep. The ones the user said to
/// leave are not news.
#[must_use]
pub fn newly_left(skipped: Vec<SkippedFile>, asked: &[String]) -> Vec<SkippedFile> {
    skipped
        .into_iter()
        .filter(|s| !asked.contains(&s.path))
        .collect()
}

/// A and B, as point ids.
pub type Pair = (String, String);

/// What a press of Keep of side `i` does.
#[derive(Debug, PartialEq, Eq)]
pub enum KeepStep {
    /// The question shown was asked of another pair: it goes, nothing is
    /// written.
    Drop,
    /// The project is that side already: the dialog closes.
    Close,
    /// The turn's own pair, files changed since: asked first.
    Ask,
    /// The turn's own Undo (A) or Redo (B).
    Write,
    /// Another pair: the plan of the keep of the point, read first.
    Plan,
    /// Another pair, its plan's question answered: the keep of the point.
    WritePoint,
    /// The turn goes either way: nothing.
    Nothing,
}

/// What Keep of side `i` does, with `asked` the question shown (its side
/// and the pair it was asked of), `now` the pair picked, `standing` the
/// side the project is on and `leaves` whether files changed since.
#[must_use]
pub fn keep_step(
    i: usize,
    own_pair: bool,
    standing: Option<usize>,
    asked: Option<&(usize, Pair)>,
    now: &Pair,
    leaves: bool,
) -> KeepStep {
    let answered = match asked {
        // Another pair's question never writes for this one (#602).
        Some((_, pair)) if pair != now => return KeepStep::Drop,
        Some((side, _)) => *side == i,
        None => false,
    };
    if !own_pair {
        return if answered {
            KeepStep::WritePoint
        } else {
            KeepStep::Plan
        };
    }
    match standing {
        Some(s) if s == i => KeepStep::Close,
        Some(_) if !answered && leaves => KeepStep::Ask,
        Some(_) => KeepStep::Write,
        None => KeepStep::Nothing,
    }
}

type Side = Option<Result<TurnSideFile, String>>;

/// Whether keeping side `i` is off for want of its bytes (#599): the
/// side the project is not on, with a file whose bytes on it are not there
/// (`missing_blob`), so the undo or redo would leave that file.
#[must_use]
pub fn keep_lacks_bytes(marked: &TurnCheckpoint, i: usize) -> bool {
    standing(marked.state).is_some_and(|s| s != i) && marked.changes.iter().any(|c| c.missing_blob)
}

/// The Compare dialog of `run`'s turn. `checkpoint` is the turn row's:
/// a keep that writes sets it, so the row turns to Undo or Redo. `row` is
/// the row's tasks: a keep closed before its answer still sets the row.
/// `start`: the points A and B to open on (two turns marked in the chat,
/// #620); `None` opens on this turn's own before and after.
#[component]
pub fn TurnCompare(
    run: String,
    checkpoint: RwSignal<Option<TurnCheckpoint>>,
    row: Tasks,
    #[prop(default = None)] start: Option<(String, String)>,
    on_close: Callback<()>,
) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let tasks = Tasks::here();
    let own = [
        point_id(&run, TurnSide::Before),
        point_id(&run, TurnSide::After),
    ];
    let run = StoredValue::new(run);
    // A and B (#602): this turn's own two when it opens, or the pair
    // marked in the chat (#620).
    let marked_start = start.is_some();
    let (first_a, first_b) = start.unwrap_or_else(|| (own[0].clone(), own[1].clone()));
    let picked = [RwSignal::new(first_a), RwSignal::new(first_b)];
    let own = StoredValue::new(own);
    let own_pair = Memo::new(move |_| {
        own.with_value(|o| picked[0].with(|a| *a == o[0]) && picked[1].with(|b| *b == o[1]))
    });
    // Every point of the project's turns, read once when it opens.
    let points = RwSignal::new(Vec::<TurnPointInfo>::new());
    // The files two other points differ by.
    let pair = RwSignal::new(None::<Result<PointsCompare, String>>);
    // The checkpoint with `changed_since`, read once when it opens.
    let marked = RwSignal::new(None::<TurnCheckpoint>);
    let page = RwSignal::new(None::<String>);
    let sides: [RwSignal<Side>; 2] = [RwSignal::new(None), RwSignal::new(None)];
    // The page's line diff (the Source tab, and the slides `[` `]` visit).
    let diff = RwSignal::new(None::<Result<LineDiff, String>>);
    let modes = Modes::new();
    // Frames, bar, linked scrolling and slides, overlay: Version
    // compare's (#526), at the Studio's device width.
    let linked = Linked::new(diff, on_close);
    let fit = Fit::new(ctx);
    let shown = RwSignal::new(1usize);
    // The question shown: the side asked of and the pair it was asked of.
    let confirming = RwSignal::new(None::<(usize, Pair)>);
    // The Keep buttons: Cancel of the question gives focus back to its own,
    // never to the page under the dialog.
    let keeps = [NodeRef::<leptos::html::Button>::new(), NodeRef::new()];
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    // The files a keep that wrote left: the dialog stays open on them.
    let left = RwSignal::new(Vec::<SkippedFile>::new());
    // Those files are a keep of a point's, done: said above them.
    let kept = RwSignal::new(false);
    // The files the keep of a point would leave, with why: asked about
    // before it writes (#602).
    let plan_left = RwSignal::new(Vec::<SkippedFile>::new());
    // Focus goes to that list once it shows: the Keep pressed was off
    // while it ran, so focus left the dialog (Esc then closes nothing).
    let left_box = NodeRef::<leptos::html::Div>::new();
    Effect::new(move |_| {
        if !left.with(Vec::is_empty)
            && let Some(b) = left_box.get()
        {
            let _ = b.focus();
        }
    });
    // Reads the marks again; `first` also picks the page to open on.
    let read_marks = move |first: bool| {
        let path = format!(
            "/api/runs/{}/checkpoint?changed=1",
            api::seg(&run.get_value())
        );
        let active = ctx.active();
        tasks.spawn(async move {
            match api::get::<Option<TurnCheckpoint>>(&path).await {
                Ok(Some(c)) => {
                    if first {
                        page.try_set(default_page(&c.changes, active.as_deref()));
                    }
                    marked.try_set(Some(c));
                }
                Ok(None) if first => on_close.run(()),
                Ok(None) => {}
                Err(e) => {
                    error.try_set(Some(ctx.failed(&e)));
                }
            }
        });
    };
    // Opened on a marked pair: its page comes from the pair's files.
    read_marks(!marked_start);
    // Reads the points again (a keep of a point made a new turn).
    let read_points = move || {
        let path = format!("/api/runs/{}/checkpoint/points", api::seg(&run.get_value()));
        tasks.spawn(async move {
            // No list: the lists offer this turn's own two only.
            if let Ok(list) = api::get::<TurnPoints>(&path).await {
                points.try_set(list.points);
            }
        });
    };
    read_points();
    // The pair picked, as `(A, B)`: what a late answer checks against.
    let pair_now = move || (picked[0].get_untracked(), picked[1].get_untracked());
    // Another pair: its files, then the page to show of them (the one
    // shown if they differ by it, else as on opening).
    Effect::new(move |first: Option<()>| {
        let asked = (picked[0].get(), picked[1].get());
        // The turn's own pair on opening: its marks pick the page.
        if first.is_none() && own_pair.get_untracked() {
            return;
        }
        let active = ctx.active();
        let keep_or_default = move |changes: &[CheckpointChange]| {
            let current = page.get_untracked();
            if current
                .as_deref()
                .is_some_and(|c| changed_pages(changes).iter().any(|p| p == c))
            {
                return current;
            }
            default_page(changes, active.as_deref())
        };
        pair.set(None);
        // A Keep asked of one pair is not asked of another.
        confirming.set(None);
        plan_left.set(Vec::new());
        if own_pair.get_untracked() {
            let changes = marked
                .with_untracked(|m| m.iter().flat_map(|m| m.changes.clone()).collect::<Vec<_>>());
            page.set(keep_or_default(&changes));
            return;
        }
        let path = format!(
            "/api/runs/{}/checkpoint/compare?from={}&to={}",
            api::seg(&run.get_value()),
            api::seg(&asked.0),
            api::seg(&asked.1)
        );
        tasks.spawn(async move {
            let res = api::get::<PointsCompare>(&path)
                .await
                .map_err(|e| ctx.failed(&e));
            // Another pair picked meanwhile: its own answer shows.
            if pair_now() != asked {
                return;
            }
            if let Ok(c) = &res {
                page.try_set(keep_or_default(&point_changes(c)));
            }
            pair.try_set(Some(res));
        });
    });
    {
        Effect::new(move |_| {
            let Some(p) = page.get() else { return };
            let asked = (picked[0].get(), picked[1].get());
            let own = own_pair.get();
            linked.reset();
            diff.set(None);
            let fresh = move |p: &str, asked: &(String, String)| {
                page.get_untracked().as_deref() == Some(p) && pair_now() == *asked
            };
            {
                let u = if own {
                    format!(
                        "/api/runs/{}/checkpoint/diff?path={}",
                        api::seg(&run.get_value()),
                        api::seg(&p)
                    )
                } else {
                    format!(
                        "/api/runs/{}/checkpoint/diff?path={}&from={}&to={}",
                        api::seg(&run.get_value()),
                        api::seg(&p),
                        api::seg(&asked.0),
                        api::seg(&asked.1)
                    )
                };
                let (p, asked) = (p.clone(), asked.clone());
                tasks.spawn(async move {
                    let res = api::get::<TurnDiffResponse>(&u)
                        .await
                        .map(LineDiff::from)
                        .map_err(|e| ctx.failed(&e));
                    if fresh(&p, &asked) {
                        diff.try_set(Some(res));
                    }
                });
            }
            for (i, side) in ["before", "after"].into_iter().enumerate() {
                sides[i].set(None);
                let at = if own {
                    format!("side={side}")
                } else {
                    format!(
                        "point={}",
                        api::seg(if i == 0 { &asked.0 } else { &asked.1 })
                    )
                };
                let u = format!(
                    "/api/runs/{}/checkpoint/file?path={}&{at}&compare=1",
                    api::seg(&run.get_value()),
                    api::seg(&p)
                );
                let (p, asked) = (p.clone(), asked.clone());
                tasks.spawn(async move {
                    let res = api::get::<TurnSideFile>(&u)
                        .await
                        .map_err(|e| ctx.failed(&e));
                    // Another page or pair picked meanwhile: its own
                    // answer shows.
                    if fresh(&p, &asked) {
                        sides[i].try_set(Some(res));
                    }
                });
            }
        });
    }
    // The files listed and the pages to pick: the turn's own, or those the
    // two points differ by.
    let changes = Memo::new(move |_| {
        if own_pair.get() {
            marked.with(|m| m.iter().flat_map(|m| m.changes.clone()).collect::<Vec<_>>())
        } else {
            pair.with(|p| match p {
                Some(Ok(c)) => point_changes(c),
                _ => Vec::new(),
            })
        }
    });
    // The list of the turns of the chat shown, for the A and B lists.
    let turns = Memo::new(move |_| {
        ctx.items.with(|items| {
            let said: Vec<(Option<String>, Option<Option<String>>)> = items
                .iter()
                .map(|it| match &it.kind {
                    super::chat_view::ItemKind::User(text) => (Some(text.clone()), None),
                    super::chat_view::ItemKind::Assistant(turn) => {
                        (None, Some(turn.with_untracked(|t| t.run_id.clone())))
                    }
                })
                .collect();
            chat_turns(said.iter().map(|(user, turn)| match (user, turn) {
                (Some(text), _) => Said::User(text),
                (None, Some(run)) => Said::Turn(run.as_deref()),
                (None, None) => Said::Turn(None),
            }))
        })
    });
    let label_of = move |p: &TurnPointInfo| {
        let this = run.get_value();
        turns.with(|turns| point_label(p, &this, turns.get(&p.run_id), super::ago))
    };
    // The heads' words: Before and After for the turn's own pair, else
    // the points'.
    let head = move |i: usize| {
        if own_pair.get() {
            return t(if i == 0 { T::TurnBefore } else { T::TurnAfter }).to_owned();
        }
        let id = picked[i].get();
        points
            .with(|ps| ps.iter().find(|p| p.id == id).map(label_of))
            .unwrap_or(id)
    };

    let changed_since = move || {
        marked.with(|m| {
            m.iter()
                .flat_map(|m| m.changes.iter())
                .filter(|c| c.changed_since)
                .map(|c| c.path.clone())
                .collect::<Vec<_>>()
        })
    };
    let state = move || checkpoint.with(|c| c.as_ref().map(|c| c.state));
    // The page shown has no bytes on that side, or another file the keep
    // would put back has none (the keep would leave it).
    let unavailable = move |i: usize| {
        sides[i].with(|s| matches!(s, Some(Ok(f)) if f.status == SideStatus::Unavailable))
            || marked.with(|m| m.as_ref().is_some_and(|m| keep_lacks_bytes(m, i)))
    };
    // The Keep pressed (or the question's) goes off while it runs, and a
    // focused button turned off drops focus to the page: Esc, caught on
    // the dialog, would then close nothing. Focus stays in the dialog.
    let hold_focus = move |i: usize| {
        if let Some(d) = keeps[i]
            .get_untracked()
            .and_then(|b| b.closest("[role=dialog]").ok().flatten())
            .and_then(|d| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(d).ok())
        {
            let _ = d.focus();
        }
    };
    let write = move |i: usize| {
        let way = if i == 0 { "undo" } else { "redo" };
        let path = format!("/api/runs/{}/{way}", api::seg(&run.get_value()));
        // The files the user was asked about and said to leave (none when
        // nothing changed since: then nothing was asked).
        let asked = untrack(changed_since);
        hold_focus(i);
        busy.set(true);
        error.set(None);
        left.set(Vec::new());
        kept.set(false);
        let work = async move { api::post::<_, TurnCheckpoint>(&path, &()).await };
        // The row's tasks: the dialog closed meanwhile, the row still
        // turns to Undo or Redo and the files are read again.
        row.spawn_then(work, move |res| {
            if let Ok(c) = &res {
                checkpoint.set(Some(c.clone()));
                ctx.refresh_files();
            }
            if !tasks.alive() {
                return;
            }
            busy.set(false);
            match res.map(|c| newly_left(c.skipped, &asked)) {
                // Every file kept, or left as the user said: done.
                Ok(new) if new.is_empty() => on_close.run(()),
                // Some left the user was not asked about: named, as the
                // Undo dialog does.
                Ok(new) => {
                    confirming.set(None);
                    left.set(new);
                    read_marks(false);
                }
                Err(e) => error.set(Some(if e.project_missing() {
                    ctx.failed(&e)
                } else {
                    keep_refusal(i, &e)
                })),
            }
        });
    };
    // Keep of a point of another pair (#602): a new turn that puts the
    // project at it, with its row in the chat shown (PR 7a: named, as a
    // fork holds the same runs). Its answer lands on the row's tasks: the
    // dialog closed meanwhile, the files are still read again and the row
    // still shows.
    let write_point = move |i: usize, point: String| {
        let chat = ctx
            .conversation_id
            .get_untracked()
            .map(|c| format!("&conversation={}", api::seg(&c)))
            .unwrap_or_default();
        let path = format!(
            "/api/runs/{}/keep?point={}{chat}",
            api::seg(&run.get_value()),
            api::seg(&point)
        );
        // The files the user was asked about and said to leave.
        let asked: Vec<String> =
            plan_left.with_untracked(|l| l.iter().map(|s| s.path.clone()).collect());
        hold_focus(i);
        busy.set(true);
        error.set(None);
        left.set(Vec::new());
        kept.set(false);
        let work = async move { api::post::<_, KeepAnswer>(&path, &()).await };
        row.spawn_then(work, move |res| {
            // The row shows here, never in the work: the Studio may be gone.
            let res = res.map(|a| {
                if let Some(m) = &a.message {
                    ctx.show_keep_row(m);
                }
                a.checkpoint
            });
            if res.is_ok() {
                ctx.refresh_files();
                ctx.reload_preview();
            }
            if !tasks.alive() {
                return;
            }
            busy.set(false);
            confirming.set(None);
            plan_left.set(Vec::new());
            // The keep's record is a new turn's, never this row's: the row
            // keeps its own. The marks of this turn's own pair are read
            // again, as the project moved.
            if res.is_ok() {
                read_marks(false);
            }
            match res.map(|c| newly_left(c.skipped, &asked)) {
                // Every file kept, or left as the user said: done.
                Ok(new) if new.is_empty() => on_close.run(()),
                // Some changed between the plan and the keep: named, under
                // a line that the keep is done.
                Ok(new) => {
                    kept.set(true);
                    left.set(new);
                    read_points();
                }
                Err(e) => match keep_point_refusal(&e) {
                    None => on_close.run(()),
                    Some(text) => error.set(Some(text)),
                },
            }
        });
    };
    // Reads the plan of the keep of side `i`'s point, then asks or keeps.
    let plan_point = move |i: usize| {
        let asked = pair_now();
        let point = if i == 0 {
            asked.0.clone()
        } else {
            asked.1.clone()
        };
        let path = format!(
            "/api/runs/{}/checkpoint/keep?point={}",
            api::seg(&run.get_value()),
            api::seg(&point)
        );
        hold_focus(i);
        busy.set(true);
        error.set(None);
        left.set(Vec::new());
        kept.set(false);
        tasks.spawn(async move {
            let res = api::get::<KeepPointPlan>(&path).await;
            busy.set(false);
            // Another pair picked meanwhile: this plan is not its own.
            if pair_now() != asked {
                return;
            }
            match res.map(plan_step) {
                Ok(PlanStep::Done) => on_close.run(()),
                Ok(PlanStep::AllLeft(files)) => {
                    error.set(Some(crate::i18n::tf(
                        T::KeepPointFailed,
                        &[t(T::ErrKeepAllLeft)],
                    )));
                    left.set(files);
                }
                Ok(PlanStep::Ask(files)) => {
                    plan_left.set(files);
                    confirming.set(Some((i, asked)));
                }
                Ok(PlanStep::Write) => write_point(i, point),
                Err(e) => error.set(keep_point_refusal(&e)),
            }
        });
    };
    let keep = move |i: usize| {
        // One at a time, however the press came.
        if busy.get_untracked() {
            return;
        }
        let now = pair_now();
        let step = confirming.with_untracked(|asked| {
            keep_step(
                i,
                own_pair.get_untracked(),
                untrack(|| state().and_then(standing)),
                asked.as_ref(),
                &now,
                untrack(|| !changed_since().is_empty()),
            )
        });
        match step {
            KeepStep::Drop => {
                confirming.set(None);
                plan_left.set(Vec::new());
            }
            KeepStep::Close => on_close.run(()),
            KeepStep::Ask => confirming.set(Some((i, now))),
            KeepStep::Write => write(i),
            KeepStep::Plan => plan_point(i),
            KeepStep::WritePoint => write_point(i, picked[i].get_untracked()),
            KeepStep::Nothing => {}
        }
    };
    // A narrow dialog shows one side and A/B to switch, but on Overlay
    // (both, B over A).
    let side_view = move |i: usize| {
        let label = move || head(i);
        view! {
            <div class="compare-side turn-compare-side" data-side=if i == 0 { "a" } else { "b" }
                class:narrow-hidden=move || shown.get() != i && modes.view.get() != View::Overlay>
                <div class="compare-side-head">
                    <span class="badge outline">{if i == 0 { "A" } else { "B" }}</span>
                    <strong>{label}</strong>
                    // `changed_since` is against the side the turn stands on.
                    {move || (own_pair.get() && marked.with(|m| m.as_ref().and_then(|m| standing(m.state))) == Some(i)
                        && !changed_since().is_empty()).then(|| view! {
                        <span class="badge" data-testid="turn-compare-changed-since">{t(T::ChangedSinceTurn)}</span>
                    })}
                    <span class="spacer"></span>
                    // The turn's own pair: its Undo or Redo, off for want of
                    // bytes or while it goes either way. Any other: the
                    // plan names what it cannot write (#602).
                    <button class="btn small" node_ref=keeps[i]
                        data-testid=if i == 0 { "turn-compare-keep-a" } else { "turn-compare-keep-b" }
                        disabled=move || busy.get() || ctx.live_run.with(Option::is_some)
                            || (own_pair.get() && (unavailable(i) || state().and_then(standing).is_none()))
                        on:click=move |_| keep(i)>
                        {t(T::KeepThisOne)}
                    </button>
                </div>
                <div class="compare-box" node_ref=fit.node_for(i)>
                    {move || sides[i].with(|s| match s {
                        None if page.with(Option::is_none) => ().into_any(),
                        None => view! { <p class="empty small compare-wait">{t(T::Loading)}</p> }.into_any(),
                        Some(Err(e)) => view! { <p class="error-text small" role="alert">{e.clone()}</p> }.into_any(),
                        Some(Ok(f)) => match f.status {
                            SideStatus::Unavailable => view! {
                                <p class="empty small" data-testid="turn-compare-unavailable">{t(T::SideUnavailable)}</p>
                            }.into_any(),
                            SideStatus::Absent => view! {
                                <p class="empty small" data-testid="turn-compare-absent">
                                    {t(if i == 0 { T::TurnPageAdded } else { T::TurnPageDeleted })}
                                </p>
                            }.into_any(),
                            // From the compare route (#602), never
                            // `srcdoc`: its CSS, images and fonts load
                            // beside it, under the preview CSP.
                            SideStatus::Present => view! {
                                <CompareFrame side=i modes=modes fit=fit linked=linked
                                    title=label()
                                    testid=if i == 0 { "turn-compare-frame-a" } else { "turn-compare-frame-b" }
                                    src=f.frame_url.clone().unwrap_or_default()/>
                            }.into_any(),
                        },
                    })}
                </div>
            </div>
        }
    };
    let file_row = move |c: CheckpointChange| {
        let run = run.get_value();
        let own = own_pair.get_untracked();
        let pair = pair_now();
        let thumbs = (is_image(&c.path) && !c.too_large).then(|| {
            let src = |side: &str| {
                let at = match (own, side) {
                    (true, _) => format!("side={side}"),
                    (false, "before") => format!("point={}", api::seg(&pair.0)),
                    (false, _) => format!("point={}", api::seg(&pair.1)),
                };
                format!(
                    "/api/runs/{}/checkpoint/file?path={}&{at}&raw=1",
                    api::seg(&run),
                    api::seg(&c.path)
                )
            };
            view! {
                <span class="turn-compare-thumbs">
                    {(c.kind != ChangeKind::Added).then(|| view! { <img src=src("before") alt="A" loading="lazy"/> })}
                    {(c.kind != ChangeKind::Deleted).then(|| view! { <img src=src("after") alt="B" loading="lazy"/> })}
                </span>
            }
        });
        view! {
            <li data-path=c.path.clone()>
                <span class="muted">{super::undo_turn::kind_text(c.kind)}</span>" "<code>{c.path.clone()}</code>
                {c.too_large.then(|| view! { " "<span class="muted" data-testid="undo-turn-too-large">{t(T::SkipTooLarge)}</span> })}
                {c.changed_since.then(|| view! { " "<span class="muted" data-testid="turn-compare-file-changed">{t(T::ChangedSinceTurn)}</span> })}
                {c.missing_blob.then(|| view! { " "<span class="muted" data-testid="turn-compare-file-missing">{t(T::SkipFailed)}</span> })}
                {thumbs}
            </li>
        }
    };
    let seg = move |i: usize| {
        view! {
            <button class="seg" role="radio" data-testid=if i == 0 { "turn-compare-show-a" } else { "turn-compare-show-b" }
                aria-checked=move || (shown.get() == i).to_string()
                tabindex=move || super::focus::roving(shown.get() == i)
                class:active=move || shown.get() == i
                on:click=move |_| shown.set(i)>
                {if i == 0 { "A" } else { "B" }}" "
                // A point's name can be long: cut, so B stays in the dialog
                // at 390 px (the full name is in the list and the head).
                <span class="turn-compare-switch-label">{move || head(i)}</span>
            </button>
        }
    };
    // A or B picked: a point that cannot be shown is never taken, and the
    // list shows the one picked again.
    let pick = move |i: usize, ev: leptos::ev::Event| {
        let id = event_target_value(&ev);
        if points.with(|ps| pickable(ps, &run.get_value(), &id)) {
            picked[i].set(id);
        } else if let Some(target) = ev.target() {
            let _ =
                js_sys::Reflect::set(&target, &"value".into(), &picked[i].get_untracked().into());
        }
    };
    let picker = move |i: usize| {
        view! {
            <label class="small turn-compare-point">
                <span class="badge outline">{if i == 0 { "A" } else { "B" }}</span>" "
                <select data-testid=if i == 0 { "turn-compare-from" } else { "turn-compare-to" }
                    on:change=live(move |ev| pick(i, ev))>
                    {move || {
                        let this = run.get_value();
                        let list = points.get();
                        let mut shown: Vec<TurnPointInfo> = listed_points(&list, &this).into_iter().cloned().collect();
                        // No list (yet): this turn's own two.
                        if shown.is_empty() {
                            shown = [TurnSide::After, TurnSide::Before].into_iter().map(|side| TurnPointInfo {
                                id: point_id(&this, side),
                                run_id: this.clone(),
                                side,
                                started_at: 0,
                                overlapped: false,
                                unavailable: None,
                                same_as_older: false,
                            }).collect();
                        }
                        let any = !list.is_empty();
                        view! {
                            {shown.into_iter().map(|p| {
                                let off = p.unavailable.is_some() && p.run_id != this;
                                let text = match p.unavailable {
                                    Some(why) => format!("{} — {}", label_of(&p), unavailable_text(why)),
                                    None => label_of(&p),
                                };
                                let id = p.id.clone();
                                view! {
                                    <option value=p.id.clone() disabled=off aria-disabled=off.then_some("true")
                                        prop:selected=move || picked[i].with(|s| *s == id)>{text}</option>
                                }
                            }).collect_view()}
                            {any.then(|| view! { <option value="" disabled=true aria-disabled="true">{t(T::PointsKept)}</option> })}
                        }
                    }}
                </select>
            </label>
        }
    };
    view! {
        <Modal title=t(T::CompareTurnTitle).to_owned() glyph=Glyph::History class="compare turn-compare"
            testid="turn-compare" on_close=on_close>
            <div class="compare-bar turn-compare-points">
                {picker(0)}{picker(1)}
            </div>
            {move || {
                let overlapped = points.with(|ps| ps.iter().any(|p| p.overlapped
                    && (picked[0].with(|a| *a == p.id) || picked[1].with(|b| *b == p.id))));
                overlapped.then(|| view! {
                    <p class="subtle small compare-note" data-testid="turn-compare-overlapped">{t(T::PointOverlapped)}</p>
                })
            }}
            {move || pair.with(|p| match p {
                Some(Ok(c)) => c.unavailable.map(|why| view! {
                    <p class="subtle small compare-note" role="status" data-testid="turn-compare-pair-unavailable">{unavailable_text(why)}</p>
                }.into_any()),
                Some(Err(e)) => Some(view! { <p class="error-text small" role="alert">{e.clone()}</p> }.into_any()),
                None => None,
            })}
            <div class="compare-bar">
                {move || Some(changes.with(|c| changed_pages(c))).filter(|p| p.len() > 1).map(|pages| view! {
                    <label class="small">{t(T::TurnPage)}" "
                        <select data-testid="turn-compare-page"
                            on:change=live(move |ev| page.set(Some(event_target_value(&ev))))>
                            {pages.into_iter().map(|p| {
                                let selected = page.with_untracked(|s| s.as_deref() == Some(p.as_str()));
                                view! { <option value=p.clone() selected=selected>{p.clone()}</option> }
                            }).collect_view()}
                        </select>
                    </label>
                })}
                <ModeBar modes=modes/>
                <span class="spacer"></span>
                <SlideNav modes=modes linked=linked/>
                <Show when=move || modes.view.get() != View::Overlay>
                    <div class="segmented small turn-compare-switch" role="radiogroup" aria-label=t(T::ShowSide)
                        on:keydown=move |ev| super::focus::group_keys(&ev, true)>
                        {seg(0)}{seg(1)}
                    </div>
                </Show>
            </div>
            <Show when=move || ctx.live_run.with(Option::is_some)>
                <p class="subtle small compare-note" data-testid="turn-compare-wait">{t(T::WaitForAgent)}</p>
            </Show>
            <Show when=move || modes.view.get() != View::Source
                && sides.iter().any(|s| s.with(|s| matches!(s, Some(Ok(f)) if f.status == SideStatus::Present && !f.bridged)))>
                <p class="subtle small compare-note">{t(T::CompareUnlinked)}</p>
            </Show>
            {move || {
                let read = if own_pair.get() { marked.with(Option::is_some) } else { pair.with(|p| matches!(p, Some(Ok(_)))) };
                (read && page.with(Option::is_none)).then(|| view! {
                    <p class="subtle small compare-note" data-testid="turn-compare-no-page">
                        {t(if own_pair.get() { T::TurnNoPage } else { T::PointsNoPage })}
                    </p>
                })
            }}
            <Show when=move || page.with(Option::is_some)>
                <div class="compare-stage turn-compare-stage"
                    class:overlaid=move || modes.view.get() == View::Overlay
                    class:sourced=move || modes.sourced()>
                    {side_view(0)}
                    {side_view(1)}
                </div>
                <Show when=move || modes.view.get() == View::Source>
                    <SourceDiff diff=diff/>
                </Show>
            </Show>
            {move || confirming.get().map(|(i, _)| view! {
                <div class="turn-compare-confirm" role="alert" data-testid="turn-compare-confirm">
                    {if own_pair.get_untracked() {
                        view! {
                            <p>{t(T::KeepLeaveTitle)}</p>
                            <ul>{changed_since().into_iter().map(|p| view! { <li><code>{p}</code></li> }).collect_view()}</ul>
                        }.into_any()
                    } else {
                        view! {
                            <p>{t(T::TurnFilesLeft)}</p>
                            <ul>{plan_left.get_untracked().into_iter().map(|s| view! {
                                <li data-path=s.path.clone()><code>{s.path.clone()}</code>" "<span class="muted">{reason_text(s.reason)}</span></li>
                            }).collect_view()}</ul>
                        }.into_any()
                    }}
                    <div class="row">
                        <button class="btn ghost small" data-testid="turn-compare-confirm-cancel"
                            on:click=move |_| {
                                confirming.set(None);
                                plan_left.set(Vec::new());
                                if let Some(b) = keeps[i].get_untracked() {
                                    let _ = b.focus();
                                }
                            }>{t(T::Cancel)}</button>
                        <button class="btn primary small" data-testid="turn-compare-confirm-keep"
                            disabled=move || busy.get() || ctx.live_run.with(Option::is_some)
                            on:click=move |_| keep(i)>{t(T::KeepLeaveFiles)}</button>
                    </div>
                </div>
            })}
            {move || (!left.with(Vec::is_empty)).then(|| view! {
                <div class="turn-compare-confirm" role="status" data-testid="turn-compare-left"
                    tabindex="-1" node_ref=left_box>
                    {move || kept.get().then(|| view! { <p data-testid="turn-compare-kept">{t(T::PointKeptLeft)}</p> })}
                    <p>{t(T::TurnFilesLeft)}</p>
                    <ul>{left.get().into_iter().map(|s| view! {
                        <li data-path=s.path.clone()><code>{s.path.clone()}</code>" "<span class="muted">{reason_text(s.reason)}</span></li>
                    }).collect_view()}</ul>
                </div>
            })}
            {move || error.get().map(|e| view! { <p class="error-text" role="alert">{e}</p> })}
            <h3 class="small">{move || t(if own_pair.get() { T::TurnFilesChanged } else { T::PointsFiles })}</h3>
            <ul class="undo-turn-files" data-testid="turn-compare-files">
                {move || changes.get().into_iter().map(file_row).collect_view()}
            </ul>
        </Modal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(path: &str) -> CheckpointChange {
        CheckpointChange {
            path: path.into(),
            kind: ChangeKind::Modified,
            app_written: false,
            too_large: false,
            changed_since: false,
            missing_blob: false,
        }
    }

    /// #599 c2: the page shown when the turn changed it, else the first
    /// page changed; none when only CSS or images changed.
    #[test]
    fn compare_opens_on_the_page_shown_or_the_first_changed() {
        let changes = [change("a.css"), change("index.html"), change("about.HTML")];
        assert_eq!(
            default_page(&changes, Some("about.html")).as_deref(),
            Some("about.HTML")
        );
        assert_eq!(
            default_page(&changes, Some("other.html")).as_deref(),
            Some("index.html")
        );
        assert_eq!(default_page(&changes, None).as_deref(), Some("index.html"));
        assert_eq!(
            default_page(&[change("a.css"), change("logo.png")], None),
            None
        );
        let mut big = change("big.html");
        big.too_large = true;
        assert_eq!(default_page(&[big.clone()], None), None);
        // A page changed too large to compare is not left for another.
        assert_eq!(
            default_page(&[big, change("a.css")], Some("other.html")),
            None
        );
    }

    /// A turn that renamed the page shown in case only opens on the name
    /// shown, not the one it took away.
    #[test]
    fn a_case_only_rename_opens_on_the_name_shown() {
        let changes = [change("A.html"), change("a.html")];
        assert_eq!(
            default_page(&changes, Some("a.html")).as_deref(),
            Some("a.html")
        );
        assert_eq!(
            default_page(&changes, Some("A.html")).as_deref(),
            Some("A.html")
        );
    }

    /// #602: a turn that changed only what a page loads opens on the page
    /// shown, if a page is shown.
    #[test]
    fn a_turn_of_only_styles_opens_on_the_page_shown() {
        let styles = [change("style.css"), change("img/logo.png")];
        assert_eq!(
            default_page(&styles, Some("deck/Index.html")).as_deref(),
            Some("deck/Index.html")
        );
        assert_eq!(default_page(&styles, Some("notes.md")), None);
        assert_eq!(default_page(&styles, None), None);
    }

    #[test]
    fn keeping_writes_only_the_side_the_project_is_not_on() {
        assert_eq!(standing(CheckpointState::Done), Some(1));
        assert_eq!(standing(CheckpointState::Undone), Some(0));
        for s in [
            CheckpointState::Running,
            CheckpointState::Undoing,
            CheckpointState::Redoing,
            CheckpointState::None,
        ] {
            assert_eq!(standing(s), None);
        }
    }

    /// A refused Keep B is a refused redo, said as one for every reason.
    #[test]
    fn a_refused_keep_names_its_own_way() {
        for reason in ["skipped", "linked", "state"] {
            let e = api::HttpError {
                status: 409,
                code: Some(od_contracts::ErrorCode::TurnNotUndoable),
                message: String::new(),
                request_id: None,
                params: [("reason".to_owned(), reason.to_owned())].into(),
            };
            assert_eq!(
                keep_refusal(1, &e),
                crate::i18n::tf(T::RedoTurnFailed, &[t(T::ErrTurnNotRedoable)]),
                "{reason}"
            );
            assert_eq!(
                keep_refusal(0, &e),
                crate::i18n::tf(T::UndoTurnFailed, &[t(T::ErrTurnNotUndoable)]),
                "{reason}"
            );
        }
    }

    /// #599: a file with no bytes on the side the project is not on turns
    /// that side's keep off, whatever page is shown; the side the project
    /// stands on writes nothing, so its keep stays.
    #[test]
    fn a_missing_blob_turns_off_the_keep_that_writes() {
        let mut broken = change("styles.css");
        broken.missing_blob = true;
        let cp = |state, changes: Vec<CheckpointChange>| TurnCheckpoint {
            run_id: "r".into(),
            project_id: "p".into(),
            state,
            reason: None,
            overlapped: false,
            changes,
            undone: Vec::new(),
            skipped: Vec::new(),
        };
        let done = cp(
            CheckpointState::Done,
            vec![change("index.html"), broken.clone()],
        );
        assert!(keep_lacks_bytes(&done, 0));
        assert!(!keep_lacks_bytes(&done, 1));
        let undone = cp(CheckpointState::Undone, vec![broken]);
        assert!(keep_lacks_bytes(&undone, 1));
        assert!(!keep_lacks_bytes(&undone, 0));
        let fine = cp(CheckpointState::Done, vec![change("index.html")]);
        assert!(!keep_lacks_bytes(&fine, 0));
        let going = cp(CheckpointState::Undoing, vec![change("a.css")]);
        assert!(!keep_lacks_bytes(&going, 0));
    }

    fn point(run: &str, side: TurnSide) -> TurnPointInfo {
        TurnPointInfo {
            id: point_id(run, side),
            run_id: run.into(),
            side,
            started_at: 5,
            overlapped: false,
            unavailable: None,
            same_as_older: false,
        }
    }

    /// #602: a point of the chat shown reads "After turn 7 · <8 words>";
    /// this turn's own two read "Before/After this turn"; one of another
    /// chat reads when it ran.
    #[test]
    fn a_point_is_named_by_its_turn_and_prompt() {
        let turns = chat_turns([
            Said::User("make the page"),
            Said::Turn(Some("r1")),
            Said::Turn(None),
            Said::User("one two three four five six seven eight nine ten"),
            Said::Turn(Some("r3")),
        ]);
        assert_eq!(turns["r1"], (1, "make the page".to_owned()));
        assert_eq!(turns["r3"].0, 3, "every agent turn is counted");
        let label =
            |p: &TurnPointInfo| point_label(p, "r3", turns.get(&p.run_id), |ms| format!("at {ms}"));
        assert_eq!(label(&point("r3", TurnSide::Before)), "Before this turn");
        assert_eq!(label(&point("r3", TurnSide::After)), "After this turn");
        assert_eq!(
            label(&point("r1", TurnSide::After)),
            "After turn 1 · make the page"
        );
        assert_eq!(
            label(&point("r1", TurnSide::Before)),
            "Before turn 1 · make the page"
        );
        let long = point_label(&point("r9", TurnSide::After), "r1", turns.get("r3"), |_| {
            String::new()
        });
        assert_eq!(
            long,
            "After turn 3 · one two three four five six seven eight…"
        );
        assert_eq!(
            label(&point("other", TurnSide::After)),
            "After a turn of another chat (at 5)"
        );
        assert_eq!(first_words("  a  b ", 8), "a b");
        assert_eq!(first_words("", 8), "");
    }

    /// Each reason a point cannot be shown has its own line.
    #[test]
    fn each_reason_has_its_own_line() {
        use PointUnavailable::*;
        let all = [
            Running,
            Slow,
            TooLarge,
            TooMany,
            Interrupted,
            Error,
            NoManifest,
            Gone,
        ];
        let lines: std::collections::HashSet<&str> =
            all.iter().map(|w| unavailable_text(*w)).collect();
        assert_eq!(lines.len(), all.len());
        assert_eq!(
            unavailable_text(NoManifest),
            "Saved by an older Contour: only this turn's own changes."
        );
    }

    /// The lists leave out a point that shows what the older one shows,
    /// but never this turn's own; a point that cannot be shown is listed
    /// and never picked, but this turn's own two always can be.
    #[test]
    fn a_point_that_cannot_be_shown_is_listed_and_never_picked() {
        let mut same = point("r2", TurnSide::Before);
        same.same_as_older = true;
        let mut slow = point("r1", TurnSide::After);
        slow.unavailable = Some(PointUnavailable::Slow);
        let mut old = point("r2", TurnSide::After);
        old.unavailable = Some(PointUnavailable::NoManifest);
        let points = vec![
            old.clone(),
            same.clone(),
            slow.clone(),
            point("r1", TurnSide::Before),
        ];
        let ids = |this: &str| {
            listed_points(&points, this)
                .iter()
                .map(|p| p.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("r9"), ["r2:after", "r1:after", "r1:before"]);
        assert_eq!(
            ids("r2"),
            ["r2:after", "r2:before", "r1:after", "r1:before"]
        );
        assert!(!pickable(&points, "r9", "r1:after"), "slow");
        assert!(!pickable(&points, "r9", "r2:after"), "no list of files");
        assert!(!pickable(&points, "r9", "r2:before"), "not listed");
        assert!(!pickable(&points, "r9", "nope"));
        assert!(pickable(&points, "r9", "r1:before"));
        assert!(pickable(&points, "r2", "r2:after"), "the turn's own");
        assert!(
            pickable(&[], "r2", "r2:before"),
            "the turn's own, with no list"
        );
        assert!(!pickable(&[], "r2", "r1:before"));
    }

    #[test]
    fn two_points_list_their_files_as_a_turn_does() {
        let c = PointsCompare {
            from: "a:before".into(),
            to: "b:after".into(),
            changes: vec![od_contracts::PointChangeInfo {
                path: "big.html".into(),
                kind: ChangeKind::Added,
                too_large: true,
            }],
            unavailable: None,
        };
        let changes = point_changes(&c);
        assert_eq!(changes.len(), 1);
        assert!(changes[0].too_large && changes[0].kind == ChangeKind::Added);
        assert_eq!(changed_pages(&changes), Vec::<String>::new());
    }

    fn refused(status: u16, code: Option<od_contracts::ErrorCode>, reason: &str) -> api::HttpError {
        api::HttpError {
            status,
            code,
            message: "boom".into(),
            request_id: None,
            params: [("reason".to_owned(), reason.to_owned())].into(),
        }
    }

    /// #602: a keep of a point refused while a run goes says to wait for
    /// it; each reason the daemon gives reads in the user's words, never
    /// "this turn can no longer be undone"; `same` says nothing.
    #[test]
    fn a_refused_keep_of_a_point_says_why_in_the_users_words() {
        let code = Some(od_contracts::ErrorCode::TurnNotUndoable);
        assert_eq!(
            keep_point_refusal(&refused(409, code, "running")).as_deref(),
            Some("Wait for the agent to finish.")
        );
        assert_eq!(keep_point_refusal(&refused(409, code, "same")), None);
        let said = |reason: &str| keep_point_refusal(&refused(409, code, reason)).unwrap();
        assert_eq!(
            said("point"),
            "Could not keep this version: Not available: Contour no longer has this version."
        );
        for r in ["slow", "too_large", "too_many", "error"] {
            assert_eq!(
                said(r),
                "Could not keep this version: Contour could not read the whole project.",
                "{r}"
            );
        }
        for r in ["changed_since", "skipped"] {
            assert_eq!(
                said(r),
                "Could not keep this version: All the files it would change are left as they are.",
                "{r}"
            );
        }
        assert_eq!(
            said("linked"),
            "Could not keep this version: This version can no longer be kept."
        );
        // Not a refusal of the keep: as the app says any failure.
        let gone = refused(404, Some(od_contracts::ErrorCode::NotFound), "");
        let text = keep_point_refusal(&gone).unwrap();
        assert!(text.starts_with("Could not keep this version"), "{text}");
        assert!(!text.contains(t(T::ErrTurnNotUndoable)), "{text}");
        let internal = refused(500, None, "");
        assert_eq!(
            keep_point_refusal(&internal).as_deref(),
            Some("Could not keep this version. Try again.")
        );
    }

    /// #602: a plan that writes nothing and leaves nothing is done; one
    /// that leaves files names them first (asks, or says nothing can be
    /// kept when it writes none); one that leaves none keeps.
    #[test]
    fn a_plan_names_what_it_leaves_before_the_keep() {
        let file = |path: &str| od_contracts::PointChangeInfo {
            path: path.into(),
            kind: ChangeKind::Modified,
            too_large: false,
        };
        let hand = SkippedFile {
            path: "hand.css".into(),
            reason: od_contracts::SkipReason::ChangedSince,
        };
        let plan =
            |writes: Vec<od_contracts::PointChangeInfo>, left: Vec<SkippedFile>| KeepPointPlan {
                point: "r1:after".into(),
                writes,
                left,
            };
        assert_eq!(plan_step(plan(vec![], vec![])), PlanStep::Done);
        assert_eq!(
            plan_step(plan(vec![], vec![hand.clone()])),
            PlanStep::AllLeft(vec![hand.clone()])
        );
        assert_eq!(
            plan_step(plan(vec![file("index.html")], vec![hand.clone()])),
            PlanStep::Ask(vec![hand])
        );
        assert_eq!(
            plan_step(plan(vec![file("index.html")], vec![])),
            PlanStep::Write
        );
    }

    /// A keep of a point that left only the files the user was asked
    /// about is done (the dialog closes); a file changed between the
    /// question and the keep is the only one named.
    #[test]
    fn a_keep_names_only_the_files_left_that_were_not_asked_about() {
        let file = |path: &str| SkippedFile {
            path: path.into(),
            reason: od_contracts::SkipReason::ChangedSince,
        };
        let asked = ["hand.txt".to_owned()];
        assert_eq!(newly_left(vec![file("hand.txt")], &asked), vec![]);
        assert_eq!(
            newly_left(vec![file("hand.txt"), file("late.css")], &asked),
            vec![file("late.css")]
        );
        // No question (the plan left nothing): every file left is news.
        assert_eq!(
            newly_left(vec![file("late.css")], &[]),
            vec![file("late.css")]
        );
    }

    /// A question asked of one pair never writes for another (#602): Keep
    /// with it shown drops it. Asked of this pair, it answers its own side
    /// only.
    #[test]
    fn a_question_of_another_pair_never_writes() {
        let own: Pair = ("r:before".into(), "r:after".into());
        let other: Pair = ("q:after".into(), "r:after".into());
        // The turn's own question, then another pair picked: dropped.
        assert_eq!(
            keep_step(0, false, Some(1), Some(&(0, own.clone())), &other, true),
            KeepStep::Drop
        );
        // A point's question, then the turn's own pair picked: dropped,
        // never its Undo.
        assert_eq!(
            keep_step(0, true, Some(1), Some(&(0, other.clone())), &own, true),
            KeepStep::Drop
        );
        // Asked of this pair: answered.
        assert_eq!(
            keep_step(0, false, Some(1), Some(&(0, other.clone())), &other, false),
            KeepStep::WritePoint
        );
        assert_eq!(
            keep_step(0, true, Some(1), Some(&(0, own.clone())), &own, true),
            KeepStep::Write
        );
        // The other side's Keep with a question shown: its own steps.
        assert_eq!(
            keep_step(1, false, Some(1), Some(&(0, other.clone())), &other, false),
            KeepStep::Plan
        );
        assert_eq!(
            keep_step(0, true, Some(1), Some(&(1, own.clone())), &own, true),
            KeepStep::Ask
        );
        // No question.
        assert_eq!(
            keep_step(0, false, None, None, &other, true),
            KeepStep::Plan
        );
        assert_eq!(
            keep_step(1, true, Some(1), None, &own, true),
            KeepStep::Close
        );
        assert_eq!(keep_step(0, true, Some(1), None, &own, true), KeepStep::Ask);
        assert_eq!(
            keep_step(0, true, Some(1), None, &own, false),
            KeepStep::Write
        );
        assert_eq!(
            keep_step(0, true, None, None, &own, false),
            KeepStep::Nothing
        );
    }

    #[test]
    fn images_get_thumbnails_and_pages_frames() {
        assert!(is_image("img/Hero.PNG") && is_image("a.svg") && !is_image("a.css"));
        assert!(is_page("x/Index.HTM") && !is_page("a.css"));
    }
}
