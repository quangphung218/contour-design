//! Model-based property of the comments on slides (od-store invariant 14):
//! a random run of writes the daemon sees (`od files write`, a move that
//! knows its places, a restore, the version after a turn), writes it does
//! not (an agent's shell), and new comments (on the page on disk, or picked
//! on an older page the preview still showed). After each step, every
//! comment is stored where `od_testkit::slides` says (`after_write`,
//! `placed`) and read where it says (`shown_on`): on its slide when its
//! slide reads as one, else kept at its place or left on its own page.
//!
//! Pages are `A|B|C`; the rule passed is the one od-server passes, told by
//! the slide's text (the real one, over HTML, is held by
//! `od-server/tests/slide_follow_prop.rs`). `PROPTEST_CASES` cases (64 by
//! default).

#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_contracts::{CreateCommentRequest, CreateProjectRequest, CreateVersionRequest, SlideAnchor};
use od_store::{DataDir, Rebased, SlideFollow, Store, StoreError};
use od_testkit::slides::{self, Edit, Page, Pinned};
use proptest::prelude::*;

const FILE: &str = "deck.html";

fn text(page: &[char]) -> String {
    page.iter()
        .map(char::to_string)
        .collect::<Vec<_>>()
        .join("|")
}

fn page_of(text: &str) -> Page {
    text.split('|').map(|s| s.chars().next().unwrap()).collect()
}

/// The rule od-server passes, over `A|B|C`: `od_testkit::slides::rebase`.
fn by_text(base: &str, now: &str, a: &SlideAnchor, known: Option<&[usize]>) -> Rebased {
    match slides::rebase(&page_of(base), &page_of(now), a.slide as usize, known) {
        slides::Found::Followed(j) => Rebased::Followed(SlideAnchor {
            slide: u32::try_from(j).unwrap(),
            selector: format!("s{j}"),
        }),
        slides::Found::Kept => Rebased::Kept,
        slides::Found::Lost => Rebased::Lost,
    }
}

fn follow(known: Option<&[usize]>) -> SlideFollow<'_> {
    SlideFollow {
        rebase: &by_text,
        known,
    }
}

#[derive(Debug, Clone)]
enum Op {
    /// `od files write` of the page on disk changed.
    Write(Edit),
    /// A slide moved (`edit_html_tracked`, its places known).
    Move { from: usize, to: usize },
    /// An agent's shell changes the page: no version, no comment moved.
    Outside(Edit),
    /// The version after a turn records the page on disk.
    Version,
    /// The `k`-th version restored.
    Restore(usize),
    /// A comment on slide `slide` of the page on disk.
    Comment(usize),
    /// A comment picked on the `k`-th version, the preview's page then.
    CommentPicked { k: usize, slide: usize },
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => slides::edit().prop_map(Op::Write),
        2 => (0..16_usize, 0..16_usize).prop_map(|(from, to)| Op::Move { from, to }),
        2 => slides::edit().prop_map(Op::Outside),
        1 => Just(Op::Version),
        2 => (0..16_usize).prop_map(Op::Restore),
        3 => (0..16_usize).prop_map(Op::Comment),
        1 => (0..16_usize, 0..16_usize).prop_map(|(k, slide)| Op::CommentPicked { k, slide }),
    ]
}

struct Model {
    disk: Page,
    /// The page the daemon recorded last: the history's current one.
    current: Page,
    comments: Vec<(String, Pinned)>,
}

impl Model {
    fn wrote(&mut self, now: Page, before: &[char], known: Option<&[usize]>) {
        for (_, c) in &mut self.comments {
            *c = slides::after_write(c, before, &now, known);
        }
        self.disk.clone_from(&now);
        self.current = now;
    }
}

