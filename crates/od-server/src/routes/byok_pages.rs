//! The pages an API-key turn sends (#659). Its model has no file tools and
//! answers with a whole page, so the request holds the page as it is on
//! the disk now: one opened with the folder, made by another agent, or
//! changed by hand since the last turn.

use od_content::prompt::ShownPage;
use od_contracts::artifact::{block_extension, blocks, identifier_for};
use od_contracts::{ChatRequest, Message, MessageRole, name_key};
use od_runtime::pages::{PageRead, PageRefusal, Pages, SentPage, read_page};
use od_store::files::ProjectRoot;
use od_store::paths::{as_on_disk, is_html_name, is_ignored_dir_name, validate_project_path};
use std::cmp::Reverse;
use std::collections::{HashMap, VecDeque};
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

/// Reads the files of [`candidates`] for the request. The run is refused
/// when it `writes` and the page it is about to replace cannot be sent, so
/// nobody pays for an answer that cannot be used: a commented page, or the
/// page meant when the message is about no other; or when no page at all can
/// be sent. A page there to look at (an attached one, one named beside
/// another) only goes unsent, and the engine keeps it ([`Pages::unsent`]).
pub(super) fn for_turn(
    root: &ProjectRoot,
    entry: Option<&str>,
    req: &ChatRequest,
    answers: &[Answer],
    writes: bool,
) -> TurnPages {
    let mut out = TurnPages::default();
    let mut bytes = 0;
    let about = candidates(root, entry, req, answers);
    for path in about.files {
        let read = read_page(&root.dir, &path);
        if let Some(refusal) = PageRefusal::of(&path, &read) {
            if writes && about.replaced.contains(&path) {
                out.pages.refused = Some(refusal);
                return out;
            }
            out.pages.unsent.push(refusal);
        }
        match read {
            PageRead::Missing => {}
            PageRead::Text(text)
                if out.pages.sent.is_empty()
                    || (out.pages.sent.len() < MAX_PAGES && bytes + text.len() <= MAX_BYTES) =>
            {
                bytes += text.len();
                let earlier = answers.iter().find(|a| a.path == path);
                let (identifier, block_name) = identifier(
                    &root.dir,
                    &path,
                    earlier.map(|a| a.block.as_str()),
                    &out.pages.sent,
                );
                out.pages.sent.push(SentPage {
                    path,
                    identifier,
                    block_name,
                    text,
                });
            }
            PageRead::Text(_) | PageRead::TooLarge | PageRead::Unreadable => {
                out.not_shown.push(path);
            }
        }
    }
    if writes && !about.new && out.pages.sent.is_empty() {
        out.pages.refused = out.pages.unsent.first().cloned();
    }
    out
}

/// The files a turn is about.
#[derive(Debug, Default)]
struct About {
    /// In the order they are sent.
    files: Vec<String>,
    /// Those of them the turn cannot go on without ([`for_turn`]).
    replaced: Vec<String>,
    /// The message names a page to make.
    new: bool,
}

/// The files to send, first those the turn is about: the comments' pages,
/// the attached pages, the pages the message names, the pages the latest
/// answer wrote, the project's page, the other files of earlier answers.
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
    let comments = req.comment_attachments.iter();
    let commented: Vec<String> = comments.filter_map(|c| page(&c.file_path)).collect();
    let attached = req.attachments.iter().filter_map(|a| page(a));
    let attached: Vec<String> = attached.collect();
    let named = named(&root.dir, &req.message);
    // The page meant when none is named.
    let pages = answers.iter().filter(|a| is_html_name(&a.block));
    let latest = pages.clone().next().map(|a| a.message.as_str());
    let mut meant: Vec<String> = pages
        .take_while(|a| Some(a.message.as_str()) == latest)
        .filter_map(|a| page(&a.path))
        .collect();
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
        && named.pages.iter().all(|p| p == first)
    {
        replaced.push(first.clone());
    }
    let rest = answers.iter().filter_map(|a| there(&a.path));
    let mut files: Vec<String> = Vec::new();
    for rel in commented
        .into_iter()
        .chain(attached)
        .chain(named.pages)
        .chain(meant)
        .chain(rest.filter(|rel| block_extension(rel).is_some()))
    {
        if !files.contains(&rel) {
            files.push(rel);
        }
    }
    About {
        files,
        replaced,
        new: named.new,
    }
}

