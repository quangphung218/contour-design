//! Properties of what follows a deck's slides (invariants 18 and 19),
//! held against `od_testkit::slides`, the rule told by slide names:
//!
//! - `rebase` over HTML: a random deck changed by random moves, inserts,
//!   deletes and replaces finds each slide where the model does (followed,
//!   kept or lost), its selector renumbered to the same heading; a move's
//!   places are taken; rebased there and back, an anchor is where it was.
//! - `follow_anchors`: a draft's anchor follows its slide or stays.
//! - Over HTTP, model-based: a random run of slide moves (with the drafts'
//!   anchors), `POST …/files`, restores, writes the daemon does not see and
//!   new comments (on the page on disk, or picked on an older page); after
//!   each step `GET …/comments` lists every comment where the model shows
//!   it, its selector naming that slide's heading.
//!
//! `PROPTEST_CASES` cases (256 for the rule, 24 runs over HTTP by default).

#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use crate::common;

use od_contracts::SlideAnchor;
use od_server::slide_follow::{follow_anchors, rebase};
use od_store::Rebased;
use od_testkit::slides::{self, Edit, Found, Page, Pinned};
use proptest::prelude::*;
use serde_json::{Value, json};

/// A deck whose slides are `<section class="slide"><h1>{name}</h1>`, in a
/// `<main>` or right in the body.
fn html(page: &[char], wrapped: bool) -> String {
    let slides: Vec<String> = page
        .iter()
        .map(|n| format!("<section class=\"slide\"><h1>{n}</h1></section>"))
        .collect();
    let slides = slides.join("\n");
    if wrapped {
        format!("<!doctype html><html><body>\n<main>\n{slides}\n</main>\n</body></html>")
    } else {
        format!("<!doctype html><html><body>\n{slides}\n</body></html>")
    }
}

fn page_of(html: &str) -> Page {
    html.split("<h1>")
        .skip(1)
        .map(|s| s.chars().next().unwrap())
        .collect()
}

/// The selector the bridge makes for the heading of slide `i` (0-based).
fn h1(i: usize, wrapped: bool) -> String {
    let main = if wrapped {
        "main:nth-of-type(1) > "
    } else {
        ""
    };
    format!(
        "html > body:nth-of-type(1) > {main}section:nth-of-type({}) > h1:nth-of-type(1)",
        i + 1
    )
}

fn on(i: usize, wrapped: bool) -> SlideAnchor {
    SlideAnchor {
        slide: u32::try_from(i).unwrap(),
        selector: h1(i, wrapped),
    }
}

fn expected(found: Found, wrapped: bool) -> Rebased {
    match found {
        Found::Followed(j) => Rebased::Followed(on(j, wrapped)),
        Found::Kept => Rebased::Kept,
        Found::Lost => Rebased::Lost,
    }
}

/// A deck and the deck after a few edits (a move alone: its places too).
fn two_pages() -> impl Strategy<Value = (Page, Page, Option<Vec<usize>>, bool)> {
    (
        slides::deck(7),
        prop::collection::vec(slides::edit(), 1..4),
        any::<bool>(),
    )
        .prop_map(|(base, edits, wrapped)| {
            let mut now = base.clone();
            let mut known = None;
            for e in &edits {
                if let Some(next) = e.apply(&now) {
                    now = next;
                }
            }
            if let [Edit::Move { from, to }] = edits.as_slice() {
                let (from, to) = (from % base.len(), to % base.len());
                if from != to {
                    known = Some(slides::move_places(base.len(), from, to));
                }
            }
            (base, now, known, wrapped)
        })
}

proptest! {
    #![proptest_config(od_testkit::config())]

    #[test]
    fn rebase_finds_each_slide_where_the_model_does((base, now, known, wrapped) in two_pages()) {
        let (b, n) = (html(&base, wrapped), html(&now, wrapped));
        for at in 0..=base.len() {
            for k in [None, known.as_deref()] {
                let got = rebase(&b, &n, &on(at, wrapped), k);
                let want = expected(slides::rebase(&base, &now, at, k), wrapped);
                prop_assert_eq!(&got, &want, "slide {} of {:?} on {:?}, known {:?}", at, base, now, k);
                // A draft's anchor: followed, or as it was.
                let drafts = follow_anchors(&b, &n, k, &[on(at, wrapped)]);
                let want = match want {
                    Rebased::Followed(a) => a,
                    Rebased::Kept | Rebased::Lost => on(at, wrapped),
                };
                prop_assert_eq!(&drafts, &vec![want]);
            }
        }
    }

    #[test]
    fn rebased_there_and_back_an_anchor_is_where_it_was((base, now, _, wrapped) in two_pages()) {
        let (b, n) = (html(&base, wrapped), html(&now, wrapped));
        // A slide that reads as one on its own page (two alike cannot be
        // told apart on the way back).
        let one = |at: usize| base.iter().filter(|s| **s == base[at]).count() == 1;
        for at in (0..base.len()).filter(|&at| one(at)) {
            if let Rebased::Followed(there) = rebase(&b, &n, &on(at, wrapped), None) {
                prop_assert_eq!(
                    rebase(&n, &b, &there, None),
                    Rebased::Followed(on(at, wrapped)),
                    "slide {} of {:?} on {:?} and back", at, base, now
                );
            }
        }
    }
}

