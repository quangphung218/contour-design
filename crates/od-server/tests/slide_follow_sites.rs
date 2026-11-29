//! A write of a page that can reorder a deck's slides carries along what
//! goes by slide place, and a read shows it where its slide is on disk
//! (od-server invariant 19, `src/slide_follow.rs`):
//!
//! - no code in `src/` restores a version, records one, makes a comment or
//!   lists comments through the store calls that carry no comment along
//!   (`restore_version`, `restore_version_if`, `create_version`,
//!   `create_comment`, `list_comments`): their `_seen` forms do, and
//!   `slide_follow::listed_comments` lists;
//! - a function that calls `restore_version_seen`, `create_version_seen`,
//!   `write_file_seen`, `edit_html_tracked`, `create_comment_seen` or
//!   `comments_on_disk` passes the rule of `slide_follow::follow_slides`
//!   (it calls it, in it or in a closure in it), not one of its own: no
//!   code but `slide_follow.rs` makes a `SlideFollow`.
//!
//! The sources are parsed as Rust (`syn`): comments and strings are not
//! code, line breaks do not matter; a call is found as a method call, a
//! call through a path (`Store::create_version(s, …)`, a module path, a
//! `use … as` of the type) and a function named as a value
//! (`let f = Store::create_version;`). A function that stays is listed
//! in [`KEPT`] with why.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use syn::visit::{self, Visit};

/// Store calls that carry no comment along, and what to call instead.
const BANNED: &[(&str, &str)] = &[
    ("restore_version", "restore_version_seen"),
    ("restore_version_if", "restore_version_seen"),
    ("create_version", "create_version_seen"),
    ("create_comment", "create_comment_seen"),
    ("list_comments", "slide_follow::listed_comments"),
];
/// Functions (file, name, call) that make a [`BANNED`] call: why.
const BANNED_KEPT: &[(&str, &str, &str, &str)] = &[
    (
        "slide_follow.rs",
        "listed_comments",
        "list_comments",
        "it is the list: the comments it reads go through comments_on_disk",
    ),
    (
        "slide_follow.rs",
        "sent_on_disk",
        "list_comments",
        "the comments a turn sends, read to go through comments_on_disk",
    ),
];
/// Store calls that carry comments along by the rule their caller passes.
const SEEN: &[&str] = &[
    "restore_version_seen",
    "create_version_seen",
    "write_file_seen",
    "edit_html_tracked",
    "create_comment_seen",
    "comments_on_disk",
];
const FOLLOW: &[&str] = &["follow_slides"];

/// Functions (file, name) that call a [`SEEN`] write and follow nothing: why.
const KEPT: &[(&str, &str, &str)] = &[];

/// Names called or named as values in one function.
#[derive(Default)]
struct Calls {
    names: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for Calls {
    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        self.names.insert(m.method.to_string());
        visit::visit_expr_method_call(self, m);
    }
    fn visit_expr_path(&mut self, p: &'ast syn::ExprPath) {
        if let Some(last) = p.path.segments.last() {
            self.names.insert(last.ident.to_string());
        }
        visit::visit_expr_path(self, p);
    }
    fn visit_expr_struct(&mut self, e: &'ast syn::ExprStruct) {
        if let Some(last) = e.path.segments.last() {
            self.names.insert(format!("{} {{}}", last.ident));
        }
        visit::visit_expr_struct(self, e);
    }
}

/// Every function of a file (free, in an `impl`, in a `mod`) with the names
/// it calls.
#[derive(Default)]
struct Fns {
    found: Vec<(String, BTreeSet<String>)>,
}

impl Fns {
    fn take(&mut self, name: String, block: &syn::Block) {
        let mut calls = Calls::default();
        calls.visit_block(block);
        self.found.push((name, calls.names));
    }
}

