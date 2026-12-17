//! The card of a finished turn (#620): a small preview of the page after
//! the turn, its status and number, Compare, Undo or Redo, and `⋯` (Open,
//! Download, Copy, Branch from here). One row, whatever the width.
//!
//! The preview loads only near the view (`lazy_frame::Near`), from the
//! frame Compare shows (`…/checkpoint/file?side=after&compare=1` gives its
//! `frameUrl`). A turn that wrote no page, or whose checkpoint cannot be
//! read, shows a plain box.
//!
//! Clicking a preview marks its turn. With two marked, a bar above the
//! composer opens Compare with A after the earlier turn and B after the
//! later one (#602): the later turn's row opens it ([`TurnMarks::open`]),
//! so a keep there turns that row to Undo or Redo as its own Compare does.

use super::api;
use super::chat_view::{ItemKind, focus_composer};
use super::focus;
use super::icons::{Glyph, icon};
use super::lazy_frame::Near;
use super::lib_ui::{MoreMenu, menu_item};
use super::studio::StudioCtx;
use super::tasks::Tasks;
use super::turn_compare::{Said, chat_turns};
use crate::chat::AssistantTurn;
use crate::i18n::{T, t, tf};
use leptos::prelude::*;
use od_contracts::{SideStatus, TurnSide, TurnSideFile, point_id};
use std::collections::HashMap;

/// The turns marked for Compare, and the turn numbers of the chat shown.
/// Provided by the chat pane.
#[derive(Clone, Copy)]
pub struct TurnMarks {
    /// The runs marked, in the order they were marked: at most two.
    pub marked: RwSignal<Vec<String>>,
    /// A pair asked to open: `(run, A, B)`, taken by the row of `run`.
    pub open: RwSignal<Option<(String, String, String)>>,
    /// Each run's turn number, as Compare counts them.
    pub numbers: Memo<HashMap<String, usize>>,
}

impl TurnMarks {
    /// New marks for the chat of `ctx`; cleared when another chat opens.
    pub fn new(ctx: StudioCtx) -> Self {
        let marked = RwSignal::new(Vec::new());
        let numbers = Memo::new(move |_| {
            ctx.items.with(|items| {
                let said: Vec<(Option<String>, Option<Option<String>>)> = items
                    .iter()
                    .map(|it| match &it.kind {
                        ItemKind::User(text) => (Some(text.clone()), None),
                        // Tracked: a turn sent here joins `items` with no
                        // run, which it gets later without `items` changing
                        // (#632 review). The memo's equality keeps the
                        // turn's stream from reaching the cards.
                        ItemKind::Assistant(turn) => (None, Some(turn.with(|t| t.run_id.clone()))),
                    })
                    .collect();
                chat_turns(said.iter().map(|(user, turn)| match (user, turn) {
                    (Some(text), _) => Said::User(text),
                    (None, Some(run)) => Said::Turn(run.as_deref()),
                    (None, None) => Said::Turn(None),
                }))
                .into_iter()
                .map(|(run, (n, _))| (run, n))
                .collect()
            })
        });
        Effect::new(move |_| {
            ctx.conversation_id.track();
            marked.set(Vec::new());
        });
        Self {
            marked,
            open: RwSignal::new(None),
            numbers,
        }
    }
}

/// The marks after a click on `run`'s preview: off when it was marked;
/// else added, and the oldest goes when two were.
#[must_use]
pub fn toggled(marked: &[String], run: &str) -> Vec<String> {
    if marked.iter().any(|m| m == run) {
        return marked.iter().filter(|m| *m != run).cloned().collect();
    }
    let mut out: Vec<String> = marked.iter().rev().take(1).rev().cloned().collect();
    out.push(run.to_owned());
    out
}

/// The two marked turns as `(A, B)`, earlier turn first, each with its
/// number; `None` unless two marked turns are in the chat shown.
#[must_use]
pub fn marked_pair(
    marked: &[String],
    numbers: &HashMap<String, usize>,
) -> Option<((String, usize), (String, usize))> {
    let [a, b] = marked else { return None };
    let (na, nb) = (*numbers.get(a)?, *numbers.get(b)?);
    Some(if na <= nb {
        ((a.clone(), na), (b.clone(), nb))
    } else {
        ((b.clone(), nb), (a.clone(), na))
    })
}

