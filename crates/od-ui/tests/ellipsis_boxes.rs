//! `text-overflow: ellipsis` draws its "…" only in a block container: on a
//! flex or grid box the text is an anonymous flex or grid item, which the
//! box cuts mid-letter with no ellipsis (#595: the project card's kind and
//! path, the Library rows, the skill suggestion). Wrap the text in its own
//! element with the ellipsis (`.truncate`), and give the box `overflow:
//! hidden` only.
//!
//! Source scan of every stylesheet in `index.html`: a rule that sets both
//! `text-overflow: ellipsis` and `display: flex | inline-flex | grid |
//! inline-grid`; or a rule of one compound (`.K`, `.K:hover`, no
//! combinator: it matches every element with `K`) that sets the ellipsis
//! when a class string of the UI source puts `K` beside a class whose own
//! rule (`.W { … }`) makes the box flex or grid (`"chip comment-chip"`).
//! An ellipsis on a flex box set by a selector with a combinator (`.meta >
//! span`, `.bar .mono`) is left to `e2e/clip-sweep.e2e.mjs`, which reads
//! the computed style: which elements it matches depends on where they sit.

use std::fs;
use std::path::Path;

use super::focus_rings::{rules, stylesheets};
use super::ui_src::rust_files;

/// The value of each `prop` declaration in `body`, in order, lowercased.
fn values(body: &str, prop: &str) -> Vec<String> {
    body.split(';')
        .filter_map(|d| {
            let (name, value) = d.split_once(':')?;
            (name.trim().eq_ignore_ascii_case(prop))
                .then(|| value.replace("!important", "").trim().to_ascii_lowercase())
        })
        .collect()
}

fn cuts_with_ellipsis(body: &str) -> bool {
    values(body, "text-overflow")
        .iter()
        .any(|v| v.split_whitespace().any(|w| w == "ellipsis"))
}

fn is_flex_or_grid(body: &str) -> bool {
    values(body, "display")
        .last()
        .is_some_and(|v| matches!(v.as_str(), "flex" | "inline-flex" | "grid" | "inline-grid"))
}

fn one_line(sel: &str) -> String {
    sel.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The selectors of `css` whose rule cuts with an ellipsis that never shows.
fn hidden_ellipses(css: &str) -> Vec<String> {
    rules(css)
        .into_iter()
        .filter(|(_, body)| cuts_with_ellipsis(body) && is_flex_or_grid(body))
        .map(|(sel, _)| one_line(&sel))
        .collect()
}

/// The classes of `sel` when it is one compound (no combinator), `:not(…)`
/// and the like left out; none for a selector with a combinator.
fn compound_classes(sel: &str) -> Vec<String> {
    let mut depth = 0;
    let mut last = String::new();
    for c in sel.trim().chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ' ' | '>' | '+' | '~' if depth == 0 => return Vec::new(),
            _ if depth == 0 => last.push(c),
            _ => {}
        }
    }
    last.split('.')
        .skip(1)
        .map(|c| c.split(':').next().unwrap_or("").to_string())
        .filter(|c| !c.is_empty())
        .collect()
}

