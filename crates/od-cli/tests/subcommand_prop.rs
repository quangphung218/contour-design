//! Property of the subcommand the desktop app routes by
//! (`src/lib.rs:subcommand`, class P6 of the fix history; 72201dc5 looked
//! at the first argument only): for argument lists drawn from `od`'s
//! global flags (`--json`, `--daemon-url <url>`, `--daemon-url=<url>`, in
//! any number and order, before and after), every top-level command, its
//! arguments, `--` and stray words or flags, `subcommand` names the command
//! clap itself runs whenever clap takes the list; and never panics, on
//! any list (a word that is not UTF-8 too).
//!
//! `PROPTEST_CASES` cases (256 by default).

#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use proptest::prelude::*;
use std::ffi::OsString;
use std::sync::atomic::{AtomicU32, Ordering};

/// Each top-level command with arguments clap takes after it.
fn commands() -> Vec<(String, Vec<String>)> {
    let cli = od_cli::command();
    let mut out = Vec::new();
    for cmd in cli.get_subcommands().filter(|c| c.get_name() != "help") {
        let name = cmd.get_name().to_owned();
        let mut tails = std::iter::once(Vec::new())
            .chain(cmd.get_subcommands().map(|s| vec![s.get_name().to_owned()]));
        let takes = |tail: &Vec<String>| {
            let argv = ["od", &name]
                .into_iter()
                .chain(tail.iter().map(String::as_str));
            od_cli::command().try_get_matches_from(argv).is_ok()
        };
        if let Some(tail) = tails.find(takes) {
            out.push((name, tail));
        }
    }
    out
}

/// A global flag as `od` takes it, before or after the command.
fn global() -> impl Strategy<Value = Vec<String>> {
    prop_oneof![
        Just(vec!["--json".to_owned()]),
        Just(vec![
            "--daemon-url".to_owned(),
            "http://127.0.0.1:5001".to_owned()
        ]),
        Just(vec!["--daemon-url=http://x:1".to_owned()]),
        // A URL that reads like a command: the flag's value, not the command.
        Just(vec!["--daemon-url".to_owned(), "daemon".to_owned()]),
    ]
}

/// What a person may also type: a flag `od` does not know, a word, `--`.
fn stray() -> impl Strategy<Value = Vec<String>> {
    prop::sample::select(vec![
        "--verbose",
        "-j",
        "--",
        "daemon",
        "x",
        "--json=1",
        "--daemon-url",
    ])
    .prop_map(|s| vec![s.to_owned()])
}

fn args(commands: Vec<(String, Vec<String>)>) -> impl Strategy<Value = Vec<String>> {
    let before = prop::collection::vec(prop_oneof![9 => global(), 1 => stray()], 0..4);
    let after = prop::collection::vec(prop_oneof![9 => global(), 1 => stray()], 0..3);
    (before, prop::sample::select(commands), after, any::<bool>()).prop_map(
        |(before, (name, tail), after, has_command)| {
            let mut out: Vec<String> = before.into_iter().flatten().collect();
            if has_command {
                out.push(name);
                out.extend(tail);
            }
            out.extend(after.into_iter().flatten());
            out
        },
    )
}

#[test]
fn the_subcommand_is_the_one_clap_runs() {
    let commands = commands();
    assert!(commands.len() >= 5, "{commands:?}");
    let agreed = AtomicU32::new(0);
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config());
    let result = runner.run(&args(commands), |args| {
        let os: Vec<OsString> = args.iter().map(OsString::from).collect();
        let ours = od_cli::subcommand(&os).and_then(|s| s.to_str());
        let argv = std::iter::once(OsString::from("od")).chain(os.iter().cloned());
        if let Ok(m) = od_cli::command().try_get_matches_from(argv) {
            agreed.fetch_add(1, Ordering::Relaxed);
            prop_assert_eq!(ours, m.subcommand_name(), "{:?}", args);
        }
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
    // A fifth of the lists at least are ones clap takes: the property is
    // not vacuous. "A third" sat at the low tail (a failing run: 83 of
    // 256) and failed 5 runs in 300; a fifth failed 0 in 500.
    let cases = od_testkit::config().cases;
    let agreed = agreed.into_inner();
    assert!(agreed * 5 >= cases, "{agreed} of {cases} lists clap takes");
}

#[test]
fn any_arguments_give_a_subcommand_without_a_panic() {
    let word = prop_oneof![
        any::<String>().prop_map(OsString::from),
        prop::sample::select(vec![
            "--",
            "--json",
            "--daemon-url",
            "--daemon-url=",
            "--=",
            "-"
        ])
        .prop_map(OsString::from),
        not_utf8(),
    ];
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config());
    let result = runner.run(&prop::collection::vec(word, 0..6), |args| {
        let _ = od_cli::subcommand(&args);
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}

#[cfg(unix)]
fn not_utf8() -> impl Strategy<Value = OsString> {
    use std::os::unix::ffi::OsStringExt as _;
    prop::collection::vec(any::<u8>(), 1..6).prop_map(|mut b| {
        b.push(0xff);
        OsString::from_vec(b)
    })
}

#[cfg(windows)]
fn not_utf8() -> impl Strategy<Value = OsString> {
    use std::os::windows::ffi::OsStringExt as _;
    prop::collection::vec(any::<u16>(), 1..6).prop_map(|mut w| {
        w.push(0xD800);
        OsString::from_wide(&w)
    })
}
