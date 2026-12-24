//! The pages an API-key turn sends (#659). Its model has no file tools and
//! answers with a whole page, so the request holds the page as it is on
//! the disk now: one opened with the folder, made by another agent, or
//! changed by hand since the last turn. It also holds the text of the other
//! files the user gives (#690: `.txt`, `.csv`, `.js`…), to read only.

use od_content::prompt::{SaidPage, ShownPage, ShownText, TakenName};
use od_contracts::artifact::{Block, block_extension, blocks, holds_tag, identifier_for};
use od_contracts::{
    AgentEvent, ChatRequest, CheckpointState, FileNotSent, Message, MessageRole, NotSentReason,
    PAGE_HOLDS_TAG_CODE, PAGE_TOO_LARGE_CODE, PAGES_TOO_LARGE_CODE, RunStatus, name_key,
};
use od_runtime::pages::{
    MAX_FILES, MAX_PAGE_BYTES, PageRead, PageRefusal, Pages, SentPage, SharedName, UnsentPage,
    has_identifier, name_of, project_files, read_page, read_text, starts_binary,
};
use od_store::Store;
use od_store::files::ProjectRoot;
use od_store::paths::{as_on_disk, assert_visible_for_import, is_html_name, validate_project_path};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Files in one request; the rest are named as not shown.
const MAX_PAGES: usize = 5;
/// Their bytes together, past the first one.
const MAX_BYTES: usize = 300_000;
/// The text of earlier messages read for the files they name.
const MAX_EARLIER_TEXT: usize = 50_000;
/// The files the user is told were not sent; past it only their number. A
/// name (`logo.png`) can fit thousands, and none past it is read.
const MAX_LEFT_OUT: usize = 20;

/// What one turn's request says of the project's pages.
#[derive(Debug, Default)]
pub(super) struct TurnPages {
    /// For the engine: what was sent, and whether the turn can start.
    pub pages: Pages,
    /// Files no block can make, for the model to read (path, text). Not in
    /// [`Pages::sent`]: no answer replaces one.
    pub texts: Vec<(String, String)>,
    /// Files the request is about that it does not show.
    pub not_shown: Vec<String>,
}

impl TurnPages {
    pub fn shown(&self) -> Vec<ShownPage<'_>> {
        let sent = self.pages.sent.iter();
        sent.map(|p| ShownPage {
            path: &p.path,
            identifier: &p.identifier,
            text: &p.text,
        })
        .collect()
    }

    pub fn shown_texts(&self) -> Vec<ShownText<'_>> {
        let texts = self.texts.iter();
        texts.map(|(path, text)| ShownText { path, text }).collect()
    }

    /// The bytes of the files the request holds.
    pub fn bytes(&self) -> usize {
        let sent = self.pages.sent.iter().map(|p| p.text.len());
        sent.chain(self.texts.iter().map(|(_, text)| text.len()))
            .sum()
    }

    /// Whether the request holds as many files as it can.
    fn is_full(&self) -> bool {
        self.pages.sent.len() + self.texts.len() >= MAX_PAGES
    }

    /// Whether a file of `len` bytes goes beside those already sent; the
    /// first one always does.
    fn has_room(&self, len: usize) -> bool {
        let first = self.pages.sent.is_empty() && self.texts.is_empty();
        first || (!self.is_full() && self.bytes() + len <= MAX_BYTES)
    }

    /// Notes a file the user is told the model did not get.
    fn tell(&mut self, path: String, reason: NotSentReason) {
        if self.pages.left_out.len() < MAX_LEFT_OUT {
            self.pages.left_out.push(FileNotSent { path, reason });
        } else {
            self.pages.left_out_more += 1;
        }
    }

    /// Adds the text file `path`, or why it cannot go.
    fn read_text(&mut self, root: &Path, path: &str) -> Result<(), NotSentReason> {
        // Only its start is read: a name can fit thousands of files.
        if starts_binary(root, path) {
            return Err(NotSentReason::NotText);
        }
        if self.is_full() && can_go_alone(root, path) {
            return Err(NotSentReason::NoRoom);
        }
        match read_text(root, path) {
            PageRead::Text(text) if self.has_room(text.len()) => {
                self.texts.push((path.to_owned(), text));
                Ok(())
            }
            PageRead::Text(_) => Err(NotSentReason::NoRoom),
            PageRead::NotText => Err(NotSentReason::NotText),
            PageRead::TooLarge => Err(NotSentReason::TooLarge),
            PageRead::Missing | PageRead::Unreadable => Err(NotSentReason::Unreadable),
        }
    }

    /// The identifiers the answer must not give: which page they mean could
    /// not be told ([`Pages::shared`]).
    pub fn taken(&self) -> Vec<TakenName<'_>> {
        let shared = self.pages.shared.iter();
        shared
            .map(|s| TakenName {
                identifier: &s.identifier,
                pages: s.listed(),
            })
            .collect()
    }

    /// Notes a page that cannot be sent, and why.
    fn unsent(&mut self, refusal: PageRefusal, answers: &[Answer]) {
        self.not_shown.push(refusal.path.clone());
        self.pages.unsent.push(UnsentPage {
            earlier: labels(answers, &refusal.path),
            refusal,
        });
    }

    /// A page that could go, but not beside those already sent.
    fn no_room(&mut self, path: String, answers: &[Answer]) {
        self.unsent(PageRefusal::new(PAGES_TOO_LARGE_CODE, &path), answers);
    }

    /// The sent page the block `name` of message `from`, called `label`, was
    /// a version of: the file it was written to, else (an answer that wrote
    /// none) the page such a block would replace now.
    pub fn of_block(
        &self,
        answers: &[Answer],
        from: &str,
        name: &str,
        label: &str,
    ) -> Option<&str> {
        let wrote = answers
            .iter()
            .find(|a| a.message == from && a.block == name);
        let mut sent = self.pages.sent.iter();
        let page = match wrote {
            Some(a) => sent.find(|p| p.path == a.path),
            None => sent.find(|p| p.is_answered_by(label, name)),
        };
        page.map(|p| p.path.as_str())
    }
}

/// A file an answer of this chat wrote. Its name need not be its block's:
/// the block `about-us` replaced `About Us.html`, or `site/about-us.html`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Answer {
    /// The id of the message.
    message: String,
    /// The file name the block gives ([`blocks`]).
    block: String,
    /// What the block was called ([`Block::label`]).
    label: String,
    /// The file, relative to the project folder `root`.
    path: String,
}

/// The files the answers of this chat wrote, the latest answer's first. The
/// engine reports block `n` of an answer as the call `artifact-<n>`, with
/// the file it wrote; a block with no such call wrote none.
pub(super) fn answers(root: &Path, prior: &[Message]) -> Vec<Answer> {
    let mut out = Vec::new();
    for m in prior.iter().rev() {
        if m.role != MessageRole::Assistant {
            continue;
        }
        for (i, b) in blocks(&m.content).whole.into_iter().enumerate() {
            let id = format!("artifact-{}", i + 1);
            let call = m
                .events
                .iter()
                .find(|e| e["type"] == "tool_use" && e["id"] == *id);
            let path = call
                .and_then(|e| e["input"]["file_path"].as_str())
                .and_then(|p| Path::new(p).strip_prefix(root).ok())
                .and_then(Path::to_str);
            if let Some(path) = path {
                out.push(Answer {
                    message: m.id.clone(),
                    label: b.label().trim().to_owned(),
                    block: b.file_name,
                    path: path.replace('\\', "/"),
                });
            }
        }
    }
    out
}

/// Whether the blocks of `m` were never written: the answer of an API-key
/// turn that ended well and wrote no file (Ask, Plan). The next request
/// keeps them ([`said`]), the only copy of what the user may ask to save.
fn only_said(m: &Message) -> bool {
    m.agent_id.as_deref() == Some(od_runtime::def::BYOK.id)
        && m.run_status == Some(RunStatus::Succeeded)
        && !blocks(&m.content).whole.is_empty()
        && !m.events.iter().any(|e| e["type"] == "tool_use")
}

/// The pages the chat showed and no file holds now, for the next request.
#[derive(Debug, Default)]
pub(super) struct Said {
    /// Sent whole beside the project's files: the transcript cuts a long
    /// message, and a page cut there would be saved without its end.
    pub pages: Vec<SaidPage>,
    /// What the transcript says in place of each block, by the id of its
    /// message and its file name.
    notes: HashMap<(String, String), String>,
}

impl Said {
    /// What the transcript says in place of the block `block` of `message`.
    pub fn note(&self, message: &str, block: &str) -> Option<String> {
        let of = (message.to_owned(), block.to_owned());
        self.notes.get(&of).cloned()
    }
}

/// Whether something is at `path` of the project folder `root`.
pub(super) fn is_there(root: &Path, path: &str) -> bool {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    let found = std::fs::symlink_metadata(root.join(as_on_disk(root, path)));
    !matches!(found, Err(e) if matches!(e.kind(), NotFound | NotADirectory))
}

/// Whether "Undo this turn" took back what the turn of `m` wrote to `path`.
pub(super) fn is_undone(store: &Store, m: &Message, path: &str) -> bool {
    let turn = m.run_id.as_deref();
    let turn = turn.and_then(|id| store.turn_checkpoint(id).ok());
    turn.is_some_and(|t| t.state == CheckpointState::Undone && t.undone.iter().any(|p| p == path))
}

/// The name a block that wrote no file goes by: that of its file, unless it
/// is in a script a file name of a block cannot hold (`联系` and `关于` would
/// both be `artifact.html`).
fn shown_name(b: &Block) -> String {
    let label = b.label().trim();
    if label.is_ascii() {
        return b.file_name.clone();
    }
    let ext = block_extension(&b.file_name).unwrap_or("html");
    format!("{}.{ext}", name_key(label))
}

