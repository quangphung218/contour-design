//! `flex-basis: content` (alone or in the `flex` shorthand) is read as
//! `auto` by WebKit, the desktop app's engine: a box with a `width` takes
//! that width as its basis, not its content's size. Chromium, where the e2e
//! mostly run, sizes it to its content (#619: the Studio's tab list stayed
//! one tab's room in WKWebView, `index.html` cut to "…tml"). Write
//! `max-content`, which both engines read the same.
//!
//! Source scan of every stylesheet in `index.html`.

use super::focus_rings::{rules, stylesheets};

/// The selectors of `css` whose `flex` or `flex-basis` uses `content`.
fn content_bases(css: &str) -> Vec<String> {
    rules(css)
        .into_iter()
        .filter(|(_, body)| {
            body.split(';').any(|d| {
                d.split_once(':').is_some_and(|(name, value)| {
                    matches!(
                        name.trim().to_ascii_lowercase().as_str(),
                        "flex" | "flex-basis"
                    ) && value
                        .replace("!important", "")
                        .split_whitespace()
                        .any(|w| w.eq_ignore_ascii_case("content"))
                })
            })
        })
        .map(|(sel, _)| sel.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn no_rule_sets_flex_basis_content() {
    let sheets = stylesheets();
    assert!(sheets.len() >= 4, "read only {} stylesheets", sheets.len());
    let found: Vec<String> = sheets
        .iter()
        .flat_map(|(file, css)| {
            content_bases(css)
                .into_iter()
                .map(move |sel| format!("{file}: `{sel}`"))
        })
        .collect();
    assert!(
        found.is_empty(),
        "WebKit reads `flex-basis: content` as `auto` (the width); write `max-content`:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_scan_finds_content_in_flex_and_flex_basis() {
    assert_eq!(
        content_bases(".a { flex: 0 1 content; width: 9px } .b { flex-basis: CONTENT }"),
        [".a", ".b"]
    );
    assert_eq!(
        content_bases("@media (x) { .c { flex: content !important } }"),
        [".c"]
    );
    assert!(
        content_bases(
            ".a { flex: 0 1 max-content } .b { flex-basis: fit-content } \
         .c { align-content: center; justify-content: space-between } \
         .d::before { content: \"\" }"
        )
        .is_empty()
    );
}
