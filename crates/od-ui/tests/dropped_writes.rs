//! A write the user asked for never fails in silence (#442). A delete, a
//! comment's status or an MCP sign-out the daemon refused left the screen
//! as if it had worked (`let _ = api::delete(…)`, then a reload that
//! brought the item back with no word why).
//!
//! This test finds every call of a write of `src/app/api.rs` (`post`,
//! `put`, `patch`, `delete` and their `_form`, `_bytes`, `_text`,
//! `_if_match`, `_now` forms) under `src` whose result goes nowhere:
//! `let _ = …`, `let _x = …`, a statement `….await;` (or `.await.ok();`),
//! `drop(…)`, `if ….is_ok()` with no `else`, `if let Ok(…) = …` with no
//! `else`, or `spawn_then(…, |_| …)`. Show the error (`api::failure`, the
//! page's error line, the Studio's notice) and put back what was shown
//! before the answer, or list the site in [`KEPT`] with why. A write
//! imported under another name (`use …api::delete`) is refused too, so
//! every call goes through the `api::` path this test reads. The scan
//! reads the text with comments and strings blanked and white space
//! removed, so line breaks rustfmt may choose do not hide a call.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The writes of `src/app/api.rs` that return the daemon's answer.
const WRITES: [&str; 11] = [
    "post",
    "put",
    "patch",
    "delete",
    "post_form",
    "post_bytes",
    "post_bytes_with_header",
    "put_text",
    "put_text_now",
    "put_if_match",
    "post_if_match",
];

/// `(file under src, times, why the answer may go unread)`.
const KEPT: &[(&str, usize, &str)] = &[
    (
        "app/drafts.rs",
        1,
        "releases the draft session as the page goes: nobody is there to read a failure, and the \
         daemon sweeps unclaimed draft images a day later",
    ),
    (
        "app/terminal.rs",
        1,
        "closes the terminal's shell as its tab goes; a shell left is stopped with the daemon",
    ),
    (
        "app/mod.rs",
        1,
        "records a Studio visit for Recently viewed, not a user's action; a miss shows nothing wrong",
    ),
    (
        "app/preview_comments.rs",
        1,
        "removes draft images no comment holds; one left is swept by the daemon a day later",
    ),
    (
        "app/ds_page.rs",
        1,
        "asks the daemon to read the packages again before listing them; the list's GET right \
         after says it if the daemon is away",
    ),
    (
        "app/studio.rs",
        2,
        "clears the stored draft before a run (the run's own answer says a failure) and saves \
         each file's version after a turn (no user waits for it; the next turn saves again)",
    ),
    (
        "app/media_page.rs",
        1,
        "makes the Library project if missing; the upload right after fails with its own error \
         when it could not be made",
    ),
];

/// `src` with comments removed and the inside of string and char literals
/// blanked, so a call in either is not seen.
fn mask(src: &str) -> String {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                i += 1;
            }
            i += 2;
        } else if c == 'r' && (next == Some('#') || next == Some('"')) && !ident_before(&b, i) {
            let mut j = i + 1;
            let mut hashes = 0;
            while b.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if b.get(j) != Some(&'"') {
                out.push(c);
                i += 1;
                continue;
            }
            j += 1;
            out.push('"');
            while j < b.len() {
                if b[j] == '"' && (0..hashes).all(|k| b.get(j + 1 + k) == Some(&'#')) {
                    j += 1 + hashes;
                    break;
                }
                j += 1;
            }
            out.push('"');
            i = j;
        } else if c == '"' {
            out.push('"');
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            out.push('"');
            i += 1;
        } else if c == '\'' && (b.get(i + 2) == Some(&'\'') || next == Some('\\')) {
            i += 1;
            while i < b.len() && b[i] != '\'' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            out.push_str("' '");
            i += 1;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

fn ident_before(b: &[char], i: usize) -> bool {
    i > 0 && (b[i - 1].is_alphanumeric() || b[i - 1] == '_')
}

/// Where the bracket opened at `open` closes in `s`.
fn closing(s: &[char], open: usize) -> Option<usize> {
    let mut depth = 0_i32;
    for (k, c) in s.iter().enumerate().skip(open) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

/// The text after `end` up to the end of its statement (`;` at depth 0),
/// or `None` when the expression ends a block (its value is used).
fn statement_rest(s: &[char], end: usize) -> Option<String> {
    let mut depth = 0_i32;
    let mut out = String::new();
    for c in &s[end..] {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
            }
            ';' if depth == 0 => return Some(out),
            _ => {}
        }
        out.push(*c);
    }
    None
}

