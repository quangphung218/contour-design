//! The pages an API-key turn sends (#659). Its model has no file tools and
//! answers with a whole page, so the request holds the page as it is on
//! the disk now: one opened with the folder, made by another agent, or
//! changed by hand since the last turn.

use od_content::prompt::{SaidPage, ShownPage, TakenName};
use od_contracts::artifact::{
    block_extension, blocks, identifier_for, may_name_a_file, replace_blocks,
};
use od_contracts::{ChatRequest, Message, MessageRole, PAGES_TOO_LARGE_CODE, RunStatus, name_key};
use od_runtime::pages::{
    MAX_PAGE_BYTES, PageRead, PageRefusal, Pages, SentPage, SharedName, UnsentPage, read_page,
};
use od_store::files::ProjectRoot;
use od_store::paths::{as_on_disk, is_html_name, is_ignored_dir_name, validate_project_path};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

/// Pages in one request; the rest are named as not shown.
const MAX_PAGES: usize = 5;
/// Their bytes together, past the first one.
const MAX_BYTES: usize = 300_000;
/// Files and folders looked at for the pages a message names.
const MAX_LISTED: usize = 20_000;

/// What one turn's request says of the project's pages.
#[derive(Debug, Default)]
pub(super) struct TurnPages {
    /// For the engine: what was sent, and whether the turn can start.
    pub pages: Pages,
    /// Pages the request is about that it does not show.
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

