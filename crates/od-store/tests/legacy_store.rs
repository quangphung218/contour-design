//! The checkpoint store from before #565, `<project>/.checkpoints`, is in
//! the project's folder, where an agent writes. A new place that got it
//! (`Ck::legacy`) or branched on it (`is_legacy()`) and trusted what it
//! found was four holes in a week: #636, #638, #639, #642 (#655).
//!
//! This test reads the code of `src/` (no comment, no `#[cfg(test)]` item,
//! no `*_tests.rs`) token by token, so a call split over lines, inside a
//! macro (`matches!`) or passed as a function counts too, and compares
//! each place, by the function it is in, with [`ALLOWED`].

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use std::collections::BTreeMap;
use std::path::Path;

use proc_macro2::{Delimiter, TokenStream, TokenTree};

const FIX: &str = "Get the old store only through `Store::legacy_of`; it returns `None` once the \
     folder is marked moved (invariant 20). If a new reader really needs it, add it to the list \
     in this test and say why in the PR.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Site {
    /// `Ck::legacy`, under any name of the type (`Self::legacy`), called
    /// or passed.
    Handle,
    /// A `Ck` written out field by field (`Ck { base, prefix }`): a way
    /// round `Ck::legacy`.
    Built,
    /// `is_legacy`: what is read is trusted or not by it.
    Branch,
    /// `CHECKPOINT_ROOT`, or `.checkpoints` in a string: the folder's path
    /// made by hand.
    Folder,
}

/// `(file in src, function, site, how many, why)`. An empty function: in
/// none (an item of the file).
const ALLOWED: &[(&str, &str, Site, usize, &str)] = &[
    (
        "checkpoints.rs",
        "legacy_of",
        Site::Handle,
        1,
        "the one gate: `None` once the project's store is marked moved",
    ),
    (
        "checkpoints.rs",
        "located",
        Site::Handle,
        1,
        "never reached: a project id with no store is refused before (see there)",
    ),
    (
        "checkpoints.rs",
        "adopt",
        Site::Handle,
        1,
        "the move itself, after its own look at the mark",
    ),
    (
        "checkpoints.rs",
        "",
        Site::Built,
        1,
        "the definition of `Ck`",
    ),
    (
        "checkpoints.rs",
        "legacy",
        Site::Built,
        1,
        "the old store's handle",
    ),
    (
        "checkpoints.rs",
        "store_of",
        Site::Built,
        1,
        "the project's own store, in the data folder",
    ),
    (
        "checkpoints.rs",
        "point_named",
        Site::Branch,
        1,
        "a manifest named in an old store is never read (#636)",
    ),
    (
        "checkpoints.rs",
        "turn_points",
        Site::Branch,
        2,
        "an old store not to be listed is left; a record of a run the project never asked is not listed",
    ),
    (
        "checkpoints.rs",
        "point_at",
        Site::Branch,
        1,
        "an old record counts only for a run the project asked",
    ),
    (
        "checkpoints.rs",
        "",
        Site::Folder,
        1,
        "the value of `CHECKPOINT_ROOT`",
    ),
    (
        "checkpoints.rs",
        "legacy",
        Site::Folder,
        1,
        "the old store's handle",
    ),
    (
        "checkpoints.rs",
        "is_legacy",
        Site::Folder,
        1,
        "tells the old store's handle",
    ),
    (
        "checkpoints.rs",
        "adopt",
        Site::Folder,
        4,
        "the move: whether the folder is there, its `turns` a link, its entries and itself removed",
    ),
    (
        "paths.rs",
        "",
        Site::Folder,
        2,
        "the reserved names: no client path goes in the folder",
    ),
];

type Found = BTreeMap<(String, Site), usize>;

/// The sites in the code of `src`, counted by the function they are in.
fn sites(src: &str) -> Found {
    let mut found = Found::new();
    scan(src.parse().unwrap(), "", &mut found);
    found
}

fn is_punct(t: Option<&TokenTree>, c: char) -> bool {
    matches!(t, Some(TokenTree::Punct(p)) if p.as_char() == c)
}

fn is_ident(t: Option<&TokenTree>, name: &str) -> bool {
    matches!(t, Some(TokenTree::Ident(i)) if i == name)
}

