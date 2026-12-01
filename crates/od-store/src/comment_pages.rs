//! The page a comment on a slide was made on (od-server invariant 19).
//!
//! A comment's `slide_index` and `selector` are places on one page: the
//! one whose text has the digest `page_digest` (sha256 hex, as
//! [`versions::content_digest`]). The page's history holds that page: a
//! comment is made on the page on disk, kept in the history first, and a
//! history keeps every version. NULL: a comment made before the column,
//! on the history's current page.
//!
//! The page on disk changes by writes the daemon sees (a move, a restore,
//! the version after a turn, `od files write`, a source edit) and by
//! writes it does not (an agent's shell, an editor). So comments of one
//! file may stand on different pages, and none is moved by one order
//! shared by all: each is rebased from its own page.
//!
//! - A write the daemon sees rebases each open or attached comment of the
//!   file to the page written, under the history's lock, and records that
//!   page as the comment's ([`Store::follow_comments`]).
//! - A read rebases to the page on disk, writing nothing
//!   ([`Store::comments_on_disk`]).
//! - A new comment picked on a page the preview showed (`pageTag`) is
//!   rebased to the page on disk before it is kept.
//!
//! The rule that finds a slide on another page parses HTML, which
//! od-store does not: od-server passes it ([`SlideFollow`]).

use crate::error::Result;
use crate::files::{self, ProjectRoot};
use crate::store::Store;
use crate::versions::{self, content_digest};
use od_contracts::{CommentStatus, PreviewComment, SlideAnchor};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use std::rc::Rc;

/// Where an anchor picked on one page is on another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rebased {
    /// Its slide is there: the place and the selector naming the element.
    Followed(SlideAnchor),
    /// Its slide was not found, and the page has as many slides: the
    /// anchor stays where it was, a place on the new page now.
    Kept,
    /// Where its slide is cannot be told (the slide count changed, the
    /// page cannot be read as slides): the anchor stays a place on its
    /// own page, rebased from there again on the next write or read.
    Lost,
}

/// The rule: `(base page, page now, anchor on base, known places)` to
/// where the anchor is on the page now.
pub type Rebase = dyn Fn(&str, &str, &SlideAnchor, Option<&[usize]>) -> Rebased;

/// What a write or read the daemon sees passes for the comments on a page.
#[derive(Clone, Copy)]
pub struct SlideFollow<'a> {
    pub rebase: &'a Rebase,
    /// Where each slide of the page on disk before the write went, when
    /// the write knows (a move: slides alike are told apart by place).
    /// Only for a comment whose page is that one.
    pub known: Option<&'a [usize]>,
}

/// The pages around a write, read under the history's lock before it.
#[derive(Debug, Default)]
pub(crate) struct Around {
    /// The page on disk before the write (none, or not text).
    pub before: Option<String>,
    /// The history's current page before the write: the page of a comment
    /// made before `page_digest` was kept (NULL).
    pub current: Option<String>,
}

impl Around {
    pub(crate) fn of(root: &ProjectRoot, name: &str, before: Option<String>) -> Self {
        Self {
            before,
            current: history_current(root, name),
        }
    }
}

/// The text of the history's current page of `name`, if any: one that
/// cannot be read (a FIFO, a link) is none, never waited on
/// ([`versions::read_current`]).
pub(crate) fn history_current(root: &ProjectRoot, name: &str) -> Option<String> {
    versions::read_current(&root.dir, name).ok().flatten()
}

/// Pages of one file by digest: those at hand first, then the history.
struct Pages<'a> {
    root: &'a ProjectRoot,
    name: &'a str,
    known: HashMap<String, Option<Rc<str>>>,
}

impl<'a> Pages<'a> {
    fn new(root: &'a ProjectRoot, name: &'a str) -> Self {
        Self {
            root,
            name,
            known: HashMap::new(),
        }
    }

    fn hold(&mut self, page: Option<&str>) -> Option<String> {
        let page = page?;
        let digest = content_digest(page);
        self.known
            .entry(digest.clone())
            .or_insert_with(|| Some(Rc::from(page)));
        Some(digest)
    }

