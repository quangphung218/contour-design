//! Every test a `CLAUDE.md` of a crate or app names is a real one: the
//! file is there and holds `fn <name>` (or `mod <name>`). A note that
//! names a test renamed or moved sends the next reader to nothing, and
//! the invariant it was the guard of looks guarded.
//!
//! A reference is a code span (between backticks) of one of these forms:
//! - `path/to/file.rs::name`: `name` is a `fn` or `mod` of that file;
//! - `::name`: the same, in the last file named in the same list item
//!   (a line that starts with `-`, `*` or `N.`, and the lines under it);
//!   a name with no `_` but `tests` is CSS (`::after`), not a test;
//! - `path/to/file.rs:Name`: `Name` is a word of that file (an entry point,
//!   a type, a constant);
//! - `path/to/file.rs` (or `.mjs`, `.sh`…, with a `/`): the file is there.
//!
//! Paths are read from the folder of the `CLAUDE.md`, then from the root
//! of the repository. A bare `file.rs` with no `/` and no `::` is a name in
//! prose (a module in a list), not a reference.

use std::fs;
use std::path::{Path, PathBuf};

/// Extensions of the files a reference may name.
const EXTENSIONS: &[&str] = &[".rs", ".mjs", ".js", ".ts", ".sh", ".py", ".toml"];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `crates/*/CLAUDE.md` and `apps/*/CLAUDE.md`, as paths from the root.
fn notes(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for top in ["crates", "apps"] {
        let Ok(dir) = fs::read_dir(root.join(top)) else {
            continue;
        };
        for entry in dir.flatten() {
            let note = entry.path().join("CLAUDE.md");
            if note.is_file() {
                out.push(PathBuf::from(top).join(entry.file_name()).join("CLAUDE.md"));
            }
        }
    }
    out.sort();
    out
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

/// Whether `s` reads as a path to a file of the repository.
fn is_path(s: &str) -> bool {
    EXTENSIONS.iter().any(|e| s.ends_with(e))
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
}

/// A line that starts a list item, so the file named before is no longer
/// the one a `::name` points into.
fn starts_item(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with("- ") || t.starts_with("* ") || t.starts_with('#') || t.is_empty() {
        return true;
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && t[digits..].starts_with(". ")
}

/// `fn name` or `mod name` (or, outside Rust, the word `name`) in `text`.
fn holds(text: &str, name: &str, rust: bool) -> bool {
    let word_at = |i: usize, len: usize| {
        let before = text[..i].chars().next_back();
        let after = text[i + len..].chars().next();
        let edge = |c: Option<char>| !matches!(c, Some(c) if c.is_alphanumeric() || c == '_');
        edge(before) && edge(after)
    };
    if !rust {
        return text
            .match_indices(name)
            .any(|(i, _)| word_at(i, name.len()));
    }
    ["fn ", "mod "].iter().any(|kw| {
        let needle = format!("{kw}{name}");
        text.match_indices(&needle)
            .any(|(i, _)| word_at(i, needle.len()))
    })
}

/// What a `CLAUDE.md` names, checked; one line per wrong reference.
fn check_note(root: &Path, note: &Path) -> Vec<String> {
    let text = fs::read_to_string(root.join(note)).unwrap();
    let dir = root.join(note.parent().unwrap());
    let resolve = |path: &str| {
        [dir.join(path), root.join(path)]
            .into_iter()
            .find(|p| p.is_file())
    };
    let mut wrong = Vec::new();
    let mut last_file: Option<(String, PathBuf)> = None;
    for (n, line) in text.lines().enumerate() {
        let at = format!("{}:{}", note.display(), n + 1).replace('\\', "/");
        if starts_item(line) {
            last_file = None;
        }
        for span in line.split('`').skip(1).step_by(2) {
            let (path, name, word) = if let Some(name) = span.strip_prefix("::") {
                if !name.contains('_') && name != "tests" {
                    continue; // a CSS pseudo-element (`::after`), not a test
                }
                let Some((path, _)) = &last_file else {
                    wrong.push(format!(
                        "{at}: `{span}` names no file before it in its item"
                    ));
                    continue;
                };
                (path.clone(), Some(name), false)
            } else if let Some((path, name)) = span.split_once("::") {
                if !is_path(path) {
                    continue; // a Rust path (`od_fs::nofollow`), not a file
                }
                (path.to_owned(), Some(name), false)
            } else if let Some((path, name)) = span.split_once(':') {
                if !is_path(path) || !is_ident(name) {
                    continue;
                }
                (path.to_owned(), Some(name), true)
            } else if is_path(span) && span.contains('/') {
                (span.to_owned(), None, false)
            } else {
                continue;
            };
            let Some(file) = resolve(&path) else {
                wrong.push(format!("{at}: `{span}`: no file `{path}`"));
                last_file = None;
                continue;
            };
            if path.ends_with(".rs") {
                last_file = Some((path.clone(), file.clone()));
            }
            let Some(name) = name else { continue };
            if !is_ident(name) {
                wrong.push(format!("{at}: `{span}`: `{name}` is not a name"));
                continue;
            }
            let body = fs::read_to_string(&file).unwrap();
            let rust = path.ends_with(".rs") && !word;
            if !holds(&body, name, rust) {
                let what = if rust { "no `fn` or `mod`" } else { "no word" };
                wrong.push(format!("{at}: `{span}`: {what} `{name}` in `{path}`"));
            }
        }
    }
    wrong
}

#[test]
fn docs_point_to_real_tests() {
    let root = repo_root();
    let notes = notes(&root);
    assert!(
        notes.len() >= 6,
        "found only {notes:?}: is the repository laid out as before?"
    );
    let wrong: Vec<String> = notes.iter().flat_map(|n| check_note(&root, n)).collect();
    assert!(
        wrong.is_empty(),
        "{} reference(s) in a CLAUDE.md name no real test or file; fix the note:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The parser on a note of its own: each form, found and not found.
#[test]
fn each_form_of_reference_is_checked() {
    let root = std::env::temp_dir().join(format!("od-docs-refs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("crates/a/tests")).unwrap();
    fs::write(
        root.join("crates/a/tests/t.rs"),
        "fn is_kept() {}\nmod inner_mod {}\nstruct Entry;\nfn is_kept_longer() {}\n",
    )
    .unwrap();
    let note = PathBuf::from("crates/a/CLAUDE.md");
    let check = |md: &str| {
        fs::write(root.join(&note), md).unwrap();
        check_note(&root, &note)
    };
    assert!(
        check("- `tests/t.rs::is_kept`, `::inner_mod`\n  `::is_kept_longer`, `tests/t.rs:Entry`\n")
            .is_empty()
    );
    assert!(check("- `od_fs::nofollow`, `skills.rs`, `<data>/skills`, `SKILL.md`\n").is_empty());
    let one = |md: &str| {
        let w = check(md);
        assert_eq!(w.len(), 1, "{md:?} gave {w:?}");
        w[0].clone()
    };
    assert!(one("- `tests/t.rs::is_gone`\n").contains("CLAUDE.md:1"));
    assert!(one("- `tests/t.rs::is_kep`\n").contains("`is_kep`"));
    assert!(one("x\n- `tests/t.rs::is_kept`\n- `::is_kept`\n").contains("CLAUDE.md:3"));
    assert!(one("- `tests/gone.rs`\n").contains("no file"));
    assert!(one("- `t.rs::is_kept`\n").contains("no file"));
    assert!(one("- `tests/t.rs:Missing`\n").contains("no word"));
    assert!(check("- `tests/t.rs::is_kept`, a tip drawn by CSS (`::after`)\n").is_empty());
    let _ = fs::remove_dir_all(&root);
}