    /// The identifiers the answer must not give: which page they mean could
    /// not be told ([`Pages::shared`]).
    pub fn taken(&self) -> Vec<TakenName<'_>> {
        let shared = self.pages.shared.iter();
        shared
            .map(|s| TakenName {
                identifier: stem(&s.block_name),
                pages: s.listed(),
            })
            .collect()
    }

    /// Notes a page that cannot be sent, and why.
    fn unsent(&mut self, refusal: PageRefusal, answers: &[Answer]) {
        self.not_shown.push(refusal.path.clone());
        self.pages.unsent.push(UnsentPage {
            block_names: block_names(&refusal.path, earlier_block(answers, &refusal.path)),
            refusal,
        });
    }

    /// A page that could go, but not beside those already sent.
    fn no_room(&mut self, path: String, answers: &[Answer]) {
        let refusal = PageRefusal {
            code: PAGES_TOO_LARGE_CODE,
            path,
            paths: Vec::new(),
        };
        self.unsent(refusal, answers);
    }

    /// The sent page the block `name` of message `from` was a version of:
    /// the file it was written to, else (an answer that wrote none) the
    /// page a block of that name would replace now.
    pub fn of_block(&self, answers: &[Answer], from: &str, name: &str) -> Option<&str> {
        let wrote = answers
            .iter()
            .find(|a| a.message == from && a.block == name);
        let mut sent = self.pages.sent.iter();
        let page = match wrote {
            Some(a) => sent.find(|p| p.path == a.path),
            None => sent.find(|p| p.path == name || p.block_name == name),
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

/// The pages the chat showed and no file holds, for the next request.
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
    /// `m` as the transcript shows it, when its answer was only said.
    pub fn told(&self, m: &Message) -> Option<String> {
        let mut any = false;
        let text = replace_blocks(&m.content, |name| {
            let note = self.notes.get(&(m.id.clone(), name.to_owned()));
            any |= note.is_some();
            note.cloned()
        });
        any.then(|| text.into_owned())
    }
}

/// The blocks of the answers in `prior` that were [`only_said`]: the latest
/// of each name, until a later answer writes a file of that name or with
/// that text. The latest one always goes, up to [`MAX_PAGE_BYTES`]; more of
/// them only beside the `shown` bytes of the project's files, within the
/// limits of those.
pub(super) fn said(prior: &[Message], answers: &[Answer], shown: usize) -> Said {
    let mut out = Said::default();
    // What later answers wrote: the block's name, its text, the file.
    let mut wrote: Vec<(String, &str, &str)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut bytes = shown;
    for m in prior.iter().rev() {
        if m.role != MessageRole::Assistant {
            continue;
        }
        let kept = only_said(m);
        for b in blocks(&m.content).whole {
            let text = m.content[b.content].trim();
            let name = b.file_name;
            if !kept {
                let answer = answers
                    .iter()
                    .find(|a| a.message == m.id && a.block == name);
                wrote.extend(answer.map(|a| (name, text, a.path.as_str())));
                continue;
            }
            let written = wrote
                .iter()
                .find(|(block, new, path)| *block == name || *new == text || *path == name);
            let note = if let Some((.., path)) = written {
                format!("[{name} was here. A later answer wrote {path}.]")
            } else if !seen.insert(name.clone()) {
                format!("[An earlier version of {name} was here. Contour did not save it.]")
            } else if text.len() as u64 <= MAX_PAGE_BYTES
                && (out.pages.is_empty()
                    || (out.pages.len() < MAX_PAGES && bytes + text.len() <= MAX_BYTES))
            {
                bytes += text.len();
                out.pages.push(SaidPage {
                    name: name.clone(),
                    text: text.to_owned(),
                });
                format!(
                    "[{name} was here. Contour saved no file of it; its whole text is under \
                     \"Pages you showed earlier\".]"
                )
            } else {
                format!(
                    "[{name} was here, too long to send again. Contour saved no file of it and you \
                     do not have its text: do not save it from memory. Tell the user to ask for the \
                     page again in Design mode.]"
                )
            };
            out.notes.insert((m.id.clone(), name), note);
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
/// A turn that does not write (Ask, Plan) goes on in every case.
pub(super) fn for_turn(
    root: &ProjectRoot,
    entry: Option<&str>,
    req: &ChatRequest,
    answers: &[Answer],
    writes: bool,
) -> TurnPages {
    let mut out = TurnPages::default();
    out.pages.read_only = !writes;
    let mut bytes = 0;
    let about = candidates(root, entry, req, answers);
    for path in about.files {
        let replaced = about.replaced.contains(&path);
        if out.pages.sent.len() == MAX_PAGES && !replaced && can_go_alone(&root.dir, &path) {
            // Not read: a name can fit thousands of files.
            out.no_room(path, answers);
            continue;
        }
        let read = read_page(&root.dir, &path);
        let refusal = PageRefusal::of(&path, &read);
        if writes && refusal.is_some() && replaced {
            out.pages.refused = refusal;
            return out;
        }
        match read {
            PageRead::Missing => {}
            PageRead::Text(text)
                if out.pages.sent.is_empty()
                    || (out.pages.sent.len() < MAX_PAGES && bytes + text.len() <= MAX_BYTES) =>
            {
                bytes += text.len();
                let owner =
                    own_block(&path).is_none_or(|own| about.owners.get(&own) == Some(&path));
                let earlier = earlier_block(answers, &path);
                let (identifier, block_name) =
                    identifier(&root.dir, &path, earlier, &out.pages.sent, owner);
                out.pages.sent.push(SentPage {
                    path,
                    identifier,
                    block_name,
                    text,
                });
            }
            PageRead::Text(_) => out.no_room(path, answers),
            PageRead::TooLarge | PageRead::Unreadable => {
                if let Some(refusal) = refusal {
                    out.unsent(refusal, answers);
                }
            }
        }
    }
    // When none of its pages went, the cause of the first is said instead.
    out.pages.shared = about.shared;
    let sent = &out.pages.sent;
    // A file at the top called so is the one a block of that name means.
    let top = |s: &SharedName| {
        let top = as_on_disk(&root.dir, &s.block_name);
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

/// The files a turn is about.
#[derive(Debug, Default)]
struct About {
    /// In the order they are sent.
    files: Vec<String>,
    /// Those of them the turn cannot go on without ([`for_turn`]).
    replaced: Vec<String>,
    /// The message names a file to make.
    new: bool,
    /// The one page each block name means when it is just a page's name.
    owners: HashMap<String, String>,
    /// The names that mean several, or a page the user gave or a new one.
    shared: Vec<SharedName>,
}

/// The files to send, first those the turn is about: the comments' pages,
/// the attached pages, the files the message names (pages before a drawing
/// or a stylesheet), the pages the latest answer wrote, the project's page,
/// the other attached files (a large logo must not take the page's room),
/// the other files of earlier answers.
fn candidates(
    root: &ProjectRoot,
    entry: Option<&str>,
    req: &ChatRequest,
    answers: &[Answer],
) -> About {
    let there = |raw: &str| {
        let rel = as_on_disk(&root.dir, &validate_project_path(raw).ok()?);
        std::fs::symlink_metadata(root.dir.join(&rel)).ok()?;
        Some(rel)
    };
    let page = |raw: &str| there(raw).filter(|rel| is_html_name(rel));
    let file = |raw: &str| there(raw).filter(|rel| block_extension(rel).is_some());
    let comments = req.comment_attachments.iter();
    let commented: Vec<String> = comments.filter_map(|c| file(&c.file_path)).collect();
    let attached = req.attachments.iter().filter_map(|a| file(a));
    let (attached, beside): (Vec<String>, Vec<String>) = attached.partition(|a| is_html_name(a));
    let named = named(&root.dir, &req.message);
    let (html, others): (Vec<String>, Vec<String>) =
        named.pages.into_iter().partition(|p| is_html_name(p));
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
        && html.iter().all(|p| p == first)
        // The page is named, or no other file is that the turn may be about
        // instead; a text or a drawing attached is there to look at.
        && (!html.is_empty() || (others.is_empty() && !beside.iter().any(|p| is_css(p))))
    {
        replaced.push(first.clone());
    }
    let given: Vec<String> = [&commented, &attached, &html, &others, &beside]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let work = meant.first().cloned();
    let (latest, cover) = meant.split_at(wrote);
    let tiers = [given, latest.to_vec(), cover.to_vec()];
    let rest = answers.iter().filter_map(|a| file(&a.path));
    let mut files: Vec<String> = Vec::new();
    for rel in commented
        .into_iter()
        .chain(attached)
        .chain(html)
        .chain(others)
        .chain(meant)
        .chain(beside)
        .chain(rest)
    {
        if !files.contains(&rel) {
            files.push(rel);
        }
    }
    // Five icons named for the page leave it a place.
    if let Some(at) = files.iter().position(|f| Some(f) == work.as_ref())
        && at >= MAX_PAGES
        && !is_html_name(&files[MAX_PAGES - 1])
    {
        let work = files.remove(at);
        files.insert(MAX_PAGES - 1, work);
    }
    let (owners, shared) = names(&files, &tiers);
    About {
        files,
        replaced,
        new: named.new,
        owners,
        shared,
    }
}

fn is_css(path: &str) -> bool {
    block_extension(path) == Some("css")
}

/// Which page each name means when a block is called just so: the page at
/// the top, else the only one the latest answer wrote or the preview shows
/// (`tiers`, in that order), or the only one there is. When that leaves
/// several, the name is shared. So is that of a page in a folder the user
/// gave (the first tier), even one alone: who gives `en/about.html` may also
/// ask for a new About page, and the two blocks must not be called alike.
fn names(files: &[String], tiers: &[Vec<String>]) -> (HashMap<String, String>, Vec<SharedName>) {
    let mut called: Vec<(String, Vec<&String>)> = Vec::new();
    for path in files {
        let Some(block_name) = own_block(path) else {
            continue;
        };
        match called.iter_mut().find(|(name, _)| *name == block_name) {
            Some((_, of)) => of.push(path),
            None => called.push((block_name, vec![path])),
        }
    }
    let mut owners = HashMap::new();
    let mut shared = Vec::new();
    for (block_name, of) in called {
        let at_top = || of.iter().filter(|p| !p.contains('/'));
        let top = at_top()
            .find(|p| name_key(p) == name_key(&block_name))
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
                owners.insert(block_name, (*owner).clone());
            }
            _ => shared.push(SharedName {
                name: file_name(meant[0]).to_owned(),
                block_name,
                paths: meant.into_iter().cloned().collect(),
            }),
        }
    }
    (owners, shared)
}

/// The files a message names.
#[derive(Debug, Default, PartialEq, Eq)]
struct Named {
    /// Those of the project, in the message's order.
    pages: Vec<String>,
    /// It names a file that is not there (one to make).
    new: bool,
}

/// The files `message` names, of those a block can replace: by path
/// (`site/About Us.html`), or by the end of the path (`About Us.html`) when
/// no file is at just that place; then every file it fits is named
/// (`en/about.html` and `vi/about.html` for `about.html`). Names are
/// compared as the disk does ([`name_key`]), the longest first.
fn named(root: &Path, message: &str) -> Named {
    if !may_name_a_file(message) {
        return Named::default();
    }
    let mut text = name_key(message);
    let files = block_files(root, MAX_LISTED);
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
        while let Some(at) = find_name(&text, &key) {
            text.replace_range(at..at + key.len(), &" ".repeat(key.len()));
            found.extend(of.iter().enumerate().map(|(n, f)| (at, n, *f)));
        }
    }
    found.sort();
    let mut out = Named::default();
    for (_, _, f) in found {
        if !out.pages.contains(f) {
            out.pages.push(f.clone());
        }
    }
    let split = |c: char| c.is_whitespace() || "`'\"()[]<>{},;:!?@*“”‘’«»".contains(c);
    let page = out.pages.iter().any(|p| is_html_name(p));
    out.new = text.split(split).any(|word| {
        let word = word.trim_end_matches('.').trim_start_matches("./");
        // A text not there, beside a page that is, is no page to make.
        (is_html_name(word) || (!page && block_extension(word).is_some()))
            && validate_project_path(word).is_ok()
    });
    out
}

/// Where `text` holds `key` as a whole name, not as the end or the start of
/// a longer one (`about.html` in `site/about.html`, `x.html.bak`).
fn find_name(text: &str, key: &str) -> Option<usize> {
    // A letter of a script written with spaces between its words.
    let letter =
        |c: char| c.is_alphanumeric() && (c < '\u{500}' || ('\u{1e00}'..'\u{2000}').contains(&c));
    text.match_indices(key).map(|(at, _)| at).find(|at| {
        let before = &text[..*at];
        let before = before.strip_suffix("./").unwrap_or(before);
        let after = &text[at + key.len()..];
        let after = after.strip_prefix('.').unwrap_or(after);
        !before.ends_with(|c| letter(c) || "-_./".contains(c))
            && !after.starts_with(|c| letter(c) || "-_".contains(c))
    })
}

/// The files of the project a block can replace ([`block_extension`]), those
/// nearest its top first: hidden and ignored folders left out, no link
/// followed, `left` entries read.
fn block_files(root: &Path, mut left: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut dirs = VecDeque::from([String::new()]);
    while let Some(dir) = dirs.pop_front() {
        for e in std::fs::read_dir(root.join(&dir))
            .into_iter()
            .flatten()
            .flatten()
        {
            if left == 0 {
                return out;
            }
            left -= 1;
            let (Ok(name), Ok(kind)) = (e.file_name().into_string(), e.file_type()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let rel = if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            };
            if kind.is_dir() {
                if !is_ignored_dir_name(&name) {
                    dirs.push_back(rel);
                }
            } else if block_extension(&name).is_some() {
                out.push(rel);
            }
        }
    }
    out
}

/// The file names a block meant for `path` may get: that of the `earlier`
/// block that wrote it, the page's own, its whole path's.
fn block_names(path: &str, earlier: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = earlier.map(str::to_owned).into_iter().collect();
    if let Some(own) = own_block(path) {
        let ext = block_extension(path).unwrap_or("html");
        out.extend([own, format!("{}.{ext}", identifier_for(stem(path)))]);
    }
    out
}

/// The file name of a block called as `path`'s file is; `None` when that
/// name holds nothing an identifier can (`関于.html`): any such page, a new
/// one too, would get the same.
fn own_block(path: &str) -> Option<String> {
    let own = stem(file_name(path));
    own.contains(|c: char| c.is_ascii_alphanumeric()).then(|| {
        format!(
            "{}.{}",
            identifier_for(own),
            block_extension(path).unwrap_or("html")
        )
    })
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn stem(path: &str) -> &str {
    path.rsplit_once('.').map_or(path, |(stem, _)| stem)
}

/// The identifier the answer gives for `path`, and the file name its block
/// gets: that of the `earlier` block that wrote it, which the model may
/// give again, else the page's own name; unless a block called so would be
/// another file of the project. A page that does not own its name
/// ([`names`]) never gets just that name.
fn identifier(
    root: &Path,
    path: &str,
    earlier: Option<&str>,
    sent: &[SentPage],
    owner: bool,
) -> (String, String) {
    let ext = block_extension(path).unwrap_or("html");
    let free = |id: &str| {
        let block = format!("{id}.{ext}");
        let there = as_on_disk(root, &block);
        !sent.iter().any(|p| p.block_name == block)
            && (there == path || std::fs::symlink_metadata(root.join(there)).is_err())
    };
    let own = identifier_for(stem(file_name(path)));
    let whole = identifier_for(stem(path));
    let numbered = (2..100).map(|n| format!("page-{n}"));
    let id = earlier
        .map(|block| stem(block).to_owned())
        .into_iter()
        .chain([own.clone(), whole])
        .chain(numbered)
        .find(|id| free(id) && (owner || *id != own))
        .unwrap_or_else(|| own.clone());
    let block = format!("{id}.{ext}");
    (id, block)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for_turn(root, entry, &asks(message), &[], true)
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
        let got = for_turn(&root, None, &asks("darker"), &answers, true);
        let sent: Vec<_> = got
            .pages
            .sent
            .iter()
            .map(|p| (&*p.path, &*p.block_name))
            .collect();
        assert_eq!(
            sent,
            [
                ("About Us.html", "about-us.html"),
                ("index.html", "index.html"),
                ("theme.css", "theme.css"),
                ("site/team.html", "the-team.html"),
                ("index.css", "index.css"),
            ]
        );
        assert_eq!(
            got.of_block(&answers, "m1", "the-team.html"),
            Some("site/team.html")
        );
        assert_eq!(got.of_block(&answers, "m1", "gone.css"), None);
        // A block of that name, but of another file.
        assert_eq!(got.of_block(&answers, "m0", "index.html"), None);
        assert_eq!(
            got.of_block(&answers, "cut", "about-us.html"),
            Some("About Us.html")
        );
    }

    #[test]
    fn a_new_project_sends_nothing_and_is_not_refused() {
        let (_tmp, root) = root(&[("notes.txt", "x")]);
        let got = for_turn(&root, None, &asks("a hero in index.html"), &[], true);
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
            let got = for_turn(&root, None, req, &[], writes);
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
            let got = for_turn(&root, None, &req, &[], true).pages;
            assert_eq!((got.refused, got.unsent.len()), (None, 1));
            assert_eq!(got.sent[0].path, "ref.html");
        }
        // Nothing can be sent.
        std::fs::write(root.dir.join("ref.html"), &big).unwrap();
        let got = for_turn(&root, None, &like, &[], true).pages;
        assert_eq!(got.refused.unwrap().path, "ref.html");
    }

    /// What a turn sends, and what it says it could not, each with why.
    fn split(root: &ProjectRoot, req: &ChatRequest) -> (Vec<String>, Vec<(String, &'static str)>) {
        let got = for_turn(root, None, req, &[], true);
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
            block_files(&root.dir, MAX_LISTED),
            ["a/about.html", "a/b/deep.html"]
        );
        // The top holds three entries, `a` two.
        assert_eq!(block_files(&root.dir, 5), ["a/about.html"]);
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
    /// it, by its own name and by its path.
    #[test]
    fn an_unsent_page_has_every_name_a_block_may_give_it() {
        let big = "x".repeat(200_001);
        let (_tmp, root) = root(&[("index.html", "x"), ("site/Team A.html", &big)]);
        let answers = [Answer {
            message: "m1".into(),
            block: "the-team.html".into(),
            path: "site/Team A.html".into(),
        }];
        let got = for_turn(&root, None, &asks("darker index.html"), &answers, true);
        assert_eq!(
            got.pages.unsent[0].block_names,
            ["the-team.html", "team-a.html", "site-team-a.html"]
        );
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
            let got = for_turn(&root, None, &req, &[], true).pages;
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

    /// Two pages in scripts an identifier cannot hold are not each other.
    #[test]
    fn a_name_no_identifier_can_hold_claims_no_block() {
        assert_eq!(block_names("关于.html", None), Vec::<String>::new());
        assert_eq!(block_names("Giới thiệu.html", None)[0], "gi-i-thi-u.html");
        let (owners, shared) = names(&["a/关于.html".into(), "b/联系.html".into()], &[]);
        assert!(owners.is_empty() && shared.is_empty());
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
            let got = for_turn(&root, entry, &asks(message), &[], true);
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

    /// The names of the pages said and sent whole, and what the transcript
    /// says in place of the last answer's block.
    fn told(prior: &[Message], shown: usize) -> (Vec<String>, String) {
        let got = said(prior, &answers(Path::new("/p"), prior), shown);
        let last = prior.iter().rfind(|m| only_said(m)).unwrap();
        let names = got.pages.iter().map(|p| p.name.clone()).collect();
        (names, got.told(last).unwrap())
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
        let got = said(&prior, &[], 0);
        assert_eq!(got.pages.len(), 1);
        assert_eq!(got.pages[0].text, "<p>2</p>");
        let old = got.told(&prior[0]).unwrap();
        assert!(old.contains("[An earlier version of offer.html was here."));
        assert_eq!(got.told(&message("m9", "No block.", &[])), None);
    }

    /// The latest goes whatever the project's files take; the others share
    /// their limits. One left out is never half there.
    #[test]
    fn pages_only_said_keep_to_the_limits() {
        let said_with = |id: &str, bytes: usize| {
            let text = "x".repeat(bytes);
            let page =
                format!("<artifact identifier=\"{id}\" type=\"text/html\">{text}</artifact>");
            message(id, &page, &[])
        };
        let sent = |prior: &[Message], shown: usize| {
            let got = said(prior, &[], shown);
            for m in prior {
                assert!(!got.told(m).unwrap().contains("xx"));
            }
            got.pages.into_iter().map(|p| p.name).collect::<Vec<_>>()
        };
        let two = [said_with("a", 100_000), said_with("b", 150_000)];
        assert_eq!(sent(&two, 50_000), ["b.html", "a.html"]);
        assert_eq!(sent(&two, 50_001), ["b.html"]);
        assert_eq!(sent(&two, MAX_BYTES), ["b.html"]);
        let limit = usize::try_from(MAX_PAGE_BYTES).unwrap();
        assert_eq!(sent(&[said_with("a", limit)], 0), ["a.html"]);
        assert!(sent(&[said_with("a", limit + 1)], 0).is_empty());
        let many: Vec<Message> = (0..7).map(|n| said_with(&format!("p{n}"), 9)).collect();
        assert_eq!(sent(&many, 0).len(), MAX_PAGES);
    }
}