    fn get(&mut self, digest: &str) -> Option<Rc<str>> {
        if !self.known.contains_key(digest) {
            let found = versions::read_by_digest(&self.root.dir, self.name, digest)
                .ok()
                .flatten()
                .map(Rc::from);
            self.known.insert(digest.to_owned(), found);
        }
        self.known.get(digest)?.clone()
    }

    /// Where `anchor`, a place on page `base`, is on `now`. Lost there, it
    /// is taken as a place on `shown` (the page its pin showed on: the page
    /// before a write, the history's current page) when that is another
    /// page that can be read: a comment lost once still follows the moves
    /// and reorders after; kept there (its slide changed, as many slides),
    /// it stays where it showed. `known(page)`: the places a move knows, for the
    /// page it moved. `None`: `base` cannot be read.
    fn rebase(
        &mut self,
        rule: &Rebase,
        base: &str,
        shown: Option<&str>,
        now: &str,
        anchor: &SlideAnchor,
        known: impl Fn(&str) -> Option<&'a [usize]>,
    ) -> Option<Rebased> {
        let page = self.get(base)?;
        let got = rule(&page, now, anchor, known(base));
        if got != Rebased::Lost {
            return Some(got);
        }
        let Some((shown, shown_page)) = shown
            .filter(|d| *d != base)
            .and_then(|d| Some((d, self.get(d)?)))
        else {
            return Some(got);
        };
        // The pin shows at the place rebased onto `shown`; only lost there
        // too does it show at the raw place.
        let on_shown = match rule(&page, &shown_page, anchor, known(base)) {
            Rebased::Followed(a) => a,
            Rebased::Kept | Rebased::Lost => anchor.clone(),
        };
        Some(match rule(&shown_page, now, &on_shown, known(shown)) {
            // Kept from there: at the place it showed, a place on `now`.
            Rebased::Kept => Rebased::Followed(on_shown),
            got => got,
        })
    }
}

/// An open or attached comment of a file, as a write rebases it.
struct Row {
    id: String,
    anchor: SlideAnchor,
    digest: Option<String>,
}

fn rows_of(conn: &Connection, project_id: &str, file_path: &str) -> rusqlite::Result<Vec<Row>> {
    let mut stmt = conn.prepare(
        "SELECT id, slide_index, selector, page_digest FROM preview_comments \
         WHERE project_id = ?1 AND file_path = ?2 AND slide_index IS NOT NULL \
         AND status IN (?3, ?4)",
    )?;
    stmt.query_map(
        params![
            project_id,
            file_path,
            CommentStatus::Open.as_str(),
            CommentStatus::Attached.as_str()
        ],
        |r| {
            let slide: i64 = r.get(1)?;
            Ok(Row {
                id: r.get(0)?,
                anchor: SlideAnchor {
                    slide: u32::try_from(slide).unwrap_or(u32::MAX),
                    selector: r.get(2)?,
                },
                digest: r.get(3)?,
            })
        },
    )?
    .collect()
}

