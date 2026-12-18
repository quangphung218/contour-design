//! Nothing downloads in the background (decisions, General constraints):
//! yt-dlp and the films it fetches are downloaded only by
//! `reference_link::fetch`, which only the reference command calls (the
//! route, and the CLI without a project).
//!
//! The sources are read as tokens (comments left out) and as Rust (`syn`),
//! so a `use` split over lines, `use … as`, a function passed as a value
//! and a call inside a macro are all seen:
//! - only the files in [`ALLOWED`] (full path) name `reference_link`;
//! - in them, `fetch`, `download`, `install_ytdlp` and `install_asset` of
//!   that module are never imported, re-exported or passed as a value, and
//!   are called only where [`CALLS`] says, as many times;
//! - no `pub use` names the module (a re-export under another name).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use proc_macro2::{TokenStream, TokenTree};
use std::collections::BTreeMap;
use std::path::Path;
use std::str::FromStr as _;
use syn::visit::{self, Visit};
use syn::{Expr, UseTree};

const MODULE: &str = "reference_link";
/// The functions that download, and `fetch`, which runs them.
const NAMES: &[&str] = &["fetch", "download", "install_ytdlp", "install_asset"];
const LINK: &str = "crates/od-server/src/routes/w3/reference_link.rs";

/// The files that may name the module, from the repository root, and why.
const ALLOWED: &[(&str, &str)] = &[
    ("crates/od-server/src/routes/w3/mod.rs", "declares it"),
    (LINK, "the module itself"),
    (
        "crates/od-server/src/routes/w3/reference.rs",
        "the route of the reference command",
    ),
    (
        "crates/od-cli/src/media_cmd.rs",
        "the reference command without a project",
    ),
];

/// Every call there is: file, function called, the function it is in, how
/// many times.
const CALLS: &[(&str, &str, &str, usize)] = &[
    (
        "crates/od-server/src/routes/w3/reference.rs",
        "fetch",
        "reference",
        1,
    ),
    (
        "crates/od-cli/src/media_cmd.rs",
        "fetch",
        "run_reference",
        1,
    ),
    (LINK, "install_ytdlp", "fetch", 1),
    (LINK, "install_asset", "install_ytdlp", 1),
    (LINK, "download", "fetch", 1),
];

fn idents(ts: TokenStream, out: &mut Vec<String>) {
    for t in ts {
        match t {
            TokenTree::Ident(i) => out.push(i.to_string()),
            TokenTree::Group(g) => idents(g.stream(), out),
            _ => {}
        }
    }
}

/// One of [`NAMES`] of the module, as `path` writes it in `file`.
fn target(file: &str, path: &syn::Path) -> Option<String> {
    let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    let last = segs.last()?;
    if !NAMES.contains(&last.as_str()) {
        return None;
    }
    let before = segs.len().checked_sub(2).map(|i| segs[i].as_str());
    let ours = before == Some(MODULE)
        || (file == LINK && (segs.len() == 1 || (segs.len() == 2 && before == Some("self"))));
    ours.then(|| last.clone())
}

struct Scan<'a> {
    file: &'a str,
    in_fn: Vec<String>,
    calls: Vec<(String, String)>,
    defs: Vec<String>,
    problems: Vec<String>,
}

impl Scan<'_> {
    fn problem(&mut self, what: String) {
        self.problems.push(format!("{}: {what}", self.file));
    }
}

fn use_names(tree: &UseTree, under_module: bool, out: &mut Vec<(String, bool)>) {
    match tree {
        UseTree::Path(p) => use_names(&p.tree, under_module || p.ident == MODULE, out),
        UseTree::Name(n) => out.push((n.ident.to_string(), under_module)),
        UseTree::Rename(r) => out.push((r.ident.to_string(), under_module)),
        UseTree::Glob(_) => out.push(("*".into(), under_module)),
        UseTree::Group(g) => g.items.iter().for_each(|t| use_names(t, under_module, out)),
    }
}