/// The tokens of `t`, when it is a group in `delimiter`.
fn group(t: Option<&TokenTree>, delimiter: Delimiter) -> Option<TokenStream> {
    match t {
        Some(TokenTree::Group(g)) if g.delimiter() == delimiter => Some(g.stream()),
        _ => None,
    }
}

/// Where the attribute at `at` ends, and whether it is `#[cfg(test)]`.
fn attribute(tokens: &[TokenTree], at: usize) -> Option<(usize, bool)> {
    if !is_punct(tokens.get(at), '#') {
        return None;
    }
    let open = at + 1 + usize::from(is_punct(tokens.get(at + 1), '!'));
    let inner: Vec<TokenTree> = group(tokens.get(open), Delimiter::Bracket)?
        .into_iter()
        .collect();
    let test = is_ident(inner.first(), "cfg")
        && group(inner.get(1), Delimiter::Parenthesis).is_some_and(|g| g.to_string() == "test");
    Some((open + 1, test))
}

/// Whether the braces of a type hold a `base` and a `prefix`: `Ck`'s own
/// fields, written out or in short.
fn names_the_fields(braces: TokenStream) -> bool {
    let tokens: Vec<TokenTree> = braces.into_iter().collect();
    let field = |name: &str| {
        (0..tokens.len())
            .any(|i| is_ident(tokens.get(i), name) && (i == 0 || is_punct(tokens.get(i - 1), ',')))
    };
    field("base") && field("prefix")
}