/// The frame of a turn's page after it, from Compare's `frameUrl`, without
/// the compare script: a preview runs no script.
#[must_use]
pub fn preview_src(frame_url: &str) -> String {
    let (path, query) = frame_url.split_once('?').unwrap_or((frame_url, ""));
    let rest: Vec<&str> = query
        .split('&')
        .filter(|kv| !kv.is_empty() && *kv != "compare=1")
        .collect();
    if rest.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", rest.join("&"))
    }
}

/// What the preview shows: not asked yet, a frame, or a plain box.
#[derive(Clone, PartialEq, Eq)]
enum Shown {
    Asking,
    Frame(String),
    Plain,
}

/// The preview of `run`'s page after the turn, and the button that marks
/// the turn. The frame loads only near the view.
#[component]
pub fn TurnThumb(run: String, page: Option<String>) -> impl IntoView {
    let marks = expect_context::<TurnMarks>();
    let tasks = Tasks::here();
    let shown = RwSignal::new(if page.is_some() {
        Shown::Asking
    } else {
        Shown::Plain
    });
    let asked = StoredValue::new(false);
    let url = page.map(|p| {
        format!(
            "/api/runs/{}/checkpoint/file?path={}&side=after&compare=1",
            api::seg(&run),
            api::seg(&p)
        )
    });
    let url = StoredValue::new(url);
    // Asked once, the first time the box comes near the view.
    let ask = move || {
        if asked.get_value() {
            return;
        }
        asked.set_value(true);
        let Some(u) = url.get_value() else { return };
        tasks.spawn(async move {
            let res = api::get::<TurnSideFile>(&u).await;
            shown.try_set(match res {
                Ok(f) if f.status == SideStatus::Present => f
                    .frame_url
                    .map_or(Shown::Plain, |f| Shown::Frame(preview_src(&f))),
                _ => Shown::Plain,
            });
        });
    };
    let run = StoredValue::new(run);
    let mark = move || {
        let run = run.get_value();
        marks.marked.with(|m| m.iter().position(|r| *r == run))
    };
    // "A" for the earlier marked turn, "B" for the later.
    let letter = move || {
        let run = run.get_value();
        let pair = marks
            .numbers
            .with(|n| marks.marked.with(|m| marked_pair(m, n)));
        match pair {
            Some((a, _)) if a.0 == run => Some("A"),
            Some(_) if mark().is_some() => Some("B"),
            _ => mark().map(|_| "A"),
        }
    };
    view! {
        <div class="turn-thumb" class:marked=move || mark().is_some() data-testid="turn-thumb"
            data-shown=move || match shown.get() { Shown::Asking => "asking", Shown::Frame(_) => "frame", Shown::Plain => "plain" }>
            {move || (shown.get() != Shown::Plain).then(|| view! {
                <Near>
                    {move || {
                        ask();
                        match shown.get() {
                            Shown::Frame(src) => Some(view! {
                                <iframe class="turn-thumb-frame" sandbox="" src=src tabindex="-1" title="" aria-hidden="true"></iframe>
                            }),
                            _ => None,
                        }
                    }}
                </Near>
            })}
            <button type="button" class="turn-thumb-pick" data-testid="turn-mark"
                aria-label=t(T::MarkTurn) data-tip=t(T::MarkTurn)
                aria-pressed=move || mark().is_some().to_string()
                on:click=move |_| {
                    let run = run.get_value();
                    marks.marked.update(|m| *m = toggled(m, &run));
                }></button>
            {move || letter().map(|l| view! { <span class="turn-thumb-badge" aria-hidden="true">{l}</span> })}
        </div>
    }
}