impl<'ast> Visit<'ast> for Scan<'_> {
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.defs.push(f.sig.ident.to_string());
        self.in_fn.push(f.sig.ident.to_string());
        visit::visit_item_fn(self, f);
        self.in_fn.pop();
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        self.defs.push(f.sig.ident.to_string());
        self.in_fn.push(f.sig.ident.to_string());
        visit::visit_impl_item_fn(self, f);
        self.in_fn.pop();
    }

    fn visit_item_use(&mut self, u: &'ast syn::ItemUse) {
        let mut names = Vec::new();
        use_names(&u.tree, false, &mut names);
        let public = !matches!(u.vis, syn::Visibility::Inherited);
        for (name, under) in names {
            if name == MODULE && public {
                self.problem(format!("re-exports `{MODULE}`"));
            }
            if NAMES.contains(&name.as_str()) || (under && name == "*") {
                self.problem(format!("imports `{name}` of `{MODULE}`"));
            }
        }
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let Expr::Path(p) = &*c.func
            && let Some(name) = target(self.file, &p.path)
        {
            let in_fn = self.in_fn.last().cloned().unwrap_or_default();
            self.calls.push((name, in_fn));
            for a in &c.args {
                self.visit_expr(a);
            }
            return;
        }
        visit::visit_expr_call(self, c);
    }

    fn visit_expr_path(&mut self, p: &'ast syn::ExprPath) {
        if let Some(name) = target(self.file, &p.path) {
            self.problem(format!("passes `{name}` as a value"));
        }
        visit::visit_expr_path(self, p);
    }
}

/// What is wrong in `file` (from the repository root) of source `src`.
fn problems(file: &str, src: &str) -> Vec<String> {
    let Ok(tokens) = TokenStream::from_str(src) else {
        return vec![format!("{file}: not Rust")];
    };
    let mut words = Vec::new();
    idents(tokens, &mut words);
    let allowed = ALLOWED.iter().any(|(f, _)| *f == file);
    if !allowed {
        return if words.iter().any(|w| w == MODULE) {
            vec![format!("{file}: names `{MODULE}`")]
        } else {
            Vec::new()
        };
    }
    let Ok(ast) = syn::parse_file(src) else {
        return vec![format!("{file}: not Rust")];
    };
    let mut scan = Scan {
        file,
        in_fn: Vec::new(),
        calls: Vec::new(),
        defs: Vec::new(),
        problems: Vec::new(),
    };
    scan.visit_file(&ast);
    // Calls where they belong, as many as there are.
    let mut found: BTreeMap<(String, String), usize> = BTreeMap::new();
    for c in &scan.calls {
        *found.entry(c.clone()).or_default() += 1;
    }
    let mut want: BTreeMap<(String, String), usize> = BTreeMap::new();
    for (f, name, in_fn, n) in CALLS {
        if *f == file {
            want.insert(((*name).to_owned(), (*in_fn).to_owned()), *n);
        }
    }
    if found != want {
        scan.problem(format!("calls {found:?}, expected {want:?}"));
    }
    // Every mention is a call read above or a definition: one inside a
    // macro (not read as Rust) is not.
    for name in NAMES {
        let seen = words.iter().filter(|w| w == name).count();
        let read = scan.calls.iter().filter(|(n, _)| n == name).count()
            + scan.defs.iter().filter(|d| d == name).count();
        if seen != read {
            scan.problem(format!("names `{name}` {seen} times, {read} read"));
        }
    }
    scan.problems
}

/// The unit tests of [`LINK`], a module of it (`#[path]`): they call its
/// functions to test them.
const LINK_TESTS: &str = "crates/od-server/src/routes/w3/reference_link_tests.rs";

