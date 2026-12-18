//! Badges have three roles and three looks (designer report 30/11, #9):
//! a kind (Prototype, Slide, Video) is `lib_ui::KindLabel` (`.kind-label`:
//! secondary text with its icon, no fill); a status is `.badge` in a color;
//! a tag or group is `.badge.outline`. The same kind showed four ways
//! (outline, gray fill, plain text) before.
//!
//! This test finds every element under `src` with the class `badge` and
//! fails when what it shows is a kind: a project's `Tag`, a template's mode,
//! anything named `kind`. A site that may keep a badge is in [`KEPT`] with
//! why. The old plain-text kind (`template-meta`) is gone too.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use std::path::Path;

/// `(file under src, text on the line, why a badge stays)`.
const KEPT: &[(&str, &str, &str)] = &[
    (
        "app/memory_settings.rs",
        "memory_kind_label(",
        "a memory's type (user, feedback, project) groups entries: a tag, `.badge.outline`",
    ),
    (
        "app/settings_page.rs",
        "memory_kind_label(",
        "a memory's type (user, feedback, project) groups entries: a tag, `.badge.outline`",
    ),
    (
        "app/library_picker.rs",
        "a.kind.clone()",
        "laid over the picture's corner (`.libpick-card .badge`): text with no fill is unreadable on a photo",
    ),
];

/// What a kind is called where a badge would show it.
const KIND_WORDS: [&str; 6] = [
    "tag.label()",
    "Tag::of(",
    "kind_of(",
    "mode_label(",
    "kind",
    "Tag::",
];

/// Where an element with the class `badge` starts on `line`: `class="badge…"`,
/// `class=format!("badge …")`, or a class string `"badge …"` returned for one.
fn badge_starts(line: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for pat in [
        "class=\"badge",
        "class=format!(\"badge",
        "=> \"badge",
        "class=\'badge",
    ] {
        out.extend(line.match_indices(pat).map(|(i, _)| i));
    }
    out
}

/// The text a badge starting at `at` shows: up to its `</span>` (or the end
/// of the line and the next two, for a view written over lines).
fn badge_body(lines: &[&str], n: usize, at: usize) -> String {
    let mut text = lines[n][at..].to_owned();
    for more in lines.iter().skip(n + 1).take(2) {
        if text.contains("</span>") {
            break;
        }
        text.push(' ');
        text.push_str(more);
    }
    text.split("</span>").next().unwrap_or_default().to_owned()
}

/// What the names a badge shows are bound to: the right side of the last
/// `let name = …;` (or `let mut name: T = …;`) above the badge, so a kind put
/// in a variable first (`let tag = Tag::of(&p); … {tag}`) still counts. A
/// closure parameter of that name after the `let` (`|name|`) hides it.
fn bindings_of(above: &str, shown: &str) -> String {
    let names = shown
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| {
            w.chars()
                .next()
                .is_some_and(|c| c.is_lowercase() || c == '_')
        });
    let mut out = String::new();
    for name in names {
        let last = [format!("let {name}"), format!("let mut {name}")]
            .iter()
            .flat_map(|head| {
                above.match_indices(head.as_str()).filter_map(|(at, _)| {
                    let rest = &above[at + head.len()..];
                    // `let tag2` is another name.
                    let next = rest.trim_start().chars().next()?;
                    (next == '=' || next == ':').then_some((at, rest))
                })
            })
            .max_by_key(|(at, _)| *at);
        let Some((at, rest)) = last else { continue };
        let after = &above[at..];
        let hidden = [
            format!("|{name}|"),
            format!("|{name},"),
            format!(", {name}|"),
        ]
        .iter()
        .any(|p| after.contains(p.as_str()));
        if !hidden {
            out.push_str(rest.split(';').next().unwrap_or_default());
            out.push('\n');
        }
    }
    out
}

