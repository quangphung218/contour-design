//! A `GET` only reads: an `<img>` or a link on any site sends one with no
//! `Origin`, so the origin guard lets it through (od-server trap, #271). A
//! `GET` handler that starts a process, probes the agent CLIs, records a
//! setup step or writes a file fails here; such work is a `POST`. A `GET`
//! that must stay one is listed in [`KEPT`] with why.
//!
//! The sources are parsed as Rust (`syn`): comments and strings are not
//! code, line breaks do not matter. A `GET` is a call of axum's `get`
//! (through `use … as`, or a full path), a `.get(h)` on a method router,
//! or `on(MethodFilter::GET, h)` / `.on(…GET…, h)`. Its handler is found by
//! name among the `fn`s of `src/` (as in `put_reads_if_match.rs`); a
//! closure, or a name not found, fails.
//!
//! From the handler the scan follows every call written as a path (`f(…)`,
//! `module::f(…)`, `crate::…::f(…)`, through `use … as`) to a `fn` of `src/`
//! it names alone, to a fixed point; calls inside macros (`tokio::join!`)
//! too. What it refuses on the way ([`forbidden`]):
//! - `Command::new` (any `Command`: std, tokio);
//! - a call (path or method) named `detect_all…`, `detect_one`,
//!   `record_setup` or `patch_config`;
//! - a `std::fs`/`tokio::fs` write, `File::create`, `OpenOptions`.
//!
//! Not seen: a method call is checked by its name only (a method named
//! `write` is a lock as often as a file), never followed; a call into
//! another crate (`od_store` writing its database) is not followed; a
//! middleware is not a handler (`preview.rs:raw_bridge` records the first
//! preview: a frame loads its page only with a `GET`).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};
use syn::{Expr, UseTree};

/// `GET` routes that do more than read: path, why.
const KEPT: &[(&str, &str)] = &[
    (
        "/api/agents",
        "the agent list every screen reads: probes only an agent whose binary or PATH changed (`AgentCache`), and records setup step 2 once; a POST would change every caller (PR 5 notes)",
    ),
    (
        "/api/projects/{id}/react/{*path}",
        "a component page the preview frame loads (a frame loads only with a GET); records the project's first preview once, as `raw_bridge` does",
    ),
];

#[derive(Clone)]
struct FnDef {
    module: Vec<String>,
    file: PathBuf,
    item: syn::ItemFn,
}

/// A file's `use` names: name → full path.
#[derive(Default)]
struct Names {
    uses: HashMap<String, Vec<String>>,
}

fn add_use(tree: &UseTree, prefix: &mut Vec<String>, out: &mut HashMap<String, Vec<String>>) {
    match tree {
        UseTree::Path(p) => {
            prefix.push(p.ident.to_string());
            add_use(&p.tree, prefix, out);
            prefix.pop();
        }
        UseTree::Name(n) => {
            let mut full = prefix.clone();
            full.push(n.ident.to_string());
            out.insert(n.ident.to_string(), full);
        }
        UseTree::Rename(r) => {
            let mut full = prefix.clone();
            full.push(r.ident.to_string());
            out.insert(r.rename.to_string(), full);
        }
        UseTree::Group(g) => g.items.iter().for_each(|t| add_use(t, prefix, out)),
        UseTree::Glob(_) => {}
    }
}

/// Whether attributes leave the item out of a non-test build.
fn test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("test")
            || (a.path().is_ident("cfg")
                && a.parse_args::<syn::Path>()
                    .is_ok_and(|p| p.is_ident("test")))
    })
}

fn collect_names(items: &[syn::Item], names: &mut Names) {
    for item in items {
        match item {
            syn::Item::Use(u) if !test_only(&u.attrs) => {
                add_use(&u.tree, &mut Vec::new(), &mut names.uses);
            }
            syn::Item::Mod(m) if !test_only(&m.attrs) => {
                if let Some((_, inner)) = &m.content {
                    collect_names(inner, names);
                }
            }
            _ => {}
        }
    }
}

fn collect_fns(items: &[syn::Item], module: &[String], file: &Path, out: &mut Vec<FnDef>) {
    for item in items {
        match item {
            syn::Item::Fn(f) if !test_only(&f.attrs) => out.push(FnDef {
                module: module.to_vec(),
                file: file.to_path_buf(),
                item: f.clone(),
            }),
            syn::Item::Mod(m) if !test_only(&m.attrs) => {
                if let Some((_, inner)) = &m.content {
                    let mut sub = module.to_vec();
                    sub.push(m.ident.to_string());
                    collect_fns(inner, &sub, file, out);
                }
            }
            _ => {}
        }
    }
}

