//! "Find in project" (#529): the text of a project's files matched line by
//! line. The walk and the reads are the store's
//! (`od_store::search::walk_text_files`: no link, no FIFO, no file past
//! 2 MB, no binary); this module matches and words the hits.
//!
//! What a query matches, by its flags:
//! - default: the text folded as `/api/search` folds it (case and Latin
//!   diacritics, NFC or NFD: `od_contracts::text_fold`), so "ngan hang"
//!   finds "Ngân hàng";
//! - `case`: the text as written, char for char, nothing folded;
//! - `word`: only where the match neither starts nor ends inside a word
//!   (letters, digits, `_`), in the text it is matched in;
//! - `regex`: a regular expression on the text as written (`(?i)` unless
//!   `case`, never folded), one line at a time; `word` wraps it in `\b`.
//!
//! `col` and `len` count chars of the line as written: a match in folded
//! text covers the marks the fold dropped after its last letter.

use od_contracts::files::{SearchHit, SearchResponse};
use od_contracts::text_fold;
use od_preview::text_at::PageMap;
use od_store::Store;
use od_store::error::StoreError;
use regex::{Regex, RegexBuilder};
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

/// Chars of the line shown before the match, at most: few enough that
/// the match shows in the find panel's row (#569).
const PREVIEW_BEFORE: usize = 12;
/// Chars of a preview, at most (more when the match itself is longer).
const PREVIEW_CHARS: usize = 160;
/// The largest compiled regex taken (the default of the `regex` crate is
/// ten times this): a search pattern needs far less.
const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// What to find and where.
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub text: String,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    pub glob: Option<String>,
    pub limit: usize,
}

/// A query made ready to run.
#[derive(Debug)]
pub enum Matcher {
    /// The needle folded ([`text_fold::fold`]).
    Folded {
        needle: String,
        word: bool,
    },
    Exact {
        needle: String,
        word: bool,
    },
    Regex(Regex),
}

impl Matcher {
    /// # Errors
    /// The regex library's own error for a pattern that does not parse (or
    /// compiles too large).
    pub fn new(q: &Query) -> Result<Self, regex::Error> {
        if q.regex {
            let pattern = if q.word {
                format!(r"\b(?:{})\b", q.text)
            } else {
                q.text.clone()
            };
            let re = RegexBuilder::new(&pattern)
                .case_insensitive(!q.case)
                .multi_line(true)
                // `^` and `$` at a `\r\n` too: the whole file a filter
                // reads sees the lines `file_hits` reads with their `\r` off.
                .crlf(true)
                .size_limit(REGEX_SIZE_LIMIT)
                .build()?;
            return Ok(Self::Regex(re));
        }
        Ok(if q.case {
            Self::Exact {
                needle: q.text.clone(),
                word: q.word,
            }
        } else {
            Self::Folded {
                needle: text_fold::fold(&q.text),
                word: q.word,
            }
        })
    }

    /// Whether `text` may hold a match at all (a whole file, before its
    /// lines are looked at); `buf` is reused between files.
    fn may_hold(&self, text: &str, buf: &mut String) -> bool {
        match self {
            Self::Folded { needle, .. } if text.is_ascii() => {
                // Lowercasing ASCII is a byte copy: no fold needed.
                buf.clear();
                buf.push_str(text);
                buf.make_ascii_lowercase();
                buf.contains(needle.as_str())
            }
            Self::Folded { needle, .. } => text_fold::holds_folded(text, needle, buf),
            Self::Exact { needle, .. } => text.contains(needle.as_str()),
            Self::Regex(re) => re.is_match(text),
        }
    }

