//! A keep turn's row in the chat (#602): the project put at a point of
//! its turns. One row says which point, and how many files the keep wrote
//! and left; its Undo, Redo and Compare are a turn's (`undo_turn`), on the
//! keep's own run (`keep-<uuid>`). The daemon adds the row when the keep
//! writes (`POST /api/runs/{id}/keep`); it is never sent to an agent.

use super::chat_view::ItemKind;
use super::icons::{Glyph, icon};
use super::studio::StudioCtx;
use super::turn_compare::{Said, chat_turns};
use super::undo_turn::UndoTurn;
use crate::chat::AssistantTurn;
use crate::i18n::{T, t, tf};
use leptos::prelude::*;
use od_contracts::{MessageKeep, TurnSide};

/// The row's words: the point by its turn's number in the chat shown
/// (`turn`, as Compare names points: every agent or keep turn counted in
/// chat order), else as a turn of another chat.
#[must_use]
pub fn keep_label(keep: &MessageKeep, turn: Option<usize>) -> String {
    let after = keep.side == TurnSide::After;
    match turn {
        Some(n) => tf(
            if after {
                T::KeptAfterTurn
            } else {
                T::KeptBeforeTurn
            },
            &[&n.to_string()],
        ),
        None => t(if after {
            T::KeptAfterOther
        } else {
            T::KeptBeforeOther
        })
        .to_owned(),
    }
}

/// What the keep wrote and left.
#[must_use]
pub fn keep_counts(keep: &MessageKeep) -> String {
    tf(
        T::KeptCounts,
        &[&keep.written.to_string(), &keep.left.to_string()],
    )
}

/// The row of a keep turn: `turn` holds its `keep` (`AssistantTurn::keep`).
#[component]
pub fn KeepRow(turn: RwSignal<AssistantTurn>) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    // A keep's row never changes: what it kept is read once.
    let Some(keep) = turn.with_untracked(|t| t.keep.clone()) else {
        return ().into_any();
    };
    let keep = StoredValue::new(keep);
    // The point's turn number moves with the chat (a turn sent, a chat
    // loaded): counted as Compare counts.
    let label = Memo::new(move |_| {
        let run = keep.with_value(|k| k.run_id.clone());
        let number = ctx.items.with(|items| {
            let said: Vec<(Option<String>, Option<Option<String>>)> = items
                .iter()
                .map(|it| match &it.kind {
                    ItemKind::User(text) => (Some(text.clone()), None),
                    ItemKind::Assistant(turn) => {
                        (None, Some(turn.with_untracked(|t| t.run_id.clone())))
                    }
                })
                .collect();
            chat_turns(said.iter().map(|(user, turn)| match (user, turn) {
                (Some(text), _) => Said::User(text),
                (None, Some(run)) => Said::Turn(run.as_deref()),
                (None, None) => Said::Turn(None),
            }))
            .get(&run)
            .map(|(n, _)| *n)
        });
        keep.with_value(|k| keep_label(k, number))
    });
    view! {
        <div class="msg assistant keep-turn" data-testid="keep-msg">
            <p class="keep-turn-text">
                {icon(Glyph::History)}
                <span data-testid="keep-text">{move || label.get()}</span>
            </p>
            <p class="subtle small" data-testid="keep-counts">{keep.with_value(keep_counts)}</p>
            <div class="turn-result">
                <UndoTurn turn=turn/>
            </div>
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(side: TurnSide) -> MessageKeep {
        MessageKeep {
            run_id: "r7".into(),
            side,
            written: 3,
            left: 1,
        }
    }

    /// The row names the point by its turn's number, before or after; a
    /// point of a turn the chat shown does not hold is "of another chat".
    #[test]
    fn a_keep_row_names_its_point_by_turn_number() {
        assert_eq!(
            keep_label(&kept(TurnSide::After), Some(7)),
            "Kept the project as it was after turn 7"
        );
        assert_eq!(
            keep_label(&kept(TurnSide::Before), Some(2)),
            "Kept the project as it was before turn 2"
        );
        assert_eq!(
            keep_label(&kept(TurnSide::After), None),
            "Kept the project as it was after a turn of another chat"
        );
        assert_eq!(
            keep_counts(&kept(TurnSide::After)),
            "Files written: 3. Left as they were: 1."
        );
    }

    /// A keep row counts as a turn, as Compare counts it: the point of a
    /// turn after it has the number after it.
    #[test]
    fn a_keep_row_counts_as_a_turn() {
        let turns = chat_turns([
            Said::User("make it"),
            Said::Turn(Some("r1")),
            Said::Turn(Some("keep-a")),
            Said::User("again"),
            Said::Turn(Some("r2")),
        ]);
        assert_eq!(turns.get("keep-a").map(|t| t.0), Some(2));
        assert_eq!(turns.get("r2").map(|t| t.0), Some(3));
    }
}