/// The pages a message names.
#[derive(Debug, Default, PartialEq, Eq)]
struct Named {
    /// Those of the project, in the message's order.
    pages: Vec<String>,
    /// It names a page that is not there (one to make).
    new: bool,
}

/// The pages `message` names: by path (`site/About Us.html`), or by the
/// file's name alone when no other page has it. Names are compared as the
/// disk does ([`name_key`]), the longest first.
fn named(root: &Path, message: &str) -> Named {
    let mut text = name_key(message);
    if !text.contains(".htm") {
        return Named::default();
    }
    let files = html_files(root);
    let mut keys: Vec<(String, &String)> = files.iter().map(|f| (name_key(f), f)).collect();
    let mut alone: HashMap<String, Vec<&String>> = HashMap::new();
    for f in &files {
        let name = f.rsplit('/').next().unwrap_or(f);
        alone.entry(name_key(name)).or_default().push(f);
    }
    for (name, of) in alone {
        if let [one] = of[..]
            && one.contains('/')
        {
            keys.push((name, one));
        }
    }
    // Two names of one key (Linux): the one spelled as in the message.
    keys.sort_by_key(|(key, f)| (Reverse(key.len()), !message.contains(*f), *f));
    let mut found: Vec<(usize, &String)> = Vec::new();
    for (key, f) in keys {
        while let Some(at) = find_name(&text, &key) {
            text.replace_range(at..at + key.len(), &" ".repeat(key.len()));
            found.push((at, f));
        }
    }
    found.sort();
    let mut out = Named::default();
    for (_, f) in found {
        if !out.pages.contains(f) {
            out.pages.push(f.clone());
        }
    }
    let split = |c: char| c.is_whitespace() || "`'\"()[]<>{},;:!?@*“”‘’«»".contains(c);
    out.new = text.split(split).any(|word| {
        let word = word.trim_end_matches('.').trim_start_matches("./");
        is_html_name(word) && validate_project_path(word).is_ok()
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

/// The HTML files of the project, those nearest its top first: hidden and
/// ignored folders left out, no link followed, [`MAX_LISTED`] entries read.
fn html_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut dirs = VecDeque::from([String::new()]);
    let mut left = MAX_LISTED;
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
            } else if is_html_name(&name) {
                out.push(rel);
            }
        }
    }
    out
}

/// The identifier the answer gives for `path`, and the file name its block
/// gets: that of the `earlier` block that wrote it, which the model may
/// give again, else the page's own name; unless a block called so would be
/// another file of the project.
fn identifier(
    root: &Path,
    path: &str,
    earlier: Option<&str>,
    sent: &[SentPage],
) -> (String, String) {
    let ext = block_extension(path).unwrap_or("html");
    let stem = |p: &str| p.rsplit_once('.').map_or(p, |(s, _)| s).to_owned();
    let free = |id: &str| {
        let block = format!("{id}.{ext}");
        let there = as_on_disk(root, &block);
        !sent.iter().any(|p| p.block_name == block)
            && (there == path || std::fs::symlink_metadata(root.join(there)).is_err())
    };
    let own = identifier_for(&stem(path.rsplit('/').next().unwrap_or(path)));
    let whole = identifier_for(&stem(path));
    let numbered = (2..100).map(|n| format!("page-{n}"));
    let id = earlier
        .map(stem)
        .into_iter()
        .chain([own.clone(), whole])
        .chain(numbered)
        .find(|id| free(id))
        .unwrap_or(own);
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
            [pair("a/x.html", "x"), pair("b/x.html", "b-x")]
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
        // Two pages have the name; none has it.
        assert_eq!(pages("x.html"), is(&[], true));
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
            let unsent: Vec<String> = got.pages.unsent.iter().map(|r| r.path.clone()).collect();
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
}
