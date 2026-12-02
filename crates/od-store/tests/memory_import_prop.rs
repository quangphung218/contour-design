//! Property of the memory import's front matter (`src/memory_index.rs:
//! split_frontmatter` through `parse_import`; class P6 of the fix
//! history): a memory file (`---`, `name:`, `type:` at the top or under
//! `metadata:` as Claude Code writes it now, `---`, then its fact) with `\n` or `\r\n` lines, a BOM or none, a body with `---` lines of its
//! own, imports as one fact of its `type` (`user` for a kind Contour does
//! not keep) whose text is the body's lines; any text imports without a
//! panic.
//!
//! `PROPTEST_CASES` cases (256 by default).

#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_store::manage::MEMORY_KINDS;
use od_store::memory_index::{Suggestion, parse_import};
use proptest::prelude::*;

/// A line of a fact: not a list item, heading or blank.
fn fact_line() -> impl Strategy<Value = String> {
    let tail = prop::collection::vec(
        prop::sample::select(vec![
            'a', 'Z', '0', ' ', '-', ':', '"', '\\', '#', '*', '.', 'ư', 'ế', '🎨', 'ب',
        ]),
        0..20,
    );
    (prop::sample::select(vec!['K', 'n', 'ữ', '1', '"']), tail).prop_map(|(head, tail)| {
        let mut s = String::from(head);
        s.extend(tail);
        s.trim_end().to_owned()
    })
}

fn body_line() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => fact_line(),
        1 => prop::sample::select(vec!["", "   ", "---", "----"]).prop_map(str::to_owned),
    ]
}

#[test]
fn a_memory_file_imports_as_its_kind_and_fact() {
    let kinds: Vec<&str> = MEMORY_KINDS.iter().copied().chain(["other", ""]).collect();
    let case = (
        prop::sample::select(kinds),
        prop::collection::vec(body_line(), 1..6),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    );
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config());
    let result = runner.run(&case, |(kind, body, crlf, bom, blank_first, nested)| {
        let nl = if crlf { "\r\n" } else { "\n" };
        let mut text = String::new();
        if bom {
            text.push('\u{feff}');
        }
        // Claude Code writes `type` at the top, or now under `metadata:`.
        let typed = if nested {
            format!("metadata:{nl}  type: {kind}")
        } else {
            format!("type: {kind}")
        };
        let head = ["---", "name: a memory", &typed, "---"];
        text.push_str(&head.join(nl));
        text.push_str(nl);
        if blank_first {
            text.push_str(nl);
        }
        text.push_str(&body.join(nl));
        text.push_str(nl);
        let fact = body
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let want_kind = if MEMORY_KINDS.contains(&kind) {
            kind
        } else {
            "user"
        };
        let want: Vec<Suggestion> = if fact.is_empty() {
            Vec::new()
        } else {
            vec![Suggestion {
                kind: want_kind.to_owned(),
                text: fact,
            }]
        };
        prop_assert_eq!(parse_import(&text), want, "{:?}", text);
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}

#[test]
fn any_text_imports_without_a_panic() {
    let shaped = prop::collection::vec(
        prop::sample::select(vec![
            "---", "\n", "\r\n", "type:", " user", "- ", "* ", "# ", "## Rules", "[a](", "**",
            "\u{feff}", "x",
        ]),
        0..24,
    )
    .prop_map(|v| v.concat());
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config());
    let result = runner.run(&prop_oneof![shaped, any::<String>()], |text| {
        let _ = parse_import(&text);
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}