/// After `if let Ok(…) = <call>`: whether the `if` has an `else`.
fn if_has_else(s: &[char], end: usize) -> bool {
    let Some(open) = s[end..].iter().position(|c| *c == '{').map(|k| end + k) else {
        return false;
    };
    let Some(close) = closing(s, open) else {
        return false;
    };
    s[close + 1..].iter().take(4).collect::<String>() == "else"
}

/// The text without white space; for each char kept, its line and
/// whether white space came right before it (`if api::…` is not `ifapi::…`).
fn squeeze(src: &str) -> (Vec<char>, Vec<usize>, Vec<bool>) {
    let mut line = 1;
    let mut lines = Vec::new();
    let mut spaced = Vec::new();
    let mut s = Vec::new();
    let mut space = false;
    for c in mask(src).chars() {
        if c == '\n' {
            line += 1;
        }
        if c.is_whitespace() {
            space = true;
        } else {
            s.push(c);
            lines.push(line);
            spaced.push(space);
            space = false;
        }
    }
    (s, lines, spaced)
}

/// Each call of a write in `src` whose answer goes unread, as `line why`;
/// and how many writes the text calls.
fn dropped(src: &str) -> (Vec<String>, usize) {
    let (s, lines, spaced) = squeeze(src);
    let text: String = s.iter().collect();
    let mut found = Vec::new();
    let mut calls = 0;
    let mut from = 0;
    while let Some(at) = text[from..].find("api::") {
        // Byte offsets equal char offsets only for ASCII: work in chars.
        let start = text[..from + at].chars().count();
        from += at + "api::".len();
        let rest: String = s[start + 5..].iter().take(40).collect();
        let Some(name) = WRITES
            .iter()
            .filter(|w| {
                rest.strip_prefix(**w)
                    .is_some_and(|r| r.starts_with('(') || r.starts_with("::<"))
            })
            .max_by_key(|w| w.len())
        else {
            continue;
        };
        if !spaced[start] && ident_before(&s, start) {
            continue; // `myapi::post`: another module
        }
        let mut open = start + 5 + name.len();
        if s.get(open) == Some(&':') {
            // `::<T, U>(`: skip the turbofish.
            let mut depth = 0_i32;
            while open < s.len() {
                match s[open] {
                    '<' => depth += 1,
                    '>' => depth -= 1,
                    '(' if depth == 0 => break,
                    _ => {}
                }
                open += 1;
            }
        }
        let Some(close) = closing(&s, open) else {
            continue;
        };
        calls += 1;
        // The path before `api::` (`super::`, `crate::app::`).
        let mut path_start = start;
        while path_start > 0
            && !spaced[path_start]
            && (s[path_start - 1].is_alphanumeric() || matches!(s[path_start - 1], '_' | ':'))
        {
            path_start -= 1;
        }
        let boundary = s[..path_start]
            .iter()
            .rposition(|c| matches!(c, ';' | '{' | '}'))
            .map_or(0, |k| k + 1);
        let head: String = s[boundary..path_start].iter().collect();
        let after: String = s[close + 1..].iter().take(60).collect();
        let tail = after.strip_prefix(".await").unwrap_or(&after);
        let why = if head.strip_prefix("let_").is_some_and(|n| {
            n.strip_suffix('=')
                .is_some_and(|n| n.chars().all(|c| c.is_alphanumeric() || c == '_'))
        }) {
            Some("bound to `_`")
        } else if head.ends_with("drop(") {
            Some("dropped")
        } else if tail.starts_with(".is_ok()")
            && (head == "if" || head.ends_with("elseif"))
            && !if_has_else(&s, close + 1)
        {
            Some("`if ….is_ok()` with no `else`")
        } else if head.ends_with('=')
            && head.trim_start_matches("else").starts_with("ifletOk(")
            && !if_has_else(&s, close + 1)
        {
            Some("`if let Ok` with no `else`")
        } else if head.is_empty()
            && statement_rest(&s, close + 1).is_some_and(|rest| !rest.contains('?'))
        {
            Some("a statement of its own")
        } else if head.ends_with("spawn_then(") {
            let past = closing(&s, open).map_or(String::new(), |c| {
                s[c + 1..].iter().take(60).collect::<String>()
            });
            let past = past.trim_start_matches(".await");
            (past.starts_with(",|_|") || past.starts_with(",move|_|"))
                .then_some("spawn_then(…, |_| …)")
        } else {
            None
        };
        if let Some(why) = why {
            found.push(format!("{} api::{name}: {why}", lines[start]));
        }
    }
    (found, calls)
}

