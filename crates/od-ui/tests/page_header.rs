//! Every page has one header: `[H1 · count] … [main action]`, and the line
//! under the title (`.page-sub`) on a row of its own, one line long. A line
//! longer than ~80 characters wraps to two at 1280 px and pushes the page
//! down, as the Design systems and Media lines did (designer report
//! 30/11, #1).
//!
//! This test finds every `.page-sub` under `src` and the key it shows,
//! then checks that key's English and Vietnamese against [`MAX_CHARS`].
//! A `.page-sub` whose key it cannot find (a variable) is read from the
//! `…PageSub` keys of its file; a file with none fails, so a new way of
//! writing the line is never skipped. Each `page-head` holds a
//! `page-title` with the page's `<h1>` first.
//!
//! A page built with `lib_ui::PageHead` gives its line as `sub=T::Key`
//! (or a variable, read as above); the `.page-sub` inside `PageHead`
//! itself shows whatever it is given and is not a page's.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const MAX_CHARS: usize = 80;

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every `T::Name` in `text`.
fn keys_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("T::") {
        let tail = &rest[at + 3..];
        let name: String = tail
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if name.starts_with(|c: char| c.is_ascii_uppercase()) {
            out.push(name.clone());
        }
        rest = &tail[name.len()..];
    }
    out
}

/// The English and Vietnamese of `key` in `od-ui-model/src/i18n.rs` (`Key => "en", "vi";`).
fn texts(i18n: &str, key: &str) -> Option<(String, String)> {
    let start = format!("{key} => ");
    let line = i18n.lines().find(|l| l.trim_start().starts_with(&start))?;
    let quoted: Vec<String> = line
        .split('"')
        .enumerate()
        .filter(|(i, _)| i % 2 == 1)
        .map(|(_, s)| s.to_owned())
        .collect();
    Some((quoted.first()?.clone(), quoted.get(1)?.clone()))
}

fn sources() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    files.sort();
    files
        .into_iter()
        .map(|p| {
            // `/` on every OS: names are compared the Unix way (Windows CI, #402).
            let name = p
                .strip_prefix(&src)
                .unwrap()
                .display()
                .to_string()
                .replace('\\', "/");
            (name, std::fs::read_to_string(&p).unwrap())
        })
        .collect()
}

/// The `<PageHead …>` tag starting on `line` (and the lines after it),
/// if one does.
fn page_head_tag(lines: &[&str], n: usize) -> Option<String> {
    let at = lines[n].find("<PageHead")?;
    let mut tag = String::new();
    for line in &lines[n..] {
        let line = if tag.is_empty() { &line[at..] } else { line };
        match line.find('>') {
            Some(end) => {
                tag.push_str(&line[..end]);
                return Some(tag);
            }
            None => tag.push_str(line),
        }
    }
    Some(tag)
}

/// The keys every `.page-sub` shows, and the places it found none.
fn page_sub_keys(files: &[(String, String)]) -> (BTreeSet<String>, Vec<String>) {
    let mut keys = BTreeSet::new();
    let mut unknown = Vec::new();
    for (name, text) in files {
        let lines: Vec<&str> = text.lines().collect();
        for (n, line) in lines.iter().enumerate() {
            let shown = match page_head_tag(&lines, n) {
                // Only what `sub=` is given: the title is a key too.
                Some(tag) if tag.contains("sub=") => {
                    let value = &tag[tag.find("sub=").unwrap() + 4..];
                    value
                        .split(|c: char| c.is_whitespace() || c == '/')
                        .next()
                        .unwrap_or("")
                        .to_owned()
                }
                Some(_) => continue,
                // The component's own line shows what it is given.
                None if line.contains("{t(s)}") && text.contains("pub fn PageHead(") => continue,
                None if line.contains("class=\"page-sub\"") => (*line).to_owned(),
                None => continue,
            };
            let line = shown.as_str();
            let direct = keys_in(line);
            if !direct.is_empty() {
                keys.extend(direct);
                continue;
            }
            let of_file: Vec<String> = keys_in(text)
                .into_iter()
                .filter(|k| k.ends_with("PageSub"))
                .collect();
            if of_file.is_empty() {
                unknown.push(format!("{name}:{}", n + 1));
            }
            keys.extend(of_file);
        }
    }
    (keys, unknown)
}