/// The blocks of the answers in `prior` that were [`only_said`], or whose new
/// file an Undo removed: the latest of each name, until a later answer writes
/// a file of that name or with that text and that write is not `undone`. They go beside the `shown` bytes of the project's files, the
/// latest first, within the limits of those. A file the user deleted or
/// renamed does not bring back its page, whichever turn showed it.
pub(super) fn said(
    prior: &[Message],
    answers: &[Answer],
    shown: usize,
    there: impl Fn(&str) -> bool,
    undone: impl Fn(&Message, &str) -> bool,
) -> Said {
    let mut out = Said::default();
    // What later answers wrote: the block's name, its text, the file.
    let mut wrote: Vec<(String, &str, &str)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut bytes = shown;
    let first_said = prior.iter().position(only_said).unwrap_or(prior.len());
    for (at, m) in prior.iter().enumerate().rev() {
        if m.role != MessageRole::Assistant {
            continue;
        }
        let kept = only_said(m);
        for b in blocks(&m.content).whole {
            let text = m.content[b.content.clone()].trim();
            let name = shown_name(&b);
            let mut gone = false;
            if !kept {
                let answer = answers
                    .iter()
                    .find(|a| a.message == m.id && a.block == b.file_name);
                let Some(answer) = answer else { continue };
                let there = there(&answer.path);
                // Read only when it matters: each asks the store.
                let undone = (!there || at > first_said) && undone(m, &answer.path);
                // Written, wherever the user put the file since: only Undo
                // makes a saved page unsaved.
                if !undone {
                    wrote.push((name, text, &answer.path));
                    continue;
                }
                gone = !there;
                if !gone {
                    continue;
                }
            }
            let saved = wrote
                .iter()
                .find(|(block, new, path)| *block == name || *new == text || *path == name);
            let (unsaved, why) = if gone {
                ("Its file is gone", "Its file is gone")
            } else {
                ("Contour saved no file of it", "Contour did not save it")
            };
            let note = if let Some((.., path)) = saved {
                format!("[{name} was here. A later answer wrote {path}.]")
            } else if !seen.insert(name.clone()) {
                format!("[An earlier version of {name} was here. {why}.]")
            } else if text.len() as u64 <= MAX_PAGE_BYTES
                && out.pages.len() < MAX_PAGES
                && bytes + text.len() <= MAX_BYTES
            {
                bytes += text.len();
                out.pages.push(SaidPage {
                    name: name.clone(),
                    text: text.to_owned(),
                });
                format!(
                    "[{name} was here. {unsaved}; its whole text is under \
                     \"Pages you showed earlier\".]"
                )
            } else {
                format!(
                    "[{name} was here, too long to send again. {unsaved} and you \
                     do not have its text: do not save it from memory. Tell the user to ask for the \
                     page again in Design mode.]"
                )
            };
            out.notes.insert((m.id.clone(), b.file_name), note);
        }
    }
    out
}

/// Reads the files of [`candidates`] for the request. The run is refused
/// when it `writes` and the page it is about to replace cannot be sent, so
/// nobody pays for an answer that cannot be used: a commented page, or the
/// page meant when the message is about no other; or when no page at all can
/// be sent. A page there to look at (an attached one, one named beside
/// another) only goes unsent, and the engine keeps it ([`Pages::unsent`]).
/// A turn that does not write (Ask, Plan) goes on in every case. `prior` is
/// the chat so far, `answers` the files it wrote.
pub(super) fn for_turn(
    root: &ProjectRoot,
    entry: Option<&str>,
    req: &ChatRequest,
    prior: &[Message],
    answers: &[Answer],
    writes: bool,
) -> TurnPages {
    let mut out = TurnPages::default();
    out.pages.read_only = !writes;
    let about = candidates(root, entry, req, prior, answers, writes);
    for path in about.lost {
        out.tell(path, NotSentReason::Unreadable);
    }
    let told = told_before(prior);
    let is_told = |path: &String, reason| {
        about.given.contains(path)
            || (about.earlier.contains(path)
                && !told.iter().any(|f| f.path == *path && f.reason == reason))
    };
    for path in about.files {
        if block_extension(&path).is_none() {
            out.pages.to_read.push(path.clone());
            if let Err(reason) = out.read_text(&root.dir, &path) {
                if is_told(&path, reason) {
                    out.tell(path.clone(), reason);
                }
                out.not_shown.push(path);
            }
            continue;
        }
        let replaced = about.replaced.contains(&path);
        if out.is_full() && !replaced && can_go_alone(&root.dir, &path) {
            // Not read: a name can fit thousands of files.
            if is_told(&path, NotSentReason::NoRoom) {
                out.tell(path.clone(), NotSentReason::NoRoom);
            }
            out.no_room(path, answers);
            continue;
        }
        let read = read_page(&root.dir, &path);
        let refusal = match &read {
            // Given back in an answer, it would end where the tag is.
            PageRead::Text(text) if writes && holds_tag(text) => {
                Some(PageRefusal::new(PAGE_HOLDS_TAG_CODE, &path))
            }
            read => PageRefusal::of(&path, read),
        };
        if writes && refusal.is_some() && replaced {
            out.pages.refused = refusal;
            return out;
        }
        if let Some(refusal) = refusal {
            let reason = match (&read, refusal.code) {
                (PageRead::NotText, _) => NotSentReason::NotText,
                (_, PAGE_TOO_LARGE_CODE) => NotSentReason::TooLarge,
                (_, PAGE_HOLDS_TAG_CODE) => NotSentReason::HoldsTag,
                _ => NotSentReason::Unreadable,
            };
            if is_told(&path, reason) {
                out.tell(path, reason);
            }
            out.unsent(refusal, answers);
            continue;
        }
        let PageRead::Text(text) = read else {
            continue;
        };
        if !out.has_room(text.len()) {
            if is_told(&path, NotSentReason::NoRoom) {
                out.tell(path.clone(), NotSentReason::NoRoom);
            }
            out.no_room(path, answers);
            continue;
        }
        let owner = about.owners.get(&name_of(&path)) == Some(&path);
        let earlier = earlier_block(answers, &path);
        out.pages.sent.push(SentPage {
            identifier: identifier(&root.dir, &path, earlier, &out.pages.sent, owner),
            earlier: labels(answers, &path),
            path,
            text,
        });
    }
    // When none of its pages went, the cause of the first is said instead.
    out.pages.shared = about.shared;
    let sent = &out.pages.sent;
    // A file at the top called so is the one a block of that name means.
    let top = |s: &SharedName| {
        let ext = block_extension(&s.name).unwrap_or("html");
        let top = as_on_disk(&root.dir, &format!("{}.{ext}", s.identifier));
        std::fs::symlink_metadata(root.dir.join(top)).is_ok()
    };
    let went = |s: &SharedName| sent.iter().any(|p| s.paths.contains(&p.path));
    out.pages.shared.retain(|s| went(s) && !top(s));
    if writes && !about.new && out.pages.sent.is_empty() {
        // A large stylesheet or text to look at does not stop a new page.
        let mut unsent = out.pages.unsent.iter().map(|u| &u.refusal);
        out.pages.refused = unsent.find(|r| is_html_name(&r.path)).cloned();
    }
    out
}

/// The files the user was told of since an answer last wrote a file, as
/// [`given_before`] gives them again: once is enough.
fn told_before(prior: &[Message]) -> Vec<FileNotSent> {
    let events = prior
        .iter()
        .rev()
        .take_while(|m| !m.events.iter().any(|e| e["type"] == "tool_use"))
        .flat_map(|m| &m.events)
        .filter(|e| e["type"] == "files_not_sent");
    events
        .filter_map(|e| serde_json::from_value(e.clone()).ok())
        .flat_map(|e| match e {
            AgentEvent::FilesNotSent { files, .. } => files,
            _ => Vec::new(),
        })
        .collect()
}

/// Whether `path` is a file small enough to be sent by itself.
fn can_go_alone(root: &Path, path: &str) -> bool {
    std::fs::symlink_metadata(root.join(path))
        .is_ok_and(|m| m.is_file() && m.len() <= MAX_PAGE_BYTES)
}

/// The latest block that wrote `path`.
fn earlier_block<'a>(answers: &'a [Answer], path: &str) -> Option<&'a str> {
    let earlier = answers.iter().find(|a| a.path == path);
    earlier.map(|a| a.block.as_str())
}

/// What the blocks that wrote `path` were called.
fn labels(answers: &[Answer], path: &str) -> Vec<String> {
    let wrote = answers.iter().filter(|a| a.path == path);
    wrote.map(|a| a.label.clone()).collect()
}

/// The files a turn is about.
#[derive(Debug, Default)]
struct About {
    /// In the order they are sent.
    files: Vec<String>,
    /// Those of them the turn cannot go on without ([`for_turn`]).
    replaced: Vec<String>,
    /// The message names a file to make.
    new: bool,
    /// The one page each name ([`name_of`]) means when it stands alone.
    owners: HashMap<String, String>,
    /// The names that mean several, or a page the user gave or a new one.
    shared: Vec<SharedName>,
    /// What this turn gives: attached, commented on, named. The user is told
    /// of each that does not go.
    given: Vec<String>,
    /// What an earlier turn gave, and the page meant: told of once.
    earlier: Vec<String>,
    /// Attached, and no file of the project the app shows.
    lost: Vec<String>,
}