/// A `use` that names a write of `api` (`use super::api::delete`, `use
/// crate::app::api::{get, post as send}`): a call under that name would
/// not be read as one.
fn imports_a_write(src: &str) -> Vec<String> {
    let (s, lines, spaced) = squeeze(src);
    let text: String = s.iter().collect();
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("use") {
        let start = text[..from + at].chars().count();
        from += at + 3;
        if !spaced[start] && ident_before(&s, start) {
            continue;
        }
        let Some(end) = s[start..].iter().position(|c| *c == ';').map(|k| start + k) else {
            continue;
        };
        let stmt: String = s[start..end].iter().collect();
        let Some(i) = stmt.find("api::") else {
            continue;
        };
        let names = &stmt[i + 5..];
        let names = names.trim_start_matches('{').trim_end_matches('}');
        for item in names.split(',') {
            let name = item.split("as").next().unwrap_or(item);
            if WRITES.contains(&name) || name == "*" {
                found.push(format!("{} imports api::{name}", lines[start]));
            }
        }
    }
    found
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

#[test]
fn no_write_the_user_asked_for_fails_in_silence() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(files.len() > 50, "scanned only {} files", files.len());
    let mut by_file: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut imports = Vec::new();
    let mut calls = 0;
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let rel = path
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let (found, n) = dropped(&text);
        calls += n;
        if !found.is_empty() {
            by_file.insert(rel.clone(), found);
        }
        if rel != "app/api.rs" {
            imports.extend(
                imports_a_write(&text)
                    .into_iter()
                    .map(|p| format!("{rel}:{p}")),
            );
        }
    }
    // The scan sees the writes (a rename would make it pass on nothing).
    assert!(calls >= 60, "found only {calls} writes");
    assert!(
        imports.is_empty(),
        "call the writes as `api::…`:\n{}",
        imports.join("\n")
    );
    let problems = kept_problems(&by_file, KEPT);
    assert!(
        problems.is_empty(),
        "a write's failure would go unsaid: show it (`api::failure`, the page's error, \
         the Studio's notice) and put back what was shown, or list it in KEPT with why (#442):\n{}",
        problems.join("\n")
    );
}

