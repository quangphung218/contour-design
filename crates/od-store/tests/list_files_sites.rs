//! `list_files` is what the files panel shows: it leaves out `vendor`,
//! `dist`, `build`… Duplicate and Export ZIP took it for what the project
//! holds, and dropped those folders without a word (#662).
//!
//! This test reads the code of every crate and app (no comment, no
//! `#[cfg(test)]` item, no `*_tests.rs`) token by token, and compares each
//! place that names `list_files`, by the function it is in, with [`KEPT`].

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use proc_macro2::{Delimiter, TokenStream, TokenTree};

mod tokens;
use tokens::{is_ident, is_punct, past_attributes};

const FIX: &str = "What copies, ships or packs a project's files takes `files::files_to_copy`, \
     which also says what it leaves out. If the place wants what the files panel shows, add it \
     to the list in this test with why.";

/// `(file, function, how many, why)`.
const KEPT: &[(&str, &str, usize, &str)] = &[
    (
        "crates/od-store/src/store.rs",
        "list_files",
        1,
        "the store's own way to it: its callers are listed here too",
    ),
    (
        "crates/od-server/src/routes/files.rs",
        "list",
        1,
        "the files panel itself",
    ),
    (
        "crates/od-server/src/routes/handoff.rs",
        "handoff",
        1,
        "names the design's files in a prompt; the agent gets the folder's path and reads the rest there",
    ),
    (
        "crates/od-server/src/routes/library/assets.rs",
        "collect",
        1,
        "the Library's pictures and films, as the panel shows them",
    ),
    (
        "crates/od-server/src/routes/library/templates.rs",
        "snapshot",
        1,
        "text files only, 20 MB at most: a saved template still misses `vendor/*.css` (PR #671)",
    ),
    (
        "crates/od-server/src/routes/media/mp4.rs",
        "composition_file",
        1,
        "looks for the film's page, which is none in a build folder",
    ),
    (
        "crates/od-server/src/routes/preview_tools.rs",
        "check_run",
        1,
        "looks for the page a run delivered",
    ),
    (
        "crates/od-mcp/src/tools.rs",
        "call",
        1,
        "calls the MCP tool of that name, which asks the daemon for the panel's list",
    ),
];

type Found = BTreeMap<String, usize>;

fn sites(src: &str) -> Found {
    let mut found = Found::new();
    scan(src.parse().unwrap(), "", &mut found);
    found
}

fn scan(stream: TokenStream, in_fn: &str, found: &mut Found) {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    // The function whose body comes next.
    let mut next_fn: Option<String> = None;
    let mut i = 0;
    while i < tokens.len() {
        if let Some(after) = past_attributes(&tokens, i) {
            i = after;
            continue;
        }
        match &tokens[i] {
            TokenTree::Ident(name) => {
                if i > 0 && is_ident(tokens.get(i - 1), "fn") {
                    next_fn = Some(name.to_string());
                } else if name == "list_files" {
                    *found.entry(in_fn.to_owned()).or_insert(0) += 1;
                }
            }
            t @ TokenTree::Punct(_) if is_punct(Some(t), ';') => next_fn = None,
            TokenTree::Group(g) => {
                let body = (g.delimiter() == Delimiter::Brace)
                    .then(|| next_fn.take())
                    .flatten();
                scan(g.stream(), body.as_deref().unwrap_or(in_fn), found);
            }
            _ => {}
        }
        i += 1;
    }
}

/// Each place in `file` not as [`KEPT`] says, one line each.
fn wrong(file: &str, src: &str) -> Vec<String> {
    // Most name it nowhere: no need to read them as tokens. One in the list
    // is read all the same: a line there with no place left is stale.
    if !src.contains("list_files") && KEPT.iter().all(|k| k.0 != file) {
        return Vec::new();
    }
    let mut left = sites(src);
    let mut out = Vec::new();
    for &(_, in_fn, kept, _) in KEPT.iter().filter(|k| k.0 == file) {
        let n = left.remove(in_fn).unwrap_or(0);
        if n != kept {
            out.push(format!("{file}: in `{in_fn}`: {n}, the list says {kept}"));
        }
    }
    out.extend(
        left.into_iter()
            .map(|(in_fn, n)| format!("{file}: in `{in_fn}`: {n}, not in the list")),
    );
    out
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return; // a crate with no `src`
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn what_takes_the_files_panels_list_says_why() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for top in ["crates", "apps"] {
        for member in std::fs::read_dir(repo.join(top)).unwrap() {
            rust_files(&member.unwrap().path().join("src"), &mut files);
        }
    }
    assert!(files.len() > 200, "no sources under {}", repo.display());
    let mut out = Vec::new();
    let mut read = Vec::new();
    for path in files {
        let name = path.strip_prefix(&repo).unwrap().to_str().unwrap();
        let name = name.replace('\\', "/");
        if name.ends_with("_tests.rs") || name.ends_with("/tests.rs") {
            continue;
        }
        let src = std::fs::read_to_string(&path).unwrap();
        out.extend(wrong(&name, &src));
        read.push(name);
    }
    // No place in an app now: that they are read is seen here alone.
    let app = "apps/desktop/src/main.rs";
    for file in KEPT.iter().map(|k| k.0).chain([app]) {
        assert!(read.iter().any(|f| f == file), "{file} is not read");
    }
    out.sort();
    assert!(out.is_empty(), "{}\n\n{FIX}", out.join("\n"));
}

/// A new place is found however it is written; a test, a comment and a
/// function's own name are none.
#[test]
fn a_new_place_is_found_however_it_is_written() {
    for body in [
        "for f in s.list_files(id)? {}",
        "let f = s\n    .list_files\n    (id);",
        "let f = od_store::files::list_files(root);",
        "let f = root.map(files::list_files);",
        "assert!(matches!(s.list_files(id), Ok(_)));",
        "#[cfg(test)] { x(); } let f = s.list_files(id);",
    ] {
        let src = format!("impl A {{ fn before(&self); fn planted(&self) {{ {body} }} }}");
        assert_eq!(sites(&src), [("planted".to_owned(), 1)].into(), "{body}");
        assert_eq!(wrong("crates/od-new/src/lib.rs", &src).len(), 1, "{body}");
    }
    assert_eq!(sites("use files::list_files as all;").len(), 1);
    for src in [
        "/// `list_files(root)`\nfn a() { /* list_files(r) */ let s = \"list_files\"; }",
        "#[cfg(test)]\nmod tests { fn a() { list_files(r); } }",
        "pub fn list_files(root: &Path) {}",
    ] {
        assert_eq!(sites(src), Found::new(), "{src}");
    }
}

/// A line of [`KEPT`] whose place is gone is told, with no `list_files` left
/// in the file too: it would let the next one in without a word.
#[test]
fn a_line_with_no_place_left_is_told() {
    for (file, in_fn, ..) in KEPT {
        for src in ["fn other() {}", "fn other() { list_files(root); }"] {
            let told = wrong(file, src);
            let line = format!("{file}: in `{in_fn}`: 0, the list says");
            assert!(told.iter().any(|t| t.starts_with(&line)), "{told:?}");
        }
    }
    assert_eq!(wrong("crates/od-new/src/lib.rs", "fn other() {}").len(), 0);
}