/// The files to send, first those the turn is about: the comments' pages,
/// the attached pages, the files the message names (pages before a drawing
/// or a stylesheet), those an Ask turn showed a version of, the page the
/// latest answer wrote and the project's page (what a message that names none
/// is about: "save it", or "darker"), the others the user gave since an
/// answer last wrote a file ([`given_before`]: many of them must not take the
/// room of these two), the other pages the latest answer wrote, the other
/// attached files (nor must a large logo), the other files of earlier answers.
///
/// The files no block can make, those of this turn first, go after every
/// file the turn may replace: with them the order is what the user gave, the
/// stylesheets of the latest answer, its other pages. When the message names
/// the page to change, those pages go after them.
///
/// A turn that does not write (Ask, Plan) replaces no page, so none keeps a
/// place from a file attached to its message: the comments' pages, all that
/// is attached, the pages named, those an Ask turn showed a version of, the
/// two pages meant, the texts named (a name can fit many files), then the rest.
fn candidates(
    root: &ProjectRoot,
    entry: Option<&str>,
    req: &ChatRequest,
    prior: &[Message],
    answers: &[Answer],
    writes: bool,
) -> About {
    let there = |raw: &str| {
        let rel = as_on_disk(&root.dir, &validate_project_path(raw).ok()?);
        std::fs::symlink_metadata(root.dir.join(&rel)).ok()?;
        Some(rel)
    };
    let page = |raw: &str| there(raw).filter(|rel| is_html_name(rel));
    let file = |raw: &str| there(raw).filter(|rel| block_extension(rel).is_some());
    // The app shows no hidden file of a folder the user opened.
    let text = |raw: &str| {
        there(raw).filter(|rel| {
            block_extension(rel).is_none() && assert_visible_for_import(rel, root.imported).is_ok()
        })
    };
    let comments = req.comment_attachments.iter();
    let commented: Vec<String> = comments.filter_map(|c| file(&c.file_path)).collect();
    let images = req.comment_attachments.iter().flat_map(|c| &c.images);
    let attachments: Vec<&String> = req.attachments.iter().chain(images).collect();
    let attached = attachments.iter().filter_map(|a| file(a));
    let (attached, beside): (Vec<String>, Vec<String>) = attached.partition(|a| is_html_name(a));
    let named = named(&root.dir, &req.message);
    let to_read: Vec<String> = attachments.iter().filter_map(|a| text(a)).collect();
    let attachments_now = [&attached[..], &beside, &to_read].concat();
    let texts = [&to_read[..], &named.texts].concat();
    let lost = attachments
        .iter()
        .filter(|a| file(a).is_none() && text(a).is_none());
    let lost: Vec<String> = lost.map(|a| (*a).clone()).collect();
    let (html, others): (Vec<String>, Vec<String>) =
        named.pages.into_iter().partition(|p| is_html_name(p));
    let (said, raw) = given_before(prior);
    let mut before: Vec<String> = raw.iter().filter_map(|a| file(a)).collect();
    let mut texts_before: Vec<String> = raw.iter().filter_map(|a| text(a)).collect();
    let named_before = self::named(&root.dir, &said);
    before.extend(named_before.pages);
    texts_before.extend(named_before.texts);
    let shown = last_said(prior);
    let (asked, before): (Vec<String>, Vec<String>) = before
        .into_iter()
        .partition(|p| shown.iter().any(|b| is_version(b, p)));
    // The page meant when none is named.
    let pages = answers.iter().filter(|a| is_html_name(&a.block));
    let latest = pages.clone().next().map(|a| a.message.as_str());
    let mut meant: Vec<String> = pages
        .take_while(|a| Some(a.message.as_str()) == latest)
        .filter_map(|a| page(&a.path))
        .collect();
    let wrote = meant.len();
    match root.cover_html(entry) {
        Some(cover) => meant.extend(page(&cover)),
        // Something the preview cannot show (a link out of the folder) may
        // still be there.
        None => meant.extend(page("index.html")),
    }
    let mut replaced = commented.clone();
    if let Some(first) = meant.first()
        && commented.is_empty()
        && attached.is_empty()
        && !named.new
        && html
            .iter()
            .chain(asked.iter().chain(&before).filter(|p| is_html_name(p)))
            .all(|p| p == first)
        // The page is named, or no other file is that the turn may be about
        // instead; a text or a drawing attached is there to look at.
        && (!html.is_empty() || (others.is_empty() && !beside.iter().any(|p| is_css(p))))
    {
        replaced.push(first.clone());
    }
    let given: Vec<String> = [
        &commented, &attached, &html, &others, &asked, &before, &beside,
    ]
    .into_iter()
    .flatten()
    .cloned()
    .collect();
    let work = meant.first().cloned();
    let (written, cover) = meant.split_at(wrote);
    let project = cover.first().cloned();
    let page_named = !commented.is_empty() || !html.is_empty();
    let now = [&commented, &attached, &html, &others, &beside, &texts];
    let now: Vec<String> = now.into_iter().flatten().cloned().collect();
    let earlier = [&asked, &before, &texts_before].into_iter().flatten();
    let earlier: Vec<String> = earlier.chain(&work).cloned().collect();
    let tiers = [given, written.to_vec(), cover.to_vec()];
    let rest = answers.iter().filter_map(|a| file(&a.path));
    let others_after: Vec<String> = if !writes {
        [named.texts, before, texts_before, meant].concat()
    } else if texts.is_empty() && texts_before.is_empty() {
        [before, meant, beside].concat()
    } else {
        // What the answer may replace: one left out would have the whole
        // answer refused. The latest answer's other pages only when the
        // message says no page.
        let last = answers.first().map(|a| a.message.as_str());
        let of_last = answers.iter().filter(|a| {
            let from = Some(a.message.as_str());
            from == last || from == latest
        });
        let styles = of_last.filter_map(|a| file(&a.path));
        let styles: Vec<String> = styles.filter(|p| !is_html_name(p)).collect();
        let (first, after) = if page_named {
            (Vec::new(), meant)
        } else {
            (meant, Vec::new())
        };
        [before, beside, styles, first, texts, texts_before, after].concat()
    };
    let (first, kept) = if writes {
        (attached, Vec::new())
    } else {
        let kept = [&commented[..], &attachments_now].concat();
        (attachments_now, kept)
    };
    let mut files: Vec<String> = Vec::new();
    for rel in commented
        .into_iter()
        .chain(first)
        .chain(html)
        .chain(others)
        .chain(asked)
        .chain(work.clone())
        .chain(project)
        .chain(others_after)
        .chain(rest)
    {
        if !files.contains(&rel) {
            files.push(rel);
        }
    }
    // Five icons named for the page leave it a place; the files attached to a
    // question keep theirs (images among them take none).
    let kept = files.iter().take_while(|f| kept.contains(f)).count();
    let place = kept.max(MAX_PAGES - 1);
    if let Some(at) = files.iter().position(|f| Some(f) == work.as_ref())
        && at > place
        && !is_html_name(&files[place])
    {
        let work = files.remove(at);
        files.insert(place, work);
    }
    let (owners, shared) = names(&files, &tiers);
    About {
        files,
        replaced,
        new: named.new,
        owners,
        shared,
        given: now,
        earlier,
        lost,
    }
}

/// What the user's messages said and attached since an answer last wrote a
/// file, the latest first. After an Ask turn, or an answer that was refused,
/// the user does not name the page again ("save it").
fn given_before(prior: &[Message]) -> (String, Vec<&str>) {
    let mut text = String::new();
    let mut attached = Vec::new();
    for m in prior.iter().rev() {
        match m.role {
            MessageRole::Assistant if m.events.iter().any(|e| e["type"] == "tool_use") => break,
            MessageRole::User => {
                attached.extend(m.attachments.iter().map(String::as_str));
                let said = m.prepared_message.as_ref().unwrap_or(&m.content);
                if text.len() + said.len() <= MAX_EARLIER_TEXT {
                    text.push_str(said);
                    text.push('\n');
                }
            }
            _ => {}
        }
    }
    (text, attached)
}

/// The blocks of the latest answer that was [`only_said`], if no answer wrote
/// a file since: what "save it" is about.
fn last_said(prior: &[Message]) -> Vec<Block> {
    let mut since = prior
        .iter()
        .rev()
        .take_while(|m| !m.events.iter().any(|e| e["type"] == "tool_use"));
    let last = since.find(|m| m.role == MessageRole::Assistant && only_said(m));
    last.map(|m| blocks(&m.content).whole).unwrap_or_default()
}

/// Whether the block `b` of an Ask turn is called as `path`: by it, or by an
/// identifier a request gives it ([`identifier`]).
fn is_version(b: &Block, path: &str) -> bool {
    let called = stem(&b.file_name);
    block_extension(&b.file_name) == block_extension(path)
        && (name_key(b.label().trim()) == name_key(path)
            || called == identifier_for(stem(path))
            || called == identifier_for(stem(file_name(path))))
}

fn is_css(path: &str) -> bool {
    block_extension(path) == Some("css")
}

/// Which page each name ([`name_of`]) means when a block is called just so:
/// the page at the top, else the only one the latest answer wrote or the
/// preview shows (`tiers`, in that order), or the only one there is. When
/// that leaves several, the name is shared. So is that of a page in a folder the user
/// gave (the first tier), even one alone: who gives `en/about.html` may also
/// ask for a new About page, and the two blocks must not be called alike.
/// A file no block can make (`about.json`) has no such name.
fn names(files: &[String], tiers: &[Vec<String>]) -> (HashMap<String, String>, Vec<SharedName>) {
    let mut called: Vec<(String, Vec<&String>)> = Vec::new();
    for path in files.iter().filter(|p| block_extension(p).is_some()) {
        let name = name_of(path);
        match called.iter_mut().find(|(of, _)| *of == name) {
            Some((_, of)) => of.push(path),
            None => called.push((name, vec![path])),
        }
    }
    let mut owners = HashMap::new();
    let mut shared = Vec::new();
    for (name, of) in called {
        let at_top = || of.iter().filter(|p| !p.contains('/'));
        let top = at_top()
            .find(|p| name_key(stem(p)) == name_key(&own_identifier(p)))
            .or_else(|| at_top().next());
        let within = |tier: &Vec<String>| -> Vec<&String> {
            of.iter().copied().filter(|p| tier.contains(p)).collect()
        };
        let mut tiers = tiers.iter().map(within);
        let given = tiers.next().filter(|given| !given.is_empty());
        let alone = given.is_none();
        let meant = given
            .or_else(|| tiers.find(|in_tier| !in_tier.is_empty()))
            .unwrap_or_else(|| of.clone());
        match (top, &meant[..]) {
            (Some(owner), _) | (None, [owner]) if top.is_some() || alone => {
                owners.insert(name, (*owner).clone());
            }
            _ => shared.push(SharedName {
                name: file_name(meant[0]).to_owned(),
                identifier: own_identifier(meant[0]),
                paths: meant.into_iter().cloned().collect(),
            }),
        }
    }
    (owners, shared)
}

/// The files a message names.
#[derive(Debug, Default, PartialEq, Eq)]
struct Named {
    /// Those of the project a block can replace, in the message's order.
    pages: Vec<String>,
    /// The others, in that order.
    texts: Vec<String>,
    /// It names a file that is not there (one to make).
    new: bool,
}

/// The files `message` names, of those the project shows: by path
/// (`site/About Us.html`), or by the end of the path (`About Us.html`) when
/// no file is at just that place; then every file it fits is named
/// (`en/about.html` and `vi/about.html` for `about.html`). Names are
/// compared as the disk does ([`name_key`]), the longest first. A file with
/// no extension (`LICENSE`) is named only as `@LICENSE` or in backticks:
/// else it is a word.
fn named(root: &Path, message: &str) -> Named {
    let mut text = name_key(message);
    let dots = text.match_indices('.');
    let extensions: HashSet<String> = dots
        .map(|(at, _)| ascii_word(&text[at + 1..]).to_owned())
        .filter(|ext| !ext.is_empty())
        .collect();
    let marked = text.contains(['@', '`']);
    if extensions.is_empty() && !marked {
        return Named::default();
    }
    let mut files = project_files(root, MAX_FILES);
    // Most names are left out here, before each is looked for in the text.
    files.retain(|f| extension_word(f).map_or(marked, |ext| extensions.contains(&ext)));
    let mut keys: Vec<(String, Vec<&String>)> =
        files.iter().map(|f| (name_key(f), vec![f])).collect();
    let whole: HashSet<String> = keys.iter().map(|(key, _)| key.clone()).collect();
    let mut ends: HashMap<String, Vec<&String>> = HashMap::new();
    for f in &files {
        for (at, _) in f.match_indices('/') {
            let key = name_key(&f[at + 1..]);
            if !whole.contains(&key) {
                ends.entry(key).or_default().push(f);
            }
        }
    }
    for (key, mut of) in ends {
        of.sort_by_key(|f| (f.matches('/').count(), *f));
        keys.push((key, of));
    }
    // Two names of one key (Linux): the one spelled as in the message.
    keys.sort_by_cached_key(|(key, of)| {
        let spelled = of.iter().any(|f| message.contains(*f));
        (
            Reverse(key.len()),
            !spelled,
            of.first().map(|f| (*f).clone()),
        )
    });
    let mut found: Vec<(usize, usize, &String)> = Vec::new();
    for (key, of) in keys {
        let bare = extension_word(&key).is_none();
        while let Some(at) = find_name(&text, &key, bare) {
            text.replace_range(at..at + key.len(), &" ".repeat(key.len()));
            found.extend(of.iter().enumerate().map(|(n, f)| (at, n, *f)));
        }
    }
    found.sort();
    let mut out = Named::default();
    for (_, _, f) in found {
        let of = if block_extension(f).is_some() {
            &mut out.pages
        } else {
            &mut out.texts
        };
        if !of.contains(f) {
            of.push(f.clone());
        }
    }
    let split = |c: char| {
        c.is_whitespace()
            || "`'\"()[]<>{},;:!?@*“”‘’«»。、，；：！？「」『』（）《》【】".contains(c)
    };
    let page = out.pages.iter().any(|p| is_html_name(p));
    out.new = text.split(split).any(|word| {
        let word = to_extension(word.trim_end_matches('.').trim_start_matches("./"));
        // A text not there, beside a page that is, is no page to make.
        (is_html_name(word) || (!page && block_extension(word).is_some()))
            && validate_project_path(word).is_ok()
    });
    out
}