/// Whether the scan leaves out `rel` (from the repository root): a crate's
/// integration tests and benches (`crates/<name>/tests`, `…/benches`, built
/// apart from the product),
/// [`LINK_TESTS`], and build output. A `tests` folder deeper in a crate and
/// a file called like [`LINK_TESTS`] elsewhere are product code.
fn skipped(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    let integration = parts.len() >= 3
        && matches!(parts[0], "crates" | "apps")
        && matches!(parts[2], "tests" | "benches");
    integration
        || rel == LINK_TESTS
        || parts
            .iter()
            .any(|p| matches!(*p, "target" | "node_modules" | "e2e"))
}

/// The files `file` (from the repository root) pulls into itself with
/// `#[path = "…"]` or `include!("…")`, from the repository root.
fn pulled_in(file: &str, src: &str) -> Vec<String> {
    let compact: String = src.chars().filter(|c| !c.is_whitespace()).collect();
    let dir = file.rsplit_once('/').map_or("", |(d, _)| d);
    let mut out = Vec::new();
    for head in ["#[path=\"", "include!(\"", "include!{\"", "include![\""] {
        for (at, _) in compact.match_indices(head) {
            let rest = &compact[at + head.len()..];
            let Some(end) = rest.find('"') else { continue };
            let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
            for p in rest[..end].split('/') {
                match p {
                    "." | "" => {}
                    ".." => {
                        parts.pop();
                    }
                    p => parts.push(p),
                }
            }
            out.push(parts.join("/"));
        }
    }
    out
}

/// A file pulled into `file` that the scan leaves out, so would not read.
fn hidden_pulls(file: &str, src: &str) -> Vec<String> {
    pulled_in(file, src)
        .into_iter()
        .filter(|t| skipped(t) && !(file == LINK && t == LINK_TESTS))
        .map(|t| format!("{file}: pulls in {t}, a file the scan leaves out"))
        .collect()
}

fn sources(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let rel = p
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if skipped(&rel) {
            continue;
        }
        if p.is_dir() {
            sources(&p, root, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push((rel, std::fs::read_to_string(&p).unwrap()));
        }
    }
}

#[test]
fn only_the_reference_command_downloads() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = root.canonicalize().unwrap();
    let mut files = Vec::new();
    for d in ["crates", "apps"] {
        sources(&root.join(d), &root, &mut files);
    }
    for (f, _) in ALLOWED {
        assert!(
            files.iter().any(|(p, _)| p == f),
            "{f} is gone: fix ALLOWED"
        );
    }
    let all: Vec<String> = files
        .iter()
        .flat_map(|(f, s)| problems(f, s).into_iter().chain(hidden_pulls(f, s)))
        .collect();
    assert!(
        all.is_empty(),
        "a download outside the reference command: {all:#?}"
    );
}

