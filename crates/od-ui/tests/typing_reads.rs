//! `Tools::typing` empty is no proof that no text is typed in the page
//! (invariant 18 of `CLAUDE.md`, #713): Chromium runs a press before the
//! messages the bridge sent earlier, so a text typed while the app was busy
//! was dropped by the code that took "none typed" for true.
//!
//! This test finds every use of the signal `.typing` and every call of a
//! helper that only says whether a text is typed ([`HELPERS`]), and checks
//! each function's count against [`KEPT`], which says why an empty value
//! loses no text there. A new use fails here, and so does a listed one that
//! went away. Comments and strings do not count. Taking the signal out of
//! `Tools` by a pattern (`let Tools { typing, .. }`) fails too: the scan
//! could not see its reads.

use crate::timer_loops::{block_end, code, enclosing_fn, words};
use std::collections::BTreeMap;
use std::path::Path;

/// The functions that hand on what `typing` says.
const HELPERS: &[&str] = &[
    "text_pending",
    "typing_file",
    "text_unsaved",
    "after_typing",
    "holds_reload",
];

/// `(file under src, enclosing fn, uses, why an empty value loses no text)`.
const KEPT: &[(&str, &str, usize, &str)] = &[
    (
        "app/preview_tools.rs",
        "typing_now",
        1,
        "only shows the line about typing in the edit strip, in place of its controls",
    ),
    (
        "app/edit_strip.rs",
        "StripHead",
        1,
        "only draws Undo on or off (`text_pending`)",
    ),
    (
        "app/preview_tools.rs",
        "typing_moved",
        2,
        "renames the text known; `late_texts` gives one read later the new name",
    ),
    (
        "app/preview_tools.rs",
        "text_pending",
        1,
        "only draws Undo on or off; the press itself reads the messages first (`manual_history`)",
    ),
    (
        "app/preview_tools.rs",
        "typing_file",
        1,
        "names the file in the leave guard; the text is written all the same (`page_left`)",
    ),
    (
        "app/preview_tools.rs",
        "tools_ready",
        3,
        "the text known gets the key that came; one not known yet comes with its own message",
    ),
    (
        "app/preview_tools.rs",
        "on_typing",
        4,
        "takes the bridge's message itself: this is where the value comes from",
    ),
    (
        "app/preview_tools.rs",
        "after_typing",
        1,
        "`false` is not final: `manual_history` asks again once the messages are read",
    ),
    (
        "app/preview_tools.rs",
        "text_unsaved",
        1,
        "holds a reload back; a reload let through hands the text over (`page_left`)",
    ),
    (
        "app/preview_tools.rs",
        "holds_reload",
        1,
        "a reload let through hands the text over (`page_left`)",
    ),
    (
        "app/preview_tools.rs",
        "release_reload",
        1,
        "a reload let through hands the text over (`page_left`)",
    ),
    (
        "app/preview_tools.rs",
        "rescue_typing",
        2,
        "runs once the messages are read (the page loaded itself again), or when it does not answer",
    ),
    (
        "app/preview_tools.rs",
        "page_left",
        1,
        "adds the last messages of the page that went to what is known (`late_texts`)",
    ),
    (
        "app/preview_tools.rs",
        "source_print",
        1,
        "only words a read; the bridge says that a text is typed before it answers the inspect that shows it",
    ),
    (
        "app/manual_edit.rs",
        "manual_history",
        2,
        "asks at once, and again after a timer that runs once the messages are read",
    ),
    (
        "app/preview_comments.rs",
        "unsent_files",
        1,
        "names the file in the leave guard; the text is written all the same (`page_left`)",
    ),
    (
        "app/studio.rs",
        "reload_preview",
        1,
        "a reload let through hands the text over (`page_left`)",
    ),
];

/// The uses in `s` (comments and strings blanked): where each one starts.
fn uses(s: &str) -> Vec<usize> {
    let field = words(s, "typing").filter(|&i| {
        // `x.typing`, not a call `x.typing()` nor a variable of that name.
        s[..i].trim_end().ends_with('.')
            && !s[..i].trim_end().ends_with("..")
            && !s[i + "typing".len()..].trim_start().starts_with('(')
    });
    let calls = HELPERS.iter().flat_map(|f| {
        // Also handed on uncalled (`StudioCtx::text_unsaved`).
        words(s, f).filter(|&i| !s[..i].trim_end().ends_with("fn"))
    });
    field.chain(calls).collect()
}