/// Each file whose unread writes are not exactly the count [`KEPT`] gives
/// it (one more is new; one fewer leaves room for a new one), and each
/// entry of `kept` with nothing left to keep.
fn kept_problems(
    by_file: &BTreeMap<String, Vec<String>>,
    kept: &[(&str, usize, &str)],
) -> Vec<String> {
    let mut problems = Vec::new();
    for (file, found) in by_file {
        let n = kept.iter().find(|(f, _, _)| f == file).map_or(0, |k| k.1);
        if found.len() != n {
            problems.push(format!(
                "{file}: {} unread, {n} kept:\n  {}",
                found.len(),
                found.join("\n  ")
            ));
        }
    }
    for (file, n, _) in kept {
        if !by_file.contains_key(*file) {
            problems.push(format!("{file}: {n} kept, none found (drop it from KEPT)"));
        }
    }
    problems
}

/// KEPT holds the count exactly: a site more, a site fewer and an entry
/// with nothing left each fail.
#[test]
fn kept_counts_are_exact() {
    let by: BTreeMap<String, Vec<String>> =
        [("a.rs".to_owned(), vec!["1 x".to_owned(), "2 y".to_owned()])].into();
    assert!(kept_problems(&by, &[("a.rs", 2, "")]).is_empty());
    assert_eq!(kept_problems(&by, &[("a.rs", 1, "")]).len(), 1, "one more");
    assert_eq!(kept_problems(&by, &[("a.rs", 3, "")]).len(), 1, "one fewer");
    assert_eq!(
        kept_problems(&by, &[("a.rs", 2, ""), ("b.rs", 1, "")]).len(),
        1,
        "gone"
    );
}

fn found(lines: &[&str]) -> Vec<String> {
    dropped(&lines.join("\n")).0
}

/// Every way an answer goes unread, as rustfmt may write it.
#[test]
fn each_way_of_dropping_the_answer_is_found() {
    let cases: &[(&str, &[&str])] = &[
        ("let _", &["let _ = api::delete::<Value>(&path).await;"]),
        (
            "let _ broken",
            &[
                "let _ =",
                "    api::patch::<_, Value>(",
                "        &path,",
                "        &req,",
                "    )",
                "    .await;",
            ],
        ),
        (
            "let _x",
            &["let _gone = api::delete::<Value>(&path).await;"],
        ),
        ("no turbofish", &["let _ = api::delete(&path).await;"]),
        ("statement", &["api::post::<_, Value>(&path, &body).await;"]),
        (
            "statement .ok()",
            &["api::post::<_, Value>(&path, &body).await.ok();"],
        ),
        (
            "full path",
            &["let _ = super::api::delete::<Value>(&path).await;"],
        ),
        (
            "crate path",
            &["let _ = crate::app::api::put::<_, Value>(&p, &b).await;"],
        ),
        ("drop", &["drop(api::delete::<Value>(&path).await);"]),
        (
            "is_ok",
            &[
                "if api::delete::<Value>(&path).await.is_ok() {",
                "    preview.set(None);",
                "}",
            ],
        ),
        (
            "if let Ok no else",
            &[
                "if let Ok(v) = api::post::<_, Value>(&p, &b).await {",
                "    list.set(v);",
                "}",
            ],
        ),
        (
            "else if let Ok no else",
            &[
                "if a {",
                "} else if let Ok(v) = api::post::<_, Value>(&p, &b).await {",
                "    list.set(v);",
                "}",
            ],
        ),
        (
            "spawn_then |_|",
            &["tasks.spawn_then(api::delete::<Value>(&p), |_| reload());"],
        ),
        (
            "spawn_then move |_|",
            &[
                "tasks.spawn_then(",
                "    api::post_form::<Value>(&p, form),",
                "    move |_| {},",
                ");",
            ],
        ),
        ("post_bytes", &["let _ = api::post_bytes(&p, &b).await;"]),
        (
            "a tuple in the turbofish",
            &[
                "if api::post::<_, (u8, u8)>(&p, &b).await.is_ok() {",
                "    x();",
                "}",
            ],
        ),
        (
            "put_if_match",
            &["let _ = api::put_if_match::<_, Value>(&p, &b, tag).await;"],
        ),
        (
            "future never awaited",
            &["let _ = api::delete::<Value>(&path);"],
        ),
    ];
    for (what, lines) in cases {
        assert_eq!(found(lines).len(), 1, "{what}: {:?}", found(lines));
    }
}

