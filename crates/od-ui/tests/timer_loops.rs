//! A loop that waits on a raw timer keeps polling while the window is
//! hidden (invariant 12 of `CLAUDE.md`, #389; the perf audit of 30/11
//! found four: design system jobs at 400 ms and 1.5 s, a clock at 1 s).
//! A loop waits with `visible::pause` instead, which stops or slows while
//! hidden and ends at once when the window shows again.
//!
//! This test finds every raw timer wait (`TimeoutFuture`, gloo's
//! `sleep`) inside the body of a `loop`, `while` or `for` under `src`,
//! and every call there of a function that waits on one (by name, to a
//! fixed point). Each site is listed in [`KEPT`] with why it may stay (a
//! bounded loop that ends in a few seconds), or fails. Comments and
//! strings do not count. A timer that is renamed (`use … as`, `type`) or
//! handed on as a value (`TimeoutFuture::new` not called) fails too: the
//! scan could no longer see it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// `(file under src, enclosing fn, times, why it may stay)`.
const KEPT: &[(&str, &str, usize, &str)] = &[
    (
        "app/mod.rs",
        "scroll_to_anchor",
        1,
        "four tries (0, 150, 400, 1000 ms) after a page opens, then done: 1.5 s at most",
    ),
    (
        "app/agent_w3.rs",
        "settle_jury",
        1,
        "30 reads 100 ms apart for the stored critique of a turn just ended: 3 s at most",
    ),
    (
        "app/palette.rs",
        "focus_later",
        1,
        "20 tries 50 ms apart to focus a field the palette just opened: 1 s at most",
    ),
    (
        "app/preview_tools.rs",
        "take_snapshot",
        1,
        "waits 50 ms at a time for the preview's answer to a snapshot, up to SNAPSHOT_WAIT_MS (4 s)",
    ),
];

