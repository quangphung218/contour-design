//! Every `PUT` route reads `If-Match` (`od_server::cas::IfMatch`), so a
//! form that saves a user's file never writes over a change made since it
//! opened (an agent, a replace, another window): `src/cas.rs`. A `PUT`
//! that does not is listed in [`KEPT`] with why.
//!
//! The sources are parsed as Rust (`syn`): comments and strings are not
//! code, line breaks do not matter. A `PUT` is a call of axum's `put`
//! (through `use … as`, or a full path), a `.put(h)` on a method router,
//! or `on(MethodFilter::PUT, h)` / `.on(…PUT…, h)`. Its handler is found
//! by name (through `use … as`, module paths) among the `fn`s of `src/`; a
//! closure, or a name not found, fails. The handler reads `If-Match` when
//! one of its arguments has the type `IfMatch` itself (through `use … as`
//! and `type … =`), under a name that does not start with `_` (an unused
//! one fails clippy's `unused_variables` anyway). `Option<IfMatch>` does
//! not count: the extractor refuses a request without the header (428),
//! and an optional one would let it through to write blind. A `PUT` outside a
//! `.route("…", …)` has no path to be listed under, so it must read it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

#[path = "common/scan.rs"]
mod scan;

use scan::{
    FnDef, Names, Sources, collect_fns, collect_names, module_of, parse, resolve, routes, segments,
    src,
};

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use syn::{Expr, FnArg, Pat};

/// `PUT` routes that do not read `If-Match`: path, why.
const KEPT: &[(&str, &str)] = &[
    (
        "/api/app-config",
        "an RFC 7396 merge patch of only the leaves changed (`patch_since`), in call-order turns; not a file the user types",
    ),
    (
        "/api/project-locations",
        "its own route under `CONFIG_LOCK`, changed one location at a time (#246)",
    ),
    (
        "/api/agent-cli-env",
        "app config (agent environment variables), not a file the user types; saved whole from Settings",
    ),
    (
        "/api/mcp/servers",
        "app config (the MCP server list), not a file the user types; replaced whole (od-server trap, #246)",
    ),
    (
        "/api/media/config",
        "a separate config store replaced whole (od-server trap, #246); not a file the user types",
    ),
    (
        "/api/projects/{id}/critique",
        "one switch (`enabled`), nothing typed to lose",
    ),
    (
        "/api/projects/{id}/conversations/{cid}/messages/{mid}",
        "an upsert of one chat message by its id for API clients (no form in the app opens on it); not a user's file",
    ),
    (
        "/api/projects/{id}/content/{*path}",
        "the Studio editors' autosave (Markdown, sketch, speaker notes): unsaved edits win over the agent's by design (`doc_view.rs`), an HTML write keeps a version",
    ),
];

fn binds_a_name(pat: &Pat) -> bool {
    match pat {
        Pat::Ident(i) => !i.ident.to_string().starts_with('_'),
        Pat::TupleStruct(t) => t.elems.iter().any(binds_a_name),
        Pat::Tuple(t) => t.elems.iter().any(binds_a_name),
        Pat::Type(t) => binds_a_name(&t.pat),
        _ => false,
    }
}

/// The name of type `ty` itself (its last path segment, through the
/// file's `use`s and `type`s), never one inside its generics.
fn type_name(ty: &syn::Type, names: &Names, depth: usize) -> Option<String> {
    if depth > 8 {
        return None;
    }
    let syn::Type::Path(p) = ty else { return None };
    let segs = segments(&p.path);
    if segs.len() == 1
        && let Some(aliased) = names.types.get(&segs[0])
    {
        return type_name(aliased, names, depth + 1);
    }
    resolve(&p.path, names).last().cloned()
}

fn reads_if_match(f: &FnDef, names: &Names) -> bool {
    f.item.sig.inputs.iter().any(|arg| {
        let FnArg::Typed(t) = arg else { return false };
        type_name(&t.ty, names, 0).as_deref() == Some("IfMatch") && binds_a_name(&t.pat)
    })
}

