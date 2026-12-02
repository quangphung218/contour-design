//! The parts of the `syn` source scans in this folder that they share:
//! reading `src/` as Rust, a file's `use` names, its `fn`s by module, and
//! which items only a test build has. A scan loads it with
//! `#[path = "common/scan.rs"] mod scan;` (not through `common`, so the
//! other test binaries build no `syn`).

#![allow(dead_code)] // each scan uses a subset

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use syn::ext::IdentExt;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, UseTree};
use syn::{Meta, Token};

#[derive(Clone)]
pub struct FnDef {
    pub module: Vec<String>,
    pub file: PathBuf,
    pub item: syn::ItemFn,
}

/// A file's `use` and `type` names: name → full path.
#[derive(Default)]
pub struct Names {
    pub uses: HashMap<String, Vec<String>>,
    pub types: HashMap<String, syn::Type>,
}

pub fn add_use(tree: &UseTree, prefix: &mut Vec<String>, out: &mut HashMap<String, Vec<String>>) {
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

/// Whether `#[test]` or a bare `#[cfg(test)]` leaves the item out of a
/// non-test build (the route scans; [`test_only`] reads `all`/`any` too).
pub fn cfg_test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("test")
            || (a.path().is_ident("cfg")
                && a.parse_args::<syn::Path>()
                    .is_ok_and(|p| p.is_ident("test")))
    })
}

pub fn collect_names(items: &[syn::Item], names: &mut Names) {
    for item in items {
        match item {
            syn::Item::Use(u) if !cfg_test_only(&u.attrs) => {
                add_use(&u.tree, &mut Vec::new(), &mut names.uses);
            }
            syn::Item::Type(t) if !cfg_test_only(&t.attrs) => {
                names.types.insert(t.ident.to_string(), (*t.ty).clone());
            }
            syn::Item::Mod(m) if !cfg_test_only(&m.attrs) => {
                if let Some((_, inner)) = &m.content {
                    collect_names(inner, names);
                }
            }
            _ => {}
        }
    }
}

pub fn collect_fns(items: &[syn::Item], module: &[String], file: &Path, out: &mut Vec<FnDef>) {
    for item in items {
        match item {
            syn::Item::Fn(f) if !cfg_test_only(&f.attrs) => out.push(FnDef {
                module: module.to_vec(),
                file: file.to_path_buf(),
                item: f.clone(),
            }),
            syn::Item::Mod(m) if !cfg_test_only(&m.attrs) => {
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
pub fn module_of(rel: &Path) -> Vec<String> {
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

pub fn segments(path: &syn::Path) -> Vec<String> {
    path.segments.iter().map(|s| s.ident.to_string()).collect()
}

/// `path` with its first name expanded through the file's `use`s.
pub fn resolve(path: &syn::Path, names: &Names) -> Vec<String> {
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

pub fn is_routing(full: &[String], name: &str) -> bool {
    full.last().is_some_and(|l| l == name) && full.iter().any(|s| s == "routing")
}

pub fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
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
pub type Sources = Vec<(PathBuf, syn::File)>;

pub fn parse(text: &str) -> syn::File {
    syn::parse_file(text).unwrap()
}

pub fn src() -> Sources {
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

/// Whether a `cfg` predicate holds only when `test` does: `test`,
/// `all(…, test, …)`, `any(…)` of such predicates only; never `not(…)`.
pub fn test_only_cfg(meta: &Meta) -> bool {
    match meta {
        Meta::Path(p) => p.is_ident("test"),
        Meta::List(list) => {
            let Ok(nested) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            else {
                return false;
            };
            if list.path.is_ident("all") {
                nested.iter().any(test_only_cfg)
            } else if list.path.is_ident("any") {
                !nested.is_empty() && nested.iter().all(test_only_cfg)
            } else {
                false
            }
        }
        Meta::NameValue(_) => false,
    }
}

/// Whether `attrs` make their item one built only for tests.
pub fn test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        let path = a.path();
        if path.is_ident("cfg") {
            return a.parse_args::<Meta>().is_ok_and(|m| test_only_cfg(&m));
        }
        // `#[test]`, `#[tokio::test]`.
        path.segments.last().is_some_and(|s| s.ident == "test")
    })
}

pub fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    use syn::Item;
    match item {
        Item::Const(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::ExternCrate(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::ForeignMod(i) => &i.attrs,
        Item::Impl(i) => &i.attrs,
        Item::Macro(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Static(i) => &i.attrs,
        Item::Struct(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::TraitAlias(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Union(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        _ => &[],
    }
}

pub fn name(ident: &syn::Ident) -> String {
    ident.unraw().to_string()
}

/// A route of one method found: the route path it was given under, its
/// handler.
pub struct Route {
    pub route: Option<String>,
    pub handler: Expr,
    pub line: usize,
}

/// The routes of `method` (`"get"`, `"put"`) in `file`: a call of axum's
/// `method` (through `use … as`, or a full path), a `.method(h)` on a
/// method router, or `on(MethodFilter::METHOD, h)` / `.on(…METHOD…, h)`,
/// each under the path of the `.route` it is in.
pub fn routes(file: &syn::File, names: &Names, method: &str) -> Vec<Route> {
    let mut finder = Finder {
        names,
        method,
        filter: method.to_uppercase(),
        route: None,
        found: Vec::new(),
    };
    finder.visit_file(file);
    finder.found
}

struct Finder<'a> {
    names: &'a Names,
    method: &'a str,
    /// The `MethodFilter` constant of `method`.
    filter: String,
    route: Option<String>,
    found: Vec<Route>,
}

impl Finder<'_> {
    fn push(&mut self, handler: &Expr) {
        self.found.push(Route {
            route: self.route.clone(),
            handler: handler.clone(),
            line: handler.span().start().line,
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

/// Whether `e` names `filter` (`MethodFilter::GET`, `….or(MethodFilter::GET)`).
fn names_filter(e: &Expr, filter: &str) -> bool {
    struct Seen<'a>(&'a str, bool);
    impl<'ast> Visit<'ast> for Seen<'_> {
        fn visit_path_segment(&mut self, s: &'ast syn::PathSegment) {
            self.1 |= s.ident == self.0;
            visit::visit_path_segment(self, s);
        }
    }
    let mut seen = Seen(filter, false);
    seen.visit_expr(e);
    seen.1
}

impl<'ast> Visit<'ast> for Finder<'_> {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        if !cfg_test_only(&m.attrs) {
            visit::visit_item_mod(self, m);
        }
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        if !cfg_test_only(&f.attrs) {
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
        if name == self.method && m.args.len() == 1 && self.method_router(&m.receiver) {
            self.push(&m.args[0]);
        }
        if name == "on"
            && m.args.len() == 2
            && names_filter(&m.args[0], &self.filter)
            && self.method_router(&m.receiver)
        {
            self.push(&m.args[1]);
        }
        visit::visit_expr_method_call(self, m);
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let Expr::Path(p) = &*c.func {
            let full = resolve(&p.path, self.names);
            if is_routing(&full, self.method) && c.args.len() == 1 {
                self.push(&c.args[0]);
            }
            if is_routing(&full, "on")
                && c.args.len() == 2
                && names_filter(&c.args[0], &self.filter)
            {
                self.push(&c.args[1]);
            }
        }
        visit::visit_expr_call(self, c);
    }
}