/// `Tools` taken apart with its `typing`.
fn taken_apart(s: &str) -> bool {
    words(s, "Tools").any(|i| {
        let rest = &s[i + "Tools".len()..];
        let Some(open) = rest.find(|c: char| !c.is_whitespace()) else {
            return false;
        };
        if !rest[open..].starts_with('{') {
            return false;
        }
        let end = block_end(rest, open);
        // A pattern is followed by `=`, `|`, `:`, `,` or `)`; the struct's
        // declaration and a `Tools { … }` made are not.
        let after = rest[end..].trim_start();
        let pattern = after.starts_with(['=', '|', ':', ',', ')']);
        let declared = s[..i].trim_end().ends_with("struct");
        pattern && !declared && words(&rest[open..end], "typing").next().is_some()
    })
}

fn scan(files: &[(String, String)]) -> (BTreeMap<(String, String), usize>, Vec<String>) {
    let mut found = BTreeMap::new();
    let mut hidden = Vec::new();
    for (file, src) in files {
        let s = code(src);
        for at in uses(&s) {
            *found
                .entry((file.clone(), enclosing_fn(&s, at)))
                .or_insert(0) += 1;
        }
        if taken_apart(&s) {
            hidden.push(file.clone());
        }
    }
    (found, hidden)
}

#[test]
fn no_code_takes_an_empty_typing_for_no_text() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files: Vec<_> = crate::ui_src::rust_files(&src)
        .iter()
        .map(|p| {
            (
                crate::ui_src::key(&src, p),
                std::fs::read_to_string(p).unwrap(),
            )
        })
        .collect();
    let (found, hidden) = scan(&files);
    assert!(hidden.is_empty(), "`Tools` taken apart: {hidden:?}");
    let kept: BTreeMap<(String, String), usize> = KEPT
        .iter()
        .map(|(f, n, c, _)| (((*f).to_owned(), (*n).to_owned()), *c))
        .collect();
    assert_eq!(
        found, kept,
        "a use of `Tools::typing` not listed (or a listed one gone). Empty does not say that \
         no text is typed: read the last messages first (`page_left`, `manual_history`), then \
         list it in KEPT with why no text is lost"
    );
}

#[test]
fn every_kept_use_says_why() {
    for (file, f, n, why) in KEPT {
        assert!(*n > 0 && why.len() > 20, "{file} {f}: say why");
    }
}

#[test]
fn the_scan_sees_every_way_to_read() {
    let one = |src: &str| {
        let (found, hidden) = scan(&[("x.rs".to_owned(), src.to_owned())]);
        (found.values().sum::<usize>(), hidden.len())
    };
    let cases: &[(&str, (usize, usize))] = &[
        ("fn a() { tools.typing.with(Option::is_none) }", (1, 0)),
        (
            "fn a() { self\n    .tools\n    // now\n    .typing\n    .get() }",
            (1, 0),
        ),
        ("fn a() { let t = tools.typing; }", (1, 0)),
        ("fn a() { f(&ctx.tools.typing) }", (1, 0)),
        ("fn a() { if !self.text_unsaved() { drop_it() } }", (1, 0)),
        ("fn a() { ctx.map(StudioCtx::text_unsaved) }", (1, 0)),
        ("fn a() { ctx.after_typing(true); }", (1, 0)),
        ("fn a() { let Tools { typing, .. } = tools; }", (0, 1)),
        (
            "fn a() { let Tools { typing: t, busy } = ctx.tools; }",
            (0, 1),
        ),
        ("fn a(Tools { typing, .. }: Tools) {}", (0, 1)),
        // Not reads of it.
        (
            "struct Tools { typing: RwSignal<Option<Typing>>, } fn a() {}",
            (0, 0),
        ),
        ("fn a() { Tools { typing: RwSignal::new(None) } }", (0, 0)),
        ("fn a() { tools.typing_early.get(); }", (0, 0)),
        ("fn a() { typing.get(); s.typing(1); }", (0, 0)),
        ("fn text_unsaved() {} // tools.typing", (0, 0)),
        ("fn a() { log(\"tools.typing\"); }", (0, 0)),
    ];
    for (src, want) in cases {
        assert_eq!(one(src), *want, "{src}");
    }
}
