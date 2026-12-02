//! Property of the front-matter parser (`src/frontmatter.rs:parse`, class
//! P6 of the fix history): what the app writes reads back as written.
//!
//! - `render_skill_md` (the skill editor's `SKILL.md`) with any name,
//!   description, triggers and body (quotes, backslashes, `---` lines,
//!   CRLF, Unicode, a previous file's own keys) parses back to the same
//!   name, description, triggers, kept keys and body;
//! - a flat map written as JSON-quoted scalars (the writers' quoting, which
//!   YAML reads as double-quoted), with `\n` or `\r\n` lines and a BOM or
//!   none, before a body with `---` lines of its own, parses back to the
//!   same map and body;
//! - any text, and any text shaped like a front-matter block, parses
//!   without a panic.
//!
//! `PROPTEST_CASES` cases (256 by default).

#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_content::frontmatter::parse;
use od_content::user_content::{SkillDraft, render_skill_md, skill_slug};
use proptest::prelude::*;
use serde_json::{Map, Value};

/// A character people type, and the ones a parser trips on.
fn ch() -> impl Strategy<Value = char> {
    prop_oneof![
        4 => prop::sample::select(vec![
            'a', 'Z', '0', ' ', '-', ':', '"', '\'', '\\', '#', '|', '>', '[', ']', ',', '{', '}',
            '~', '\t', 'ư', 'ế', '🎨', 'ب', '\u{feff}', '\u{200b}', '\u{3000}',
        ]),
        1 => any::<char>().prop_filter("one line", |c| !matches!(c, '\n' | '\r')),
    ]
}

/// One line of text (no `\n`, no `\r`).
fn line(max: usize) -> impl Strategy<Value = String> {
    prop::collection::vec(ch(), 0..max).prop_map(|v| v.into_iter().collect())
}

/// Lines, a `---` or `---x` among them, joined by `\n` or `\r\n`.
fn lines() -> impl Strategy<Value = String> {
    let one = prop_oneof![
        4 => line(24),
        1 => prop::sample::select(vec!["---", "--- ", "----", "---x", "...", ""])
            .prop_map(str::to_owned),
    ];
    (prop::collection::vec(one, 0..6), any::<bool>())
        .prop_map(|(ls, crlf)| ls.join(if crlf { "\r\n" } else { "\n" }))
}

/// A block scalar reads each line as written, a blank one as empty.
fn block_text(description: &str) -> String {
    description
        .trim()
        .lines()
        .map(|l| if l.trim().is_empty() { "" } else { l })
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_owned()
}

fn draft() -> impl Strategy<Value = SkillDraft> {
    (
        line(20),
        lines(),
        prop::collection::vec(line(12), 0..4),
        lines(),
    )
        .prop_map(|(name, description, triggers, body)| SkillDraft {
            name,
            description,
            triggers,
            body,
        })
}

fn check_skill_md(d: &SkillDraft, previous: Option<&str>) -> Result<(), TestCaseError> {
    let slug = skill_slug(&d.name);
    let id = if slug.is_empty() { "skill" } else { &slug };
    let text = render_skill_md(d, id, previous);
    let (front, body) =
        parse(&text).map_err(|e| TestCaseError::fail(format!("{e} in {text:?}")))?;
    prop_assert_eq!(
        front.get("name").and_then(Value::as_str),
        Some(id),
        "{:?}",
        text
    );
    let shown = d.name.trim();
    let en_name = (!shown.is_empty() && shown != id).then_some(shown);
    prop_assert_eq!(
        front.get("en_name").and_then(Value::as_str),
        en_name,
        "{:?}",
        text
    );
    let description = block_text(&d.description);
    prop_assert_eq!(
        front.get("description").and_then(Value::as_str),
        (!description.is_empty()).then_some(description.as_str()),
        "{:?}",
        text
    );
    let triggers: Vec<Value> = d
        .triggers
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .map(Value::from)
        .collect();
    let triggers = (!triggers.is_empty()).then_some(Value::Array(triggers));
    prop_assert_eq!(front.get("triggers"), triggers.as_ref(), "{:?}", text);
    if previous.is_some() {
        prop_assert_eq!(front.get("od"), Some(&serde_json::json!({"mode": "deck"})));
        prop_assert_eq!(front.get("license").and_then(Value::as_str), Some("MIT"));
    }
    prop_assert_eq!(body, format!("\n{}\n", d.body.trim()), "{:?}", text);
    Ok(())
}

