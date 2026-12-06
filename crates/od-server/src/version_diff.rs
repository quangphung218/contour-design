//! The line diff of two versions of a page (`GET …/versions/diff`, #526):
//! Myers over lines (`similar`), with a deadline so a page of any shape
//! answers within its budget, and unchanged runs folded.

use od_contracts::{DiffRow, DiffRowKind};
use od_preview::slide_order::slide_spans;
use similar::{Algorithm, DiffOp, TextDiff};
use std::time::{Duration, Instant};

/// Unchanged lines shown on each side of a change; a run longer than
/// twice this folds.
pub const CONTEXT: usize = 3;

/// How long Myers may look for the fewest changes before it settles for
/// a coarser diff (still true, maybe with more lines marked).
pub const DIFF_BUDGET: Duration = Duration::from_millis(200);

/// Rows sent at most: past them the diff says `truncated` (a page
/// rewritten whole is no list to read line by line, nor to draw).
pub const MAX_ROWS: usize = 5000;

/// The rows of the diff of `a` to `b`, lines added and removed, and
/// whether the deadline cut the search short.
#[derive(Debug, Default)]
pub struct Diffed {
    pub rows: Vec<DiffRow>,
    pub added: u32,
    pub removed: u32,
    pub approximate: bool,
    /// Rows past [`MAX_ROWS`] were left out (`added` and `removed` still
    /// count every line).
    pub truncated: bool,
}