/// The module path of source file `rel` (relative to `src`).
fn module_of(rel: &Path) -> Vec<String> {
    let mut parts: Vec<String> = rel
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let last = parts.pop().unwrap();
    let stem = last.trim_end_matches(".rs");
    if stem != "mod" && stem != "lib" && stem != "main" {
        parts.push(stem.to_owned());
    }
    parts
}

fn segments(path: &syn::Path) -> Vec<String> {
    path.segments.iter().map(|s| s.ident.to_string()).collect()
}

/// `path` with its first name expanded through the file's `use`s.
fn resolve(path: &syn::Path, names: &Names) -> Vec<String> {
    let segs = segments(path);
    match names.uses.get(&segs[0]) {
        Some(full) => full
            .iter()
            .cloned()
            .chain(segs[1..].iter().cloned())
            .collect(),
        None => segs,
    }
}

fn is_routing(full: &[String], name: &str) -> bool {
    full.last().is_some_and(|l| l == name) && full.iter().any(|s| s == "routing")
}

/// A `GET` found: the route path it was given under, its handler.
struct Get {
    route: Option<String>,
    handler: Expr,
    line: usize,
}

struct Finder<'a> {
    names: &'a Names,
    route: Option<String>,
    found: Vec<Get>,
}

impl Finder<'_> {
    fn push(&mut self, handler: &Expr) {
        self.found.push(Get {
            route: self.route.clone(),
            handler: handler.clone(),
            line: line_of(handler),
        });
    }

    /// Whether `e` is (a method chain on) a call of an axum routing fn.
    fn method_router(&self, e: &Expr) -> bool {
        match e {
            Expr::MethodCall(m) => self.method_router(&m.receiver),
            Expr::Call(c) => match &*c.func {
                Expr::Path(p) => resolve(&p.path, self.names).iter().any(|s| s == "routing"),
                _ => false,
            },
            Expr::Paren(p) => self.method_router(&p.expr),
            _ => false,
        }
    }
}

fn line_of<T: syn::spanned::Spanned>(e: &T) -> usize {
    e.span().start().line
}

/// Whether `e` names `GET` (`MethodFilter::GET`, `….or(MethodFilter::GET)`).
fn names_get(e: &Expr) -> bool {
    struct Seen(bool);
    impl<'ast> Visit<'ast> for Seen {
        fn visit_path_segment(&mut self, s: &'ast syn::PathSegment) {
            self.0 |= s.ident == "GET";
            visit::visit_path_segment(self, s);
        }
    }
    let mut seen = Seen(false);
    seen.visit_expr(e);
    seen.0
}

impl<'ast> Visit<'ast> for Finder<'_> {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        if !test_only(&m.attrs) {
            visit::visit_item_mod(self, m);
        }
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        if !test_only(&f.attrs) {
            visit::visit_item_fn(self, f);
        }
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        let name = m.method.to_string();
        if name == "route" && m.args.len() == 2 {
            self.visit_expr(&m.receiver);
            let path = match &m.args[0] {
                Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) => Some(s.value()),
                _ => None,
            };
            let outer = std::mem::replace(&mut self.route, path);
            self.visit_expr(&m.args[1]);
            self.route = outer;
            return;
        }
        if name == "get" && m.args.len() == 1 && self.method_router(&m.receiver) {
            self.push(&m.args[0]);
        }
        if name == "on"
            && m.args.len() == 2
            && names_get(&m.args[0])
            && self.method_router(&m.receiver)
        {
            self.push(&m.args[1]);
        }
        visit::visit_expr_method_call(self, m);
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let Expr::Path(p) = &*c.func {
            let full = resolve(&p.path, self.names);
            if is_routing(&full, "get") && c.args.len() == 1 {
                self.push(&c.args[0]);
            }
            if is_routing(&full, "on") && c.args.len() == 2 && names_get(&c.args[0]) {
                self.push(&c.args[1]);
            }
        }
        visit::visit_expr_call(self, c);
    }
}