/// Each one-compound ellipsis rule over a class that the UI source puts
/// beside a flex or grid class, as "selector (on .W)".
fn ellipses_beside_flex(css: &[(String, String)], source: &[String]) -> Vec<String> {
    // `.W { display: flex }`: one class, nothing else in the selector.
    let flex: Vec<String> = css
        .iter()
        .filter(|(_, body)| is_flex_or_grid(body))
        .flat_map(|(list, _)| {
            list.split(',')
                .map(str::trim)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|sel| {
            sel.strip_prefix('.').is_some_and(|c| {
                !c.is_empty()
                    && c.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            })
        })
        .map(|sel| sel[1..].to_string())
        .collect();
    let mut out = Vec::new();
    for (list, _) in css.iter().filter(|(_, body)| cuts_with_ellipsis(body)) {
        for sel in list.split(',') {
            let on = compound_classes(sel);
            let hit = source
                .iter()
                .flat_map(|text| text.split(['"', '\n']))
                .find_map(|words| {
                    let words: Vec<&str> = words.split_whitespace().collect();
                    on.iter()
                        .all(|k| words.contains(&k.as_str()))
                        .then_some(())?;
                    words
                        .iter()
                        .find(|w| {
                            !on.contains(&(**w).to_string()) && flex.contains(&(**w).to_string())
                        })
                        .copied()
                });
            if let (false, Some(w)) = (on.is_empty(), hit) {
                out.push(format!("{} (on .{w})", one_line(sel)));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn no_rule_sets_an_ellipsis_on_a_flex_or_grid_box() {
    let sheets = stylesheets();
    assert!(sheets.len() >= 4, "read only {} stylesheets", sheets.len());
    let found: Vec<String> = sheets
        .iter()
        .flat_map(|(file, css)| {
            hidden_ellipses(css)
                .into_iter()
                .map(move |sel| format!("{file}: `{sel}`"))
        })
        .collect();
    let css: Vec<(String, String)> = sheets.iter().flat_map(|(_, c)| rules(c)).collect();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let source: Vec<String> = rust_files(&src)
        .iter()
        .map(|p| fs::read_to_string(p).expect("a UI source"))
        .collect();
    let found: Vec<String> = found
        .into_iter()
        .chain(ellipses_beside_flex(&css, &source))
        .collect();
    assert!(
        found.is_empty(),
        "text-overflow: ellipsis on a flex or grid box draws no \"…\"; wrap the text \
         in an element with the ellipsis (`.truncate`):\n{}",
        found.join("\n")
    );
}

#[test]
fn the_scan_finds_an_ellipsis_on_a_class_beside_a_flex_class() {
    let source = vec![r#"<span class="chip comment-chip" title=x>"#.to_string()];
    let found = |css: &str| ellipses_beside_flex(&rules(css), &source);
    let chip = ".chip { display: inline-flex; gap: 4px }";
    assert_eq!(
        found(&format!(
            "{chip} .comment-chip {{ overflow: hidden; text-overflow: ellipsis }}"
        )),
        [".comment-chip (on .chip)"]
    );
    assert_eq!(
        found(&format!(
            "{chip} .x, .comment-chip:hover {{ text-overflow: ellipsis }}"
        )),
        [".comment-chip:hover (on .chip)"]
    );
    // Not beside it in the source, not flex, a flex rule that is not the
    // class alone, a selector with a combinator (it may match another
    // element with the class).
    assert!(found(&format!("{chip} .other {{ text-overflow: ellipsis }}")).is_empty());
    assert!(found(".chip { display: block } .comment-chip { text-overflow: ellipsis }").is_empty());
    assert!(
        found(".x .chip { display: flex } .comment-chip { text-overflow: ellipsis }").is_empty()
    );
    assert!(
        found(&format!(
            "{chip} .comment-chip > span {{ text-overflow: ellipsis }}"
        ))
        .is_empty()
    );
    assert!(
        found(&format!(
            "{chip} .bar .comment-chip {{ text-overflow: ellipsis }}"
        ))
        .is_empty()
    );
}

#[test]
fn the_scan_finds_each_ellipsis_on_a_flex_or_grid_box() {
    for display in ["flex", "inline-flex", "grid", "inline-grid", "FLEX"] {
        let css =
            format!(".a {{ display: {display}; overflow: hidden; text-overflow: ellipsis; }}");
        assert_eq!(hidden_ellipses(&css), [".a"], "{display}");
    }
    // In @media, in a list, on many lines, `!important`, the two-value form.
    assert_eq!(
        hidden_ellipses(
            "@media (min-width: 1px) { .a .b { text-overflow: ellipsis; display: flex } }"
        ),
        [".a .b"]
    );
    assert_eq!(
        hidden_ellipses(
            ".a,\n.b {\n  display:inline-flex;\n  text-overflow:\n    ellipsis !important;\n}"
        ),
        [".a, .b"]
    );
    assert_eq!(
        hidden_ellipses(".a { display: grid; text-overflow: clip ellipsis }"),
        [".a"]
    );
    // A block box, a flex box with no ellipsis, the last display wins, a
    // comment, an ellipsis on the flex box's child.
    assert!(hidden_ellipses(".a { display: block; text-overflow: ellipsis }").is_empty());
    assert!(hidden_ellipses(".a { display: flex; overflow: hidden }").is_empty());
    assert!(
        hidden_ellipses(".a { display: flex; display: block; text-overflow: ellipsis }").is_empty()
    );
    assert!(hidden_ellipses("/* .a { display: flex; text-overflow: ellipsis } */").is_empty());
    assert!(hidden_ellipses(".a { display: flex } .a > .b { text-overflow: ellipsis }").is_empty());
}