/// `⋯` of a turn card: Download of its one file, Copy, Branch from here.
/// The file opens from its name on the card.
#[component]
pub fn TurnMore(turn: RwSignal<AssistantTurn>, item_id: String) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let tasks = Tasks::here();
    let open = RwSignal::new(false);
    let item_id = StoredValue::new(item_id);
    let exists = move |path: &str| ctx.files.with(|f| f.iter().any(|x| x.path == path));
    let file = Memo::new(move |_| turn.with(super::chat_ops::result_file));
    view! {
        <MoreMenu open=open label=t(T::MoreActions) testid="turn-more" list_testid="turn-more-menu"
            small=true tip_left=true anchored=true>
            {move || file.get().filter(|(p, _)| exists(p)).map(|(path, _)| {
                let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                let raw = format!("{}/raw/{}", ctx.base(), api::file_path(&path));
                view! {
                    <a class="menu-item" role="menuitem" href=raw download=name data-testid="turn-file-download"
                        on:click=move |_| open.set(false)>
                        {icon(Glyph::Download)}{t(T::Download)}
                    </a>
                }
            })}
            // Focus back on `⋯`: the item goes with the menu.
            {menu_item(Glyph::Duplicate, t(T::CopyMessage), "copy-message", move |ev| {
                focus::to_menu_button(&ev);
                open.set(false);
                let text = turn.with_untracked(crate::guide::copy_text);
                tasks.spawn(async move {
                    if super::lib_ui::copy_text(&text).await.is_ok() {
                        ctx.notice.set(Some(t(T::CopiedMessage).to_owned()));
                    }
                });
            })}
            {menu_item(Glyph::Fork, t(T::Fork), "fork", move |_| {
                open.set(false);
                ctx.new_conversation(Some(item_id.get_value()));
            })}
        </MoreMenu>
    }
}

/// The bar above the composer once two turns are marked: "Compare turn 2
/// with turn 5", Compare and Clear.
#[component]
pub fn CompareMarked() -> impl IntoView {
    let marks = expect_context::<TurnMarks>();
    let pair = Memo::new(move |_| {
        marks
            .numbers
            .with(|n| marks.marked.with(|m| marked_pair(m, n)))
    });
    move || {
        pair.get().map(|((a, na), (b, nb))| {
            view! {
                <div class="compare-marked" role="group" data-testid="compare-marked"
                    aria-label=t(T::CompareTurn)>
                    {icon(Glyph::History)}
                    <span class="compare-marked-text">
                        {tf(T::CompareMarked, &[&na.to_string(), &nb.to_string()])}
                    </span>
                    <button type="button" class="btn small primary" data-testid="compare-marked-open"
                        on:click=move |_| {
                            marks.open.set(Some((
                                b.clone(),
                                point_id(&a, TurnSide::After),
                                point_id(&b, TurnSide::After),
                            )));
                        }>
                        {t(T::CompareTurn)}
                    </button>
                    <button type="button" class="btn small ghost" data-testid="compare-marked-clear"
                        on:click=move |_| {
                            marks.marked.set(Vec::new());
                            focus_composer();
                        }>
                        {t(T::ClearMarks)}
                    </button>
                </div>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_marks_or_unmarks_and_a_third_drops_the_oldest() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(toggled(&[], "r1"), s(&["r1"]));
        assert_eq!(toggled(&s(&["r1"]), "r2"), s(&["r1", "r2"]));
        assert_eq!(toggled(&s(&["r1", "r2"]), "r1"), s(&["r2"]));
        assert_eq!(toggled(&s(&["r1", "r2"]), "r3"), s(&["r2", "r3"]));
    }

    #[test]
    fn the_pair_is_the_earlier_turn_first_and_needs_both_in_the_chat() {
        let numbers: HashMap<String, usize> = [("r2".to_owned(), 2), ("r5".to_owned(), 5)].into();
        let pair = |m: &[&str]| {
            marked_pair(
                &m.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>(),
                &numbers,
            )
        };
        let want = Some((("r2".to_owned(), 2), ("r5".to_owned(), 5)));
        assert_eq!(pair(&["r5", "r2"]), want);
        assert_eq!(pair(&["r2", "r5"]), want);
        assert_eq!(pair(&["r2"]), None);
        // A turn of another chat (a mark left from before) is no pair.
        assert_eq!(pair(&["r2", "gone"]), None);
    }

    #[test]
    fn the_preview_frame_runs_no_compare_script() {
        assert_eq!(
            preview_src("/api/runs/r/checkpoint/after/s/index.html?compare=1"),
            "/api/runs/r/checkpoint/after/s/index.html"
        );
        assert_eq!(preview_src("/a/b.html?x=1&compare=1"), "/a/b.html?x=1");
        assert_eq!(preview_src("/a/b.html"), "/a/b.html");
    }
}
