//! A settings save the daemon refuses is never silent (#476). With an
//! `app-config.json` it cannot read, every `PUT /api/app-config` is a 409;
//! `Shell::save_config` then reads the config back (the control snaps back
//! to the setting in effect) and returns the error for the caller to show.
//! A caller that drops it leaves the user with a picker or a theme that
//! "forgot" the choice and no word why (composer model picker, palette
//! theme, Home's recent folder before #476).
//!
//! This test finds every call of `save_config` and `add_recent_dir` under
//! `src` and refuses one whose result goes nowhere: `let _ = …`, `let _x =
//! …`, a statement `….await;` (or `….await.ok();`), `drop(…)`, or
//! `spawn_then(…, |_| …)`. Show it (`shell.notice`, the form's status
//! line), or pass it on. The scan reads the text with comments and strings
//! blanked and white space removed, so line breaks and spacing rustfmt may
//! choose do not hide a call. It does not follow a future kept in a
//! variable and dropped later.

use std::path::{Path, PathBuf};

/// The saves that return the daemon's refusal.
const SAVES: [&str; 2] = ["save_config", "add_recent_dir"];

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
            // r"…", r#"…"#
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
            loop {
                if j >= b.len() {
                    break;
                }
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
            // A char literal ('x', '\n', '\u{…}'); a lifetime has no closing quote.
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

/// Where the parenthesis opened at `open` closes in `s`.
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

/// The calls of a save in `src` whose result goes nowhere, as `line why`.
fn dropped(src: &str) -> Vec<String> {
    let masked = mask(src);
    // Line of each kept char, then the text without white space.
    let mut line = 1;
    let mut lines = Vec::new();
    let mut s = Vec::new();
    for c in masked.chars() {
        if c == '\n' {
            line += 1;
        }
        if !c.is_whitespace() {
            s.push(c);
            lines.push(line);
        }
    }
    let text: String = s.iter().collect();
    let mut found = Vec::new();
    for name in SAVES {
        let call = format!("{name}(");
        let mut from = 0;
        while let Some(at) = text[from..].find(&call) {
            // Byte offsets equal char offsets only for ASCII: work in chars.
            let start = text[..from + at].chars().count();
            from += at + call.len();
            let before: String = s[..start].iter().collect();
            if !(before.ends_with('.') || before.ends_with("::")) {
                continue; // its definition, or another function's name
            }
            let open = start + name.len();
            let Some(close) = closing(&s, open) else {
                continue;
            };
            let boundary = s[..start]
                .iter()
                .rposition(|c| matches!(c, ';' | '{' | '}'))
                .map_or(0, |k| k + 1);
            let prefix: String = s[boundary..start].iter().collect();
            // The statement before the receiver (`shell.`, `Shell::`).
            let head = prefix
                .trim_end_matches(|c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | ':'));
            let after: String = s[close + 1..].iter().take(40).collect();
            let why = if head.strip_prefix("let_").is_some_and(|name| {
                name.strip_suffix('=')
                    .is_some_and(|n| n.chars().all(|c| c.is_alphanumeric() || c == '_'))
            }) {
                // `let _ = …`, `let _x = …`: bound to a name never read.
                Some("bound to `_`")
            } else if head.ends_with("drop(") {
                Some("dropped")
            } else if head.is_empty()
                && statement_rest(&s, close + 1).is_some_and(|rest| !rest.contains('?'))
            {
                Some("a statement of its own")
            } else if head.ends_with("spawn_then(")
                && (after.starts_with(",|_|") || after.starts_with(",move|_|"))
            {
                Some("spawn_then(…, |_| …)")
            } else {
                None
            };
            if let Some(why) = why {
                found.push(format!("{} {name}: {why}", lines[start]));
            }
        }
    }
    found.sort();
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
fn no_refused_settings_save_is_silent() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(files.len() > 50, "scanned only {} files", files.len());
    let mut problems = Vec::new();
    let mut calls = 0;
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let rel = path
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        calls += SAVES
            .iter()
            .map(|n| mask(&text).matches(&format!(".{n}(")).count())
            .sum::<usize>();
        problems.extend(dropped(&text).into_iter().map(|p| format!("{rel}:{p}")));
    }
    // The scan sees the saves (a rename would make it pass on nothing).
    assert!(calls >= 10, "found only {calls} saves");
    assert!(
        problems.is_empty(),
        "a refused settings save would go unsaid: show the error (`shell.notice`, the \
         form's status line) or pass it on (#476):\n{}",
        problems.join("\n")
    );
}