#[test]
fn every_line_under_a_page_title_fits_one_line() {
    let files = sources();
    // The strings live in od-ui-model (`od_ui::i18n` re-exports it).
    let i18n = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../od-ui-model/src/i18n.rs"),
    )
    .unwrap();
    let (keys, unknown) = page_sub_keys(&files);
    assert!(
        unknown.is_empty(),
        "a .page-sub with no key found: {unknown:?}"
    );
    // A floor so a scan that finds nothing fails; 7 since the Messages page went (decision #10).
    assert!(keys.len() >= 7, "too few page lines found: {keys:?}");
    let mut long = Vec::new();
    for key in &keys {
        let Some((en, vi)) = texts(&i18n, key) else {
            long.push(format!("{key}: not in i18n.rs"));
            continue;
        };
        for (lang, text) in [("en", en), ("vi", vi)] {
            let n = text.chars().count();
            if n > MAX_CHARS {
                long.push(format!("{key} ({lang}, {n}): {text}"));
            }
        }
    }
    assert!(
        long.is_empty(),
        "page lines over {MAX_CHARS} characters:\n{}",
        long.join("\n")
    );
}

#[test]
fn every_page_head_leads_with_its_title() {
    let mut bad = Vec::new();
    let mut seen = 0;
    for (name, text) in sources() {
        let lines: Vec<&str> = text.lines().collect();
        for (n, line) in lines.iter().enumerate() {
            if page_head_tag(&lines, n).is_some() {
                // `PageHead` writes the title first itself.
                seen += 1;
                continue;
            }
            if !line.contains("<header class=\"page-head\"") {
                continue;
            }
            seen += 1;
            let next = lines.get(n + 1).map_or("", |l| l.trim());
            let title = lines.get(n + 2).map_or("", |l| l.trim());
            if next != "<div class=\"page-title\">" || !title.starts_with("<h1>") {
                bad.push(format!("{name}:{}", n + 1));
            }
        }
    }
    // 9 since the Messages page went (decision #10).
    assert!(seen >= 9, "page heads found: {seen}");
    assert!(
        bad.is_empty(),
        "a page-head without its page-title and <h1> first: {bad:?}"
    );
}

#[test]
fn the_scan_finds_a_key_and_a_line_written_otherwise() {
    let files = vec![
        (
            "a.rs".to_owned(),
            "<p class=\"page-sub\">{t(T::FooPageSub)}</p>".to_owned(),
        ),
        (
            "b.rs".to_owned(),
            "let x = (T::Nav, T::BarPageSub);\n<p class=\"page-sub\">{t(sub)}</p>".to_owned(),
        ),
        (
            "c.rs".to_owned(),
            "<p class=\"page-sub\">{text}</p>".to_owned(),
        ),
        (
            "d.rs".to_owned(),
            "<PageHead title=T::Nav\n    sub=T::BazPageSub>".to_owned(),
        ),
        (
            "e.rs".to_owned(),
            "let x = T::QuxPageSub;\n<PageHead title=T::Nav sub=sub/>".to_owned(),
        ),
        (
            "f.rs".to_owned(),
            "<PageHead title=T::Nav sub=sub/>".to_owned(),
        ),
        ("g.rs".to_owned(), "<PageHead title=T::Nav/>".to_owned()),
    ];
    let (keys, unknown) = page_sub_keys(&files);
    assert_eq!(
        keys.into_iter().collect::<Vec<_>>(),
        ["BarPageSub", "BazPageSub", "FooPageSub", "QuxPageSub"]
    );
    assert_eq!(unknown, ["c.rs:1", "f.rs:1"]);
    let i18n = "    FooPageSub => \"Short.\", \"Ngắn.\";";
    assert_eq!(
        texts(i18n, "FooPageSub"),
        Some(("Short.".to_owned(), "Ngắn.".to_owned()))
    );
}