impl<'ast> Visit<'ast> for Fns {
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.take(f.sig.ident.to_string(), &f.block);
        visit::visit_item_fn(self, f);
    }
    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        self.take(f.sig.ident.to_string(), &f.block);
        visit::visit_impl_item_fn(self, f);
    }
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// What `source` breaks: one line per function.
fn problems(file: &str, source: &str) -> Vec<String> {
    let parsed = syn::parse_file(source).unwrap();
    let mut fns = Fns::default();
    fns.visit_file(&parsed);
    let mut out = Vec::new();
    for (name, calls) in &fns.found {
        for (banned, instead) in BANNED.iter().filter(|(b, _)| calls.contains(*b)) {
            let kept = BANNED_KEPT
                .iter()
                .any(|(f, n, c, _)| *f == file && *n == name.as_str() && c == banned);
            if !kept {
                out.push(format!(
                    "{file}: `{name}` calls `{banned}`: use `{instead}` with `follow_slides`"
                ));
            }
        }
        // A rule of its own, anywhere but where `follow_slides` makes it.
        if calls.contains("SlideFollow {}") && file != "slide_follow.rs" {
            out.push(format!(
                "{file}: `{name}` makes a `SlideFollow` of its own: use `follow_slides`"
            ));
        }
        let writes: Vec<&&str> = SEEN.iter().filter(|s| calls.contains(**s)).collect();
        let follows = FOLLOW.iter().any(|f| calls.contains(*f));
        let kept = KEPT
            .iter()
            .any(|(f, n, _)| *f == file && *n == name.as_str());
        if !writes.is_empty() && !follows && !kept {
            out.push(format!(
                "{file}: `{name}` carries comments along ({writes:?}) by no rule of `follow_slides`"
            ));
        }
    }
    out
}

#[test]
fn every_page_write_that_can_reorder_slides_carries_the_comments_along() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let mut found = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        found.extend(problems(&rel, &std::fs::read_to_string(&path).unwrap()));
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn the_scan_finds_every_way_of_writing_the_call() {
    let bad = [
        "fn a(s: &Store) { s.create_version(&id, &f, req); }",
        "fn a(s: &Store) {\n    s\n        .restore_version_if(\n            &id, &f, &v, None, None,\n        );\n}",
        "fn a(s: &Store) { let r = state.blocking(move |s| s.restore_version(&id, &f, &v, None)); }",
        "fn a(s: &Store) { od_store::Store::create_version(s, &id, &f, req); }",
        "use od_store::Store as S;\nfn a(s: &S) { S::restore_version_if(s, &id, &f, &v, None, None); }",
        "fn a() { let f = Store::create_version; }",
        "impl X { fn a(&self, s: &Store) { s.create_version(&id, &f, req); } }",
        "fn a(s: &Store) { let x = s.restore_version_seen(&id, &f, &v, None, None); }",
        "fn a(s: &Store) { s.write_file_seen(&id, &f, b, true, None); }",
        "fn a(s: &Store) { s.edit_html_tracked(&id, &f, l, |h| Ok(h.into())); }",
        "mod m { fn a(s: &Store) { s.create_version_seen(&id, &f, req, &x); } }",
        "fn a(s: &Store) { s.create_comment(&p, &c, req); }",
        "fn a(s: &Store) { let l = s.list_comments(&p, &c)?; }",
        "fn a(s: &Store) { s.create_comment_seen(&p, &c, req, &SlideFollow { rebase: &mine, known: None }); }",
        "fn a(s: &Store) { s.comments_on_disk(&p, &mut l, |_| true, &f); }",
        "fn a(s: &Store) { s.create_version_seen(&id, &f, req, &od_store::SlideFollow { rebase: &mine, known: None }); follow_slides(None); }",
        "fn a() -> SlideFollow<'static> {\n    od_store::comment_pages::SlideFollow {\n        rebase: &mine,\n        known: None,\n    }\n}",
        "fn listed_comments(s: &Store) { s.list_comments(&p, &c); }",
        "fn a(s: &Store) {\n    let f = od_store::Store::write_file_seen;\n}",
    ];
    for source in bad {
        assert!(!problems("x.rs", source).is_empty(), "missed:\n{source}");
    }
    let good = [
        "fn a(s: &Store) { let x = s.restore_version_seen(&id, &f, &v, None, None, &follow_slides(None))?; }",
        "fn a(s: &Store) { let follow = crate::slide_follow::follow_slides(Some(&p));\n s.edit_html_tracked(&id, &f, l, &follow, |h| Ok(h.into())); }",
        "fn a(s: &Store) { s.write_file_seen(&id, &f, x, true, None, &slide_follow::follow_slides(None)); }",
        "fn a(s: &Store) { s.write_file(&id, &f, b, true, None); }",
        "// s.create_version(&id, &f, req)\nfn a() { let t = \"s.restore_version(x)\"; }",
    ];
    for source in good {
        assert_eq!(problems("x.rs", source), Vec::<String>::new(), "{source}");
    }
}