    /// The matches in `line` as byte ranges of it, in order, none empty.
    fn matches(&self, line: &str, out: &mut Vec<(usize, usize)>) {
        out.clear();
        match self {
            Self::Folded { needle, word } => folded_matches(line, needle, *word, out),
            Self::Exact { needle, word } => {
                for (at, m) in line.match_indices(needle.as_str()) {
                    let end = at + m.len();
                    if !*word || at_word_edges(line, at, end) {
                        out.push((at, end));
                    }
                }
            }
            Self::Regex(re) => {
                out.extend(
                    re.find_iter(line)
                        .filter(|m| !m.is_empty())
                        .map(|m| (m.start(), m.end())),
                );
            }
        }
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `text[start..end]` neither starts nor ends inside a word.
fn at_word_edges(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
}

/// Matches of the folded `needle` in `line`, as byte ranges of `line`.
fn folded_matches(line: &str, needle: &str, word: bool, out: &mut Vec<(usize, usize)>) {
    if needle.is_empty() {
        return;
    }
    if line.is_ascii() {
        let lower = line.to_ascii_lowercase();
        for (at, m) in lower.match_indices(needle) {
            let end = at + m.len();
            if !word || at_word_edges(&lower, at, end) {
                out.push((at, end));
            }
        }
        return;
    }
    // Each folded char with the index of the char of `line` it came from.
    let folded = text_fold::fold_indexed(line);
    let starts: Vec<usize> = line.char_indices().map(|(b, _)| b).collect();
    let byte_of = |char_index: usize| starts.get(char_index).copied().unwrap_or(line.len());
    let needle: Vec<char> = needle.chars().collect();
    let n = needle.len();
    let mut k = 0;
    while k + n <= folded.len() {
        if !folded[k..k + n]
            .iter()
            .map(|(c, _)| *c)
            .eq(needle.iter().copied())
        {
            k += 1;
            continue;
        }
        let edges = !word
            || (!(k > 0 && is_word_char(folded[k - 1].0))
                && !folded.get(k + n).is_some_and(|(c, _)| is_word_char(*c)));
        if edges {
            // The match ends where the next char of the line that folds to
            // something starts: the marks after its last letter are its.
            let last = folded[k + n - 1].1;
            let end_char = folded[k + n..]
                .iter()
                .map(|(_, i)| *i)
                .find(|&i| i > last)
                .unwrap_or_else(|| line.chars().count());
            out.push((byte_of(folded[k].1), byte_of(end_char)));
            k += n;
        } else {
            k += 1;
        }
    }
}

/// Whether `c` is drawn as part of the character before it: a combining
/// mark (a diacritic typed NFD), a joiner, a variation selector, a skin
/// tone or a tag of an emoji.
fn joins_previous(c: char) -> bool {
    unicode_normalization::char::is_combining_mark(c)
        || matches!(c,
            '\u{200d}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{1f3fb}'..='\u{1f3ff}'
            | '\u{e0020}'..='\u{e007f}'
            | '\u{e0100}'..='\u{e01ef}')
}

fn is_regional_indicator(c: char) -> bool {
    matches!(c, '\u{1f1e6}'..='\u{1f1ff}')
}

/// Whether a cut of `text` at byte `at` splits no character as it is
/// drawn: not before a mark or after a joiner, not inside a flag (two
/// regional indicators, paired from the start of their run).
fn at_cluster_edge(text: &str, at: usize) -> bool {
    let (Some(prev), Some(next)) = (text[..at].chars().next_back(), text[at..].chars().next())
    else {
        return true;
    };
    if joins_previous(next) || prev == '\u{200d}' {
        return false;
    }
    if is_regional_indicator(prev) && is_regional_indicator(next) {
        let run = text[..at]
            .chars()
            .rev()
            .take_while(|&c| is_regional_indicator(c))
            .count();
        return run % 2 == 0;
    }
    true
}

/// Where the preview of a match at byte `start` begins, at or after
/// `floor` (the line less its indent): at most [`PREVIEW_BEFORE`] chars
/// back, at a word's start when one starts there, never inside a drawn
/// character.
fn preview_from(line: &str, floor: usize, start: usize) -> usize {
    let mut from = line[floor..start]
        .char_indices()
        .rev()
        .nth(PREVIEW_BEFORE - 1)
        .map_or(floor, |(b, _)| floor + b);
    if from == floor {
        return from;
    }
    let word = |c: char| is_word_char(c) || joins_previous(c);
    let mid_word = line[..from].chars().next_back().is_some_and(word)
        && line[from..].chars().next().is_some_and(word);
    if mid_word && let Some((b, _)) = line[from..start].char_indices().find(|&(_, c)| !word(c)) {
        // From the end of the word cut, less the spaces after it.
        from += b;
        let rest = &line[from..start];
        from += rest.len() - rest.trim_start().len();
    }
    while from < start && !at_cluster_edge(line, from) {
        from += line[from..].chars().next().map_or(1, char::len_utf8);
    }
    from
}

/// The line cut around `line[start..end]`, and where the match starts in
/// it (in chars).
fn preview(line: &str, start: usize, end: usize) -> (String, usize) {
    let lead = line.len() - line.trim_start().len();
    let from = preview_from(line, lead.min(start), start);
    let shown_before = line[from..start].chars().count();
    let room = PREVIEW_CHARS.saturating_sub(shown_before + line[start..end].chars().count());
    let mut to = line[end..]
        .char_indices()
        .nth(room)
        .map_or(line.len(), |(b, _)| end + b);
    while to > end && !at_cluster_edge(line, to) {
        to -= line[..to].chars().next_back().map_or(1, char::len_utf8);
    }
    let mut out = String::new();
    let mut at = shown_before;
    if from > lead {
        out.push('…');
        at += 1;
    }
    out.push_str(line[from..to].trim_end());
    if to < line.trim_end().len() {
        out.push('…');
    }
    (out, at)
}

fn is_page(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".html") || lower.ends_with(".htm")
}

/// The hits of `matcher` in one file's `text`, at most `most`.
fn file_hits(path: &str, text: &str, matcher: &Matcher, most: usize) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let (mut buf, mut ranges) = (String::new(), Vec::new());
    if !matcher.may_hold(text, &mut buf) {
        return hits;
    }
    let mut page: Option<Option<PageMap>> = None;
    let mut line_start = 0;
    for (i, raw) in text.split('\n').enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        matcher.matches(line, &mut ranges);
        let (mut col, mut counted) = (0, 0);
        for &(start, end) in &ranges {
            if hits.len() == most {
                return hits;
            }
            col += line[counted..start].chars().count();
            counted = start;
            let selector = if is_page(path) {
                page.get_or_insert_with(|| PageMap::new(text))
                    .as_ref()
                    .and_then(|map| map.selector_at(line_start + start))
            } else {
                None
            };
            let (preview, preview_start) = preview(line, start, end);
            hits.push(SearchHit {
                path: path.to_owned(),
                line: i + 1,
                col: col + 1,
                len: line[start..end].chars().count(),
                preview,
                preview_start,
                selector,
            });
        }
        line_start += raw.len() + 1;
    }
    hits
}

