//! Property of the boundary of the user content roots (`<data>/skills`,
//! `<data>/plugins`, `<data>/design-systems`; class P2 of the fix
//! history). Over the same tree drawn at random in each
//! (`od_testkit::tree`: folders, files, FIFOs and links at any depth, out
//! of the root, in a loop, nowhere, the entry the user's own link), every
//! read the index, the Library and an install make of an entry, then a
//! delete of one entry:
//!
//! - none waits on a FIFO (each one done within 3 s);
//! - the folder outside keeps every byte and every mtime;
//! - no answer holds a byte from outside: the index, a package file (a
//!   link to a file beside it is followed, none out of its folder), a skill
//!   read for export or install (the entry resolved once, nothing below it
//!   followed), the tag of a `SKILL.md`, a plugin's validation;
//! - a manifest there that cannot be read (a link, a FIFO, a folder) is
//!   named by the validation, never taken for no manifest (43ff4c85);
//! - a delete of an entry that is the user's own link keeps the folder it
//!   points at.
//!
//! The rule differs by reader, as decided: the index and the copies take
//! an entry that is itself a link; nothing below it is followed.
//!
//! `PROPTEST_CASES` cases (64 by default).

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_content::design_systems::read_package_file;
use od_content::plugin_validate::validate_plugin_dir;
use od_content::user_content::{ExportFiles, delete_user_dir, read_copy, skill_tag};
use od_content::{ContentIndex, ContentRoots};
use od_testkit::tree::{ENTRY_NAMES, Planted, Seen, entries, leaks, within};
use proptest::prelude::*;
use std::path::{Path, PathBuf};

/// The files of a copy as text, path then bytes: `{:?}` of the bytes
/// writes numbers, so [`leaks`] would never see the marker in them.
fn files_text<'a>(files: impl Iterator<Item = (&'a Path, &'a [u8])>) -> String {
    files
        .map(|(p, b)| format!("{}: {}\n", p.display(), String::from_utf8_lossy(b)))
        .collect()
}

#[test]
fn a_copy_is_checked_by_its_bytes_as_text() {
    let secret = od_testkit::tree::MARKER.as_bytes();
    let files = [
        (Path::new("SKILL.md"), &b"ok"[..]),
        (Path::new("a/x"), secret),
    ];
    assert!(leaks(&files_text(files.into_iter())));
    assert!(!leaks(&files_text(
        [(Path::new("SKILL.md"), &b"ok"[..])].into_iter()
    )));
}

/// The copy's answer in [`reads`] holds the bytes it copied as text: a
/// file inside the root holding the marker shows in it (written as
/// numbers, no file read out of the root ever would).
#[test]
fn the_copy_read_is_checked_by_its_bytes_as_text() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("skills/s");
    std::fs::create_dir_all(dir.join("a")).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: s\ndescription: d\n---\nok\n",
    )
    .unwrap();
    std::fs::write(dir.join("a/x.md"), od_testkit::tree::MARKER).unwrap();
    let copy = reads(&dir)
        .into_iter()
        .find(|(at, _)| *at == "copy")
        .unwrap()
        .1;
    assert!(leaks(&copy), "{copy}");
}

/// Every read of the entry `dir`, as text.
fn reads(dir: &Path) -> Vec<(&'static str, String)> {
    vec![
        ("validate", format!("{:?}", validate_plugin_dir(dir))),
        (
            "DESIGN.md",
            format!("{:?}", read_package_file(dir, "DESIGN.md")),
        ),
        (
            "tokens.css",
            format!("{:?}", read_package_file(dir, "tokens.css")),
        ),
        (
            "export read",
            format!("{:?}", ExportFiles::read(dir).map(|f| f.paths())),
        ),
        (
            "export bytes",
            format!("{:?}", ExportFiles::read(dir).map(|f| f.skill_md())),
        ),
        (
            "install read",
            format!("{:?}", ExportFiles::read_copy(dir).map(|f| f.skill_md())),
        ),
        (
            "copy",
            format!(
                "{:?}",
                read_copy(dir, 1 << 20).map(|t| files_text(
                    t.files
                        .iter()
                        .map(|(p, f)| (p.as_path(), f.bytes.as_slice()))
                ))
            ),
        ),
        ("tag", skill_tag(dir)),
    ]
}

#[test]
fn no_content_read_reaches_out_of_its_root_or_waits_on_a_fifo() {
    let config = proptest::test_runner::Config {
        max_shrink_iters: 64,
        ..od_testkit::config_cases(64)
    };
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let result = runner.run(
        &(entries(), prop::sample::select(ENTRY_NAMES.to_vec())),
        |(entries, gone)| {
            let p = Planted::new(entries, "skills");
            let data = p.root.parent().unwrap().to_path_buf();
            let roots = ["plugins", "design-systems", "design-templates"];
            for r in roots {
                p.plant_also(&data.join(r));
            }
            let outside = p.outside_now();
            let check = |at: &str, answer: Option<String>| -> Result<(), TestCaseError> {
                let Some(answer) = answer else {
                    p.release_fifos();
                    panic!("{at}: still running after 3 s (waits on a FIFO)");
                };
                prop_assert_eq!(
                    &p.outside_now(),
                    &outside,
                    "{}: changed outside the root",
                    at
                );
                prop_assert!(!leaks(&answer), "{}: read outside: {}", at, answer);
                Ok(())
            };
            let index = {
                let roots = ContentRoots::bundled(&data.join("no-bundled")).with_user_root(&data);
                within(5, move || format!("{:?}", ContentIndex::build(&roots)))
            };
            check("the index", index)?;
            // What the index lists, and a route reads by id: no hidden
            // folder (`.previous` is read through `Guard`, link-free).
            let names: Vec<String> = p
                .entries
                .keys()
                .filter(|n| !n.starts_with('.'))
                .cloned()
                .collect();
            for root in ["skills", "plugins", "design-systems"] {
                for name in &names {
                    let dir = data.join(root).join(name);
                    let answer = within(3, move || reads(&dir));
                    let at = format!("{root}/{name}");
                    check(&at, answer.as_ref().map(|a| format!("{a:?}")))?;
                    // A manifest there the index skips is named.
                    let manifest = p.seen(&Path::new(name).join("open-design.json"));
                    if p.seen(Path::new(name)) == Seen::Dir
                        && matches!(manifest, Seen::Link | Seen::Fifo | Seen::Dir)
                    {
                        let validation = &answer.unwrap()[0].1;
                        prop_assert!(
                            validation.contains("open-design.json is"),
                            "{}: a manifest that is {:?} not named: {}",
                            at,
                            manifest,
                            validation
                        );
                    }
                }
            }
            // A Library delete of one entry: never the user's own folder.
            let root: PathBuf = p.root.clone();
            let dir = root.join(gone);
            let deleted = within(3, move || format!("{:?}", delete_user_dir(&root, &dir)));
            check(&format!("delete {gone}"), deleted)?;
            prop_assert!(
                p.own().join("assets/a.css").is_file(),
                "delete {}: removed the user's folder",
                gone
            );
            Ok(())
        },
    );
    result.unwrap_or_else(|e| panic!("{e}"));
}