fn new_store() -> (tempfile::TempDir, Store, String, String) {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(DataDir::new(tmp.path())).unwrap();
    let (project, conv) = store
        .create_project(CreateProjectRequest {
            name: "p".into(),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    (tmp, store, project.id, conv)
}

/// The versions of the page, oldest first, with their pages.
fn versions(s: &Store, p: &str) -> Vec<(String, Page)> {
    let mut out: Vec<(String, Page)> = s
        .list_versions(p, FILE)
        .unwrap()
        .versions
        .into_iter()
        .map(|v| {
            let (_, page) = s.read_version(p, FILE, &v.id).unwrap();
            (v.id, page_of(&page))
        })
        .collect();
    out.reverse();
    out
}

fn check(s: &Store, p: &str, conv: &str, m: &Model, step: &Op) -> Result<(), TestCaseError> {
    let stored = s.list_comments(p, conv).unwrap();
    let mut read = stored.clone();
    s.comments_on_disk(p, &mut read, |_| true, &follow(None))
        .unwrap();
    for (id, want) in &m.comments {
        let at = |list: &[od_contracts::PreviewComment]| {
            let c = list.iter().find(|c| c.id == *id).unwrap();
            (c.slide_index.unwrap() as usize, c.selector.clone())
        };
        let (slide, selector) = at(&stored);
        prop_assert_eq!(
            slide,
            want.slide,
            "after {:?}: comment {} stored at {} of {:?}, model {:?}; disk {:?}",
            step,
            id,
            slide,
            text(&m.disk),
            want,
            m.disk
        );
        prop_assert_eq!(selector, format!("s{slide}"));
        let shown = slides::shown_on(want, &m.disk, &m.current);
        let (slide, selector) = at(&read);
        prop_assert_eq!(
            slide,
            shown,
            "after {:?}: comment {} read at {}, model {} ({:?}); disk {:?}, current {:?}",
            step,
            id,
            slide,
            shown,
            want,
            m.disk,
            m.current
        );
        prop_assert_eq!(selector, format!("s{slide}"));
    }
    Ok(())
}

fn run(first: &Page, ops: &[Op]) -> Result<(), TestCaseError> {
    let (_tmp, s, p, conv) = new_store();
    s.write_file(&p, FILE, text(first).as_bytes(), true, None)
        .unwrap();
    let mut m = Model {
        disk: first.clone(),
        current: first.clone(),
        comments: Vec::new(),
    };
    let disk_path = s.stat_file(&p, FILE).unwrap().1;
    for op in ops {
        match *op {
            Op::Write(edit) => {
                let Some(now) = edit.apply(&m.disk) else {
                    continue;
                };
                s.write_file_seen(&p, FILE, text(&now).as_bytes(), true, None, &follow(None))
                    .unwrap();
                let before = m.disk.clone();
                m.wrote(now, &before, None);
            }
            Op::Move { from, to } => {
                let n = m.disk.len();
                let (from, to) = (from % n, to % n);
                if from == to {
                    continue;
                }
                let known = slides::move_places(n, from, to);
                let now = slides::moved(&m.disk, from, to);
                let written = text(&now);
                s.edit_html_tracked::<StoreError>(&p, FILE, "move", &follow(Some(&known)), |_| {
                    Ok(written.clone())
                })
                .unwrap();
                let before = m.disk.clone();
                m.wrote(now, &before, Some(&known));
            }
            Op::Outside(edit) => {
                let Some(now) = edit.apply(&m.disk) else {
                    continue;
                };
                std::fs::write(&disk_path, text(&now)).unwrap();
                m.disk = now;
            }
            Op::Version => {
                if m.disk == m.current {
                    continue;
                }
                s.create_version_seen(&p, FILE, CreateVersionRequest::default(), &follow(None))
                    .unwrap();
                // The page before the turn is not known: the history's.
                let (now, shown) = (m.disk.clone(), m.current.clone());
                m.wrote(now, &shown, None);
            }
            Op::Restore(k) => {
                let all = versions(&s, &p);
                let (id, page) = all[k % all.len()].clone();
                if page == m.disk {
                    continue;
                }
                s.restore_version_seen(&p, FILE, &id, None, None, &follow(None))
                    .unwrap();
                let before = m.disk.clone();
                m.wrote(page, &before, None);
            }
            Op::Comment(slide) => {
                let slide = slide % m.disk.len();
                let id = comment(&s, &p, &conv, slide, None);
                m.current.clone_from(&m.disk);
                m.comments
                    .push((id, slides::placed(&m.disk, &m.disk, slide)));
            }
            Op::CommentPicked { k, slide } => {
                let all = versions(&s, &p);
                let (_, picked) = all[k % all.len()].clone();
                let slide = slide % picked.len();
                let tag = od_store::versions::content_digest(&text(&picked));
                let id = comment(&s, &p, &conv, slide, Some(tag));
                m.current.clone_from(&m.disk);
                m.comments
                    .push((id, slides::placed(&picked, &m.disk, slide)));
            }
        }
        check(&s, &p, &conv, &m, op)?;
    }
    Ok(())
}

fn comment(s: &Store, p: &str, conv: &str, slide: usize, tag: Option<String>) -> String {
    s.create_comment_seen(
        p,
        conv,
        CreateCommentRequest {
            file_path: FILE.into(),
            selector: format!("s{slide}"),
            slide_index: Some(u32::try_from(slide).unwrap()),
            note: format!("on {slide}"),
            page_tag: tag,
            ..CreateCommentRequest::default()
        },
        &follow(None),
    )
    .unwrap()
    .id
}

proptest! {
    #![proptest_config(od_testkit::config_cases(64))]

    #[test]
    fn each_comment_stays_on_its_slide_or_where_it_shows(
        first in slides::deck(6),
        ops in prop::collection::vec(op(), 1..14),
    ) {
        run(&first, &ops)?;
    }
}