/// Each way of writing a download outside the command is found.
#[test]
fn the_scan_finds_each_way_of_writing_it() {
    let route = "crates/od-server/src/routes/w3/reference.rs";
    let cli = "crates/od-cli/src/media_cmd.rs";
    let good_route =
        "fn reference() { let got = super::reference_link::fetch(&raw, &b, &d, &t)?; }";
    assert!(
        problems(route, good_route).is_empty(),
        "{:?}",
        problems(route, good_route)
    );
    for (file, src, want) in [
        // Another file, however it names the module.
        (
            "crates/od-server/src/routes/probe_bg/a.rs",
            "use crate::routes::w3::reference_link::{\n    download,\n};\nfn f() { download(&y, &f, u, d, l, t); }",
            "names `reference_link`",
        ),
        (
            "crates/od-server/src/routes/probe_bg/a.rs",
            "use crate::routes::w3::reference_link as rl;\nfn f() { let get = rl::fetch; get(); }",
            "names `reference_link`",
        ),
        (
            "crates/od-server/src/routes/probe_bg/a.rs",
            "use crate::routes::w3::reference_link::{\n    fetch,\n    Fetched,\n};",
            "names `reference_link`",
        ),
        // A file named like an allowed one, elsewhere.
        (
            "crates/od-store/src/reference.rs",
            "fn reference() { super::reference_link::fetch(a, b, c, d); }",
            "names `reference_link`",
        ),
        // An allowed file that hands it on.
        (
            route,
            "pub(crate) use super::reference_link::fetch as grab;\nfn reference() { super::reference_link::fetch(a, b, c, d); }",
            "imports `fetch`",
        ),
        (
            route,
            "pub use super::reference_link as rl;\nfn reference() { super::reference_link::fetch(a, b, c, d); }",
            "re-exports",
        ),
        (
            route,
            "fn reference() { super::reference_link::fetch(a, b, c, d); }\npub fn grab() { super::reference_link::fetch(a, b, c, d); }",
            "calls",
        ),
        (
            route,
            "fn reference() { let v = vec![super::reference_link::fetch(a, b, c, d)]; }",
            "names `fetch` 1 times",
        ),
        (
            cli,
            "fn run_reference() { let f = reference_link::fetch; f(); f(); }",
            "passes `fetch` as a value",
        ),
        (
            cli,
            "fn run_reference() { reference_link::fetch(a); reference_link::download(a); }",
            "calls",
        ),
        (
            "crates/od-server/src/routes/w3/mod.rs",
            "pub mod reference_link;\npub use reference_link::*;",
            "imports `*`",
        ),
        (
            LINK,
            "pub fn fetch() { install_ytdlp(); download(); }\npub fn install_ytdlp() { install_asset(); }\nfn install_asset() {}\nfn download() {}\npub fn later() { download(); }",
            "calls",
        ),
        (
            LINK,
            "pub fn fetch() { install_ytdlp(); download(); }\npub fn install_ytdlp() { install_asset(); }\nfn install_asset() {}\nfn download() {}\nstatic D: fn() = download;",
            "passes `download` as a value",
        ),
    ] {
        let found = problems(file, src);
        assert!(
            found.iter().any(|p| p.contains(want)),
            "{want:?} not found in {file}:\n{src}\n{found:?}"
        );
    }
}

/// The scan leaves out only a crate's integration tests and the link's own
/// unit tests, and sees a skipped file pulled into a scanned one.
#[test]
fn the_scan_skips_only_the_tests_built_apart() {
    for rel in [
        "crates/od-server/tests/reference_downloads.rs",
        "apps/desktop/tests/a.rs",
        "crates/od-server/benches/sse_latency.rs",
        LINK_TESTS,
        "crates/od-ui/e2e/x.rs",
    ] {
        assert!(skipped(rel), "{rel}");
    }
    for rel in [
        "crates/od-server/src/routes/tests/grab.rs",
        "crates/od-server/src/tests/a.rs",
        "crates/od-store/src/reference_link_tests.rs",
        "crates/od-server/src/routes/w3/reference.rs",
    ] {
        assert!(!skipped(rel), "{rel}");
    }
    let file = "crates/od-store/src/a.rs";
    for (src, want) in [
        (
            "#[path = \"../tests/grab.rs\"]\nmod grab;",
            "crates/od-store/tests/grab.rs",
        ),
        (
            "#[path =\n    \"../../od-server/src/routes/w3/reference_link_tests.rs\"]\nmod t;",
            LINK_TESTS,
        ),
        (
            "include!(\"../tests/grab.rs\");",
            "crates/od-store/tests/grab.rs",
        ),
    ] {
        let got = hidden_pulls(file, src);
        assert!(got.len() == 1 && got[0].contains(want), "{src}: {got:?}");
    }
    // A unit test module beside its file is scanned itself; the link's own
    // tests are its module.
    assert!(hidden_pulls(file, "#[path = \"a_tests.rs\"]\nmod tests;").is_empty());
    assert!(hidden_pulls(LINK, "#[path = \"reference_link_tests.rs\"]\nmod tests;").is_empty());
}