// Over HTTP.

const FILE: &str = "deck.html";

#[derive(Debug, Clone)]
enum Op {
    /// `POST …/files`: the page on disk changed.
    Write(Edit),
    /// `POST …/slides/move`, with a draft's anchor on every slide.
    Move { from: usize, to: usize },
    /// An agent's shell changes the page: no version, no comment moved.
    Outside(Edit),
    /// The `k`-th version (oldest first) restored.
    Restore(usize),
    /// A comment on slide `slide` of the page on disk.
    Comment(usize),
    /// A comment picked on the `k`-th version, the preview's page then.
    CommentPicked { k: usize, slide: usize },
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => slides::edit().prop_map(Op::Write),
        3 => (0..16_usize, 0..16_usize).prop_map(|(from, to)| Op::Move { from, to }),
        2 => slides::edit().prop_map(Op::Outside),
        2 => (0..16_usize).prop_map(Op::Restore),
        3 => (0..16_usize).prop_map(Op::Comment),
        1 => (0..16_usize, 0..16_usize).prop_map(|(k, slide)| Op::CommentPicked { k, slide }),
    ]
}

struct Model {
    disk: Page,
    /// The page the daemon recorded last: the history's current one.
    current: Page,
    /// By note.
    comments: Vec<(String, Pinned)>,
}

impl Model {
    fn wrote(&mut self, now: Page, known: Option<&[usize]>) {
        let before = std::mem::replace(&mut self.disk, now.clone());
        for (_, c) in &mut self.comments {
            *c = slides::after_write(c, &before, &now, known);
        }
        self.current = now;
    }
}

struct Run<'a> {
    d: &'a common::Daemon,
    project: String,
    comments: String,
}

impl Run<'_> {
    async fn json(&self, res: reqwest::Response) -> Value {
        let status = res.status().as_u16();
        let body: Value = res.json().await.unwrap_or(Value::Null);
        assert_eq!(status, 200, "{body}");
        body
    }

    async fn write(&self, page: &[char]) {
        let res = self
            .d
            .post(
                &format!("/api/projects/{}/files", self.project),
                &json!({"name": FILE, "content": html(page, false)}),
            )
            .await;
        self.json(res).await;
    }

    fn outside(&self, page: &[char]) {
        let path = self.d.data.join("projects").join(&self.project).join(FILE);
        std::fs::write(path, html(page, false)).unwrap();
    }

    /// The versions, oldest first: id and page.
    async fn versions(&self) -> Vec<(String, Page)> {
        let base = format!("/api/projects/{}/files/{FILE}/versions", self.project);
        let list = self.d.get_json(&base).await;
        let mut out = Vec::new();
        for v in list["versions"].as_array().unwrap() {
            let id = v["id"].as_str().unwrap().to_owned();
            let body = self.d.get_json(&format!("{base}/{id}")).await;
            out.push((id, page_of(body["content"].as_str().unwrap())));
        }
        out.sort_by_key(|(id, _)| {
            let v = list["versions"].as_array().unwrap();
            v.iter().find(|x| x["id"] == *id).unwrap()["version"]
                .as_u64()
                .unwrap()
        });
        out
    }

    async fn comment(&self, note: &str, slide: usize, tag: Option<String>) {
        let mut body = json!({
            "filePath": FILE,
            "selector": h1(slide, false),
            "label": "h1",
            "slideIndex": slide,
            "note": note,
            "status": "open",
        });
        if let Some(tag) = tag {
            body["pageTag"] = json!(tag);
        }
        let res = self.d.post(&self.comments, &body).await;
        self.json(res).await;
    }

    /// Moves slide `from` to `to`; checks where the drafts' anchors went.
    async fn move_slide(&self, n: usize, from: usize, to: usize) -> Result<(), TestCaseError> {
        let slides = self
            .d
            .http
            .get(format!(
                "{}/api/projects/{}/slides/{FILE}",
                self.d.base, self.project
            ))
            .send()
            .await
            .unwrap();
        let tag = self.json(slides).await["tag"].as_str().unwrap().to_owned();
        let anchors: Vec<SlideAnchor> = (0..n).map(|i| on(i, false)).collect();
        let res = self
            .d
            .http
            .post(format!(
                "{}/api/projects/{}/slides/move",
                self.d.base, self.project
            ))
            .header("if-match", format!("\"{tag}\""))
            .json(&json!({"file": FILE, "from": from, "to": to, "count": n, "anchors": anchors}))
            .send()
            .await
            .unwrap();
        let body = self.json(res).await;
        let known = slides::move_places(n, from, to);
        let want: Vec<SlideAnchor> = known.iter().map(|&j| on(j, false)).collect();
        prop_assert_eq!(
            body["anchors"].clone(),
            json!(want),
            "the drafts' anchors of a move"
        );
        Ok(())
    }
}

