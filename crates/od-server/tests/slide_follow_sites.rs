//! A write of a page that can reorder a deck's slides carries along what
//! goes by slide place (od-server invariant 19, `src/slide_follow.rs`):
//!
//! - no code in `src/` restores a version or records one through the
//!   store calls that do not give the page before (`restore_version`,
//!   `restore_version_if`, `create_version`): their `_seen` forms do;
//! - a function that calls `restore_version_seen`, `create_version_seen`,
//!   `write_file_seen` or `edit_html_tracked` also calls
//!   `follow_slide_order` or `follow_write` (in it or in a closure in it).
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

/// Store calls that do not give the page before.
const BANNED: &[&str] = &["restore_version", "restore_version_if", "create_version"];
/// Writes that give the page before: their caller follows the slides.
const SEEN: &[&str] = &[
    "restore_version_seen",
    "create_version_seen",
    "write_file_seen",
    "edit_html_tracked",
];
const FOLLOW: &[&str] = &["follow_slide_order", "follow_write"];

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
        for banned in BANNED.iter().filter(|b| calls.contains(**b)) {
            let instead = if banned.starts_with("restore") {
                "restore_version_seen"
            } else {
                "create_version_seen"
            };
            out.push(format!(
                "{file}: `{name}` calls `{banned}`: use `{instead}` and `follow_slide_order`"
            ));
        }
        let writes: Vec<&&str> = SEEN.iter().filter(|s| calls.contains(**s)).collect();
        let follows = FOLLOW.iter().any(|f| calls.contains(*f));
        let kept = KEPT
            .iter()
            .any(|(f, n, _)| *f == file && *n == name.as_str());
        if !writes.is_empty() && !follows && !kept {
            out.push(format!(
                "{file}: `{name}` writes a page ({writes:?}) and does not call `follow_slide_order`/`follow_write`"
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
        "mod m { fn a(s: &Store) { s.create_version_seen(&id, &f, req); } }",
    ];
    for source in bad {
        assert!(!problems("x.rs", source).is_empty(), "missed:\n{source}");
    }
    let good = [
        "fn a(s: &Store) { let x = s.restore_version_seen(&id, &f, &v, None, None)?; follow_slide_order(s, &id, &p, &b, &a); }",
        "fn a(s: &Store) { let (f, b) = s.write_file_seen(&id, &f, x, true, None)?; crate::slide_follow::follow_write(s, &id, &f.path, b, x); }",
        "fn a(s: &Store) { s.write_file(&id, &f, b, true, None); }",
        "// s.create_version(&id, &f, req)\nfn a() { let t = \"s.restore_version(x)\"; }",
    ];
    for source in good {
        assert_eq!(problems("x.rs", source), Vec::<String>::new(), "{source}");
    }
}
