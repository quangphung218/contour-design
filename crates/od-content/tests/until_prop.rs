//! Property of a stage's `until` expression (`src/pipeline.rs:parse_until`,
//! class P6 of the fix history):
//!
//! - an expression printed from any `a && b || c` of comparisons, with any
//!   spacing and parentheses around a comparison, a group or the whole,
//!   and a bare boolean signal (`!signal`) for `== true` / `== false`,
//!   parses back to the same expression;
//! - the same expression with one side of an `||` or `&&` taken out is
//!   [`UntilError::MissingOperand`] (b4512a6a read it as the other side);
//! - any text parses without a panic.
//!
//! `PROPTEST_CASES` cases (256 by default).

#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_content::pipeline::{Comparison, Literal, Op, Signal, Until, UntilError, parse_until};
use proptest::prelude::*;

const NUMBERS: [(Signal, &str); 2] = [
    (Signal::CritiqueScore, "critique.score"),
    (Signal::Iterations, "iterations"),
];
const BOOLS: [(Signal, &str); 4] = [
    (Signal::UserConfirmed, "user.confirmed"),
    (Signal::PreviewOk, "preview.ok"),
    (Signal::BuildPassing, "build.passing"),
    (Signal::TestsPassing, "tests.passing"),
];
const OPS: [(Op, &str); 6] = [
    (Op::Eq, "=="),
    (Op::Ne, "!="),
    (Op::Ge, ">="),
    (Op::Le, "<="),
    (Op::Gt, ">"),
    (Op::Lt, "<"),
];

/// Spacing a person types: none, spaces, a tab.
fn gap() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec!["", " ", "  ", "\t"])
}

/// A comparison and how it is written.
fn comparison() -> impl Strategy<Value = (Comparison, String)> {
    let number = (
        0..NUMBERS.len(),
        0..OPS.len(),
        prop_oneof![
            (-1000i32..1000).prop_map(f64::from),
            (-1e6f64..1e6).prop_filter("finite", |n| n.is_finite()),
        ],
        gap(),
        gap(),
    )
        .prop_map(|(s, o, n, g1, g2)| {
            let (signal, name) = NUMBERS[s];
            let (op, op_text) = OPS[o];
            let c = Comparison {
                signal,
                op,
                value: Literal::Number(n),
            };
            (c, format!("{name}{g1}{op_text}{g2}{n}"))
        });
    let boolean = (0..BOOLS.len(), any::<bool>(), 0..4usize, gap()).prop_map(|(s, b, form, g)| {
        let (signal, name) = BOOLS[s];
        let (op, value, text) = match form {
            0 => (Op::Eq, b, format!("{name}{g}=={g}{b}")),
            1 => (Op::Ne, b, format!("{name}{g}!={g}{b}")),
            2 => (Op::Eq, true, name.to_owned()),
            _ => (Op::Eq, false, format!("!{g}{name}")),
        };
        let c = Comparison {
            signal,
            op,
            value: Literal::Bool(value),
        };
        (c, text)
    });
    prop_oneof![number, boolean]
}

fn wrap(text: String, paren: bool) -> String {
    if paren { format!("({text})") } else { text }
}

/// An `until` (disjunction of conjunctions) and how it is written.
fn until() -> impl Strategy<Value = (Until, String)> {
    let all = prop::collection::vec((comparison(), any::<bool>(), gap()), 1..4);
    (
        prop::collection::vec((all, any::<bool>(), gap()), 1..4),
        any::<bool>(),
    )
        .prop_map(|(any_of, outer)| {
            let mut groups = Vec::new();
            let mut texts = Vec::new();
            for (all, paren, g) in any_of {
                let (cs, ts): (Vec<_>, Vec<_>) = all
                    .into_iter()
                    .map(|((c, t), p, g)| (c, format!("{g}{}{g}", wrap(t, p))))
                    .unzip();
                groups.push(cs);
                texts.push(format!("{g}{}{g}", wrap(ts.join("&&"), paren)));
            }
            (Until { any: groups }, wrap(texts.join("||"), outer))
        })
}

#[test]
fn an_until_printed_parses_back_to_itself() {
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config());
    let result = runner.run(&until(), |(want, text)| {
        let got = parse_until(&text).map_err(|e| TestCaseError::fail(format!("{e}: {text:?}")))?;
        prop_assert_eq!(got, want, "{:?}", text);
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}

#[test]
fn an_until_missing_a_side_is_an_error() {
    let case = (
        until(),
        prop::sample::select(vec!["||", "&&"]),
        any::<bool>(),
        gap(),
    );
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config());
    let result = runner.run(&case, |((_, text), op, before, g)| {
        // `x ||`, `|| x`, `x && `, `&& x`: the side left empty.
        let cut = if before {
            format!("{text}{g}{op}{g}")
        } else {
            format!("{g}{op}{g}{text}")
        };
        match parse_until(&cut) {
            Err(UntilError::MissingOperand { .. }) => Ok(()),
            other => Err(TestCaseError::fail(format!("{cut:?}: {other:?}"))),
        }
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}

#[test]
fn any_text_parses_without_a_panic() {
    let shaped = prop::collection::vec(
        prop::sample::select(vec![
            "(",
            ")",
            "||",
            "&&",
            "|",
            "&",
            "!",
            "==",
            ">=",
            "<",
            "critique.score",
            "user.confirmed",
            "1",
            "-1.5",
            "true",
            " ",
            "é",
            "NaN",
            "inf",
        ]),
        0..16,
    )
    .prop_map(|v| v.concat());
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config());
    let result = runner.run(&prop_oneof![shaped, any::<String>()], |text| {
        let _ = parse_until(&text);
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}