async fn check(r: &Run<'_>, m: &Model, step: &Op) -> Result<(), TestCaseError> {
    let disk =
        r.d.http
            .get(format!(
                "{}/api/projects/{}/files/{FILE}",
                r.d.base, r.project
            ))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
    prop_assert_eq!(
        &page_of(&disk),
        &m.disk,
        "after {:?}: the page on disk",
        step
    );
    let listed = r.d.get_json(&r.comments).await;
    for (note, c) in &m.comments {
        let got = listed["comments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["note"] == note.as_str())
            .unwrap();
        let slide = usize::try_from(got["slideIndex"].as_u64().unwrap()).unwrap();
        let want = slides::shown_on(c, &m.disk, &m.current);
        prop_assert_eq!(
            slide,
            want,
            "after {:?}: {} listed at {}, model {:?}; disk {:?}, current {:?}",
            step,
            note,
            slide,
            c,
            m.disk,
            m.current
        );
        prop_assert_eq!(
            got["selector"].as_str().unwrap(),
            h1(slide, false),
            "{}",
            note
        );
    }
    Ok(())
}

async fn run(d: &common::Daemon, first: &Page, ops: &[Op]) -> Result<(), TestCaseError> {
    let (project, conversation) = d.project().await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let r = Run {
        d,
        project,
        comments,
    };
    r.write(first).await;
    let mut m = Model {
        disk: first.clone(),
        current: first.clone(),
        comments: Vec::new(),
    };
    for op in ops {
        match *op {
            Op::Write(edit) => {
                let Some(now) = edit.apply(&m.disk) else {
                    continue;
                };
                r.write(&now).await;
                m.wrote(now, None);
            }
            Op::Move { from, to } => {
                let n = m.disk.len();
                let (from, to) = (from % n, to % n);
                if from == to {
                    continue;
                }
                r.move_slide(n, from, to).await?;
                let known = slides::move_places(n, from, to);
                m.wrote(slides::moved(&m.disk, from, to), Some(&known));
            }
            Op::Outside(edit) => {
                let Some(now) = edit.apply(&m.disk) else {
                    continue;
                };
                r.outside(&now);
                m.disk = now;
            }
            Op::Restore(k) => {
                let all = r.versions().await;
                let (id, page) = all[k % all.len()].clone();
                if page == m.disk {
                    continue;
                }
                let res = d
                    .post(
                        &format!(
                            "/api/projects/{}/files/{FILE}/versions/{id}/restore",
                            r.project
                        ),
                        &json!({}),
                    )
                    .await;
                r.json(res).await;
                m.wrote(page, None);
            }
            Op::Comment(slide) => {
                let slide = slide % m.disk.len();
                let note = format!("c{}", m.comments.len());
                r.comment(&note, slide, None).await;
                m.current.clone_from(&m.disk);
                m.comments
                    .push((note, slides::placed(&m.disk, &m.disk, slide)));
            }
            Op::CommentPicked { k, slide } => {
                let all = r.versions().await;
                let (_, picked) = all[k % all.len()].clone();
                let slide = slide % picked.len();
                let tag = od_store::versions::content_digest(&html(&picked, false));
                let note = format!("c{}", m.comments.len());
                r.comment(&note, slide, Some(tag)).await;
                m.current.clone_from(&m.disk);
                m.comments
                    .push((note, slides::placed(&picked, &m.disk, slide)));
            }
        }
        check(&r, &m, op).await?;
    }
    Ok(())
}

#[test]
fn comments_over_http_stay_where_the_model_shows_them() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let d = rt.block_on(common::daemon());
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config_cases(24));
    let strategy = (slides::deck(6), prop::collection::vec(op(), 1..12));
    let result = runner.run(&strategy, |(first, ops)| rt.block_on(run(&d, &first, &ops)));
    if let Err(e) = result {
        panic!("{e}");
    }
}