/// The `fn` handler `path` (written in file `file` of module `module`).
fn find_handler<'a>(
    path: &syn::Path,
    names: &Names,
    module: &[String],
    file: &Path,
    fns: &'a [FnDef],
) -> Result<&'a FnDef, String> {
    let full = resolve(path, names);
    let name = full.last().unwrap();
    let mut qualifier: Vec<String> = Vec::new();
    let mut base = module.to_vec();
    for seg in &full[..full.len() - 1] {
        match seg.as_str() {
            "crate" => base.clear(),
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
        ([one], _, _) | (_, [one], _) | (_, _, [one]) => Ok(one),
        _ => Err(format!(
            "handler `{}` not found ({} candidates)",
            full.join("::"),
            candidates.len()
        )),
    }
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
        for put in routes(file, names, "put") {
            let at = format!(
                "{}:{} {}",
                rel.display(),
                put.line,
                put.route.as_deref().unwrap_or("(no route path)")
            );
            let handler = match &put.handler {
                Expr::Path(p) => find_handler(&p.path, names, &module_of(rel), rel, &fns)
                    .map(|f| (f, &names_of[&f.file])),
                _ => Err("a closure or expression handler, not a `fn`".to_owned()),
            };
            match handler {
                Ok((f, f_names)) if reads_if_match(f, f_names) => {}
                Ok(_) if put.route.as_deref().is_some_and(|r| kept.contains_key(r)) => {}
                Ok(f) => out.push(format!(
                    "{at}: `{}` reads no `IfMatch` (add one, or list the route in KEPT with why)",
                    f.0.item.sig.ident
                )),
                Err(why) => out.push(format!("{at}: {why}")),
            }
        }
    }
    out
}

#[test]
fn every_put_route_reads_if_match() {
    let bad = violations(&src());
    assert!(
        bad.is_empty(),
        "PUT routes that do not read If-Match:\n{}",
        bad.join("\n")
    );
}

#[test]
fn every_kept_route_is_still_a_put() {
    // A listed route that went (or moved to a handler that reads it)
    // leaves the list.
    let sources = src();
    let mut puts = Vec::new();
    for (rel, file) in &sources {
        let mut names = Names::default();
        collect_names(&file.items, &mut names);
        let _ = rel;
        puts.extend(
            routes(file, &names, "put")
                .into_iter()
                .filter_map(|p| p.route),
        );
    }
    for (route, _) in KEPT {
        assert!(
            puts.iter().any(|p| p == route),
            "{route} is listed in KEPT but is no PUT route"
        );
    }
}

/// The rule, on sources written every way it may meet: each case is a
/// `routes/x.rs` beside a `cas.rs`.
fn check(x: &str) -> Vec<String> {
    let sources = vec![
        (
            PathBuf::from("cas.rs"),
            parse("pub struct IfMatch(pub Option<String>);"),
        ),
        (PathBuf::from("routes/x.rs"), parse(x)),
        (
            PathBuf::from("routes/other.rs"),
            parse("pub async fn save(t: crate::cas::IfMatch) {} pub async fn bare() {}"),
        ),
    ];
    violations(&sources)
}

const READS: &str = "use crate::cas::IfMatch; async fn h(if_match: IfMatch) {}";
const READS_NOT: &str = "async fn h(body: String) {}";

#[test]
fn the_rule_finds_a_put_written_any_way() {
    let cases: &[(&str, &str)] = &[
        (
            "bare",
            "use axum::routing::put; fn r() { R::new().route(\"/a\", put(h)); }",
        ),
        (
            "grouped",
            "use axum::routing::{get, put}; fn r() { R::new().route(\"/a\", get(g).put(h)); }",
        ),
        (
            "full path",
            "fn r() { R::new().route(\"/a\", axum::routing::put(h)); }",
        ),
        (
            "renamed",
            "use axum::routing::put as p; fn r() { R::new().route(\"/a\", p(h)); }",
        ),
        (
            "routing module",
            "use axum::routing; fn r() { R::new().route(\"/a\", routing::put(h)); }",
        ),
        (
            "method",
            "use axum::routing::get; fn r() { R::new().route(\"/a\", get(g).put(h)); }",
        ),
        (
            "broken lines",
            "use axum::routing::get; fn r() { R::new().route(\n\"/a\",\nget(g)\n.put(\nh,\n),\n); }",
        ),
        (
            "on PUT",
            "use axum::routing::{on, MethodFilter}; fn r() { R::new().route(\"/a\", on(MethodFilter::PUT, h)); }",
        ),
        (
            "on PUT or",
            "use axum::routing::{on, MethodFilter}; fn r() { R::new().route(\"/a\", on(MethodFilter::POST.or(MethodFilter::PUT), h)); }",
        ),
        (
            "method on",
            "use axum::routing::{get, MethodFilter}; fn r() { R::new().route(\"/a\", get(g).on(MethodFilter::PUT, h)); }",
        ),
        (
            "variable",
            "use axum::routing::put; fn r() { let m = put(h); R::new().route(\"/a\", m); }",
        ),
        (
            "self path",
            "use axum::routing::put; fn r() { R::new().route(\"/a\", put(self::h)); }",
        ),
    ];
    for (what, router) in cases {
        let bad = check(&format!("{router} {READS_NOT}"));
        assert_eq!(bad.len(), 1, "{what}: {bad:?}");
        let ok = check(&format!("{router} {READS}"));
        assert!(ok.is_empty(), "{what}: {ok:?}");
    }
}

