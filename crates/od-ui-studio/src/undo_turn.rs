//! "Undo this turn" and Redo under a finished turn (#525).
//!
//! The daemon keeps a checkpoint of each agent turn that changed a file
//! (`od_store::checkpoints`): `GET /api/runs/{id}/checkpoint` says what the
//! turn changed, `POST …/undo` and `…/redo` apply it. A file changed since
//! is left as it is and listed with why; the dialog shows that list once
//! the answer comes.

use super::api;
use super::icons::{Glyph, icon};
use super::lib_ui::Modal;
use super::studio::StudioCtx;
use super::tasks::Tasks;
use super::turn_compare::TurnCompare;
use super::visible;
use crate::chat::AssistantTurn;
use crate::i18n::{T, t, tf};
use leptos::prelude::*;
use od_contracts::{ChangeKind, CheckpointState, ErrorCode, SkipReason, TurnCheckpoint};

/// Times a checkpoint still `running` is asked again, `CLOSE_WAIT` apart.
const CLOSE_TRIES: usize = 10;
const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// Which way a click goes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    Undo,
    Redo,
}

/// The way the turn can go now: Undo while it stands as it ended (or an
/// undo was cut short), Redo once undone; none for a turn with nothing to
/// take back (every file over 25 MB or written by the app, #565), one
/// whose undo put nothing back (nothing to redo), or one that ran beside
/// another.
fn way_of(c: &TurnCheckpoint) -> Option<Way> {
    if c.overlapped || c.changes.iter().all(|ch| ch.too_large || ch.app_written) {
        return None;
    }
    match c.state {
        CheckpointState::Done | CheckpointState::Undoing => Some(Way::Undo),
        CheckpointState::Undone if c.undone.is_empty() => None,
        CheckpointState::Undone | CheckpointState::Redoing => Some(Way::Redo),
        CheckpointState::Running | CheckpointState::None => None,
    }
}

pub(crate) fn kind_text(kind: ChangeKind) -> &'static str {
    t(match kind {
        ChangeKind::Added => T::TurnAdded,
        ChangeKind::Modified => T::TurnModified,
        ChangeKind::Deleted => T::TurnDeleted,
    })
}

pub(crate) fn reason_text(reason: SkipReason) -> &'static str {
    t(match reason {
        SkipReason::ChangedSince => T::SkipChangedSince,
        SkipReason::WrittenByApp => T::SkipWrittenByApp,
        SkipReason::TooLarge => T::SkipTooLarge,
        _ => T::SkipFailed,
    })
}

/// What a refused undo or redo says, named by its own way (#596). The
/// daemon gives one set of reasons for both; the general one ("can no
/// longer be undone") is said as a redo's for a redo.
pub(crate) fn refusal(w: Way, e: &api::HttpError) -> String {
    match w {
        Way::Undo => api::failure(T::UndoTurnFailed, e),
        Way::Redo
            if e.code == Some(ErrorCode::TurnNotUndoable)
                && api::turn_refusal(e.params.get("reason").map(String::as_str))
                    == T::ErrTurnNotUndoable =>
        {
            tf(T::RedoTurnFailed, &[t(T::ErrTurnNotRedoable)])
        }
        Way::Redo => api::failure(T::RedoTurnFailed, e),
    }
}

