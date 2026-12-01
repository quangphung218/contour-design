//! Every `data-tip` shows in the app's one tooltip box (`src/app/tooltip.rs`),
//! a child of `body`. A tip drawn by CSS on the element itself (`::after`
//! with `attr(data-tip)`) is cut by any scroller or clipped bar around it:
//! the sidebar's rail and the tab bar hid theirs (#426). Source scan of
//! every stylesheet: no rule draws a tip on a `data-tip` element.

use std::fs;
use std::path::Path;

/// The rules of `css` as (selector, body), comments left out.
fn rules(css: &str) -> Vec<(String, String)> {
    let mut text = String::new();
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        text.push_str(&rest[..start]);
        rest = rest[start + 2..]
            .find("*/")
            .map_or("", |end| &rest[start + 2 + end + 2..]);
    }
    text.push_str(rest);
    // Blocks nest (`@media { a { … } }`): the selector is what comes before
    // each `{` since the last `{`, `}` or `;`.
    let mut out = Vec::new();
    let mut open: Vec<(String, usize)> = Vec::new();
    let mut since = 0;
    for (i, c) in text.char_indices() {
        match c {
            '{' => {
                open.push((text[since..i].trim().to_string(), i + 1));
                since = i + 1;
            }
            '}' => {
                if let Some((selector, from)) = open.pop() {
                    out.push((selector, text[from..i].to_string()));
                }
                since = i + 1;
            }
            ';' => since = i + 1,
            _ => {}
        }
    }
    out
}

/// What is wrong with a rule, if anything.
fn draws_a_tip(selector: &str, body: &str) -> Option<&'static str> {
    if body.contains("attr(data-tip") {
        return Some("takes its text from attr(data-tip)");
    }
    let pseudo = selector.split(',').any(|s| {
        let s = s.to_ascii_lowercase();
        s.contains("data-tip") && (s.contains(":after") || s.contains(":before"))
    });
    pseudo.then_some("styles a ::after/::before of a data-tip element")
}

#[test]
fn no_stylesheet_draws_a_tooltip_on_its_element() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("styles");
    let mut found = Vec::new();
    let mut files = 0;
    for entry in fs::read_dir(&dir).expect("styles folder") {
        let path = entry.expect("styles entry").path();
        if path.extension().is_none_or(|e| e != "css") {
            continue;
        }
        files += 1;
        let css = fs::read_to_string(&path).expect("read a stylesheet");
        for (selector, body) in rules(&css) {
            if let Some(why) = draws_a_tip(&selector, &body) {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                found.push(format!("{name}: `{selector}` {why}"));
            }
        }
    }
    assert!(
        files >= 4,
        "read only {files} stylesheets in {}",
        dir.display()
    );
    assert!(
        found.is_empty(),
        "tips show in the one tooltip box (src/app/tooltip.rs), not on their element:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_scan_finds_each_way_of_writing_a_tip() {
    let caught = |css: &str| rules(css).iter().any(|(s, b)| draws_a_tip(s, b).is_some());
    assert!(caught("[data-tip]::after { content: attr(data-tip); }"));
    assert!(caught(".sidebar [data-tip]:hover::after { opacity: 1 }"));
    assert!(caught("a, .x[data-tip-pos=\"right\"]:before { top: 0 }"));
    assert!(caught("[DATA-TIP]::AFTER { display: none }"));
    assert!(caught(
        "@media (min-width: 1px) { .b[data-tip]::after { left: 0 } }"
    ));
    assert!(caught(".tip::after {\n  content: attr(data-tip);\n}"));
    // Not a tip: other pseudo-elements, a data-tip rule without one, comments.
    assert!(!caught(
        ".btn::after { content: ''; } [data-tip] { position: relative; }"
    ));
    assert!(!caught(
        "/* [data-tip]::after { content: attr(data-tip) } */ .a { color: red }"
    ));
}