#[test]
fn the_rule_reads_the_handler_however_it_names_if_match() {
    let route = "use axum::routing::put; fn r() { R::new().route(\"/a\", put(h)); }";
    let ok: &[&str] = &[
        "async fn h(t: crate::cas::IfMatch) {}",
        "use crate::cas::IfMatch as Tag; async fn h(t: Tag) {}",
        "use crate::cas; async fn h(t: cas::IfMatch) {}",
        "use crate::cas::IfMatch; type Tag = IfMatch; async fn h(t: Tag) {}",
        "use crate::cas::IfMatch; async fn h(IfMatch(t): IfMatch) {}",
        "use crate::cas::IfMatch; async fn h(s: State<S>, t: IfMatch, b: Json<B>) {}",
    ];
    for handler in ok {
        assert!(check(&format!("{route} {handler}")).is_empty(), "{handler}");
    }
    let bad: &[&str] = &[
        "async fn h(body: String) {}",
        "use crate::cas::IfMatch; async fn h(_t: IfMatch) {}",
        "use crate::cas::IfMatch; async fn h(_: IfMatch) {}",
        "use crate::cas::IfMatch; async fn h(IfMatch(_): IfMatch) {}",
        // Optional: a request without the header would write blind.
        "use crate::cas::IfMatch; async fn h(t: Option<IfMatch>) {}",
        "use crate::cas::IfMatch; type Tag = Option<IfMatch>; async fn h(t: Tag) {}",
        "use crate::cas::IfMatch; async fn h(t: Result<IfMatch, E>) {}",
        // A comment or a string is not an argument.
        "async fn h(b: String) { /* IfMatch */ let _ = \"IfMatch\"; }",
        // Only built for tests.
        "async fn h(b: String) {} #[cfg(test)] mod t { async fn h(t: crate::cas::IfMatch) {} }",
    ];
    for handler in bad {
        assert_eq!(check(&format!("{route} {handler}")).len(), 1, "{handler}");
    }
}

#[test]
fn the_rule_follows_the_handler_to_its_module() {
    let in_other = "use axum::routing::put; use super::other; fn r() { R::new().route(\"/a\", put(other::save)); }";
    assert!(check(in_other).is_empty());
    let full = "use axum::routing::put; fn r() { R::new().route(\"/a\", put(crate::routes::other::save)); }";
    assert!(check(full).is_empty());
    let imported = "use axum::routing::put; use super::other::save; fn r() { R::new().route(\"/a\", put(save)); }";
    assert!(check(imported).is_empty());
    let bare =
        "use axum::routing::put; fn r() { R::new().route(\"/a\", put(super::other::bare)); }";
    assert_eq!(check(bare).len(), 1);
    let closure = "use axum::routing::put; fn r() { R::new().route(\"/a\", put(|| async {})); }";
    assert_eq!(check(closure).len(), 1);
    let missing = "use axum::routing::put; fn r() { R::new().route(\"/a\", put(nowhere)); }";
    assert_eq!(check(missing).len(), 1);
}

#[test]
fn a_kept_route_needs_no_if_match_and_nothing_else_does() {
    let kept = format!(
        "use axum::routing::put; fn r() {{ R::new().route(\"/api/app-config\", put(h)); }} {READS_NOT}"
    );
    assert!(check(&kept).is_empty());
    let other = format!(
        "use axum::routing::put; fn r() {{ R::new().route(\"/api/app-config/x\", put(h)); }} {READS_NOT}"
    );
    assert_eq!(check(&other).len(), 1);
    // Not axum's: a `put` of something else, a method `.put` on no router.
    let not_routes = format!("fn r() {{ map.put(h); store::put(h); }} {READS_NOT}");
    assert!(check(&not_routes).is_empty());
}