/// The `fn` that `path` (written in file `file` of module `module`) names
/// alone, if any.
fn find_fn<'a>(
    full: &[String],
    module: &[String],
    file: &Path,
    fns: &'a [FnDef],
) -> Result<&'a FnDef, usize> {
    let name = full.last().unwrap();
    let mut qualifier: Vec<String> = Vec::new();
    let mut base = module.to_vec();
    for seg in &full[..full.len() - 1] {
        match seg.as_str() {
            "crate" | "od_server" => base.clear(),
            "self" => {}
            "super" => {
                base.pop();
            }
            other => qualifier.push(other.to_owned()),
        }
    }
    let candidates: Vec<&FnDef> = fns
        .iter()
        .filter(|f| f.item.sig.ident == name.as_str())
        .filter(|f| f.module.ends_with(&qualifier))
        .collect();
    let same_file: Vec<&FnDef> = candidates
        .iter()
        .copied()
        .filter(|f| qualifier.is_empty() && f.file == file)
        .collect();
    let under_base: Vec<&FnDef> = candidates
        .iter()
        .copied()
        .filter(|f| {
            let mut want = base.clone();
            want.extend(qualifier.iter().cloned());
            f.module == want
        })
        .collect();
    match (
        same_file.as_slice(),
        under_base.as_slice(),
        candidates.as_slice(),
    ) {
        ([one], _, _) | (_, [one], _) => Ok(one),
        // A bare name not `use`d is of its own module (or a local
        // closure, or a prelude fn): never one of another module.
        (_, _, [one]) if !qualifier.is_empty() => Ok(one),
        _ => Err(candidates.len()),
    }
}

/// Calls by these names do more than read, whatever they are called on.
fn named_side_effect(name: &str) -> bool {
    name.starts_with("detect_all") || matches!(name, "detect_one" | "record_setup" | "patch_config")
}

/// What `fs::<name>` / `File::<name>` call writes.
const FS_WRITES: &[&str] = &[
    "write",
    "create_dir",
    "create_dir_all",
    "remove_file",
    "remove_dir",
    "remove_dir_all",
    "rename",
    "copy",
    "hard_link",
    "soft_link",
    "symlink",
    "set_permissions",
];

/// Why the call of `full` (a path, expanded) does more than read, if it does.
fn forbidden(full: &[String]) -> Option<String> {
    let last = full.last()?.as_str();
    let owner = full.len().checked_sub(2).map(|i| full[i].as_str());
    if owner == Some("Command") && last == "new" {
        return Some("starts a process (`Command::new`)".to_owned());
    }
    if named_side_effect(last) {
        return Some(format!("calls `{last}`"));
    }
    if owner == Some("fs") && FS_WRITES.contains(&last) {
        return Some(format!("writes a file (`fs::{last}`)"));
    }
    if owner == Some("File") && matches!(last, "create" | "create_new") {
        return Some(format!("writes a file (`File::{last}`)"));
    }
    if owner == Some("OpenOptions") {
        return Some("opens a file to write (`OpenOptions`)".to_owned());
    }
    None
}

/// The calls in one `fn`: paths (expanded) and method names, with lines.
#[derive(Default)]
struct Calls {
    paths: Vec<(Vec<String>, usize)>,
    methods: Vec<(String, usize)>,
}

struct CallFinder<'a> {
    names: &'a Names,
    calls: Calls,
}

impl<'ast> Visit<'ast> for CallFinder<'_> {
    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let Expr::Path(p) = &*c.func {
            self.calls
                .paths
                .push((resolve(&p.path, self.names), line_of(c)));
        }
        visit::visit_expr_call(self, c);
    }

    fn visit_expr_path(&mut self, p: &'ast syn::ExprPath) {
        // A fn passed as a value (`.map(std::fs::remove_file)`), or the
        // callee itself (counted twice, which changes nothing).
        self.calls
            .paths
            .push((resolve(&p.path, self.names), line_of(p)));
        visit::visit_expr_path(self, p);
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        self.calls.methods.push((m.method.to_string(), line_of(m)));
        visit::visit_expr_method_call(self, m);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        if let Ok(args) = m.parse_body_with(Punctuated::<Expr, syn::Token![,]>::parse_terminated) {
            args.iter().for_each(|e| self.visit_expr(e));
        }
        visit::visit_macro(self, m);
    }

    fn visit_item(&mut self, _: &'ast syn::Item) {
        // An item inside the body (a nested `fn`) is reached only if called.
    }
}