/// The raw timer waits.
const WAITS: &[&str] = &["TimeoutFuture", "future::sleep"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// `src` with comments and the insides of string and char literals
/// blanked out (same length, newlines kept).
fn code(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let blank = |c: u8| if c == b'\n' { b'\n' } else { b' ' };
    while i < b.len() {
        if b[i..].starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                out.push(b' ');
                i += 1;
            }
        } else if b[i..].starts_with(b"/*") {
            let mut depth = 0;
            while i < b.len() {
                if b[i..].starts_with(b"/*") {
                    depth += 1;
                    out.extend(b"  ");
                    i += 2;
                } else if b[i..].starts_with(b"*/") {
                    depth -= 1;
                    out.extend(b"  ");
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    out.push(blank(b[i]));
                    i += 1;
                }
            }
        } else if b[i] == b'r' && (b.get(i + 1) == Some(&b'"') || b.get(i + 1) == Some(&b'#')) {
            // Raw string: r"…", r#"…"#.
            let mut j = i + 1;
            let mut hashes = 0;
            while b.get(j) == Some(&b'#') {
                hashes += 1;
                j += 1;
            }
            if b.get(j) != Some(&b'"') {
                out.push(b[i]);
                i += 1;
                continue;
            }
            let end: Vec<u8> = std::iter::once(b'"')
                .chain(std::iter::repeat_n(b'#', hashes))
                .collect();
            out.extend(&b[i..=j]);
            j += 1;
            while j < b.len() && !b[j..].starts_with(&end) {
                out.push(blank(b[j]));
                j += 1;
            }
            out.extend(&b[j..(j + end.len()).min(b.len())]);
            i = j + end.len();
        } else if b[i] == b'"' {
            out.push(b'"');
            i += 1;
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' {
                    out.push(b' ');
                    i += 1;
                }
                if i < b.len() {
                    out.push(blank(b[i]));
                    i += 1;
                }
            }
            out.push(b'"');
            i += 1;
        } else if b[i] == b'\'' && b.get(i + 2) == Some(&b'\'')
            || (b[i] == b'\'' && b.get(i + 1) == Some(&b'\\'))
        {
            // A char literal ('x', '\n', '\u{..}'), not a lifetime.
            let mut j = i + 1;
            while j < b.len() && b[j] != b'\'' {
                if b[j] == b'\\' {
                    j += 1;
                }
                j += 1;
            }
            out.extend(std::iter::repeat_n(b' ', j + 1 - i));
            i = j + 1;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// The start of every whole word `w` in `s`.
fn words<'a>(s: &'a str, w: &'a str) -> impl Iterator<Item = usize> + 'a {
    s.match_indices(w).map(|(i, _)| i).filter(move |&i| {
        let b = s.as_bytes();
        (i == 0 || !is_ident(b[i - 1])) && b.get(i + w.len()).is_none_or(|&c| !is_ident(c))
    })
}

/// The end (index after the `}`) of the block opened at `open`.
fn block_end(s: &str, open: usize) -> usize {
    let mut depth = 0;
    for (i, c) in s.bytes().enumerate().skip(open) {
        match c {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
    }
    s.len()
}

/// The bodies (`start..end`) of every `loop`, `while` and `for` in `s`:
/// from the first `{` after the keyword outside brackets.
fn loop_bodies(s: &str) -> Vec<(usize, usize)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    for kw in ["loop", "while", "for"] {
        for at in words(s, kw) {
            // `for<'a>` (a bound), `impl X for Y {` (an impl).
            if kw == "for" && (b.get(at + 3) == Some(&b'<') || line_of(s, at).contains("impl")) {
                continue;
            }
            let mut depth = 0i32;
            let mut j = at + kw.len();
            while j < b.len() {
                match b[j] {
                    b'(' | b'[' => depth += 1,
                    b')' | b']' => depth -= 1,
                    b'{' if depth == 0 => break,
                    b';' if depth == 0 => break,
                    _ => {}
                }
                j += 1;
            }
            if j < b.len() && b[j] == b'{' {
                out.push((j, block_end(s, j)));
            }
        }
    }
    out
}

fn line_of(s: &str, at: usize) -> &str {
    let start = s[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = s[at..].find('\n').map_or(s.len(), |i| at + i);
    &s[start..end]
}

/// The name of the last `fn` declared before `at`.
fn enclosing_fn(s: &str, at: usize) -> String {
    words(&s[..at], "fn")
        .last()
        .map(|i| {
            s[i + 2..]
                .trim_start()
                .bytes()
                .take_while(|&c| is_ident(c))
                .map(char::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Every `fn` in `s`: `(name, body start, body end)`.
fn fns(s: &str) -> Vec<(String, usize, usize)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    for at in words(s, "fn") {
        let name: String = s[at + 2..]
            .trim_start()
            .bytes()
            .take_while(|&c| is_ident(c))
            .map(char::from)
            .collect();
        if name.is_empty() {
            continue; // `fn(` a type
        }
        let mut j = at;
        let mut depth = 0i32;
        while j < b.len() {
            match b[j] {
                b'(' | b'<' | b'[' => depth += 1,
                b')' | b'>' | b']' => depth -= 1,
                b'{' if depth <= 0 => break,
                b';' if depth <= 0 => break,
                _ => {}
            }
            j += 1;
        }
        if j < b.len() && b[j] == b'{' {
            out.push((name, j, block_end(s, j)));
        }
    }
    out
}

/// Whether `s` holds a raw wait, or a call of a fn in `waiting`.
fn waits(s: &str, waiting: &BTreeSet<String>) -> usize {
    let raw: usize = WAITS.iter().map(|w| s.matches(w).count()).sum();
    let calls: usize = waiting
        .iter()
        .map(|f| {
            words(s, f)
                .filter(|&i| s[i + f.len()..].trim_start().starts_with('('))
                .filter(|&i| !s[..i].trim_end().ends_with("fn"))
                .count()
        })
        .sum();
    raw + calls
}

/// A timer the scan could not see: renamed, or handed on uncalled.
fn hidden_timer(s: &str) -> Option<String> {
    // `use … as …` naming a timer, also over several lines.
    for at in words(s, "use") {
        let end = s[at..].find(';').map_or(s.len(), |i| at + i);
        let stmt = &s[at..end];
        if stmt.contains("gloo_timers") && words(stmt, "as").next().is_some() {
            return Some(stmt.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    for at in words(s, "type") {
        let end = s[at..].find(';').map_or(s.len(), |i| at + i);
        if WAITS.iter().any(|w| s[at..end].contains(w)) {
            return Some(s[at..end].to_owned());
        }
    }
    for (at, _) in s.match_indices("TimeoutFuture::new") {
        let rest = s[at + "TimeoutFuture::new".len()..].trim_start();
        if !rest.starts_with('(') {
            return Some(line_of(s, at).trim().to_owned());
        }
    }
    None
}

/// `(file, fn) → waits in a loop`, and the timers the scan cannot see.
fn scan(files: &[(String, String)]) -> (BTreeMap<(String, String), usize>, Vec<String>) {
    let coded: Vec<(String, String)> = files.iter().map(|(f, s)| (f.clone(), code(s))).collect();
    // Fns that wait on a timer, through another fn too (to a fixed
    // point): a name counts when every fn of that name waits, as in
    // `task_kinds.rs` (by bare name alone, `get`, `t`, `new` come in and
    // then every fn).
    let defs: Vec<(String, &str)> = coded
        .iter()
        .flat_map(|(_, s)| fns(s).into_iter().map(move |(n, a, z)| (n, &s[a..z])))
        .collect();
    let mut waiting = BTreeSet::new();
    loop {
        let mut all: BTreeMap<&str, bool> = BTreeMap::new();
        for (name, body) in &defs {
            let w = waits(body, &waiting) > 0;
            all.entry(name).and_modify(|e| *e &= w).or_insert(w);
        }
        let next: BTreeSet<String> = all
            .into_iter()
            .filter(|&(_, w)| w)
            .map(|(n, _)| n.to_owned())
            .collect();
        if next == waiting {
            break;
        }
        waiting = next;
    }
    let mut found = BTreeMap::new();
    let mut hidden = Vec::new();
    for (file, s) in &coded {
        if let Some(h) = hidden_timer(s) {
            hidden.push(format!("{file}: {h}"));
        }
        let bodies = loop_bodies(s);
        // An outer loop's body holds the inner one: count each wait once,
        // in the innermost loop.
        let mut seen = BTreeSet::new();
        let mut bodies = bodies;
        bodies.sort_by_key(|&(a, z)| z - a);
        for (a, z) in bodies {
            let body = &s[a..z];
            let mut n = 0;
            for w in WAITS {
                for (i, _) in body.match_indices(w) {
                    if seen.insert(a + i) {
                        n += 1;
                    }
                }
            }
            for f in &waiting {
                for i in words(body, f) {
                    let called = body[i + f.len()..].trim_start().starts_with('(');
                    if called && !body[..i].trim_end().ends_with("fn") && seen.insert(a + i) {
                        n += 1;
                    }
                }
            }
            if n > 0 {
                *found.entry((file.clone(), enclosing_fn(s, a))).or_insert(0) += n;
            }
        }
    }
    (found, hidden)
}

fn src_files() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut paths = Vec::new();
    rust_files(&src, &mut paths);
    paths
        .iter()
        .map(|p| {
            let rel = p
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (rel, std::fs::read_to_string(p).unwrap())
        })
        .collect()
}

#[test]
fn no_loop_waits_on_a_raw_timer() {
    let (found, hidden) = scan(&src_files());
    assert!(
        hidden.is_empty(),
        "a timer the scan cannot see: {hidden:#?}"
    );
    let kept: BTreeMap<(String, String), usize> = KEPT
        .iter()
        .map(|(f, n, c, _)| (((*f).to_owned(), (*n).to_owned()), *c))
        .collect();
    let new: Vec<_> = found
        .iter()
        .filter(|(k, n)| kept.get(*k) != Some(n))
        .collect();
    assert!(
        new.is_empty(),
        "a loop waits on a raw timer (wait with `visible::pause`, or list it in KEPT with why): {new:#?}"
    );
    let gone: Vec<_> = kept.keys().filter(|k| !found.contains_key(*k)).collect();
    assert!(
        gone.is_empty(),
        "listed in KEPT, not found any more: {gone:#?}"
    );
}

#[test]
fn every_kept_site_says_why() {
    for (file, f, n, why) in KEPT {
        assert!(*n > 0 && why.len() > 20, "{file} {f}: say why");
    }
}

/// The ways a timer can be written in a loop, each found; and what is not
/// a timer wait in a loop, not found.
#[test]
fn the_scan_sees_every_way_a_loop_waits() {
    let one = |src: &str| {
        let (found, hidden) = scan(&[("x.rs".to_owned(), src.to_owned())]);
        (found.values().sum::<usize>(), hidden.len())
    };
    let cases: &[(&str, &str, (usize, usize))] = &[
        (
            "full path",
            "async fn a() { loop { gloo_timers::future::TimeoutFuture::new(400).await; } }",
            (1, 0),
        ),
        (
            "imported",
            "use gloo_timers::future::TimeoutFuture;\nasync fn a() { loop { TimeoutFuture::new(400).await; } }",
            (1, 0),
        ),
        (
            "over lines",
            "async fn a() {\n    loop {\n        gloo_timers::future::TimeoutFuture::new(\n            POLL_MS,\n        )\n        .await;\n    }\n}",
            (1, 0),
        ),
        (
            "while",
            "async fn a() { while go() { TimeoutFuture::new(1).await; } }",
            (1, 0),
        ),
        (
            "for",
            "async fn a() { for i in 0..3 { TimeoutFuture::new(i).await; } }",
            (1, 0),
        ),
        (
            "sleep",
            "async fn a() { loop { gloo_timers::future::sleep(D).await; } }",
            (1, 0),
        ),
        (
            "in a closure in a loop",
            "fn a() { loop { spawn(async move { TimeoutFuture::new(1).await; }); } }",
            (1, 0),
        ),
        (
            "nested loops count once",
            "async fn a() { loop { while x { TimeoutFuture::new(1).await; } } }",
            (1, 0),
        ),
        (
            "a helper that waits",
            "async fn nap() { TimeoutFuture::new(1).await; }\nasync fn a() { loop { nap().await; } }",
            (1, 0),
        ),
        (
            "a helper of a helper",
            "async fn nap() { TimeoutFuture::new(1).await; }\nasync fn doze() { nap().await }\nasync fn a() { loop { doze().await; } }",
            (1, 0),
        ),
        (
            "a method helper",
            "impl X { async fn nap(&self) { TimeoutFuture::new(1).await; } }\nasync fn a(x: X) { loop { x.nap().await; } }",
            (1, 0),
        ),
        (
            "use as",
            "use gloo_timers::future::TimeoutFuture as Wait;\nasync fn a() { loop { Wait::new(1).await; } }",
            (0, 1),
        ),
        (
            "use as in a group",
            "use gloo_timers::future::{\n    TimeoutFuture as Wait,\n};",
            (0, 1),
        ),
        (
            "type alias",
            "type Wait = gloo_timers::future::TimeoutFuture;",
            (0, 1),
        ),
        (
            "handed on",
            "fn a() { let w = TimeoutFuture::new; }",
            (0, 1),
        ),
        (
            "handed on, cloned",
            "fn a() { call(TimeoutFuture::new.clone()); }",
            (0, 1),
        ),
        (
            "no loop",
            "async fn a() { TimeoutFuture::new(1).await; }",
            (0, 0),
        ),
        (
            "a comment",
            "async fn a() { loop { // TimeoutFuture::new(1)\n /* TimeoutFuture */ go(); } }",
            (0, 0),
        ),
        (
            "a string",
            "fn a() { loop { log(\"TimeoutFuture::new(1)\"); } }",
            (0, 0),
        ),
        (
            "visible::pause",
            "async fn a() { loop { visible::pause(job_pace(D)).await; } }",
            (0, 0),
        ),
        (
            "impl for",
            "impl Drop for X { fn drop(&mut self) { TimeoutFuture::new(1); } }",
            (0, 0),
        ),
    ];
    for (name, src, want) in cases {
        assert_eq!(one(src), *want, "{name}: {src}");
    }
}