fn line_no(i: usize) -> Option<u32> {
    u32::try_from(i + 1).ok()
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn text(line: &str) -> String {
    line.strip_suffix('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .unwrap_or(line)
        .to_owned()
}

/// The diff of `a` to `b` by lines, run until `budget` at most.
#[must_use]
pub fn diff(a: &str, b: &str, budget: Duration) -> Diffed {
    let started = Instant::now();
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .timeout(budget)
        .diff_lines(a, b);
    let approximate = started.elapsed() >= budget;
    let (old, new) = (diff.old_lookup(), diff.new_lookup());
    let ops = diff.ops();
    let mut out = Diffed {
        approximate,
        ..Diffed::default()
    };
    let push = |out: &mut Diffed, row: DiffRow| {
        if out.rows.len() < MAX_ROWS {
            out.rows.push(row);
        } else {
            out.truncated = true;
        }
    };
    let same = |out: &mut Diffed, i: usize, j: usize| {
        push(
            out,
            DiffRow {
                kind: DiffRowKind::Same,
                a_line: line_no(i),
                b_line: line_no(j),
                text: text(&old[i]),
                count: 0,
            },
        );
    };
    for (n, op) in ops.iter().enumerate() {
        let (_, olds, news) = op.as_tag_tuple();
        if let DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = *op
        {
            // No context to keep before the first change or after the last.
            let head = if n == 0 { 0 } else { CONTEXT };
            let tail = if n + 1 == ops.len() { 0 } else { CONTEXT };
            if len > 2 * CONTEXT && len > head + tail {
                for k in 0..head {
                    same(&mut out, old_index + k, new_index + k);
                }
                push(
                    &mut out,
                    DiffRow {
                        kind: DiffRowKind::Folded,
                        a_line: line_no(old_index + head),
                        b_line: line_no(new_index + head),
                        text: String::new(),
                        count: count(len - head - tail),
                    },
                );
                for k in len - tail..len {
                    same(&mut out, old_index + k, new_index + k);
                }
            } else {
                for k in 0..len {
                    same(&mut out, old_index + k, new_index + k);
                }
            }
            continue;
        }
        for i in olds {
            out.removed += 1;
            push(
                &mut out,
                DiffRow {
                    kind: DiffRowKind::Removed,
                    a_line: line_no(i),
                    b_line: None,
                    text: text(&old[i]),
                    count: 0,
                },
            );
        }
        for j in news {
            out.added += 1;
            push(
                &mut out,
                DiffRow {
                    kind: DiffRowKind::Added,
                    a_line: None,
                    b_line: line_no(j),
                    text: text(&new[j]),
                    count: 0,
                },
            );
        }
    }
    out
}

/// [`diff`] and [`changed_slides`] of `a` to `b`, side by side.
#[must_use]
pub fn compare(a: &str, b: &str, budget: Duration) -> (Diffed, Option<Vec<u32>>) {
    std::thread::scope(|s| {
        let slides = s.spawn(|| changed_slides(a, b));
        let diffed = diff(a, b, budget);
        (diffed, slides.join().ok().flatten())
    })
}

/// The slide places whose source differs between the decks `a` and `b`,
/// or that only one has. `None` unless both are decks.
#[must_use]
pub fn changed_slides(a: &str, b: &str) -> Option<Vec<u32>> {
    // Every slide selector names `slide` (`[data-od-slide]`, `.slide`,
    // `.reveal .slides > section`): a page without the word is no deck,
    // and is not parsed.
    if !a.contains("slide") || !b.contains("slide") {
        return None;
    }
    // The two parses side by side: each is most of the diff's time on a
    // large deck.
    let (old, new) = std::thread::scope(|s| {
        let old = s.spawn(|| slide_spans(a).ok());
        let new = slide_spans(b).ok();
        (old.join().ok().flatten(), new)
    });
    let (old, new) = (old?, new?);
    if old.is_empty() || new.is_empty() {
        return None;
    }
    let slide = |html: &'_ str, spans: &[(usize, usize)], i: usize| {
        spans
            .get(i)
            .map(|&(s, e)| html.get(s..e).unwrap_or_default().to_owned())
    };
    Some(
        (0..old.len().max(new.len()))
            .filter(|&i| slide(a, &old, i) != slide(b, &new, i))
            .map(count)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(d: &Diffed) -> Vec<(DiffRowKind, Option<u32>, Option<u32>, u32)> {
        d.rows
            .iter()
            .map(|r| (r.kind, r.a_line, r.b_line, r.count))
            .collect()
    }

    fn lines(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    #[test]
    fn a_changed_line_shows_with_three_lines_around_and_the_rest_folded() {
        let a = lines(20);
        let b = a.replace("line 10\n", "line ten\n");
        let d = diff(&a, &b, DIFF_BUDGET);
        use DiffRowKind::{Added, Folded, Removed, Same};
        assert_eq!(
            kinds(&d),
            vec![
                (Folded, Some(1), Some(1), 6),
                (Same, Some(7), Some(7), 0),
                (Same, Some(8), Some(8), 0),
                (Same, Some(9), Some(9), 0),
                (Removed, Some(10), None, 0),
                (Added, None, Some(10), 0),
                (Same, Some(11), Some(11), 0),
                (Same, Some(12), Some(12), 0),
                (Same, Some(13), Some(13), 0),
                (Folded, Some(14), Some(14), 7),
            ]
        );
        assert_eq!((d.added, d.removed), (1, 1));
        assert_eq!(d.rows[4].text, "line 10");
        assert_eq!(d.rows[5].text, "line ten");
        assert!(!d.approximate);
    }

    #[test]
    fn a_run_of_six_between_changes_stays_and_seven_folds() {
        for (run, folded) in [(6usize, false), (7, true)] {
            let a = format!("x\n{}y\n", lines(run));
            let b = format!("X\n{}Y\n", lines(run));
            let d = diff(&a, &b, DIFF_BUDGET);
            let has_fold = d.rows.iter().any(|r| r.kind == DiffRowKind::Folded);
            assert_eq!(has_fold, folded, "run of {run}: {:?}", kinds(&d));
            if folded {
                let f = d
                    .rows
                    .iter()
                    .find(|r| r.kind == DiffRowKind::Folded)
                    .unwrap();
                assert_eq!(f.count, 1);
            }
        }
    }

    #[test]
    fn the_same_page_is_one_fold_and_a_short_one_no_fold() {
        let d = diff(&lines(40), &lines(40), DIFF_BUDGET);
        assert_eq!(kinds(&d), vec![(DiffRowKind::Folded, Some(1), Some(1), 40)]);
        assert_eq!((d.added, d.removed), (0, 0));
        let d = diff(&lines(5), &lines(5), DIFF_BUDGET);
        assert_eq!(d.rows.len(), 5);
        assert!(d.rows.iter().all(|r| r.kind == DiffRowKind::Same));
    }

    #[test]
    fn a_diff_past_its_rows_says_so_and_still_counts_every_line() {
        let a = lines(MAX_ROWS);
        let b: String = (1..=MAX_ROWS).map(|i| format!("other {i}\n")).collect();
        let d = diff(&a, &b, DIFF_BUDGET);
        assert_eq!(d.rows.len(), MAX_ROWS);
        assert!(d.truncated);
        assert_eq!((d.added, d.removed), (count(MAX_ROWS), count(MAX_ROWS)));
        assert!(!diff(&lines(10), &lines(11), DIFF_BUDGET).truncated);
    }

    #[test]
    fn crlf_and_a_last_line_with_no_break_read_as_text() {
        let d = diff("a\r\nb", "a\r\nc", DIFF_BUDGET);
        let texts: Vec<_> = d.rows.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["a", "b", "c"]);
    }

    const DECK: &str = r#"<section class="slide">one</section><section class="slide">two</section><section class="slide">three</section>"#;

    #[test]
    fn changed_slides_are_those_whose_source_differs() {
        let b = DECK.replace("two", "TWO");
        assert_eq!(changed_slides(DECK, &b), Some(vec![1]));
        assert_eq!(changed_slides(DECK, DECK), Some(vec![]));
        let more = DECK.replace(
            "</section><section class=\"slide\">three",
            "</section><section class=\"slide\">three</section><section class=\"slide\">four",
        );
        assert_eq!(changed_slides(DECK, &more), Some(vec![3]));
    }

    #[test]
    fn changed_slides_need_two_decks() {
        assert_eq!(changed_slides(DECK, "<p>no deck</p>"), None);
        assert_eq!(changed_slides("<p>no deck</p>", DECK), None);
    }
}
