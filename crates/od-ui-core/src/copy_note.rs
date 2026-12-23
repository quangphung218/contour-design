//! What a project's copy does not hold (#662), kept in `sessionStorage`
//! under the copy's id until a screen says it: the Studio opens the copy
//! with a full load, and the user may leave Projects while the daemon
//! still copies.

use crate::i18n::{T, tf};
use od_contracts::DuplicateProjectResponse;

/// How many paths the message names; the rest is a count.
const NAMED: usize = 3;

fn key(id: &str) -> String {
    format!("od.copy-note.{id}")
}

fn session() -> Option<web_sys::Storage> {
    web_sys::window()?.session_storage().ok()?
}

/// Keeps the note of the copy `res` names; nothing when it is whole.
pub fn keep(res: &DuplicateProjectResponse) {
    if let Some(left) = &res.left_out
        && let Some(s) = session()
    {
        let _ = s.set_item(
            &key(&res.project.id),
            &tf(T::NotInCopy, &[&left.list(NAMED)]),
        );
    }
}

/// The note kept for the copy `id`, once.
#[must_use]
pub fn take(id: &str) -> Option<String> {
    let s = session()?;
    let note = s.get_item(&key(id)).ok()??;
    let _ = s.remove_item(&key(id));
    Some(note)
}