#[test]
fn a_skill_md_the_editor_writes_reads_back_as_written() {
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config());
    let result = runner.run(&(draft(), draft(), any::<bool>()), |(d, before, keep)| {
        // An override keeps the keys the editor does not own.
        // Named as its id, so it has no `en_name` to keep.
        let previous = keep.then(|| {
            let before = SkillDraft {
                name: "old".to_owned(),
                ..before
            };
            let old = render_skill_md(&before, "old", None);
            old.replacen("---\n", "---\nlicense: MIT\nod:\n  mode: deck\n", 1)
        });
        check_skill_md(&d, previous.as_deref())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}

/// A key the subset reads as one: a word, not a list item or comment.
fn key() -> impl Strategy<Value = String> {
    "[a-z_][a-z0-9_-]{0,10}".prop_filter("not a scalar word", |k| {
        !matches!(k.as_str(), "true" | "false" | "null")
    })
}

fn scalar() -> impl Strategy<Value = Value> {
    prop_oneof![
        line(16).prop_map(Value::from),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        Just(Value::Null),
    ]
}

#[test]
fn a_flat_map_written_quoted_reads_back_whatever_its_lines_and_body() {
    let case = (
        prop::collection::btree_map(key(), scalar(), 0..6),
        lines(),
        any::<bool>(),
        any::<bool>(),
    );
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config());
    let result = runner.run(&case, |(map, body, crlf, bom)| {
        let nl = if crlf { "\r\n" } else { "\n" };
        let mut text = String::new();
        if bom {
            text.push('\u{feff}');
        }
        text.push_str("---");
        text.push_str(nl);
        // An empty block still needs a line between the fences.
        text.push_str("# written by the test");
        for (k, v) in &map {
            text.push_str(nl);
            text.push_str(&format!("{k}: {v}"));
        }
        text.push_str(nl);
        text.push_str("---");
        text.push_str(nl);
        text.push_str(&body);
        let (front, read_body) =
            parse(&text).map_err(|e| TestCaseError::fail(format!("{e} in {text:?}")))?;
        let want: Map<String, Value> = map.into_iter().collect();
        prop_assert_eq!(front, want, "{:?}", text);
        prop_assert_eq!(read_body, body.as_str(), "{:?}", text);
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}

/// A line of a front-matter block at its worst: indents, list items,
/// block scalars, inline arrays, keys with no value.
fn yaml_line() -> impl Strategy<Value = String> {
    let piece = prop::sample::select(vec![
        "  ",
        "\t",
        "- ",
        "-",
        "a:",
        "b: ",
        "c: x",
        ": ",
        "|",
        "|-",
        ">",
        "[",
        "]",
        "[a, \"b\"]",
        "\"",
        "'",
        "#",
        "---",
        "\u{3000}",
        "\u{feff}",
        "x",
        "1",
        ".5",
        "~",
        "\r",
    ]);
    prop::collection::vec(piece, 0..6).prop_map(|v| v.concat())
}

#[test]
fn any_text_parses_without_a_panic() {
    let block = prop::collection::vec(yaml_line(), 0..12)
        .prop_map(|ls| format!("---\n{}\n---\nbody", ls.join("\n")));
    let anything = prop_oneof![block, any::<String>(), lines()];
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config());
    let result = runner.run(&anything, |text| {
        let _ = parse(&text);
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}