/// Threads reading and matching files: the reads wait on the disk as much
/// as on the CPU.
fn workers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().clamp(1, 4))
}

/// Searches the project's text files (draft images and paths `glob`
/// leaves out skipped) for `matcher`: the first `q.limit` hits in path
/// order, then line.
///
/// # Errors
/// The store's: no such project, or its folder cannot be listed.
pub fn search(
    store: &Store,
    project_id: &str,
    q: &Query,
    matcher: &Matcher,
    cancel: &AtomicBool,
) -> Result<SearchResponse, StoreError> {
    if q.text.is_empty() || q.limit == 0 {
        return Ok(SearchResponse {
            hits: Vec::new(),
            truncated: false,
            files: 0,
        });
    }
    let drafts: HashSet<String> = store.unclaimed_draft_uploads(project_id)?;
    // One more than asked: whether there were more.
    let most = q.limit + 1;
    let scan = |path: &str, text: &str| -> Option<(Vec<SearchHit>, usize)> {
        if drafts.contains(path)
            || q.glob
                .as_deref()
                .is_some_and(|g| !od_contracts::glob::glob_match(g, path))
        {
            return None;
        }
        let hits = file_hits(path, text, matcher, most);
        let n = hits.len();
        (n > 0).then_some((hits, n))
    };
    let scanned = store.scan_text_files(project_id, cancel, workers(), most, &scan)?;
    let mut hits: Vec<SearchHit> = scanned.found.into_iter().flat_map(|(_, h)| h).collect();
    let truncated = hits.len() > q.limit;
    hits.truncate(q.limit);
    Ok(SearchResponse {
        hits,
        truncated,
        files: scanned.files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_normalization::UnicodeNormalization as _;

    fn query(text: &str, case: bool, word: bool, regex: bool) -> Query {
        Query {
            text: text.to_owned(),
            case,
            word,
            regex,
            glob: None,
            limit: 500,
        }
    }

    /// The text of each match of `q` in `line`.
    fn found(q: &Query, line: &str) -> Vec<String> {
        let m = Matcher::new(q).unwrap();
        let mut out = Vec::new();
        m.matches(line, &mut out);
        out.into_iter()
            .map(|(s, e)| line[s..e].to_owned())
            .collect()
    }

    #[test]
    fn a_plain_query_folds_case_and_diacritics_in_either_form() {
        let q = query("ngan hang", false, false, false);
        assert_eq!(found(&q, "Chào Ngân hàng ABC"), ["Ngân hàng"]);
        let nfd: String = "Chào Ngân hàng ABC".nfd().collect();
        assert_eq!(found(&q, &nfd), ["Ngân hàng".nfd().collect::<String>()]);
        assert_eq!(found(&query("NGÂN", false, false, false), "ngan"), ["ngan"]);
        assert_eq!(
            found(&query("lorem", false, false, false), "Lorem LOREM"),
            ["Lorem", "LOREM"]
        );
    }

    #[test]
    fn a_folded_match_takes_the_marks_after_its_last_letter() {
        let nfd: String = "hàng".nfd().collect();
        let got = found(&query("ha", false, false, false), &nfd);
        assert_eq!(got, ["h\u{0061}\u{0300}"], "the grave goes with its a");
        assert_eq!(found(&query("đa", false, false, false), "Đà Nẵng"), ["Đà"]);
    }

    /// Every combination of the three flags, each with what it finds.
    #[test]
    fn the_flag_matrix() {
        let line = "Ngân hàng ngan hang nganhang Ngan_x";
        let cases: [(bool, bool, bool, &str, &[&str]); 8] = [
            (
                false,
                false,
                false,
                "ngan",
                &["Ngân", "ngan", "ngan", "Ngan"],
            ),
            (true, false, false, "ngan", &["ngan", "ngan"]),
            (false, true, false, "ngan", &["Ngân", "ngan"]),
            (true, true, false, "ngan", &["ngan"]),
            (false, false, true, "ngan", &["ngan", "ngan", "Ngan"]),
            (true, false, true, "ngan", &["ngan", "ngan"]),
            (false, true, true, "ngan", &["ngan"]),
            (true, true, true, "Ngan", &[]),
        ];
        for (case, word, regex, text, want) in cases {
            assert_eq!(
                found(&query(text, case, word, regex), line),
                want,
                "case={case} word={word} regex={regex}"
            );
        }
        // A regex as such: classes, alternation, anchors per line.
        assert_eq!(
            found(&query(r"h[aà]ng\b", false, false, true), line),
            ["hàng", "hang", "hang"]
        );
        assert_eq!(found(&query("^ngân", false, false, true), line), ["Ngân"]);
    }

    /// A file of `\r\n` lines is found as one of `\n` lines: `$` and `^`
    /// hold at each line's end and start, in the filter on the whole text
    /// and on the line.
    #[test]
    fn a_regex_anchored_at_line_ends_finds_crlf_lines() {
        for nl in ["\n", "\r\n"] {
            let text = format!("foo{nl}bar foo{nl}");
            for (pattern, want) in [
                ("foo$", vec![(1, 1), (2, 5)]),
                ("^foo", vec![(1, 1)]),
                ("^bar foo$", vec![(2, 1)]),
            ] {
                let m = Matcher::new(&query(pattern, false, false, true)).unwrap();
                let got: Vec<(usize, usize)> = file_hits("a.txt", &text, &m, 10)
                    .iter()
                    .map(|h| (h.line, h.col))
                    .collect();
                assert_eq!(got, want, "{pattern:?} with {nl:?}");
            }
        }
    }

    #[test]
    fn an_invalid_regex_is_refused_and_an_empty_match_is_none() {
        assert!(Matcher::new(&query("(unclosed", false, false, true)).is_err());
        assert!(Matcher::new(&query("[z-a]", false, false, true)).is_err());
        assert!(found(&query("x*", false, false, true), "abc").is_empty());
        // Not a regex: the same text is a plain one.
        assert_eq!(
            found(&query("(unclosed", false, false, false), "a (unclosed b"),
            ["(unclosed"]
        );
    }

    #[test]
    fn a_preview_cuts_long_lines_around_the_match() {
        let (p, at) = preview("    short lorem line", 10, 15);
        assert_eq!((p.as_str(), at), ("short lorem line", 6));
        let long = format!("{}lorem{}", "a".repeat(100), "b".repeat(300));
        let (p, at) = preview(&long, 100, 105);
        assert!(p.starts_with('…') && p.ends_with('…'), "{p}");
        assert_eq!(&p.chars().skip(at).take(5).collect::<String>(), "lorem");
        assert!(p.chars().count() <= PREVIEW_CHARS + 2);
        let viet = format!("{}Ngân hàng", "ư".repeat(60));
        let start = viet.find('N').unwrap();
        let (p, at) = preview(&viet, start, viet.len());
        assert_eq!(p.chars().skip(at).collect::<String>(), "Ngân hàng");
        assert_eq!(at, PREVIEW_BEFORE + 1, "a word too long to keep whole");
    }

    /// #569: so few chars before the match that the find panel's row shows
    /// it; the cut starts a word when one starts there, and splits no
    /// character as drawn: a diacritic typed NFD, an emoji with a joiner
    /// or a skin tone, a flag.
    #[test]
    fn a_preview_keeps_little_before_the_match_cut_at_a_word() {
        let cut = |line: &str, needle: &str| {
            let start = line.find(needle).unwrap();
            let (p, at) = preview(line, start, start + needle.len());
            assert_eq!(
                p.chars()
                    .skip(at)
                    .take(needle.chars().count())
                    .collect::<String>(),
                needle,
                "{p}"
            );
            assert!(at <= PREVIEW_BEFORE + 1, "{at}: {p}");
            p.chars().take(at).collect::<String>()
        };
        // The issue's page: the style before the price is cut.
        let page =
            r#"<div class="price" style="font-size:28px;margin-top:8px">49 USD per month</div>"#;
        assert_eq!(cut(page, "49 USD"), "…-top:8px\">");
        // Mid-word: from the next word.
        assert_eq!(cut("the quick brownfox jumps over", "over"), "…jumps ");
        assert_eq!(cut("Thông tin tài khoản ngân hàng", "ngân"), "…tài khoản ");
        let nfd: String = "Thông tin tài khoản ngân hàng".nfd().collect();
        assert_eq!(
            cut(&nfd, "ngân".nfd().collect::<String>().as_str()),
            "…tài khoản ".nfd().collect::<String>()
        );
        // A long word: by chars, never between a letter and its marks.
        let marks: String = "ệ".nfd().collect();
        // 61 chars before the match: a cut 12 back lands on a mark.
        let long = format!("{}xNgân", marks.repeat(20));
        let before = cut(&long, "Ngân");
        let first = before.chars().nth(1).unwrap();
        assert!(!joins_previous(first), "{before:?}");
        // Emoji: a family (joiners), a skin tone, a flag pair.
        for emoji in ["👨‍👩‍👧", "👍🏽", "🇻🇳"] {
            let line = format!("{} Ngân", emoji.repeat(12));
            let before = cut(&line, "Ngân");
            let shown = before.trim_start_matches('…').trim_end();
            assert!(!shown.is_empty(), "{emoji}");
            assert!(
                shown.len() % emoji.len() == 0 && shown == emoji.repeat(shown.len() / emoji.len()),
                "{emoji}: {before:?}"
            );
        }
        // The end too: no char split after the match.
        // 154 chars after the space: a cut there lands inside a family.
        let tail = format!("Ngân  {}", "👨‍👩‍👧".repeat(80));
        let (p, _) = preview(&tail, 0, "Ngân".len());
        let shown = p
            .trim_end_matches('…')
            .trim_start_matches("Ngân")
            .trim_start();
        assert_eq!(shown, "👨‍👩‍👧".repeat(shown.len() / "👨‍👩‍👧".len()), "{p}");
    }
}