impl Store {
    /// After `after` was written at `file_path` by a write the daemon sees
    /// (`around`: the pages before it): each open or attached comment on a
    /// slide of the file is rebased from its own page to `after`, in one
    /// transaction, and `after` is its page now. One whose slide is
    /// [`Rebased::Lost`] stays a place on its page (a comment from before
    /// `page_digest` gets that page's digest). One whose page the history
    /// no longer reads stays as it is. The caller holds
    /// [`Store::versions_guard`] and wrote the page already: an error is
    /// logged (od-store invariant 5). Returns how many changed place.
    pub(crate) fn follow_comments(
        &self,
        root: &ProjectRoot,
        project_id: &str,
        file_path: &str,
        around: &Around,
        after: &str,
        follow: &SlideFollow<'_>,
    ) -> usize {
        let res = self.with_conn(|conn| {
            let tx = conn.unchecked_transaction()?;
            let rows = rows_of(&tx, project_id, file_path)?;
            if rows.is_empty() {
                return Ok(0);
            }
            let mut pages = Pages::new(root, file_path);
            let before = pages.hold(around.before.as_deref());
            let current = pages.hold(around.current.as_deref());
            let now = content_digest(after);
            let mut moved = 0;
            for row in rows {
                let Some(base) = row.digest.clone().or_else(|| current.clone()) else {
                    continue;
                };
                // The page the pin showed on while this was written.
                let shown = before.as_deref().or(current.as_deref());
                let known = |page: &str| follow.known.filter(|_| before.as_deref() == Some(page));
                let got = if base == now {
                    None
                } else {
                    pages.rebase(follow.rebase, &base, shown, after, &row.anchor, known)
                };
                let (anchor, digest) = match got {
                    None if base == now => (None, now.clone()),
                    Some(Rebased::Followed(anchor)) => (Some(anchor), now.clone()),
                    Some(Rebased::Kept) => (None, now.clone()),
                    Some(Rebased::Lost) | None => (None, base),
                };
                if let Some(anchor) = anchor.filter(|a| *a != row.anchor) {
                    moved += tx.execute(
                        "UPDATE preview_comments SET slide_index = ?2, selector = ?3, \
                         page_digest = ?4 WHERE id = ?1",
                        params![row.id, i64::from(anchor.slide), anchor.selector, digest],
                    )?;
                } else if row.digest.as_deref() != Some(digest.as_str()) {
                    tx.execute(
                        "UPDATE preview_comments SET page_digest = ?2 WHERE id = ?1",
                        params![row.id, digest],
                    )?;
                }
            }
            tx.commit()?;
            Ok(moved)
        });
        res.unwrap_or_else(|err| {
            tracing::warn!(file = %file_path, error = %err, "the comments on the slides of a page written cannot follow it");
            0
        })
    }

    /// Comments of `file_path` made before `page_digest` (NULL) stand on
    /// the history's current page: they get its digest before the history
    /// takes another current page that is not theirs. The caller holds
    /// [`Store::versions_guard`]; an error is logged.
    fn pin_to_current(&self, root: &ProjectRoot, project_id: &str, file_path: &str) {
        let Some(current) = history_current(root, file_path) else {
            return;
        };
        let digest = content_digest(&current);
        let res = self.with_conn(|conn| {
            Ok(conn.execute(
                "UPDATE preview_comments SET page_digest = ?3 \
                 WHERE project_id = ?1 AND file_path = ?2 AND page_digest IS NULL \
                 AND slide_index IS NOT NULL",
                params![project_id, file_path, digest],
            )?)
        });
        if let Err(err) = res {
            tracing::warn!(file = %file_path, error = %err, "the comments of a page cannot keep the page they were made on");
        }
    }

    /// The page a new comment on a slide is made on, and its anchor there.
    /// The page on disk goes in the history first (an agent writes the
    /// page itself, and a turn cancelled records no version), without
    /// moving the comments already there: those from before `page_digest`
    /// get the current page's digest first. `page_tag`, the digest of the
    /// page the preview showed when the anchor was picked: when it is not
    /// the page on disk and the history holds it, the anchor is rebased to
    /// the page on disk (a draft picked before a restore, an undo, a
    /// turn). A page that cannot be kept (not text, a linked history) is
    /// logged, never a comment refused: the anchor is then as sent, on the
    /// page on disk.
    pub(crate) fn place_commented(
        &self,
        root: &ProjectRoot,
        project_id: &str,
        name: &str,
        anchor: SlideAnchor,
        page_tag: Option<&str>,
        follow: &SlideFollow<'_>,
    ) -> (SlideAnchor, Option<String>) {
        let _guard = self.versions_guard();
        let Some(disk) = files::read_file(root, name)
            .ok()
            .and_then(|(_, b)| String::from_utf8(b).ok())
        else {
            return (anchor, None);
        };
        self.pin_to_current(root, project_id, name);
        crate::store::snapshot_written(root, name, disk.as_bytes());
        let on_disk = content_digest(&disk);
        let shown = page_tag
            .map(str::to_ascii_lowercase)
            .filter(|tag| *tag != on_disk);
        let Some(shown) = shown else {
            return (anchor, Some(on_disk));
        };
        let Ok(Some(page)) = versions::read_by_digest(&root.dir, name, &shown) else {
            return (anchor, Some(on_disk));
        };
        match (follow.rebase)(&page, &disk, &anchor, None) {
            Rebased::Followed(moved) => (moved, Some(on_disk)),
            Rebased::Kept => (anchor, Some(on_disk)),
            Rebased::Lost => (anchor, Some(shown)),
        }
    }