/// Why `start` does more than read: the chain of calls to the first
/// forbidden one.
fn side_effect(
    start: &FnDef,
    fns: &[FnDef],
    names_of: &BTreeMap<PathBuf, Names>,
) -> Option<String> {
    let key = |f: &FnDef| {
        let at = f.item.sig.ident.span().start();
        (f.file.clone(), at.line, at.column)
    };
    let mut seen = HashSet::from([key(start)]);
    let mut queue = vec![(start, vec![start.item.sig.ident.to_string()])];
    while let Some((f, chain)) = queue.pop() {
        let names = &names_of[&f.file];
        let mut finder = CallFinder {
            names,
            calls: Calls::default(),
        };
        finder.visit_block(&f.item.block);
        let calls = finder.calls;
        let at = |line: usize| format!("{} ({}:{line})", chain.join(" → "), f.file.display());
        for (name, line) in &calls.methods {
            if named_side_effect(name) {
                return Some(format!("{}: calls `.{name}()`", at(*line)));
            }
        }
        for (full, line) in &calls.paths {
            if let Some(why) = forbidden(full) {
                return Some(format!("{}: {why}", at(*line)));
            }
            if let Ok(next) = find_fn(full, &f.module, &f.file, fns)
                && seen.insert(key(next))
            {
                let mut chain = chain.clone();
                chain.push(next.item.sig.ident.to_string());
                queue.push((next, chain));
            }
        }
    }
    None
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

/// Parsed sources: (relative path, file).
type Sources = Vec<(PathBuf, syn::File)>;

fn gets(file: &syn::File, names: &Names) -> Vec<Get> {
    let mut finder = Finder {
        names,
        route: None,
        found: Vec::new(),
    };
    finder.visit_file(file);
    finder.found
}

/// What breaks the rule in `sources`: `file:line route: why`.
fn violations(sources: &Sources) -> Vec<String> {
    let mut fns = Vec::new();
    let mut names_of = BTreeMap::new();
    for (rel, file) in sources {
        collect_fns(&file.items, &module_of(rel), rel, &mut fns);
        let mut names = Names::default();
        collect_names(&file.items, &mut names);
        names_of.insert(rel.clone(), names);
    }
    let kept: HashMap<&str, &str> = KEPT.iter().copied().collect();
    let mut out = Vec::new();
    for (rel, file) in sources {
        let names = &names_of[rel];
        for get in gets(file, names) {
            let route = get.route.as_deref().unwrap_or("(no route path)");
            let at = format!("{}:{} {route}", rel.display(), get.line);
            let handler = match &get.handler {
                Expr::Path(p) => find_fn(&resolve(&p.path, names), &module_of(rel), rel, &fns)
                    .map_err(|n| {
                        format!(
                            "handler `{}` not found ({n} candidates)",
                            segments(&p.path).join("::")
                        )
                    }),
                _ => Err("a closure or expression handler, not a `fn`".to_owned()),
            };
            match handler {
                Ok(f) => {
                    if let Some(why) = side_effect(f, &fns, &names_of)
                        && !kept.contains_key(route)
                    {
                        out.push(format!(
                            "{at}: {why} (make it a POST, or list the route in KEPT with why)"
                        ));
                    }
                }
                Err(why) => out.push(format!("{at}: {why}")),
            }
        }
    }
    out
}

fn parse(text: &str) -> syn::File {
    syn::parse_file(text).unwrap()
}

fn src() -> Sources {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    files.sort();
    files
        .into_iter()
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap();
            (p.strip_prefix(&root).unwrap().to_path_buf(), parse(&text))
        })
        .collect()
}

#[test]
fn every_get_route_only_reads() {
    let bad = violations(&src());
    assert!(
        bad.is_empty(),
        "GET routes that do more than read:\n{}",
        bad.join("\n")
    );
}

#[test]
fn every_kept_route_is_a_get_that_does_more_than_read() {
    // A listed route that went, or that only reads now, leaves the list.
    let sources = src();
    let mut fns = Vec::new();
    let mut names_of = BTreeMap::new();
    for (rel, file) in &sources {
        collect_fns(&file.items, &module_of(rel), rel, &mut fns);
        let mut names = Names::default();
        collect_names(&file.items, &mut names);
        names_of.insert(rel.clone(), names);
    }
    let mut writing = Vec::new();
    for (rel, file) in &sources {
        for get in gets(file, &names_of[rel]) {
            let Expr::Path(p) = &get.handler else {
                continue;
            };
            let full = resolve(&p.path, &names_of[rel]);
            if let Ok(f) = find_fn(&full, &module_of(rel), rel, &fns)
                && side_effect(f, &fns, &names_of).is_some()
            {
                writing.extend(get.route);
            }
        }
    }
    for (route, _) in KEPT {
        assert!(
            writing.iter().any(|r| r == route),
            "{route} is listed in KEPT but is no GET that does more than read"
        );
    }
}