fn scan(stream: TokenStream, in_fn: &str, found: &mut Found) {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    // The function whose body comes next.
    let mut next_fn: Option<String> = None;
    let mut i = 0;
    while i < tokens.len() {
        if let Some((mut end, mut test)) = attribute(&tokens, i) {
            // A doc comment is an attribute too: none is code.
            while let Some((e, t)) = attribute(&tokens, end) {
                (end, test) = (e, test || t);
            }
            if test {
                // Up to the item's end. One that ends later (`if … {} else
                // {}`) has its rest read as code: more is found, never less.
                while end < tokens.len()
                    && !is_punct(tokens.get(end), ';')
                    && !is_punct(tokens.get(end), ',')
                    && group(tokens.get(end), Delimiter::Brace).is_none()
                {
                    end += 1;
                }
                end += 1;
            }
            i = end;
            continue;
        }
        let before = |n: usize| i.checked_sub(n).and_then(|at| tokens.get(at));
        let mut add = |site| *found.entry((in_fn.to_owned(), site)).or_insert(0) += 1;
        match &tokens[i] {
            TokenTree::Ident(name) => {
                let defined = is_ident(before(1), "fn") || is_ident(before(1), "const");
                if is_ident(before(1), "fn") {
                    next_fn = Some(name.to_string());
                }
                if name == "legacy" && is_punct(before(1), ':') && is_punct(before(2), ':') {
                    add(Site::Handle);
                } else if name == "is_legacy" && !defined {
                    add(Site::Branch);
                } else if name == "CHECKPOINT_ROOT" && !defined {
                    add(Site::Folder);
                }
                if group(tokens.get(i + 1), Delimiter::Brace).is_some_and(names_the_fields) {
                    add(Site::Built);
                }
            }
            TokenTree::Literal(text) if text.to_string().contains(".checkpoints") => {
                add(Site::Folder);
            }
            TokenTree::Punct(p) if p.as_char() == ';' => next_fn = None,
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

/// Each place not as [`ALLOWED`] says, one line each.
fn wrong(file: &str, src: &str) -> Vec<String> {
    let mut left = sites(src);
    let mut out = Vec::new();
    for &(_, in_fn, site, allowed, _) in ALLOWED.iter().filter(|a| a.0 == file) {
        let n = left.remove(&(in_fn.to_owned(), site)).unwrap_or(0);
        if n > allowed {
            out.push(format!(
                "{file}: {site:?} in `{in_fn}`: {n}, allowed {allowed}"
            ));
        } else if n < allowed {
            out.push(format!(
                "{file}: {site:?} in `{in_fn}`: {n}, the list says {allowed}: lower it there"
            ));
        }
    }
    out.extend(
        left.into_iter()
            .map(|((in_fn, site), n)| format!("{file}: {site:?} in `{in_fn}`: {n}, not allowed")),
    );
    out
}

#[test]
fn the_old_checkpoint_store_is_got_only_through_legacy_of() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    let mut read = Vec::new();
    let mut folders = vec![src.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let name = path.strip_prefix(&src).unwrap().to_str().unwrap();
            let name = name.replace('\\', "/");
            if !name.ends_with(".rs") || name.ends_with("_tests.rs") {
                continue;
            }
            out.extend(wrong(&name, &std::fs::read_to_string(&path).unwrap()));
            read.push(name);
        }
    }
    for (file, ..) in ALLOWED {
        assert!(read.iter().any(|f| f == file), "{file} is not in src");
    }
    out.sort();
    assert!(out.is_empty(), "{}\n\n{FIX}", out.join("\n"));
}

/// Every way to write a new reader is found, in the function it is in.
#[test]
fn a_new_reader_is_found_however_it_is_written() {
    for (site, body) in [
        (Site::Handle, "let ck = Ck::legacy(project);"),
        (Site::Handle, "let ck = Ck::\n    legacy\n    (project);"),
        (Site::Handle, "let ck = super::checkpoints::Ck::legacy(p);"),
        (Site::Handle, "let ck = dir.map(Ck::legacy);"),
        (Site::Handle, "let ck = Self::legacy(project);"),
        // As #617 and `50e67502` wrote it.
        (Site::Handle, "own.chain([Ck::legacy(&root.dir)]);"),
        (
            Site::Handle,
            "matches!(turns_folder(&Ck::legacy(&p)), Folder::Turns(_));",
        ),
        (Site::Branch, "if ck.is_legacy() { return; }"),
        (Site::Branch, "cks.iter().any(Ck::is_legacy);"),
        (Site::Folder, "read(project.join(CHECKPOINT_ROOT));"),
        (
            Site::Folder,
            "read(project.join(checkpoints::CHECKPOINT_ROOT));",
        ),
        (Site::Folder, "read(project.join(\".checkpoints\"));"),
        (Site::Folder, "read(format!(\"{p}/.checkpoints/turns\"));"),
        (Site::Built, "let ck = Ck { base, prefix };"),
        (
            Site::Built,
            "let ck = Self { prefix: root(), base: p.into() };",
        ),
        // After a test's item in the same function.
        (
            Site::Handle,
            "#[cfg(test)] hook::fire(a, b); let ck = Ck::legacy(p);",
        ),
        (
            Site::Handle,
            "#[cfg(test)] { x(); } let ck = Ck::legacy(p);",
        ),
        (Site::Handle, "#[cfg(not(test))] let ck = Ck::legacy(p);"),
    ] {
        let src = format!("impl Store {{ fn before(&self); fn planted(&self) {{ {body} }} }}");
        let found = sites(&src);
        assert_eq!(
            found.get(&("planted".to_owned(), site)),
            Some(&1),
            "{body}: {found:?}"
        );
        let said = wrong("store.rs", &src);
        assert!(!said.is_empty(), "{body}");
    }
    // One more in a function that has one.
    let src = "fn legacy_of() { Ck::legacy(p); Ck::legacy(p); }";
    assert!(
        wrong("checkpoints.rs", src)
            .iter()
            .any(|w| w.contains("`legacy_of`: 2, allowed 1")),
    );
}

#[test]
fn what_is_no_reader_is_not_found() {
    for src in [
        "/// `Ck::legacy(` in `.checkpoints`\nfn a() { /* Ck::legacy(p) */ let legacy = 1; }",
        "//! `.checkpoints`\nfn a() { let b = S { c: legacy }; }",
        "#[cfg(test)]\nmod tests { fn a() { Ck::legacy(p).is_legacy(); } }",
        "#[cfg(test)]\n#[path = \"t.rs\"]\nmod tests;",
        "#[cfg(test)]\nfn a() { p.join(CHECKPOINT_ROOT); }",
        "impl Ck { fn legacy(p: &Path) -> Ck { todo!() } fn is_legacy(&self) -> bool { true } }",
    ] {
        assert_eq!(sites(src), Found::new(), "{src}");
    }
}
