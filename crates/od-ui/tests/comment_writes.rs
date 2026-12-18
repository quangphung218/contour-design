//! A comment load replaces the whole list. A local change to a comment (a
//! comment made, Detach, Remove, the statuses a send sets, a rename or
//! delete followed) shown while a load reads would be put back by its answer
//! (an agent's write reloads the comments at any time). So every change to
//! `StudioCtx::comments` goes through `begin_comment_write` (its write on
//! its way, closed by `end_comment_write`) or `comments_changed`; the load
//! itself and a few listed sites write the signal directly.
//!
//! This test finds every write to a `comments` signal (`update`, `set`,
//! `write`, their `try_` and `_untracked` forms, whitespace ignored) and
//! every copy of the signal into a variable, and checks each file's count
//! against [`KEPT`]: a new write fails here, and so does a listed one that
//! went away.

use std::collections::BTreeMap;
use std::path::Path;

/// `(file under src, writes, why it may write the list directly)`.
const KEPT: &[(&str, usize, &str)] = &[
    (
        "app/comments_panel.rs",
        2,
        "`load_comments` sets the list it read; `begin_comment_write` is the helper",
    ),
    (
        "app/studio.rs",
        1,
        "`open_conversation` empties the list of the conversation left, then loads",
    ),
    (
        "app/preview_comments.rs",
        1,
        "the comment made is pushed inside its write (begun before the POST, \
         ended right after the push)",
    ),
];

fn writes(text: &str) -> usize {
    let flat: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut n = 0;
    for owner in ["ctx", "self", "studio"] {
        // A copy of the signal into a variable would hide its writes.
        n += flat.matches(&format!("={owner}.comments;")).count();
        for op in ["update", "set", "write", "maybe_update"] {
            for form in [
                format!(".{op}("),
                format!(".{op}_untracked("),
                format!(".try_{op}("),
                format!(".try_{op}_untracked("),
            ] {
                n += flat.matches(&format!("{owner}.comments{form}")).count();
            }
        }
    }
    n
}

#[test]
fn every_local_comment_change_goes_through_its_write() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = BTreeMap::new();
    for file in crate::ui_src::rust_files(&src) {
        let n = writes(&std::fs::read_to_string(&file).unwrap());
        if n > 0 {
            found.insert(crate::ui_src::key(&src, &file), n);
        }
    }
    let kept: BTreeMap<String, usize> =
        KEPT.iter().map(|(f, n, _)| ((*f).to_owned(), *n)).collect();
    assert_eq!(
        found, kept,
        "a write to StudioCtx::comments outside begin_comment_write/comments_changed \
         (or a listed one gone): see the doc of this file"
    );
}

#[test]
fn the_scan_sees_every_way_to_write() {
    assert_eq!(writes("ctx.comments.update(|c| c.clear());"), 1);
    assert_eq!(writes("self\n    .comments\n    .set(list);"), 1);
    assert_eq!(writes("ctx.comments.try_update(|c| c.clear());"), 1);
    assert_eq!(writes("ctx.comments.set_untracked(v);"), 1);
    assert_eq!(writes("let list = ctx.comments;"), 1);
    assert_eq!(writes("ctx.comments.with(|c| c.len());"), 0);
    assert_eq!(writes("ctx.comments_sync.update_value(f);"), 0);
}