/// The rule on sources written every way it may meet: each case is a
/// `routes/x.rs` beside a `routes/other.rs`.
fn check(x: &str) -> Vec<String> {
    let sources = vec![
        (PathBuf::from("routes/x.rs"), parse(x)),
        (
            PathBuf::from("routes/other.rs"),
            parse(
                "pub async fn spawns() { tokio::process::Command::new(\"x\"); } \
                 pub async fn reads() { let _ = std::fs::read(\"x\"); }",
            ),
        ),
    ];
    violations(&sources)
}

const ROUTE: &str = "use axum::routing::get; fn r() { R::new().route(\"/a\", get(h)); }";

#[test]
fn the_rule_finds_a_get_written_any_way() {
    let cases: &[(&str, &str)] = &[
        ("bare", ROUTE),
        (
            "grouped",
            "use axum::routing::{get, post}; fn r() { R::new().route(\"/a\", post(p).get(h)); }",
        ),
        (
            "full path",
            "fn r() { R::new().route(\"/a\", axum::routing::get(h)); }",
        ),
        (
            "renamed",
            "use axum::routing::get as g; fn r() { R::new().route(\"/a\", g(h)); }",
        ),
        (
            "routing module",
            "use axum::routing; fn r() { R::new().route(\"/a\", routing::get(h)); }",
        ),
        (
            "method",
            "use axum::routing::post; fn r() { R::new().route(\"/a\", post(p).get(h)); }",
        ),
        (
            "broken lines",
            "use axum::routing::post; fn r() { R::new().route(\n\"/a\",\npost(p)\n.get(\nh,\n),\n); }",
        ),
        (
            "on GET",
            "use axum::routing::{on, MethodFilter}; fn r() { R::new().route(\"/a\", on(MethodFilter::GET, h)); }",
        ),
        (
            "on GET or",
            "use axum::routing::{on, MethodFilter}; fn r() { R::new().route(\"/a\", on(MethodFilter::POST.or(MethodFilter::GET), h)); }",
        ),
        (
            "variable",
            "use axum::routing::get; fn r() { let m = get(h); R::new().route(\"/a\", m); }",
        ),
        (
            "self path",
            "use axum::routing::get; fn r() { R::new().route(\"/a\", get(self::h)); }",
        ),
    ];
    for (what, router) in cases {
        let bad = check(&format!(
            "{router} async fn h() {{ std::fs::write(\"x\", b\"\"); }}"
        ));
        assert_eq!(bad.len(), 1, "{what}: {bad:?}");
        let ok = check(&format!(
            "{router} async fn h() {{ let _ = std::fs::read(\"x\"); }}"
        ));
        assert!(ok.is_empty(), "{what}: {ok:?}");
    }
    // A POST that writes is no GET.
    let post = "use axum::routing::post; fn r() { R::new().route(\"/a\", post(h)); } async fn h() { std::fs::write(\"x\", b\"\"); }";
    assert!(check(post).is_empty());
}