/// The ASCII letters and digits `text` starts with.
fn ascii_word(text: &str) -> &str {
    let end = text.find(|c: char| !c.is_ascii_alphanumeric());
    &text[..end.unwrap_or(text.len())]
}

/// The start of the extension of `path`, as [`name_key`] spells it; `None`
/// when it has none.
fn extension_word(path: &str) -> Option<String> {
    let (_, ext) = file_name(path).rsplit_once('.')?;
    let word = ascii_word(ext).to_ascii_lowercase();
    (!word.is_empty()).then_some(word)
}

/// `word` without what a script with no spaces writes right after the
/// extension of a file name (`contact.htmlを`, `contact.html页面`).
fn to_extension(word: &str) -> &str {
    let mut ends = word.match_indices('.').map(|(dot, _)| {
        let ext = &word[dot + 1..];
        let len = ext.find(|c: char| !c.is_ascii_alphanumeric());
        dot + 1 + len.unwrap_or(ext.len())
    });
    let end = ends.find(|end| {
        block_extension(&word[..*end]).is_some() && !word[*end..].starts_with(is_word_letter)
    });
    &word[..end.unwrap_or(word.len())]
}

/// A letter of a script written with spaces between its words, or what joins
/// the parts of a name.
fn is_word_letter(c: char) -> bool {
    "-_./".contains(c)
        || (c.is_alphanumeric() && (c < '\u{500}' || ('\u{1e00}'..'\u{2000}').contains(&c)))
}

/// Where `text` holds `key` as a whole name, not as the end or the start of
/// a longer one (`about.html` in `site/about.html`, `x.html.bak`); a `bare`
/// one only right after `@` or a backtick.
fn find_name(text: &str, key: &str, bare: bool) -> Option<usize> {
    text.match_indices(key).map(|(at, _)| at).find(|at| {
        let before = &text[..*at];
        let before = before.strip_suffix("./").unwrap_or(before);
        let after = &text[at + key.len()..];
        let after = after.strip_prefix('.').unwrap_or(after);
        !before.ends_with(is_word_letter)
            && (!bare || before.ends_with(['@', '`']))
            && !after.starts_with(|c| is_word_letter(c) && !"./".contains(c))
    })
}