/// An answer shown, passed on or kept is no problem; a call in a comment
/// or a string, a read, or another module's function is no write.
#[test]
fn an_answer_read_is_left_alone() {
    let cases: &[(&str, &[&str])] = &[
        (
            "if let Err",
            &[
                "if let Err(e) = api::delete::<Value>(&p).await {",
                "    error.set(Some(api::failure(T::DeleteFailed, &e)));",
                "}",
            ],
        ),
        (
            "if let Ok with else",
            &[
                "if let Ok(v) = api::post::<_, Value>(&p, &b).await {",
                "    list.set(v);",
                "} else {",
                "    error.set(Some(t(T::Failed).to_owned()));",
                "}",
            ],
        ),
        (
            "match",
            &[
                "match api::delete::<Value>(&p).await {",
                "    Ok(_) => reload(),",
                "    Err(e) => fail(e),",
                "}",
            ],
        ),
        ("named", &["let res = api::delete::<Value>(&p).await;"]),
        (
            "match then a statement",
            &[
                "match api::post::<_, Value>(&p, &b).await {",
                "    Ok(r) => fresh.set(r),",
                "    Err(e) => fail(e),",
                "}",
                "page.reload();",
            ],
        ),
        (
            "is_err counted",
            &[
                "if api::delete::<Value>(&p).await.is_err() {",
                "    failed += 1;",
                "}",
            ],
        ),
        (
            "is_ok with else",
            &[
                "if api::delete::<Value>(&p).await.is_ok() {",
                "    done();",
                "} else {",
                "    error.set(Some(t(T::DeleteFailed).to_owned()));",
                "}",
            ],
        ),
        ("question mark", &["api::delete::<Value>(&p).await?;"]),
        (
            "map_err ?",
            &["api::post::<_, Value>(&p, &b).await.map_err(|e| x(e))?;"],
        ),
        (
            "tail",
            &["let work = async move { api::delete::<Value>(&p).await };"],
        ),
        (
            "spawn_then",
            &["tasks.spawn_then(api::delete::<Value>(&p), move |res| done(res));"],
        ),
        ("a read", &["let _ = api::get::<Value>(&p).await;"]),
        ("another module", &["let _ = myapi::delete(&p).await;"]),
        ("a longer name", &["let _ = api::post_unloading(&p);"]),
        (
            "comment",
            &["// done; let _ = api::delete::<Value>(&p).await;"],
        ),
        (
            "block comment",
            &["/* done; let _ = api::delete::<Value>(&p).await; */"],
        ),
        (
            "string",
            &["let s = \"done; let _ = api::delete(&p).await;\";"],
        ),
        (
            "raw string",
            &["let s = r#\"a \"quoted; let _ = api::delete(&p).await;\"#;"],
        ),
    ];
    for (what, lines) in cases {
        assert!(found(lines).is_empty(), "{what}: {:?}", found(lines));
    }
}

/// A write imported under its own or another name is refused, in every
/// way `use` can be written; a read imported is fine.
#[test]
fn a_write_imported_by_name_is_found() {
    for (what, src, n) in [
        ("plain", "use super::api::delete;", 1),
        ("group", "use super::api::{get, post};", 1),
        ("alias", "use crate::app::api::{patch as send};", 1),
        ("glob", "use super::api::*;", 1),
        (
            "broken",
            "use super::api::{\n    get,\n    put_if_match,\n};",
            1,
        ),
        ("a read", "use super::api::{get, seg};", 0),
        ("the module", "use super::api;", 0),
    ] {
        assert_eq!(
            imports_a_write(src).len(),
            n,
            "{what}: {:?}",
            imports_a_write(src)
        );
    }
}