    /// `comments` (those `which` takes, on a slide) where their slide is on
    /// the page on disk now: rebased from each one's page, nothing written.
    /// The pin and the prompt follow a page an agent or an editor wrote
    /// without the daemon. A file that cannot be read as text, or a page
    /// the history no longer reads, leaves its comments as stored.
    ///
    /// # Errors
    /// Project and SQLite errors.
    pub fn comments_on_disk(
        &self,
        project_id: &str,
        comments: &mut [PreviewComment],
        which: impl Fn(&PreviewComment) -> bool,
        follow: &SlideFollow<'_>,
    ) -> Result<()> {
        let root = self.root_for(project_id)?;
        let mut by_file: HashMap<String, Option<(String, Option<String>)>> = HashMap::new();
        let mut pages: HashMap<String, Pages<'_>> = HashMap::new();
        for c in comments.iter_mut().filter(|c| which(c)) {
            let Some(slide) = c.slide_index else {
                continue;
            };
            let digest: Option<String> = self.with_conn(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT page_digest FROM preview_comments WHERE id = ?1",
                        [&c.id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten())
            })?;
            let file = by_file.entry(c.file_path.clone()).or_insert_with(|| {
                let disk = files::read_file(&root, &c.file_path)
                    .ok()
                    .and_then(|(_, b)| String::from_utf8(b).ok())?;
                let current = history_current(&root, &c.file_path).map(|p| content_digest(&p));
                Some((disk, current))
            });
            let Some((disk, current)) = file.as_ref() else {
                continue;
            };
            let Some(base) = digest.or_else(|| current.clone()) else {
                continue;
            };
            if base == content_digest(disk) {
                continue;
            }
            let file_pages = pages
                .entry(c.file_path.clone())
                .or_insert_with(|| Pages::new(&root, &c.file_path));
            let anchor = SlideAnchor {
                slide,
                selector: c.selector.clone(),
            };
            // Lost on its page: its pin showed on the page the daemon
            // wrote last, the history's current one.
            let got = file_pages.rebase(
                follow.rebase,
                &base,
                current.as_deref(),
                disk,
                &anchor,
                |_| None,
            );
            if let Some(Rebased::Followed(now)) = got {
                c.slide_index = Some(now.slide);
                c.selector = now.selector;
            }
        }
        Ok(())
    }

    /// The text of the version of `name` whose content has `digest`, the
    /// newest such first; `None` when its history holds none.
    ///
    /// # Errors
    /// Project, path and history errors.
    pub fn read_version_by_digest(
        &self,
        project_id: &str,
        name: &str,
        digest: &str,
    ) -> Result<Option<String>> {
        let root = self.root_for(project_id)?;
        let safe = crate::paths::as_on_disk(&root.dir, &crate::paths::validate_project_path(name)?);
        versions::read_by_digest(&root.dir, &safe, digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DataDir, StoreError};
    use od_contracts::{CreateCommentRequest, CreateProjectRequest, CreateVersionRequest};

    /// A rule for pages written `S1|S2|S3`: a slide is found by its text
    /// when it reads as one slide.
    fn by_text(base: &str, now: &str, a: &SlideAnchor, known: Option<&[usize]>) -> Rebased {
        let old: Vec<&str> = base.split('|').collect();
        let new: Vec<&str> = now.split('|').collect();
        let place = match known {
            Some(k) => k.get(a.slide as usize).copied(),
            None => old.get(a.slide as usize).and_then(|s| {
                let hits: Vec<usize> = (0..new.len()).filter(|&j| new[j] == *s).collect();
                (hits.len() == 1).then(|| hits[0])
            }),
        };
        match place {
            Some(j) => Rebased::Followed(SlideAnchor {
                slide: j as u32,
                selector: format!("s{j}"),
            }),
            None if old.len() == new.len() => Rebased::Kept,
            None => Rebased::Lost,
        }
    }

    const FOLLOW: SlideFollow<'static> = SlideFollow {
        rebase: &by_text,
        known: None,
    };

    fn store() -> (tempfile::TempDir, Store, String, String) {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
        let (project, conv) = store
            .create_project(CreateProjectRequest {
                name: "p".into(),
                ..CreateProjectRequest::default()
            })
            .unwrap_or_else(|e| panic!("{e}"));
        (tmp, store, project.id, conv)
    }

    fn outside(s: &Store, p: &str, page: &str) {
        let full = s
            .stat_file(p, "deck.html")
            .unwrap_or_else(|e| panic!("{e}"))
            .1;
        std::fs::write(full, page).unwrap_or_else(|e| panic!("{e}"));
    }

    fn comment(s: &Store, p: &str, c: &str, slide: u32, tag: Option<&str>) -> String {
        s.create_comment_seen(
            p,
            c,
            CreateCommentRequest {
                file_path: "deck.html".into(),
                selector: format!("s{slide}"),
                slide_index: Some(slide),
                note: format!("on {slide}"),
                page_tag: tag.map(str::to_owned),
                ..CreateCommentRequest::default()
            },
            &FOLLOW,
        )
        .unwrap_or_else(|e| panic!("{e}"))
        .id
    }

    /// A comment's slide and the page it stands on.
    fn row(s: &Store, id: &str) -> (i64, Option<String>) {
        s.with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT slide_index, page_digest FROM preview_comments WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .unwrap_or_else(|e| panic!("{e}"))
    }

    fn d(page: &str) -> Option<String> {
        Some(content_digest(page))
    }

    #[test]
    fn a_new_comment_moves_no_other_and_each_follows_from_its_own_page() {
        let (_tmp, s, p, c) = store();
        s.write_file(&p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let c1 = comment(&s, &p, &c, 2, None);
        assert_eq!(row(&s, &c1), (2, d("S1|S2|S3")));
        // Reordered outside the daemon; a comment on S3 where it is now.
        outside(&s, &p, "S3|S1|S2");
        let c2 = comment(&s, &p, &c, 0, None);
        assert_eq!(row(&s, &c2), (0, d("S3|S1|S2")));
        assert_eq!(
            row(&s, &c1),
            (2, d("S1|S2|S3")),
            "the page commented went in the history; the older comment stays on its own"
        );
        // A write the daemon sees: each from its page.
        s.write_file_seen(&p, "deck.html", b"S2|S3|S1", true, None, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(row(&s, &c1), (1, d("S2|S3|S1")));
        assert_eq!(row(&s, &c2), (1, d("S2|S3|S1")));
    }

    #[test]
    fn a_comment_whose_slide_is_lost_stays_on_its_page_until_found() {
        let (_tmp, s, p, c) = store();
        s.write_file(&p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let c1 = comment(&s, &p, &c, 1, None);
        s.write_file_seen(&p, "deck.html", b"S0|S1|X|S3", true, None, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(row(&s, &c1), (1, d("S1|S2|S3")), "lost: kept on its page");
        // Its slide reads as one again: found.
        s.write_file_seen(&p, "deck.html", b"S2|S3|S1", true, None, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(row(&s, &c1), (0, d("S2|S3|S1")));
        // Its slide changed, as many slides: kept, on the page now.
        s.write_file_seen(&p, "deck.html", b"X|S3|S1", true, None, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(row(&s, &c1), (0, d("X|S3|S1")));
    }

    /// Found by `tests/comment_pages_prop.rs`: lost from its page, found
    /// on the page it shows on, then that slide changed with the count
    /// kept: it stays where it showed, not at its place on its own page.
    #[test]
    fn a_comment_kept_on_the_page_it_shows_on_stays_where_it_showed() {
        let (_tmp, s, p, c) = store();
        s.write_file(&p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let c1 = comment(&s, &p, &c, 2, None);
        // Reordered and a slide added outside: S3 shows at 0.
        outside(&s, &p, "S3|S1|S2|S4");
        s.write_file_seen(&p, "deck.html", b"X|S1|S2|S4", true, None, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            row(&s, &c1),
            (0, d("X|S1|S2|S4")),
            "a write: where it showed"
        );
        // A read: the page it shows on is the history's current one.
        let (_tmp, s, p, c) = store();
        s.write_file(&p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let c1 = comment(&s, &p, &c, 2, None);
        outside(&s, &p, "S3|S1|S2|S4");
        comment(&s, &p, &c, 3, None);
        outside(&s, &p, "X|S1|S2|S4");
        let mut listed = s.list_comments(&p, &c).unwrap_or_else(|e| panic!("{e}"));
        s.comments_on_disk(&p, &mut listed, |_| true, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        let shown = listed.iter().find(|x| x.id == c1).map(|x| x.slide_index);
        assert_eq!(shown, Some(Some(0)), "a read: where it showed");
    }

    #[test]
    fn a_comment_found_on_the_page_shown_is_retried_from_where_it_shows() {
        let (_tmp, s, p, c) = store();
        s.write_file(&p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let c1 = comment(&s, &p, &c, 2, None);
        // Reordered outside the daemon: S3 shows at 0, S2 at its old place 2.
        outside(&s, &p, "S3|S1|S2");
        // S3 is dropped: lost from its page and from where it shows, so it
        // stays on its page; its old place 2 on the page shown (S2) is not it.
        s.write_file_seen(&p, "deck.html", b"S1|S2", true, None, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(row(&s, &c1), (2, d("S1|S2|S3")), "lost: kept on its page");
    }

    #[test]
    fn a_comment_from_before_page_digest_stands_on_the_history_s_current_page() {
        let (_tmp, s, p, c) = store();
        s.write_file(&p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let old = comment(&s, &p, &c, 2, None);
        s.with_conn(|conn| {
            Ok(conn.execute(
                "UPDATE preview_comments SET page_digest = NULL WHERE id = ?1",
                [&old],
            )?)
        })
        .unwrap_or_else(|e| panic!("{e}"));
        // Reordered outside; a new comment puts that page in the history.
        outside(&s, &p, "S3|S1|S2");
        comment(&s, &p, &c, 0, None);
        assert_eq!(
            row(&s, &old),
            (2, d("S1|S2|S3")),
            "it gets the page that was current, not the one kept for the new comment"
        );
        // The version after the turn: it follows from that page.
        s.create_version_seen(&p, "deck.html", CreateVersionRequest::default(), &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(row(&s, &old), (0, d("S3|S1|S2")));
    }

    /// The comment as made before `page_digest`: on no page (NULL).
    fn from_before_page_digest(s: &Store, id: &str) {
        s.with_conn(|conn| {
            Ok(conn.execute(
                "UPDATE preview_comments SET page_digest = NULL WHERE id = ?1",
                [id],
            )?)
        })
        .unwrap_or_else(|e| panic!("{e}"));
    }

    /// A comment from before `page_digest` on S3 of the history's current
    /// page `S1|S2|S3`, the page on disk reordered outside since.
    fn old_comment_page_moved_outside(s: &Store, p: &str, c: &str) -> String {
        s.write_file(p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let id = comment(s, p, c, 2, None);
        from_before_page_digest(s, &id);
        outside(s, p, "S3|S1|S2");
        id
    }

    #[test]
    fn a_comment_from_before_page_digest_follows_od_files_write() {
        let (_tmp, s, p, c) = store();
        let id = old_comment_page_moved_outside(&s, &p, &c);
        s.write_file_seen(&p, "deck.html", b"S2|S3|S1", true, None, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            row(&s, &id),
            (1, d("S2|S3|S1")),
            "from the history's current page, not the one on disk"
        );
    }

    #[test]
    fn a_comment_from_before_page_digest_follows_an_edit() {
        let (_tmp, s, p, c) = store();
        let id = old_comment_page_moved_outside(&s, &p, &c);
        s.edit_html_tracked::<StoreError>(&p, "deck.html", "move", &FOLLOW, |_| {
            Ok("S2|S3|S1".into())
        })
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(row(&s, &id), (1, d("S2|S3|S1")));
    }

    #[test]
    fn a_comment_from_before_page_digest_follows_a_restore() {
        let (_tmp, s, p, c) = store();
        s.write_file(&p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let root = s.root_for(&p).unwrap_or_else(|e| panic!("{e}"));
        let v1 = versions::list_versions(&root.dir, "deck.html").unwrap_or_else(|e| panic!("{e}"))
            [0]
        .id
        .clone();
        // The current page is `S2|S3|S1`; the comment on S2 there.
        s.write_file(&p, "deck.html", b"S2|S3|S1", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let id = comment(&s, &p, &c, 0, None);
        from_before_page_digest(&s, &id);
        outside(&s, &p, "S3|S1|S2");
        s.restore_version_seen(&p, "deck.html", &v1, None, None, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(row(&s, &id), (1, d("S1|S2|S3")));
    }

    #[test]
    fn a_comment_picked_on_a_page_shown_before_lands_where_its_slide_is() {
        let (_tmp, s, p, c) = store();
        s.write_file(&p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let shown = content_digest("S1|S2|S3");
        outside(&s, &p, "S3|S1|S2");
        let id = comment(&s, &p, &c, 2, Some(&shown.to_ascii_uppercase()));
        assert_eq!(row(&s, &id), (0, d("S3|S1|S2")));
        // Lost on the page now: it stays on the page it was picked on.
        outside(&s, &p, "S0|S3|S1|X");
        let id = comment(&s, &p, &c, 1, Some(&shown));
        assert_eq!(row(&s, &id), (1, Some(shown)));
        // A tag of no page kept: the page on disk.
        let id = comment(&s, &p, &c, 1, Some("f00d"));
        assert_eq!(row(&s, &id), (1, d("S0|S3|S1|X")));
    }

    #[test]
    fn a_read_shows_each_comment_on_the_page_on_disk_and_writes_nothing() {
        let (_tmp, s, p, c) = store();
        s.write_file(&p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let id = comment(&s, &p, &c, 2, None);
        outside(&s, &p, "S3|S1|S2");
        let mut listed = s.list_comments(&p, &c).unwrap_or_else(|e| panic!("{e}"));
        s.comments_on_disk(&p, &mut listed, |_| true, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(listed[0].slide_index, Some(0));
        assert_eq!(listed[0].selector, "s0");
        assert_eq!(row(&s, &id), (2, d("S1|S2|S3")), "nothing written");
        // Those `which` leaves are as stored.
        let mut listed = s.list_comments(&p, &c).unwrap_or_else(|e| panic!("{e}"));
        s.comments_on_disk(&p, &mut listed, |_| false, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(listed[0].slide_index, Some(2));
    }

    #[test]
    fn a_comment_on_a_page_changed_twice_outside_is_listed_on_its_slide() {
        // The page commented is in the history only because the comment
        // put it there: no write the daemon sees comes between.
        let (_tmp, s, p, c) = store();
        s.write_file(&p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        outside(&s, &p, "S3|S1|S2");
        comment(&s, &p, &c, 0, None);
        outside(&s, &p, "S1|S2|S3");
        let mut listed = s.list_comments(&p, &c).unwrap_or_else(|e| panic!("{e}"));
        s.comments_on_disk(&p, &mut listed, |_| true, &FOLLOW)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(listed[0].slide_index, Some(2), "S3 is slide 2 on disk");
    }

    /// Every file of the history of `deck.html` whose name `swap` takes
    /// becomes a FIFO (an agent's shell can make one there).
    #[cfg(unix)]
    fn fifos_in_history(s: &Store, p: &str, swap: impl Fn(&str) -> bool) {
        let root = s.root_for(p).unwrap_or_else(|e| panic!("{e}"));
        let history = root.dir.join(versions::VERSION_ROOT);
        let mut swapped = 0;
        for dir in std::fs::read_dir(&history).unwrap_or_else(|e| panic!("{e}")) {
            let dir = dir.unwrap_or_else(|e| panic!("{e}")).path();
            for f in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{e}")) {
                let f = f.unwrap_or_else(|e| panic!("{e}")).path();
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned());
                if name.as_deref().is_some_and(&swap) {
                    std::fs::remove_file(&f).unwrap_or_else(|e| panic!("{e}"));
                    let made = std::process::Command::new("mkfifo")
                        .arg(&f)
                        .status()
                        .unwrap_or_else(|e| panic!("{e}"));
                    assert!(made.success());
                    swapped += 1;
                }
            }
        }
        assert!(swapped > 0, "no file of the history swapped");
    }

    /// A comment on slide 2 of `S1|S2|S3`, the page then reordered outside
    /// and its history's files `swap` takes made FIFOs: the read the list
    /// and a turn's prompt make (`comments_on_disk`) returns within 5 s,
    /// the comment as stored.
    #[cfg(unix)]
    fn read_returns_over_fifos(swap: impl Fn(&str) -> bool) {
        let (tmp, s, p, c) = store();
        s.write_file(&p, "deck.html", b"S1|S2|S3", true, None)
            .unwrap_or_else(|e| panic!("{e}"));
        comment(&s, &p, &c, 2, None);
        outside(&s, &p, "S3|S1|S2");
        fifos_in_history(&s, &p, swap);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let follow = SlideFollow {
                rebase: &by_text,
                known: None,
            };
            let mut listed = s.list_comments(&p, &c).unwrap_or_else(|e| panic!("{e}"));
            let res = s.comments_on_disk(&p, &mut listed, |_| true, &follow);
            let _ = tx.send(res.map(|()| listed[0].slide_index));
            drop(tmp);
        });
        let got = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap_or_else(|_| panic!("the read waited on a FIFO in the history"));
        assert_eq!(
            got.ok(),
            Some(Some(2)),
            "its page unread: the comment as stored"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_snapshot_never_holds_a_read() {
        read_returns_over_fifos(|name| name.ends_with(".html"));
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_manifest_never_holds_a_read() {
        read_returns_over_fifos(|name| name == "manifest.json");
    }

    #[test]
    fn a_version_is_read_by_the_digest_of_its_text() {
        let (_tmp, s, p, _) = store();
        for page in ["<p>1</p>", "<p>2</p>"] {
            s.write_file(&p, "a.html", page.as_bytes(), true, None)
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let found = |digest: &str| {
            s.read_version_by_digest(&p, "A.html", digest)
                .unwrap_or_else(|e| panic!("{e}"))
        };
        assert_eq!(
            found(&content_digest("<p>1</p>")).as_deref(),
            Some("<p>1</p>")
        );
        assert_eq!(found(&content_digest("<p>3</p>")), None);
        // A snapshot changed on disk is no longer that version.
        let root = s.root_for(&p).unwrap_or_else(|e| panic!("{e}"));
        let v1 = versions::list_versions(&root.dir, "a.html").unwrap_or_else(|e| panic!("{e}"))[0]
            .id
            .clone();
        let history = root.dir.join(versions::VERSION_ROOT);
        for dir in std::fs::read_dir(&history).unwrap_or_else(|e| panic!("{e}")) {
            let dir = dir.unwrap_or_else(|e| panic!("{e}")).path();
            for f in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{e}")) {
                let f = f.unwrap_or_else(|e| panic!("{e}")).path();
                if f.to_string_lossy().contains(&v1) {
                    std::fs::write(&f, "<p>x</p>").unwrap_or_else(|e| panic!("{e}"));
                }
            }
        }
        assert_eq!(found(&content_digest("<p>1</p>")), None);
    }
}