/// The identifier made of just the name of `path`'s file; the name itself
/// when it holds nothing an identifier can (`关于`).
fn own_identifier(path: &str) -> String {
    let own = stem(file_name(path));
    if has_identifier(path) {
        identifier_for(own)
    } else {
        own.to_owned()
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn stem(path: &str) -> &str {
    path.rsplit_once('.').map_or(path, |(stem, _)| stem)
}

/// The identifier the answer gives for `path`: that of the `earlier` block
/// that wrote it, which the model may give again, else the page's own name;
/// unless a block called so would be another file of the project. A page
/// that does not own its name ([`names`]) never gets just that name.
fn identifier(
    root: &Path,
    path: &str,
    earlier: Option<&str>,
    sent: &[SentPage],
    owner: bool,
) -> String {
    let ext = block_extension(path).unwrap_or("html");
    let free = |id: &str| {
        let block = format!("{id}.{ext}");
        let there = as_on_disk(root, &block);
        !sent.iter().any(|p| p.block_name() == block)
            && (there == path || std::fs::symlink_metadata(root.join(there)).is_err())
    };
    let own = identifier_for(stem(file_name(path)));
    let whole = identifier_for(stem(path));
    let numbered = (2..100).map(|n| format!("page-{n}"));
    earlier
        .map(|block| stem(block).to_owned())
        .into_iter()
        .chain([own.clone(), whole])
        .chain(numbered)
        .find(|id| free(id) && (owner || *id != own))
        .unwrap_or(own)
}

#[cfg(test)]
mod tests {
    use super::*;
    use od_contracts::artifact::replace_blocks;

    fn root(files: &[(&str, &str)]) -> (tempfile::TempDir, ProjectRoot) {
        let tmp = tempfile::tempdir().unwrap();
        for (rel, text) in files {
            let path = tmp.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let root = ProjectRoot {
            dir: tmp.path().to_path_buf(),
            imported: false,
        };
        (tmp, root)
    }

    fn asks(message: &str) -> ChatRequest {
        ChatRequest {
            message: message.into(),
            ..ChatRequest::default()
        }
    }

    fn sent(root: &ProjectRoot, entry: Option<&str>, message: &str) -> Vec<(String, String)> {
        for_turn(root, entry, &asks(message), &[], &[], true)
            .pages
            .sent
            .into_iter()
            .map(|p| (p.path, p.identifier))
            .collect()
    }

    fn pair(path: &str, id: &str) -> (String, String) {
        (path.into(), id.into())
    }

    #[test]
    fn the_page_named_goes_first_and_the_projects_page_after_it() {
        let (_tmp, root) = root(&[
            ("index.html", "home"),
            ("about.html", "about"),
            ("My Page.html", "mine"),
            ("site/index.html", "site"),
        ]);
        assert_eq!(sent(&root, None, "darker"), [pair("index.html", "index")]);
        assert_eq!(
            sent(&root, None, "make About.html darker."),
            [pair("about.html", "about"), pair("index.html", "index")]
        );
        assert_eq!(
            sent(&root, None, "fix `site/index.html` and My Page.html"),
            [
                pair("site/index.html", "site-index"),
                pair("My Page.html", "my-page"),
                pair("index.html", "index"),
            ]
        );
        assert_eq!(
            sent(&root, Some("about.html"), "darker"),
            [pair("about.html", "about")]
        );
        assert!(sent(&root, Some("../x.html"), "../../etc/x.html")[0].0 == "index.html");
    }

    /// Each page keeps its place whatever it is called: the identifier the
    /// request gives leads back to that file, and to no other.
    #[test]
    fn every_page_name_has_an_identifier_of_its_own() {
        let ids = |files: &[&str], message: &str| {
            let files: Vec<(&str, &str)> = files.iter().map(|f| (*f, "x")).collect();
            let (_tmp, root) = root(&files);
            sent(&root, None, message)
        };
        assert_eq!(
            ids(&["landing.html"], "x"),
            [pair("landing.html", "landing")]
        );
        assert_eq!(ids(&["Index.html"], "x"), [pair("Index.html", "index")]);
        assert_eq!(
            ids(&["About Us.html"], "x"),
            [pair("About Us.html", "about-us")]
        );
        assert_eq!(ids(&["関于.html"], "x"), [pair("関于.html", "artifact")]);
        assert_eq!(
            ids(&["a/x.html", "b/x.html"], "a/x.html b/x.html"),
            [pair("a/x.html", "a-x"), pair("b/x.html", "b-x")]
        );
        assert_eq!(
            ids(&["a b.html", "a-b.html"], "a b.html a-b.html"),
            [pair("a b.html", "page-2"), pair("a-b.html", "a-b")]
        );
    }

    /// The files earlier answers wrote are sent as they are now: the latest
    /// answer's page before the project's own, each by the identifier its
    /// block had, whatever the file is called.
    #[test]
    fn the_files_of_earlier_answers_are_sent_too() {
        let (_tmp, root) = root(&[
            ("index.html", "home"),
            ("About Us.html", "about"),
            ("site/team.html", "team"),
            ("theme.css", "a{}"),
            ("index.css", "b{}"),
        ]);
        let wrote = |message: &str, block: &str, path: &str| Answer {
            message: message.into(),
            block: block.into(),
            label: stem(block).into(),
            path: path.into(),
        };
        let answers = [
            wrote("m2", "about-us.html", "About Us.html"),
            wrote("m2", "theme.css", "theme.css"),
            wrote("m1", "the-team.html", "site/team.html"),
            wrote("m1", "index.css", "index.css"),
            wrote("m1", "gone.css", "gone.css"),
            wrote("m0", "index.html", "old/index.html"),
        ];
        let got = for_turn(&root, None, &asks("darker"), &[], &answers, true);
        let sent: Vec<_> = got
            .pages
            .sent
            .iter()
            .map(|p| (&*p.path, p.block_name()))
            .collect();
        assert_eq!(
            sent,
            [
                ("About Us.html", "about-us.html".into()),
                ("index.html", "index.html".into()),
                ("theme.css", "theme.css".into()),
                ("site/team.html", "the-team.html".into()),
                ("index.css", "index.css".into()),
            ]
        );
        assert_eq!(
            got.of_block(&answers, "m1", "the-team.html", "the-team"),
            Some("site/team.html")
        );
        assert_eq!(got.of_block(&answers, "m1", "gone.css", "gone"), None);
        // A block of that name, but of another file.
        assert_eq!(got.of_block(&answers, "m0", "index.html", "index"), None);
        assert_eq!(
            got.of_block(&answers, "cut", "about-us.html", "about-us"),
            Some("About Us.html")
        );
    }

    #[test]
    fn a_new_project_sends_nothing_and_is_not_refused() {
        let (_tmp, root) = root(&[("notes.txt", "x")]);
        let got = for_turn(&root, None, &asks("a hero in index.html"), &[], &[], true);
        assert!(got.pages.sent.is_empty() && got.pages.refused.is_none());
    }

    /// Each way a page named in the message can differ from its file: in a
    /// folder, with a space, in another case, in another Unicode form.
    #[test]
    fn a_page_is_named_as_the_disk_compares_names() {
        let nfd = "Gio\u{31b}\u{301}i thie\u{323}\u{302}u.html";
        let (_tmp, root) = root(&[
            ("index.html", "x"),
            ("My Page.html", "x"),
            ("site/My Page.html", "x"),
            ("site/Team.html", "x"),
            ("a/x.html", "x"),
            ("b/x.html", "x"),
            (nfd, "x"),
        ]);
        let pages = |message: &str| {
            let named = named(&root.dir, message);
            (named.pages, named.new)
        };
        let is = |names: &[&str], new: bool| {
            let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
            (names, new)
        };
        assert_eq!(
            pages("make site/My Page.html darker"),
            is(&["site/My Page.html"], false)
        );
        assert_eq!(
            pages("make my page.html darker"),
            is(&["My Page.html"], false)
        );
        assert_eq!(
            pages("s\u{1eed}a Gi\u{1edb}i thi\u{1ec7}u.html."),
            is(&[nfd], false)
        );
        assert_eq!(pages("把team.html改成黑色"), is(&["site/Team.html"], false));
        assert_eq!(
            pages("`./index.html`, @a/x.html"),
            is(&["index.html", "a/x.html"], false)
        );
        assert_eq!(pages(&format!("make {nfd} darker")), is(&[nfd], false));
        // Two pages have the name: both; none has it.
        assert_eq!(pages("x.html"), is(&["a/x.html", "b/x.html"], false));
        assert_eq!(
            pages("old-index.html index.html.bak other/index.html"),
            is(&[], true)
        );
        assert_eq!(
            pages("index.html like ../x/y.html"),
            is(&["index.html"], false)
        );
        assert_eq!(pages("darker"), is(&[], false));
    }

    /// A page that cannot be sent stops the turn when the turn would replace
    /// it, not when the message is about another page.
    #[test]
    fn only_a_page_to_replace_stops_the_turn() {
        let big = "x".repeat(usize::try_from(od_runtime::pages::MAX_PAGE_BYTES).unwrap() + 1);
        let turn = |index: &str, req: &ChatRequest, writes: bool| {
            let (_tmp, root) = root(&[("index.html", index), ("ref.html", &big)]);
            let got = for_turn(&root, None, req, &[], &[], writes);
            let unsent = got.pages.unsent.iter().map(|u| u.refusal.path.clone());
            let unsent: Vec<String> = unsent.collect();
            assert_eq!(unsent, got.not_shown);
            (got.pages.refused.map(|r| r.path), unsent)
        };
        let stops = |page: &str| (Some(page.to_owned()), Vec::<String>::new());
        let goes_without = |pages: &[&str]| {
            let pages: Vec<String> = pages.iter().map(|p| (*p).to_owned()).collect();
            (None, pages)
        };
        assert_eq!(turn(&big, &asks("darker"), true), stops("index.html"));
        assert_eq!(
            turn(&big, &asks("index.html darker"), true),
            stops("index.html")
        );
        assert_eq!(
            turn(&big, &asks("what is this?"), false),
            goes_without(&["index.html"])
        );
        let new = asks("create a new page contact.html, leave index.html alone");
        assert_eq!(turn(&big, &new, true), goes_without(&["index.html"]));
        let ideas = asks("restyle the page, take ideas from ref.html");
        assert_eq!(turn("small", &ideas, true), goes_without(&["ref.html"]));
        let mut like = asks("make index.html look like the attached page");
        like.attachments = vec!["ref.html".into()];
        assert_eq!(turn("small", &like, true), goes_without(&["ref.html"]));
        let mut commented = asks("see the comment");
        commented.comment_attachments = vec![od_contracts::CommentAttachment {
            file_path: "ref.html".into(),
            ..od_contracts::CommentAttachment::default()
        }];
        assert_eq!(turn("small", &commented, true), stops("ref.html"));
        // About a page that can be sent, beside a large project page.
        let (_tmp, root) = root(&[("index.html", &big), ("ref.html", "small")]);
        for req in [&like, &commented] {
            let mut req = req.clone();
            req.message = "darker".into();
            let got = for_turn(&root, None, &req, &[], &[], true).pages;
            assert_eq!((got.refused, got.unsent.len()), (None, 1));
            assert_eq!(got.sent[0].path, "ref.html");
        }
        // Nothing can be sent.
        std::fs::write(root.dir.join("ref.html"), &big).unwrap();
        let got = for_turn(&root, None, &like, &[], &[], true).pages;
        assert_eq!(got.refused.unwrap().path, "ref.html");
    }

    /// What a turn sends, and what it says it could not, each with why.
    fn split(root: &ProjectRoot, req: &ChatRequest) -> (Vec<String>, Vec<(String, &'static str)>) {
        let got = for_turn(root, None, req, &[], &[], true);
        assert_eq!(got.pages.refused, None);
        let unsent: Vec<_> = got.pages.unsent.iter().map(|u| &u.refusal).collect();
        assert!(unsent.iter().map(|r| &r.path).eq(&got.not_shown));
        (
            got.pages.sent.iter().map(|p| p.path.clone()).collect(),
            unsent.iter().map(|r| (r.path.clone(), r.code)).collect(),
        )
    }

    /// The limits of one request: a page past either is named with a cause
    /// of its own, and asked for alone it is sent.
    #[test]
    fn a_request_holds_five_pages_and_300_kb() {
        let (_tmp, small) = root(&[
            ("index.html", "x"),
            ("p1.html", "x"),
            ("p2.html", "x"),
            ("p3.html", "x"),
            ("p4.html", "x"),
            ("p5.html", "x"),
        ]);
        let all = asks("fix p1.html p2.html p3.html p4.html p5.html index.html");
        let (sent, unsent) = split(&small, &all);
        assert_eq!(
            sent,
            ["p1.html", "p2.html", "p3.html", "p4.html", "p5.html"]
        );
        assert_eq!(unsent, [("index.html".into(), PAGES_TOO_LARGE_CODE)]);
        // Commented pages too, though they are read past the last place.
        let mut comments = asks("see the comments");
        let on = |n: usize| od_contracts::CommentAttachment {
            file_path: format!("p{n}.html"),
            ..od_contracts::CommentAttachment::default()
        };
        comments.comment_attachments = (1..6).map(on).collect();
        let index = od_contracts::CommentAttachment {
            file_path: "index.html".into(),
            ..on(0)
        };
        comments.comment_attachments.push(index);
        assert_eq!(split(&small, &comments).0.len(), 5);

        let page = "x".repeat(160_000);
        let (_tmp, large) = root(&[("index.html", &page), ("about.html", &page)]);
        let (sent, unsent) = split(&large, &asks("the footer of index.html and about.html"));
        assert_eq!(sent, ["index.html"]);
        assert_eq!(unsent, [("about.html".into(), PAGES_TOO_LARGE_CODE)]);
        let (sent, _) = split(&large, &asks("the footer of about.html"));
        assert_eq!(sent, ["about.html"]);
    }

    /// Only the files the project shows are looked for: not those of
    /// `node_modules` or a hidden folder, and no more than the limit, those
    /// nearest the top first.
    #[test]
    fn a_name_is_looked_for_in_the_project_only_and_within_the_limit() {
        let (_tmp, root) = root(&[
            ("a/about.html", "x"),
            ("node_modules/pkg/about.html", "x"),
            (".drafts/about.html", "x"),
            ("a/b/deep.html", "x"),
        ]);
        assert_eq!(named(&root.dir, "about.html").pages, ["a/about.html"]);
        assert_eq!(
            project_files(&root.dir, MAX_FILES),
            ["a/about.html", "a/b/deep.html"]
        );
        // The top holds three entries, `a` two.
        assert_eq!(project_files(&root.dir, 5), ["a/about.html"]);
    }

    /// A name several folders have: each page goes with its path and an
    /// identifier of its own; past the limits, the paths are said. A file
    /// at just the path named is the one meant.
    #[test]
    fn every_page_of_a_name_is_sent_or_named() {
        let (_tmp, two) = root(&[
            ("index.html", "home"),
            ("vi/about.html", "vi"),
            ("en/about.html", "en"),
        ]);
        assert_eq!(
            sent(&two, None, "make about.html darker"),
            [
                pair("en/about.html", "en-about"),
                pair("vi/about.html", "vi-about"),
                pair("index.html", "index"),
            ]
        );
        assert_eq!(
            sent(&two, None, "make vi/about.html darker")[0].0,
            "vi/about.html"
        );
        for top in ["about.html", "z.html", "en/z.html"] {
            std::fs::write(two.dir.join(top), "top").unwrap();
        }
        for top in ["about.html", "z.html"] {
            assert_eq!(named(&two.dir, top).pages, [top]);
        }
        assert_eq!(named(&two.dir, "Z.html").pages, ["z.html"]);

        let langs = ["de", "en", "fr", "ja", "ko", "th", "vi"];
        let files: Vec<String> = langs.iter().map(|l| format!("{l}/about.html")).collect();
        let files: Vec<(&str, &str)> = files.iter().map(|f| (&**f, "x")).collect();
        let (_tmp, many) = root(&files);
        let (sent, unsent) = split(&many, &asks("make about.html darker"));
        assert_eq!(sent.len(), 5);
        assert_eq!(
            unsent,
            [
                ("th/about.html".into(), PAGES_TOO_LARGE_CODE),
                ("vi/about.html".into(), PAGES_TOO_LARGE_CODE),
            ]
        );
        // By the end of its path.
        let (_tmp, deep) = root(&[("site/vi/about.html", "x"), ("site/en/about.html", "x")]);
        let one = named(&deep.dir, "make vi/about.html darker");
        assert_eq!(
            (one.pages, one.new),
            (vec!["site/vi/about.html".into()], false)
        );
    }

    /// A stylesheet, a drawing or a text goes as a page does, but one there
    /// to look at takes no room from the page, nor stops a new one.
    #[test]
    fn files_that_are_no_page_are_sent_too() {
        let (_tmp, small) = root(&[
            ("index.html", "home"),
            ("css/My Style.css", "a{}"),
            ("logo.svg", "<svg/>"),
            ("README.md", "# x"),
            ("notes.txt", "x"),
        ]);
        let (sent, _) = split(
            &small,
            &asks("use my style.css, logo.svg, readme.md and notes.txt"),
        );
        assert_eq!(
            sent,
            ["css/My Style.css", "logo.svg", "README.md", "index.html"]
        );
        let mut attached = asks("change the colour");
        attached.attachments = vec!["css/My Style.css".into(), "notes.txt".into()];
        assert_eq!(
            split(&small, &attached).0,
            ["index.html", "css/My Style.css"]
        );
        assert!(named(&small.dir, "make theme.css").new);
        // The name of a new page, in scripts that write words right after it.
        for ask in [
            "contact.html",
            "add contact.html.",
            "contact.htmlを追加して",
            "contact.html을 추가해 줘",
            "新建contact.html页面",
            "添加 contact.html。",
            "请添加「contact.html」",
            "新建contact.html页面v1.2",
        ] {
            assert!(named(&small.dir, ask).new, "{ask}");
        }
        for ask in [
            "contact.html.bak",
            "contact.html-old",
            "contact.htmls",
            "index.htmlを",
        ] {
            assert!(!named(&small.dir, ask).new, "{ask}");
        }

        let page = "x".repeat(160_000);
        let (_tmp, large) = root(&[("index.html", &page), ("logo.svg", &page)]);
        let mut logo = asks("put my logo in the header");
        logo.attachments = vec!["logo.svg".into()];
        let (sent, unsent) = split(&large, &logo);
        assert_eq!(sent, ["index.html"]);
        assert_eq!(unsent, [("logo.svg".into(), PAGES_TOO_LARGE_CODE)]);
        // As the message of that cause says to.
        assert_eq!(split(&large, &asks("redraw logo.svg")).0, ["logo.svg"]);

        let big = "x".repeat(200_001);
        let (_tmp, no_page) = root(&[("spec.md", &big)]);
        let mut spec = asks("make the page of this spec");
        spec.attachments = vec!["spec.md".into()];
        let (sent, unsent) = split(&no_page, &spec);
        assert!(sent.is_empty() && unsent.len() == 1);
        // A stylesheet to change beside a page too large to send.
        let (_tmp, styled) = root(&[("index.html", &big), ("style.css", "a{}")]);
        let mut style = asks("make the links red");
        style.attachments = vec!["style.css".into()];
        for req in [style, asks("make the links of style.css red")] {
            assert_eq!(split(&styled, &req).0, ["style.css"]);
        }
    }

    /// A page too large to send now is still known by the block that wrote
    /// it.
    #[test]
    fn an_unsent_page_keeps_what_its_block_was_called() {
        let big = "x".repeat(200_001);
        let (_tmp, root) = root(&[("index.html", "x"), ("site/Team A.html", &big)]);
        let answers = [Answer {
            message: "m1".into(),
            block: "the-team.html".into(),
            label: "The Team".into(),
            path: "site/Team A.html".into(),
        }];
        let got = for_turn(&root, None, &asks("darker index.html"), &[], &answers, true);
        assert_eq!(got.pages.unsent[0].earlier, ["The Team"]);
    }

    /// Files named for the page never push it out of the request, and named
    /// itself it goes first.
    #[test]
    fn files_named_for_the_page_leave_it_a_place() {
        let icons = ["a.svg", "b.svg", "c.svg", "d.svg", "e.svg"];
        let mut files: Vec<(&str, &str)> = icons.map(|i| (i, "<svg/>")).to_vec();
        files.push(("index.html", "home"));
        let (_tmp, small) = root(&files);
        let (sent, unsent) = split(
            &small,
            &asks("add a.svg b.svg c.svg d.svg e.svg to the page"),
        );
        assert_eq!(sent, ["a.svg", "b.svg", "c.svg", "d.svg", "index.html"]);
        assert_eq!(unsent, [("e.svg".into(), PAGES_TOO_LARGE_CODE)]);

        let page = "x".repeat(160_000);
        let (_tmp, large) = root(&[("index.html", &page), ("logo.svg", &page)]);
        let header = "put logo.svg in the header";
        assert_eq!(split(&large, &asks(header)).0, ["logo.svg"]);
        // As the message of that cause says to.
        let named = asks(&format!("{header} of index.html"));
        assert_eq!(split(&large, &named).0, ["index.html"]);
    }

    /// The provider is not paid for a turn that is about a page too large to
    /// send, whatever else it names or attaches to look at.
    #[test]
    fn a_large_page_stops_its_turn_beside_other_files() {
        let big = "x".repeat(200_001);
        let (_tmp, root) = root(&[
            ("index.html", &big),
            ("logo.svg", "<svg/>"),
            ("brief.md", "# x"),
            ("style.css", "a{}"),
        ]);
        let refused = |message: &str, attached: &[&str]| {
            let mut req = asks(message);
            req.attachments = attached.iter().map(|a| (*a).to_owned()).collect();
            let got = for_turn(&root, None, &req, &[], &[], true).pages;
            got.refused.map(|r| r.path)
        };
        let stopped = Some("index.html".to_owned());
        assert_eq!(refused("put logo.svg in index.html", &[]), stopped);
        assert_eq!(refused("index.html as gone.md says", &[]), stopped);
        assert_eq!(refused("make it darker", &["brief.md"]), stopped);
        assert_eq!(refused("darker index.html", &["style.css"]), stopped);
        assert_eq!(refused("fix the typos in brief.md", &[]), None);
        assert_eq!(refused("make the links red", &["style.css"]), None);
        assert_eq!(refused("make theme.css", &[]), None);
    }

    /// Two names in scripts an identifier cannot hold, or that give the same
    /// one, are two names; one name in two folders is shared as any other.
    #[test]
    fn names_are_told_apart_in_every_script() {
        let list = |of: &[&str]| -> Vec<String> { of.iter().map(|p| (*p).to_owned()).collect() };
        for two in [["a/关于.html", "b/联系.html"], ["a/Thơ.html", "b/Thư.html"]] {
            let (owners, shared) = names(&list(&two), &[]);
            assert_eq!((owners.len(), shared.len()), (2, 0), "{two:?}");
        }
        for (two, taken) in [
            (["a/关于.html", "b/关于.html"], "关于"),
            (["a/Thơ.html", "b/thơ.html"], "th"),
        ] {
            let (_, shared) = names(&list(&two), &[]);
            assert_eq!(
                (&*shared[0].identifier, &shared[0].paths),
                (taken, &list(&two))
            );
        }
        let (_tmp, root) = root(&[("en/关于.html", "x"), ("vi/关于.html", "x")]);
        assert_eq!(
            sent(&root, None, "改 关于.html"),
            [pair("en/关于.html", "en"), pair("vi/关于.html", "vi")]
        );
    }

    /// Whose name it is: the page at the top, the one just written, the one
    /// shown; two of one kind share it, and one the user gives has it taken.
    #[test]
    fn a_name_alone_means_one_page_or_is_shared() {
        let (en, vi, top) = ("en/about.html", "vi/about.html", "about.html");
        let list = |of: &[&str]| -> Vec<String> { of.iter().map(|p| (*p).to_owned()).collect() };
        let owner = |files: &[&str], tiers: &[&[&str]]| {
            let tiers: Vec<_> = tiers.iter().map(|t| list(t)).collect();
            let (owners, shared) = names(&list(files), &tiers);
            assert_eq!(owners.len() + shared.len(), 1);
            match shared.first() {
                Some(s) => Err(s.paths.clone()),
                None => Ok(owners["about.html"].clone()),
            }
        };
        assert_eq!(owner(&[en, top], &[&[en]]), Ok(top.into()));
        assert_eq!(owner(&[vi, en], &[&[en], &[vi]]), Err(list(&[en])));
        assert_eq!(owner(&[vi, en], &[&[], &[en], &[vi]]), Ok(en.into()));
        assert_eq!(owner(&[vi, en], &[&[], &[en, vi]]), Err(list(&[vi, en])));
        assert_eq!(owner(&[vi, en], &[&[], &[], &[en]]), Ok(en.into()));
        assert_eq!(owner(&[vi, en], &[&[], &[], &[]]), Err(list(&[vi, en])));
        assert_eq!(owner(&[vi], &[&[], &[], &[]]), Ok(vi.into()));
    }

    /// Only an answer of an API-key turn that ended well and wrote nothing
    /// is kept whole in the next request.
    #[test]
    fn an_answer_that_wrote_no_file_is_told_from_the_others() {
        let said = |agent: &str, status: &str, events: serde_json::Value| -> Message {
            let page = "<artifact identifier=\"a\" type=\"text/html\"><p>x</p></artifact>";
            serde_json::from_value(serde_json::json!({
                "id": "m", "conversationId": "c", "role": "assistant", "content": page,
                "agentId": agent, "runStatus": status, "events": events, "position": 1,
                "createdAt": 1,
            }))
            .unwrap()
        };
        let none = serde_json::json!([]);
        let wrote = serde_json::json!([{"type": "tool_use", "id": "artifact-1"}]);
        assert!(only_said(&said("byok", "succeeded", none.clone())));
        assert!(!only_said(&said("claude", "succeeded", none.clone())));
        assert!(!only_said(&said("byok", "failed", none)));
        assert!(!only_said(&said("byok", "succeeded", wrote)));
    }

    /// Past the last place, a page too large even alone is still said to be:
    /// asking for it alone would not help.
    #[test]
    fn a_page_past_the_last_place_keeps_its_cause() {
        let big = "x".repeat(200_001);
        let (_tmp, root) = root(&[
            ("1.html", "x"),
            ("2.html", "x"),
            ("3.html", "x"),
            ("4.html", "x"),
            ("5.html", "x"),
            ("6.html", &big),
        ]);
        let (_, unsent) = split(&root, &asks("1.html 2.html 3.html 4.html 5.html 6.html"));
        assert_eq!(
            unsent,
            [("6.html".into(), od_contracts::PAGE_TOO_LARGE_CODE)]
        );
    }

    /// Just the name of a page in a folder is taken once the user gives the
    /// page, unless a file at the top has it, sent or not. One sent only
    /// because the preview shows it goes by its name, which stays its own.
    #[test]
    fn the_name_of_a_page_given_in_a_folder_is_taken() {
        let (_tmp, root) = root(&[("index.html", "x"), ("en/about.html", "x")]);
        let turn = |entry: Option<&str>, message: &str| {
            let got = for_turn(&root, entry, &asks(message), &[], &[], true);
            let taken = got.taken().into_iter();
            let taken: Vec<_> = taken.map(|t| (t.identifier.to_owned(), t.pages)).collect();
            (got.pages.sent[0].identifier.clone(), taken)
        };
        let taken = vec![("about".to_owned(), "en/about.html".to_owned())];
        for ask in ["make en/about.html darker", "make about.html darker"] {
            assert_eq!(turn(None, ask), ("en-about".into(), taken.clone()));
        }
        assert_eq!(
            turn(Some("en/about.html"), "darker"),
            ("about".into(), vec![])
        );
        assert_eq!(turn(None, "make index.html darker").1, vec![]);
        std::fs::write(root.dir.join("about.html"), "x").unwrap();
        assert_eq!(
            turn(None, "make en/about.html darker"),
            ("en-about".into(), vec![])
        );
    }

    fn user(content: &str, attachments: &[&str]) -> Message {
        serde_json::from_value(serde_json::json!({
            "id": "u", "conversationId": "c", "role": "user", "content": content,
            "events": [], "attachments": attachments, "position": 1, "createdAt": 1,
        }))
        .unwrap()
    }

    /// What the user named or attached since an answer last wrote a file is
    /// sent again, the latest first and after what this message names; its
    /// name stays taken. It is what the turn may be about: a project page
    /// too large does not stop it.
    #[test]
    fn a_page_given_since_the_last_write_is_sent_again() {
        let big = "x".repeat(200_001);
        let (_tmp, root) = root(&[
            ("index.html", &big),
            ("old.html", "x"),
            ("en/about.html", "x"),
            ("team.html", "x"),
            ("now.html", "x"),
        ]);
        let block = "<artifact identifier=\"a\" type=\"text/html\">x</artifact>";
        let mut chat = vec![
            user("fix old.html", &[]),
            message("m1", block, &["a.html"]),
            user("how would en/about.html look?", &[]),
            message("m2", block, &[]),
            user("and this one?", &["team.html"]),
            message("m3", "Nice.", &[]),
        ];
        let turn = |chat: &[Message], ask: &str| {
            let got = for_turn(&root, None, &asks(ask), chat, &[], true);
            let taken = got
                .taken()
                .iter()
                .map(|t| t.identifier.to_owned())
                .collect();
            let sent = got.pages.sent.into_iter().map(|p| p.path);
            (sent.collect(), taken, got.pages.refused.is_some())
        };
        let is = |sent: &[&str], taken: &[&str], refused: bool| {
            let own = |of: &[&str]| -> Vec<String> { of.iter().map(|p| (*p).to_owned()).collect() };
            (own(sent), own(taken), refused)
        };
        assert_eq!(
            turn(&chat, "save it"),
            is(&["team.html", "en/about.html"], &["about"], false)
        );
        assert_eq!(
            turn(&chat, "like now.html").0,
            ["now.html", "team.html", "en/about.html"]
        );
        chat.push(message("m4", block, &["b.html"]));
        assert_eq!(turn(&chat, "darker"), is(&[], &[], true));
        // A long one is passed over, not one before it.
        let long = "x ".repeat(MAX_EARLIER_TEXT) + "team.html";
        let chat = [user("en/about.html", &[]), user(&long, &[])];
        assert_eq!(turn(&chat, "save it").0, ["en/about.html"]);
    }

    /// A file that holds the tag of a block goes to a turn that only reads
    /// it, and stops one that would replace it.
    #[test]
    fn a_page_with_an_artifact_tag_is_only_read() {
        let (_tmp, root) = root(&[("index.html", "<p></artifact></p>")]);
        let turn = |writes| for_turn(&root, None, &asks("darker"), &[], &[], writes).pages;
        assert_eq!(turn(false).sent.len(), 1);
        assert_eq!(turn(true).refused.unwrap().code, PAGE_HOLDS_TAG_CODE);
    }

    /// Two pages said in one script are not one by the file name they give.
    #[test]
    fn pages_said_are_told_apart_in_every_script() {
        let said_as = |m: &str, id: &str| {
            let page = format!("<artifact identifier=\"{id}\" type=\"text/html\">{id}</artifact>");
            message(m, &page, &[])
        };
        let prior = [said_as("m1", "关于"), said_as("m2", "联系")];
        let got = said(&prior, &[], 0, |_| true, |_, _| false);
        let names: Vec<_> = got.pages.iter().map(|p| &*p.name).collect();
        assert_eq!(names, ["联系.html", "关于.html"]);
    }

    fn message(id: &str, content: &str, wrote: &[&str]) -> Message {
        let events: Vec<_> = wrote
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let id = format!("artifact-{}", i + 1);
                let input = serde_json::json!({"file_path": format!("/p/{path}")});
                serde_json::json!({"type": "tool_use", "id": id, "input": input})
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": id, "conversationId": "c", "role": "assistant", "content": content,
            "agentId": "byok", "runStatus": "succeeded", "events": events, "position": 1,
            "createdAt": 1,
        }))
        .unwrap()
    }

    /// `m` as the transcript shows it.
    fn as_told(said: &Said, m: &Message) -> String {
        replace_blocks(&m.content, |name, _| said.note(&m.id, name)).into_owned()
    }

    /// The names of the pages said and sent whole, and what the transcript
    /// says in place of the last answer's block.
    fn told(prior: &[Message], shown: usize) -> (Vec<String>, String) {
        let got = said(
            prior,
            &answers(Path::new("/p"), prior),
            shown,
            |_| true,
            |_, _| false,
        );
        let last = prior.iter().rfind(|m| only_said(m)).unwrap();
        let names = got.pages.iter().map(|p| p.name.clone()).collect();
        (names, as_told(&got, last))
    }

    /// A page only said is sent whole until an answer writes it: under its
    /// name, or its text under another, wherever the file is.
    #[test]
    fn a_page_only_said_is_sent_until_it_is_saved() {
        let page = |id: &str, text: &str| {
            format!("Hi.\n<artifact identifier=\"{id}\" type=\"text/html\">{text}</artifact>")
        };
        let offer = message("m1", &page("offer", "<p>one</p>"), &[]);
        let after = |content: &str, path: &str| {
            let (names, told) = told(&[offer.clone(), message("m2", content, &[path])], 0);
            assert!(!told.contains("<p>"), "{told}");
            (names.len(), told)
        };
        let (sent, told_of) = after(&page("index", "<p>other</p>"), "index.html");
        assert_eq!(sent, 1);
        assert!(told_of.contains("its whole text is under \"Pages you showed earlier\""));
        for (content, path) in [
            (page("offer", "<p>changed</p>"), "offer.html"),
            (page("en-offer", "<p>changed</p>"), "offer.html"),
            (page("offer", "<p>changed</p>"), "site/offer.html"),
            (page("promo", " <p>one</p>\n"), "site/promo.html"),
        ] {
            let (sent, told_of) = after(&content, path);
            assert_eq!(sent, 0, "{path}");
            assert_eq!(
                told_of,
                format!("Hi.\n[offer.html was here. A later answer wrote {path}.]")
            );
        }
        // Written before it was said again: not that one.
        let first = message("m0", &page("offer", "<p>zero</p>"), &["offer.html"]);
        assert_eq!(told(&[first, offer.clone()], 0).0, ["offer.html"]);
        // The latest of a name.
        let prior = [
            offer.clone(),
            message("m3", &page("offer", "<p>2</p>"), &[]),
        ];
        let got = said(&prior, &[], 0, |_| true, |_, _| false);
        assert_eq!(got.pages.len(), 1);
        assert_eq!(got.pages[0].text, "<p>2</p>");
        let old = as_told(&got, &prior[0]);
        assert!(old.contains("[An earlier version of offer.html was here."));
        assert_eq!(got.note("m9", "offer.html"), None);
    }

    /// A block shown in Ask is a version of the page it is called as, not of
    /// another type of file of that name.
    #[test]
    fn a_block_shown_in_ask_is_a_version_of_its_own_page() {
        let of = |id: &str, kind: &str, path: &str| {
            let text = format!("<artifact identifier=\"{id}\" type=\"{kind}\">x</artifact>");
            is_version(&blocks(&text).whole[0], path)
        };
        for id in ["en-about", "about", "en/about.html"] {
            assert!(of(id, "html", "en/about.html"), "{id}");
            assert!(!of(id, "css", "en/about.html"), "{id}");
        }
        assert!(!of("team", "html", "en/about.html"));
        assert!(of("关于.html", "html", "关于.html"));
    }

    /// A page an Undo removed is sent whole again, the latest of its name; one
    /// shown in Ask also when its file is there as it was before the turn. A
    /// file gone in another way (deleted, renamed) was saved: neither is sent.
    #[test]
    fn a_page_whose_file_was_taken_back_is_not_saved() {
        let page = |text: &str| {
            format!("Hi.\n<artifact identifier=\"offer\" type=\"text/html\">{text}</artifact>")
        };
        let prior = [
            message("m1", &page("asked"), &[]),
            message("m2", &page("saved"), &["offer.html"]),
        ];
        let written = answers(Path::new("/p"), &prior);
        let sent = |there: bool, undone: bool| {
            let got = said(&prior, &written, 0, |_| there, |_, _| undone);
            let texts: Vec<_> = got.pages.iter().map(|p| p.text.clone()).collect();
            (texts, got.note("m2", "offer.html").is_some())
        };
        assert_eq!(sent(true, false), (vec![], false));
        assert_eq!(sent(true, true), (vec!["asked".into()], false));
        assert_eq!(sent(false, true), (vec!["saved".into()], true));
        assert_eq!(sent(false, false), (vec![], false));
    }

    /// They share the limits of the project's files, the latest first. One
    /// left out is never half there, and is said to be.
    #[test]
    fn pages_only_said_keep_to_the_limits() {
        let said_with = |id: &str, bytes: usize| {
            let text = "x".repeat(bytes);
            let page =
                format!("<artifact identifier=\"{id}\" type=\"text/html\">{text}</artifact>");
            message(id, &page, &[])
        };
        let sent = |prior: &[Message], shown: usize| {
            let got = said(prior, &[], shown, |_| true, |_, _| false);
            for m in prior {
                assert!(!as_told(&got, m).contains("xx"));
            }
            got.pages.into_iter().map(|p| p.name).collect::<Vec<_>>()
        };
        let two = [said_with("a", 100_000), said_with("b", 150_000)];
        assert_eq!(sent(&two, 50_000), ["b.html", "a.html"]);
        assert_eq!(sent(&two, 50_001), ["b.html"]);
        assert_eq!(sent(&two, 150_001), ["a.html"]);
        assert!(sent(&two, MAX_BYTES).is_empty());
        let note = told(&two, MAX_BYTES).1;
        assert!(note.contains("too long to send again"), "{note}");
        let limit = usize::try_from(MAX_PAGE_BYTES).unwrap();
        assert_eq!(sent(&[said_with("a", limit)], 0), ["a.html"]);
        assert!(sent(&[said_with("a", limit + 1)], 0).is_empty());
        let many: Vec<Message> = (0..7).map(|n| said_with(&format!("p{n}"), 9)).collect();
        assert_eq!(sent(&many, 0).len(), MAX_PAGES);
    }

    /// What a turn sends: pages, texts, and what the user is told.
    fn all(root: &ProjectRoot, req: &ChatRequest, answers: &[Answer]) -> [Vec<String>; 3] {
        let got = for_turn(root, None, req, &[], answers, true);
        assert_eq!(got.pages.refused, None);
        let pages = got.pages.sent.into_iter().map(|p| p.path);
        let texts = got.texts.into_iter().map(|(path, _)| path);
        let left = got.pages.left_out.into_iter();
        [
            pages.collect(),
            texts.collect(),
            left.map(|f| format!("{} {:?}", f.path, f.reason)).collect(),
        ]
    }

    /// The files a turn may replace come first, within the limits all files
    /// share: many texts never push one out, nor do pages nobody spoke of
    /// push out a text.
    #[test]
    fn a_text_never_takes_the_place_of_a_page_to_replace() {
        let texts = ["1.txt", "2.txt", "3.txt", "4.txt", "5.txt"];
        let mut files: Vec<(&str, &str)> = texts.map(|t| (t, "x")).to_vec();
        files.extend([("index.html", "x"), ("about.html", "x"), ("a.css", "a{}")]);
        let (_tmp, small) = root(&files);
        let mut req = asks("make about.html as these say");
        req.attachments = texts.iter().map(|t| (*t).to_owned()).collect();
        req.attachments.push("a.css".into());
        let [pages, sent, left] = all(&small, &req, &[]);
        assert_eq!(pages, ["about.html", "index.html", "a.css"]);
        assert_eq!(sent, ["1.txt", "2.txt"]);
        assert_eq!(left, ["3.txt NoRoom", "4.txt NoRoom", "5.txt NoRoom"]);

        // So do the files the latest answer wrote, its stylesheet with them:
        // an answer that changes one not sent would be refused whole.
        let wrote = |names: &[&str]| -> Vec<Answer> {
            let answer = |name: &&str| Answer {
                message: "m1".into(),
                block: (*name).into(),
                label: stem(name).into(),
                path: (*name).into(),
            };
            names.iter().map(answer).collect()
        };
        let mut req = asks("change the colours as these say");
        req.attachments = texts[..4].iter().map(|t| (*t).to_owned()).collect();
        let [pages, sent, left] = all(&small, &req, &wrote(&["index.html", "a.css"]));
        assert_eq!(pages, ["index.html", "a.css"]);
        assert_eq!((sent.len(), left), (3, vec!["4.txt NoRoom".to_owned()]));

        // It wrote five pages: a text goes once the message names the page.
        let names = ["index.html", "b.html", "c.html", "d.html", "e.html"];
        let mut files: Vec<(&str, &str)> = names.map(|f| (f, "x")).to_vec();
        files.push(("notes.txt", "x"));
        let (_tmp, site) = root(&files);
        let [pages, _, left] = all(&site, &asks("put notes.txt on the page"), &wrote(&names));
        assert_eq!(
            (pages.len(), left),
            (5, vec!["notes.txt NoRoom".to_owned()])
        );
        let named = asks("put notes.txt on b.html");
        let [pages, sent, _] = all(&site, &named, &wrote(&names));
        assert_eq!((&*pages[0], pages.len(), sent.len()), ("b.html", 4, 1));

        // An image past the last place is no text: fewer files would not help.
        std::fs::write(small.dir.join("logo.png"), "\0").unwrap();
        req.attachments = texts.iter().map(|t| (*t).to_owned()).collect();
        req.attachments.push("logo.png".into());
        let left = &all(&small, &req, &[])[2];
        assert_eq!(left.last().unwrap(), "logo.png NotText");

        // By bytes too, and the advice of the notice works.
        let page = "x".repeat(160_000);
        let (_tmp, large) = root(&[("index.html", &page), ("a.txt", &page), ("b.txt", "x")]);
        let [pages, sent, left] = all(&large, &asks("use a.txt and b.txt"), &[]);
        assert_eq!(pages, ["index.html"]);
        assert_eq!(
            (sent, left),
            (vec!["b.txt".to_owned()], vec!["a.txt NoRoom".to_owned()])
        );
    }

    /// Ask and Plan replace no page, so none keeps a place from a file
    /// attached to the message, by number or by bytes; Design does.
    #[test]
    fn a_file_attached_in_ask_goes_before_the_pages() {
        let wrote = |names: &[&str]| -> Vec<Answer> {
            let answer = |name: &&str| Answer {
                message: "m1".into(),
                block: (*name).into(),
                label: stem(name).into(),
                path: (*name).into(),
            };
            names.iter().map(answer).collect()
        };
        let turn = |root: &ProjectRoot, req: &ChatRequest, prior: &[Message], names, writes| {
            let got = for_turn(root, None, req, prior, &wrote(names), writes);
            assert_eq!(got.pages.refused, None);
            let pages = got.pages.sent.iter().map(|p| p.path.clone());
            let texts = got.texts.iter().map(|(path, _)| path.clone());
            let left = got.pages.left_out.iter();
            (
                pages.collect::<Vec<_>>(),
                texts.collect::<Vec<_>>(),
                left.map(|f| format!("{} {:?}", f.path, f.reason))
                    .collect::<Vec<_>>(),
            )
        };
        let attach = |message: &str, files: &[&str]| {
            let mut req = asks(message);
            req.attachments = files.iter().map(|f| (*f).to_owned()).collect();
            req
        };
        let mixed = ["index.html", "b.html", "c.html", "a.css", "b.css"];
        let html = ["index.html", "b.html", "c.html", "d.html", "e.html"];
        let texts = ["1.txt", "2.txt", "3.txt", "4.txt", "5.txt"];
        let mut files: Vec<(&str, &str)> = [&mixed[..], &html[3..], &texts[..]]
            .concat()
            .into_iter()
            .map(|f| (f, "x"))
            .collect();
        files.extend([("notes.txt", "x"), ("brief.md", "x")]);
        let scripts: Vec<String> = (0..7).map(|n| format!("d{n}/main.js")).collect();
        files.extend(scripts.iter().map(|f| (&**f, "x")));
        let (_tmp, small) = root(&files);

        let ask = "what does the attached text say?";
        for names in [&mixed[..], &html[..]] {
            let notes = attach(ask, &["notes.txt"]);
            let (pages, sent, left) = turn(&small, &notes, &[], names, false);
            assert_eq!((&*pages[0], pages.len()), ("index.html", 4));
            assert_eq!((sent, left), (vec!["notes.txt".to_owned()], vec![]));
            let (pages, _, left) = turn(&small, &notes, &[], names, true);
            assert_eq!((pages.len(), &*left[0]), (5, "notes.txt NoRoom"));
            // A Markdown file is one of them, though a block can make it.
            let brief = attach(ask, &["brief.md"]);
            let (pages, _, left) = turn(&small, &brief, &[], names, false);
            assert!(pages.contains(&"brief.md".to_owned()), "{pages:?}");
            assert!(left.is_empty(), "{left:?}");
        }

        // As many as a request holds.
        let (pages, sent, left) = turn(&small, &attach(ask, &texts), &[], &html, false);
        assert_eq!((pages.len(), sent.len()), (0, 5));
        assert_eq!(left, ["index.html NoRoom"]);
        let five = ["a.css", "b.css", "brief.md", "1.txt", "2.txt"];
        let (pages, sent, _) = turn(&small, &attach(ask, &five), &[], &html, false);
        assert_eq!((pages.len(), sent.len()), (3, 2));

        // A text named goes too, after the page it may be about: a name can
        // fit many files.
        let (pages, sent, _) = turn(&small, &asks("see notes.txt"), &[], &html, false);
        assert_eq!((&*pages[0], sent), ("index.html", vec!["notes.txt".into()]));
        let (pages, sent, _) = turn(&small, &asks("why main.js?"), &[], &html, false);
        assert_eq!((pages, sent.len()), (vec!["index.html".to_owned()], 4));

        // Images attached leave the page its place beside icons named.
        let icons = ["a.svg", "b.svg", "c.svg", "d.svg", "e.svg"];
        let images = ["1.png", "2.png", "3.png", "4.png", "5.png"];
        let mut files: Vec<(&str, &str)> = icons.map(|f| (f, "<svg/>")).to_vec();
        files.extend(images.map(|f| (f, "\0")));
        files.push(("index.html", "x"));
        let (_tmp, drawn) = root(&files);
        let why = "why are a.svg b.svg c.svg d.svg e.svg not on the page?";
        for images in [&[][..], &images[..1], &images[..]] {
            let (pages, _, _) = turn(&drawn, &attach(why, images), &[], &[], false);
            assert!(pages.contains(&"index.html".to_owned()), "{pages:?}");
            assert_eq!(pages.len(), 5);
        }

        // The next question is about it still.
        let prior = [user(ask, &["notes.txt"])];
        let (_, sent, _) = turn(&small, &asks("and then?"), &prior, &html, false);
        assert_eq!(sent, ["notes.txt"]);

        let page = "x".repeat(160_000);
        let (_tmp, large) = root(&[("index.html", &page), ("a.txt", &page)]);
        let req = attach(ask, &["a.txt"]);
        let (pages, sent, left) = turn(&large, &req, &[], &[], false);
        assert_eq!((pages.len(), &*sent[0]), (0, "a.txt"));
        assert_eq!(left, ["index.html NoRoom"]);
        assert_eq!(turn(&large, &req, &[], &[], true).0, ["index.html"]);
    }

    /// Images take no place, and a name thousands of files have is told of
    /// in a few lines.
    #[test]
    fn a_file_left_out_takes_no_place() {
        let names: Vec<String> = (0..30).map(|n| format!("d{n}/logo.png")).collect();
        let mut files: Vec<(&str, &str)> = names.iter().map(|n| (&**n, "\0")).collect();
        files.push(("z/notes.txt", "x"));
        let (_tmp, root) = root(&files);
        let mut req = asks("logo.png");
        req.message = "logo.png z/notes.txt".into();
        let got = for_turn(&root, None, &req, &[], &[], true);
        assert_eq!(got.texts.len(), 1);
        assert_eq!(
            (got.pages.left_out.len(), got.pages.left_out_more),
            (20, 10)
        );
        assert_eq!(got.not_shown.len(), 30);
        assert!(
            got.pages
                .left_out
                .iter()
                .all(|f| f.reason == NotSentReason::NotText)
        );
    }

    /// Any page the user gave or means that does not go is told of too.
    #[test]
    fn a_page_that_does_not_go_is_told_of() {
        let big = "x".repeat(200_001);
        let tag = "<p></artifact></p>";
        let (_tmp, root) = root(&[("index.html", "x"), ("big.html", &big), ("tag.html", tag)]);
        let [_, _, left] = all(&root, &asks("index.html like big.html and tag.html"), &[]);
        assert_eq!(left, ["big.html TooLarge", "tag.html HoldsTag"]);
        std::fs::write(root.dir.join("index.html"), &big).unwrap();
        let got = for_turn(&root, None, &asks("what is it?"), &[], &[], false);
        assert_eq!(got.pages.left_out[0].path, "index.html");
        // Told once, while nothing changed.
        let mut earlier = user("what is it?", &[]);
        earlier.events = vec![serde_json::to_value(got.pages.notice().unwrap()).unwrap()];
        let got = for_turn(&root, None, &asks("and now?"), &[earlier], &[], false);
        assert_eq!(got.pages.left_out, []);
        // The run that is refused says why itself.
        let mut darker = asks("darker");
        darker.attachments = vec!["gone.txt".into()];
        let got = for_turn(&root, None, &darker, &[], &[], true).pages;
        assert_eq!((got.left_out.len(), got.refused.is_some()), (1, true));
        assert_eq!(got.notice(), None);
    }

    /// Names in the message, of files no block can make: whole, in any folder,
    /// in scripts with no spaces; a word is no file name.
    #[test]
    fn a_text_is_named_as_a_page_is() {
        let (_tmp, root) = root(&[
            ("src/App.js", "x"),
            ("content", "x"),
            ("LICENSE", "x"),
            ("D\u{1eef} li\u{1ec7}u.csv", "x"),
            ("next.json", "x"),
        ]);
        let texts = |message: &str| named(&root.dir, message).texts;
        for (ask, want) in [
            ("change app.js, please", "src/App.js"),
            ("@src/App.js", "src/App.js"),
            ("把app.js改成黑色", "src/App.js"),
            (
                "d\u{f9}ng d\u{1eef} li\u{1ec7}u.csv.",
                "D\u{1eef} li\u{1ec7}u.csv",
            ),
            ("show `LICENSE`", "LICENSE"),
            ("@content", "content"),
            ("change the content of `next.json`", "next.json"),
        ] {
            assert_eq!(texts(ask), [want], "{ask}");
        }
        for ask in [
            "change the content.",
            "myapp.js",
            "app.jsx",
            "next.js",
            "LICENSE",
            "v1.2",
        ] {
            assert_eq!(texts(ask), [""; 0], "{ask}");
        }
        assert!(!named(&root.dir, "make data.json").new, "no page to make");
    }

    /// The app shows no hidden file of a folder the user opened, so none is
    /// sent; one of a project it made is, when attached.
    #[test]
    fn a_hidden_file_of_an_opened_folder_is_never_sent() {
        let (_tmp, mut root) = root(&[(".env", "KEY=1"), ("index.html", "x")]);
        let mut req = asks("use it");
        req.attachments = vec![".env".into()];
        assert_eq!(all(&root, &req, &[])[1], [".env"]);
        root.imported = true;
        let [_, sent, left] = all(&root, &req, &[]);
        assert_eq!((sent.len(), left), (0, vec![".env Unreadable".to_owned()]));
    }
}