#[test]
fn the_rule_finds_a_side_effect_written_any_way() {
    let bad: &[&str] = &[
        // A process, any `Command`, however named.
        "async fn h() { tokio::process::Command::new(\"x\"); }",
        "async fn h() { std::process::Command::new(\"x\"); }",
        "use std::process::Command; async fn h() { Command::new(\"x\").spawn(); }",
        "use tokio::process::Command as Cmd; async fn h() { Cmd::new(\"x\"); }",
        "use std::process; async fn h() { process::Command::new(\"x\"); }",
        "async fn h() {\n    let c = tokio::process::Command\n        ::new(\n\"x\",\n);\n}",
        // The agent probes and setup steps, as paths and as methods.
        "async fn h() { od_runtime::detect::detect_all(p, b).await; }",
        "async fn h() { od_runtime::detect::detect_all_in(p, e, b).await; }",
        "use od_runtime::detect::detect_all_in as probe; async fn h() { probe(p, e, b).await; }",
        "async fn h(s: S) { s.runs.agents.detect_all(p, e, b).await; }",
        "async fn h(s: S) { s.agents.detect_one(d, p, e, b).await; }",
        "async fn h(s: S) { super::usage::record_setup(&s, Step::A).await; }",
        "async fn h(s: S) { crate::routes::ui::patch_config(&s, v); }",
        // A file written.
        "async fn h() { std::fs::write(\"x\", b\"\"); }",
        "async fn h() { tokio::fs::write(\"x\", b\"\").await; }",
        "use std::fs; async fn h() { fs::create_dir_all(\"x\"); }",
        "use std::fs::remove_file as rm; async fn h() { rm(\"x\"); }",
        "async fn h() { let _ = [\"x\"].iter().map(std::fs::remove_file); }",
        "async fn h() { let w = std::fs::rename; w(\"a\", \"b\"); }",
        "async fn h() { std::fs::File::create(\"x\"); }",
        "use std::fs::OpenOptions; async fn h() { OpenOptions::new().write(true).open(\"x\"); }",
        // Inside a closure, an async block, a macro.
        "async fn h() { crate::spawn::run(move || { std::fs::write(\"x\", b\"\") }); }",
        "async fn h() { let f = async { std::fs::write(\"x\", b\"\") }; f.await; }",
        "async fn h() { tokio::join!(a(), async { std::fs::write(\"x\", b\"\") }); }",
        "async fn h() { let _ = format!(\"{}\", std::fs::write(\"x\", b\"\").is_ok()); }",
        // Through the crate's own fns, however named.
        "async fn h() { helper(); } fn helper() { deeper(); } fn deeper() { std::fs::write(\"x\", b\"\"); }",
        "async fn h() { super::other::spawns().await; }",
        "async fn h() { crate::routes::other::spawns().await; }",
        "use super::other::spawns; async fn h() { spawns().await; }",
        "use super::other::spawns as go; async fn h() { go().await; }",
        "use super::other; async fn h() { other::spawns().await; }",
        "async fn h() { let _ = [1].iter().map(|_| helper()); } fn helper() { std::fs::write(\"x\", b\"\"); }",
    ];
    for handler in bad {
        assert_eq!(check(&format!("{ROUTE} {handler}")).len(), 1, "{handler}");
    }
    let ok: &[&str] = &[
        "async fn h() { let _ = std::fs::read(\"x\"); }",
        "async fn h() { super::other::reads().await; }",
        // A comment or a string is not code.
        "async fn h() { /* std::fs::write(x) Command::new */ let _ = \"record_setup()\"; }",
        // A lock or a map named like a write is no file.
        "async fn h(l: L, m: M) { l.write(); m.remove(&k); m.rename(); }",
        // Only built for tests.
        "async fn h() {} #[cfg(test)] mod t { fn h() { std::fs::write(\"x\", b\"\"); } }",
        // A nested fn that is never called.
        "async fn h() { fn unused() { std::fs::write(\"x\", b\"\"); } }",
        // A bare name not `use`d is a local closure, never another module's fn.
        "async fn h() { let spawns = || 1; spawns(); }",
        // Recursion ends.
        "async fn h() { again(); } fn again() { h(); again(); }",
    ];
    for handler in ok {
        let bad = check(&format!("{ROUTE} {handler}"));
        assert!(bad.is_empty(), "{handler}: {bad:?}");
    }
}

#[test]
fn a_kept_route_may_do_more_and_nothing_else_may() {
    let writes = "async fn h() { std::fs::write(\"x\", b\"\"); }";
    let kept = format!(
        "use axum::routing::get; fn r() {{ R::new().route(\"/api/agents\", get(h)); }} {writes}"
    );
    assert!(check(&kept).is_empty());
    let other = format!(
        "use axum::routing::get; fn r() {{ R::new().route(\"/api/agents/x\", get(h)); }} {writes}"
    );
    assert_eq!(check(&other).len(), 1);
    // A closure or a name not found fails: the scan cannot read it.
    let closure = "use axum::routing::get; fn r() { R::new().route(\"/a\", get(|| async {})); }";
    assert_eq!(check(closure).len(), 1);
    let missing = "use axum::routing::get; fn r() { R::new().route(\"/a\", get(nowhere)); }";
    assert_eq!(check(missing).len(), 1);
    // Not axum's: a `get` of a map, of a client.
    let not_routes = format!("fn r() {{ map.get(h); api::get(h); }} {writes}");
    assert!(check(&not_routes).is_empty());
}