fn found(lines: &[&str]) -> Vec<String> {
    dropped(&lines.join("\n"))
}

/// Every way a result is dropped, as rustfmt may write it.
#[test]
fn each_way_of_dropping_the_result_is_found() {
    let cases: &[(&str, &[&str])] = &[
        ("let _", &["let _ = shell.save_config(next).await;"]),
        (
            "let _ broken",
            &[
                "let _ =",
                "    shell",
                "        .save_config(next)",
                "        .await;",
            ],
        ),
        ("let _x", &["let _ignored = shell.save_config(next).await;"]),
        ("statement", &["shell.save_config(next).await;"]),
        ("statement .ok()", &["shell.save_config(next).await.ok();"]),
        (
            "in a detached block",
            &[
                "detached(async move {",
                "    shell.save_config(next).await;",
                "});",
            ],
        ),
        ("path call", &["Shell::save_config(shell, next).await;"]),
        ("drop", &["drop(shell.save_config(next).await);"]),
        (
            "spawn_then |_|",
            &["tasks.spawn_then(shell.save_config(next), |_| ());"],
        ),
        (
            "spawn_then move |_|",
            &[
                "tasks.spawn_then(",
                "    shell.save_config(next),",
                "    move |_| {},",
                ");",
            ],
        ),
        ("recent dir", &["let _ = shell.add_recent_dir(&dir).await;"]),
        (
            "future never awaited",
            &["let _ = shell.save_config(next);"],
        ),
    ];
    for (what, lines) in cases {
        assert_eq!(found(lines).len(), 1, "{what}: {:?}", found(lines));
    }
}

/// A result shown, passed on or kept in a name read later is no problem;
/// a call in a comment or a string is no call.
#[test]
fn a_result_used_is_left_alone() {
    let cases: &[(&str, &[&str])] = &[
        (
            "if let",
            &[
                "if let Err(e) = shell.save_config(next).await {",
                "    shell.notice.set(Some(e));",
                "}",
            ],
        ),
        ("named", &["let res = shell.save_config(config).await;"]),
        (
            "spawn_then",
            &["tasks.spawn_then(shell.save_config(next), move |res| status.set(Some(res)));"],
        ),
        (
            "match",
            &[
                "match shell.save_config(next).await {",
                "    Ok(()) => {}",
                "    Err(e) => notice(e),",
                "}",
            ],
        ),
        ("question mark", &["shell.save_config(next).await?;"]),
        (
            "tail",
            &["let work = async move { shell.save_config(next).await };"],
        ),
        // A `;` before the call in the comment or string: read as code,
        // the call would start a statement of its own.
        (
            "comment",
            &["// done; let _ = shell.save_config(next).await;"],
        ),
        (
            "block comment",
            &["/* done; let _ = shell.save_config(next).await; */"],
        ),
        (
            "string",
            &["let s = \"done; let _ = shell.save_config(next).await;\";"],
        ),
        (
            "raw string",
            &["let s = r#\"a \"quoted; let _ = shell.save_config(next).await;\"#;"],
        ),
        ("char literal", &["let c = ';'; let _s = ';';"]),
        (
            "definition",
            &["pub async fn save_config(self, next: AppConfig) -> Result<(), String> {}"],
        ),
    ];
    for (what, lines) in cases {
        assert!(found(lines).is_empty(), "{what}: {:?}", found(lines));
    }
}