/// `(file:line, text)` of every badge that shows a kind, not kept.
fn kinds_in_badges(files: &[(String, String)]) -> Vec<String> {
    let mut found = Vec::new();
    for (name, text) in files {
        let lines: Vec<&str> = text.lines().collect();
        for (n, line) in lines.iter().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for at in badge_starts(line) {
                let body = badge_body(&lines, n, at);
                // The class itself is not what it shows.
                let shown = body.split_once('>').map_or("", |(_, b)| b);
                let above = &text[..lines[n].as_ptr() as usize - text.as_ptr() as usize + at];
                let bound = bindings_of(above, shown);
                if !KIND_WORDS
                    .iter()
                    .any(|w| shown.contains(w) || bound.contains(w))
                {
                    continue;
                }
                if KEPT.iter().any(|(f, t, _)| f == name && shown.contains(t)) {
                    continue;
                }
                found.push(format!("{name}:{}: {}", n + 1, body.trim()));
            }
        }
    }
    found
}

fn sources() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    crate::ui_src::rust_files(&src)
        .into_iter()
        .map(|p| {
            // `/` on every OS: KEPT names files the Unix way (Windows CI, #402).
            let name = crate::ui_src::key(&src, &p);
            (name, std::fs::read_to_string(&p).unwrap())
        })
        .collect()
}

#[test]
fn no_badge_shows_a_kind() {
    let files = sources();
    let found = kinds_in_badges(&files);
    assert!(
        found.is_empty(),
        "a kind in a badge; use lib_ui::KindLabel:\n{}",
        found.join("\n")
    );
    for (file, text, _) in KEPT {
        let there = files.iter().any(|(n, t)| n == file && t.contains(text));
        assert!(there, "kept site gone: {file} {text}");
    }
    let plain: Vec<&String> = files
        .iter()
        .filter(|(_, t)| t.contains("\"template-meta\""))
        .map(|(n, _)| n)
        .collect();
    assert!(
        plain.is_empty(),
        "a kind as plain text (template-meta): {plain:?}"
    );
}

#[test]
fn the_scan_sees_every_way_a_badge_is_written() {
    let one = |src: &str| kinds_in_badges(&[("x.rs".to_owned(), src.to_owned())]).len();
    assert_eq!(one(r#"<span class="badge">{tag.label()}</span>"#), 1);
    assert_eq!(one(r#"<span class="badge outline">{kind}</span>"#), 1);
    assert_eq!(
        one(r#"<span class="badge" data-testid="t">{Tag::of(&p).label()}</span>"#),
        1
    );
    assert_eq!(
        one(r#"<span class=format!("badge {c}")>{mode_label(&m)}</span>"#),
        1
    );
    assert_eq!(
        one("<span class=\"badge\">\n    {a.kind.clone()}\n</span>"),
        1
    );
    assert_eq!(
        one(r#"<span class="badge accent">{t(T::Current)}</span>"#),
        0
    );
    assert_eq!(
        one(r#"<span class="badge outline">{t(T::Optional)}</span>"#),
        0
    );
    assert_eq!(one(r#"// <span class="badge">{kind}</span>"#), 0);
    // A kind put in a variable first, on one line or over several.
    assert_eq!(
        one("let tag = Tag::of(&p).label();\nview! { <span class=\"badge\">{tag}</span> }"),
        1
    );
    assert_eq!(
        one(
            "let mut shown: String =\n    mode_label(&m);\n<span class=\"badge outline\">{shown.clone()}</span>"
        ),
        1
    );
    assert_eq!(
        one("let label = t(T::Optional);\n<span class=\"badge outline\">{label}</span>"),
        0
    );
    // A closure parameter hides the `let` above it; a `let` below counts not.
    assert_eq!(
        one("let c = Tag::of(&p);\nx.map(|c| view! { <span class=\"badge\">{c}</span> })"),
        0
    );
    assert_eq!(
        one("<span class=\"badge\">{tag}</span>\nlet tag = Tag::of(&p);"),
        0
    );
    // `let tag2` binds another name.
    assert_eq!(
        one("let tag2 = Tag::of(&p);\n<span class=\"badge\">{tag}</span>"),
        0
    );
    // The kept site counts in its own file only.
    let kept = r#"<span class="badge">{a.kind.clone()}</span>"#;
    assert_eq!(
        kinds_in_badges(&[("app/library_picker.rs".to_owned(), kept.to_owned())]).len(),
        0
    );
}