/// The Undo (or Redo) button of a finished turn, and its dialog.
#[component]
pub fn UndoTurn(turn: RwSignal<AssistantTurn>) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let tasks = Tasks::here();
    let checkpoint = RwSignal::new(None::<TurnCheckpoint>);
    // The way the dialog is open for, kept while it is: the answer turns
    // the button to Redo, and the dialog must not be built again under it.
    let open = RwSignal::new(None::<Way>);
    let close_button = NodeRef::<leptos::html::Button>::new();
    let busy = RwSignal::new(false);
    // Compare open: `Some(None)` on the turn's own pair, else on the pair
    // marked in the chat (A, B).
    let comparing = RwSignal::new(None::<Option<(String, String)>>);
    let error = RwSignal::new(None::<String>);
    // The answer of the last undo or redo, shown in the dialog.
    let done = RwSignal::new(None::<(Way, TurnCheckpoint)>);
    // Taken anew each time the dialog closes: an answer that lands after
    // its dialog closed (Esc while it ran) updates the turn, never the
    // dialog opened next (its Confirm would be gone).
    let shown = StoredValue::new(0u32);
    // The run of a turn that ended; asked once it has.
    let ended =
        Memo::new(move |_| turn.with(|tn| tn.run_id.clone().filter(|_| !tn.state.is_live())));
    Effect::new(move |_| {
        let Some(run) = ended.get() else { return };
        let path = format!("/api/runs/{}/checkpoint", api::seg(&run));
        tasks.spawn(async move {
            // The daemon closes the checkpoint right after the turn's
            // `end` reached the chat: a record still `running` is asked
            // again, a few times.
            for _ in 0..CLOSE_TRIES {
                match api::get::<Option<TurnCheckpoint>>(&path).await {
                    Ok(Some(c)) if c.state == CheckpointState::Running => {
                        visible::pause(|shown| shown.then_some(CLOSE_WAIT)).await;
                    }
                    Ok(c) => return checkpoint.set(c),
                    Err(_) => return,
                }
            }
        });
    });
    let way = Memo::new(move |_| checkpoint.with(|c| c.as_ref().and_then(way_of)));
    let apply = move |w: Way| {
        let Some(run) = ended.get_untracked() else {
            return;
        };
        busy.set(true);
        error.set(None);
        let at = shown.get_value();
        let path = format!(
            "/api/runs/{}/{}",
            api::seg(&run),
            if w == Way::Undo { "undo" } else { "redo" }
        );
        let work = async move { api::post::<_, TurnCheckpoint>(&path, &()).await };
        tasks.spawn_then(work, move |res| {
            busy.set(false);
            let here = shown.get_value() == at;
            match res {
                Ok(c) => {
                    checkpoint.set(Some(c.clone()));
                    ctx.refresh_files();
                    if !here {
                        return;
                    }
                    done.set(Some((w, c)));
                    // Confirm went with the answer: focus stays in the
                    // dialog, on Close.
                    if let Some(b) = close_button.get_untracked() {
                        let _ = b.focus();
                    }
                }
                Err(e) if here => error.set(Some(if e.project_missing() {
                    ctx.failed(&e)
                } else {
                    refusal(w, &e)
                })),
                Err(_) => {}
            }
        });
    };
    let close = move || {
        shown.update_value(|n| *n = n.wrapping_add(1));
        open.set(None);
        done.set(None);
        error.set(None);
    };
    // A pair marked in the chat (#620) opens here when this is its later
    // turn: the row's own checkpoint and tasks, as its own Compare.
    if let Some(marks) = use_context::<super::turn_card::TurnMarks>() {
        Effect::new(move |_| {
            let Some((run, a, b)) = marks.open.get() else {
                return;
            };
            if ended.get_untracked().as_deref() == Some(run.as_str()) {
                marks.open.set(None);
                comparing.set(Some(Some((a, b))));
            }
        });
    }
    view! {
        // Compare (#599) with its words, so it is seen on every turn
        // (#620); reads only, so open while a run goes. Then one icon
        // button whose way follows the turn: the dialog gives focus back
        // to it when it closes, after an undo too.
        <Show when=move || way.with(Option::is_some)>
            <button class="btn ghost small" data-testid="compare-turn"
                on:click=move |_| comparing.set(Some(None))>
                {icon(Glyph::History)}{t(T::CompareTurn)}
            </button>
            <button class="icon-btn small" data-testid=move || if way.get() == Some(Way::Redo) { "redo-turn" } else { "undo-turn" }
                aria-label=move || t(if way.get() == Some(Way::Redo) { T::RedoTurn } else { T::UndoTurn })
                data-tip=move || t(if way.get() == Some(Way::Redo) { T::RedoTurn } else { T::UndoTurn })
                disabled=move || ctx.live_run.with(Option::is_some)
                on:click=move |_| open.set(way.get_untracked())>
                {move || icon(if way.get() == Some(Way::Redo) { Glyph::Redo } else { Glyph::Restore })}
            </button>
        </Show>
        {move || comparing.get().and_then(|start| ended.get_untracked().map(|run| view! {
            <TurnCompare run=run checkpoint=checkpoint row=tasks start=start
                on_close=Callback::new(move |()| comparing.set(None))/>
        }))}
        {move || open.get().map(|w| {
                let title = t(if w == Way::Undo { T::UndoTurn } else { T::RedoTurn }).to_owned();
                let body = t(if w == Way::Undo { T::UndoTurnBody } else { T::RedoTurnBody }).to_owned();
                view! {
                    <Modal title=title subtitle=body glyph=if w == Way::Undo { Glyph::Restore } else { Glyph::Redo }
                        testid="undo-turn-dialog" initial_focus="[data-testid=undo-turn-cancel]"
                        on_close=Callback::new(move |()| close())>
                        <div class="dialog-body">
                            <ul class="undo-turn-files" data-testid="undo-turn-files">
                                {move || checkpoint.with(|c| c.iter().flat_map(|c| c.changes.iter()).map(|ch| view! {
                                    <li data-path=ch.path.clone()>
                                        <span class="muted">{kind_text(ch.kind)}</span>" "<code>{ch.path.clone()}</code>
                                        {ch.too_large.then(|| view! {
                                            " "<span class="muted" data-testid="undo-turn-too-large">{t(T::SkipTooLarge)}</span>
                                        })}
                                    </li>
                                }).collect_view())}
                            </ul>
                            {move || done.with(|d| d.as_ref().map(|(w, c)| {
                                let head = t(if *w == Way::Undo { T::TurnUndone } else { T::TurnRedone });
                                let skipped = c.skipped.clone();
                                view! {
                                    <p role="status" data-testid="undo-turn-done">{head}</p>
                                    {(!skipped.is_empty()).then(|| view! {
                                        <p>{t(T::TurnFilesLeft)}</p>
                                        <ul data-testid="undo-turn-skipped">
                                            {skipped.into_iter().map(|s| view! {
                                                <li data-path=s.path.clone()><code>{s.path.clone()}</code>" "<span class="muted">{reason_text(s.reason)}</span></li>
                                            }).collect_view()}
                                        </ul>
                                    })}
                                }
                            }))}
                            {move || error.get().map(|e| view! { <p class="error-text" role="alert">{e}</p> })}
                        </div>
                        <div class="dialog-foot">
                            <button class="btn ghost" data-testid="undo-turn-cancel" node_ref=close_button on:click=move |_| close()>
                                {move || t(if done.with(Option::is_some) { T::Close } else { T::Cancel })}
                            </button>
                            <Show when=move || done.with(Option::is_none)>
                                <button class="btn primary" data-testid="undo-turn-confirm"
                                    disabled=move || busy.get() || ctx.live_run.with(Option::is_some)
                                    on:click=move |_| apply(w)>
                                    {move || busy.get().then(|| view! { <span class="spinner on-accent"></span> })}
                                    {t(if w == Way::Undo { T::Undo } else { T::Redo })}
                                </button>
                            </Show>
                        </div>
                    </Modal>
                }
        })}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use od_contracts::CheckpointChange;

    fn cp(state: CheckpointState, changes: usize, overlapped: bool) -> TurnCheckpoint {
        TurnCheckpoint {
            run_id: "r".into(),
            project_id: "p".into(),
            state,
            reason: None,
            overlapped,
            changes: (0..changes)
                .map(|i| CheckpointChange {
                    path: format!("f{i}"),
                    kind: ChangeKind::Modified,
                    app_written: false,
                    too_large: false,
                    changed_since: false,
                    missing_blob: false,
                })
                .collect(),
            undone: (0..changes).map(|i| format!("f{i}")).collect(),
            skipped: Vec::new(),
        }
    }

    #[test]
    fn a_turn_offers_undo_or_redo_only_when_it_can_go_that_way() {
        use CheckpointState as S;
        assert!(way_of(&cp(S::Done, 1, false)) == Some(Way::Undo));
        assert!(way_of(&cp(S::Undoing, 1, false)) == Some(Way::Undo));
        assert!(way_of(&cp(S::Undone, 1, false)) == Some(Way::Redo));
        assert!(way_of(&cp(S::Redoing, 1, false)) == Some(Way::Redo));
        assert!(way_of(&cp(S::Running, 1, false)).is_none());
        assert!(way_of(&cp(S::None, 1, false)).is_none());
        assert!(way_of(&cp(S::Done, 0, false)).is_none());
        assert!(way_of(&cp(S::Done, 1, true)).is_none());
    }

    /// #565: a turn whose every file is over 25 MB or written by the app
    /// has nothing to undo; one with a small file too still offers Undo. #569: an undo that put
    /// nothing back leaves nothing to redo.
    #[test]
    fn a_turn_with_nothing_to_take_back_offers_neither_way() {
        use CheckpointState as S;
        let mut large = cp(S::Done, 2, false);
        for ch in &mut large.changes {
            ch.too_large = true;
        }
        assert!(way_of(&large).is_none());
        large.changes[1].too_large = false;
        assert!(way_of(&large) == Some(Way::Undo));
        // One over 25 MB, one the app wrote: neither is ever put back.
        large.changes[1].app_written = true;
        assert!(way_of(&large).is_none());
        let mut empty = cp(S::Undone, 1, false);
        empty.undone.clear();
        assert!(way_of(&empty).is_none());
    }

    fn refused(reason: &str) -> api::HttpError {
        api::HttpError {
            status: 409,
            code: Some(ErrorCode::TurnNotUndoable),
            message: format!("this turn cannot be undone now ({reason})"),
            request_id: None,
            params: [("reason".to_owned(), reason.to_owned())].into(),
        }
    }

    /// #596: a refused Redo says it could not redo the turn, never undo,
    /// for every reason the daemon gives; an Undo still says undo.
    #[test]
    fn a_refusal_names_the_way_that_was_refused() {
        let changed = t(T::ErrTurnChangedSince);
        assert_eq!(
            refusal(Way::Redo, &refused("changed_since")),
            tf(T::RedoTurnFailed, &[changed])
        );
        assert_eq!(
            refusal(Way::Undo, &refused("changed_since")),
            tf(T::UndoTurnFailed, &[changed])
        );
        assert_eq!(
            refusal(Way::Redo, &refused("running")),
            tf(T::RedoTurnFailed, &[t(T::ErrTurnRunning)])
        );
        // The general reason names the way too.
        for reason in ["state", "skipped", "linked", "error", "none"] {
            assert_eq!(
                refusal(Way::Redo, &refused(reason)),
                tf(T::RedoTurnFailed, &[t(T::ErrTurnNotRedoable)]),
                "{reason}"
            );
            assert_eq!(
                refusal(Way::Undo, &refused(reason)),
                tf(T::UndoTurnFailed, &[t(T::ErrTurnNotUndoable)]),
                "{reason}"
            );
        }
        assert!(t(T::RedoTurnFailed).starts_with("Could not redo"));
    }
}
