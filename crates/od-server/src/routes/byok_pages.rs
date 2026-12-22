//! The pages an API-key turn sends (#659). Its model has no file tools and
//! answers with a whole page, so the request holds the page as it is on
//! the disk now: one opened with the folder, made by another agent, or
//! changed by hand since the last turn.

use od_content::prompt::ShownPage;
use od_contracts::artifact::{block_extension, blocks, identifier_for};
use od_contracts::{ChatRequest, Message, MessageRole};
use od_runtime::pages::{PageRead, PageRefusal, Pages, SentPage, read_page};
use od_store::files::ProjectRoot;
use od_store::paths::{as_on_disk, is_html_name, validate_project_path};
use std::path::Path;

/// Pages in one request; the rest are named as not shown.
const MAX_PAGES: usize = 5;
/// Their bytes together, past the first one.
const MAX_BYTES: usize = 300_000;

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

    /// The sent page a block of an earlier answer was a version of.
    pub fn of_block(&self, file_name: &str) -> Option<&str> {
        self.pages
            .sent
            .iter()
            .find(|p| p.path == file_name || p.block_name == file_name)
            .map(|p| p.path.as_str())
    }
}

/// The files the answers of this chat were, the latest answer's first: a
/// model that wrote a page and its stylesheet gives both again.
pub(super) fn answered(prior: &[Message]) -> Vec<String> {
    let mut names = Vec::new();
    let answers = prior.iter().rev();
    for m in answers.filter(|m| m.role == MessageRole::Assistant) {
        for b in blocks(&m.content).whole {
            if !names.contains(&b.file_name) {
                names.push(b.file_name);
            }
        }
    }
    names
}

/// Reads the pages `req` is about, then the project's own page (`entry`:
/// its declared one), then the other files this chat `answered`. The first
/// is the one the turn is most likely to
/// replace: when it cannot be sent and the turn `writes`, the run is
/// refused, so nobody pays for an answer that cannot be used.
pub(super) fn for_turn(
    root: &ProjectRoot,
    entry: Option<&str>,
    req: &ChatRequest,
    answered: &[String],
    writes: bool,
) -> TurnPages {
    let mut out = TurnPages::default();
    let mut bytes = 0;
    for (i, path) in candidates(root, entry, req, answered)
        .into_iter()
        .enumerate()
    {
        let read = read_page(&root.dir, &path);
        if let Some(refusal) = PageRefusal::of(&path, &read)
            && i == 0
            && writes
        {
            out.pages.refused = Some(refusal);
            return out;
        }
        match read {
            PageRead::Missing => {}
            PageRead::Text(text)
                if out.pages.sent.is_empty()
                    || (out.pages.sent.len() < MAX_PAGES && bytes + text.len() <= MAX_BYTES) =>
            {
                bytes += text.len();
                let (identifier, block_name) = identifier(&root.dir, &path, &out.pages.sent);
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
    out
}

/// The pages to send, first the one the turn is about: the comments' files,
/// the attached pages, the pages the message names, the project's page.
fn candidates(
    root: &ProjectRoot,
    entry: Option<&str>,
    req: &ChatRequest,
    answered: &[String],
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |raw: &str, takes: fn(&str) -> bool| {
        let Ok(rel) = validate_project_path(raw) else {
            return;
        };
        let rel = as_on_disk(&root.dir, &rel);
        if takes(&rel)
            && std::fs::symlink_metadata(root.dir.join(&rel)).is_ok()
            && !out.contains(&rel)
        {
            out.push(rel);
        }
    };
    for c in &req.comment_attachments {
        add(&c.file_path, is_html_name);
    }
    for a in &req.attachments {
        add(a, is_html_name);
    }
    for name in named(&root.dir, &req.message) {
        add(&name, is_html_name);
    }
    match root.cover_html(entry) {
        Some(cover) => add(&cover, is_html_name),
        // Something the preview cannot show (a link out of the folder) may
        // still be there.
        None => add("index.html", is_html_name),
    }
    for name in answered {
        add(name, |rel| block_extension(rel).is_some());
    }
    out
}

/// The pages `message` names, in its order: a path (`site/about.html`), or
/// a page at the top of the project, whose name may hold spaces.
fn named(root: &Path, message: &str) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    let split = |c: char| c.is_whitespace() || "`'\"()[]<>{},;:!?@*“”‘’«»".contains(c);
    for word in message.split(split) {
        let word = word.trim_end_matches('.').trim_start_matches("./");
        if is_html_name(word) {
            let at = word.as_ptr() as usize - message.as_ptr() as usize;
            found.push((at, word.to_owned()));
        }
    }
    let top = std::fs::read_dir(root).into_iter().flatten().flatten();
    for name in top.filter_map(|e| e.file_name().into_string().ok()) {
        if name.contains(' ')
            && is_html_name(&name)
            && let Some(at) = message.find(&name)
        {
            found.push((at, name));
        }
    }
    found.sort();
    found.into_iter().map(|(_, name)| name).collect()
}

/// The identifier the answer gives for `path`, and the file name its block
/// gets: the page's own name, unless a block called so would be another
/// file of the project.
fn identifier(root: &Path, path: &str, sent: &[SentPage]) -> (String, String) {
    let ext = block_extension(path).unwrap_or("html");
    let stem = |p: &str| p.rsplit_once('.').map_or(p, |(s, _)| s).to_owned();
    let free = |id: &str| {
        let there = as_on_disk(root, &format!("{id}.{ext}"));
        !sent.iter().any(|p| p.identifier == id)
            && (there == path || std::fs::symlink_metadata(root.join(there)).is_err())
    };
    let own = identifier_for(&stem(path.rsplit('/').next().unwrap_or(path)));
    let whole = identifier_for(&stem(path));
    let numbered = (2..100).map(|n| format!("page-{n}"));
    let id = [own.clone(), whole]
        .into_iter()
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

    /// A stylesheet an earlier answer wrote is sent as it is now, after the
    /// page: the next answer may give both again.
    #[test]
    fn the_files_of_earlier_answers_are_sent_too() {
        let (_tmp, root) = root(&[("index.html", "home"), ("theme.css", "a{}"), ("x.js", "1")]);
        let names = ["theme.css", "index.html", "gone.css", "x.js"].map(str::to_owned);
        let got = for_turn(&root, None, &asks("darker"), &names, true)
            .pages
            .sent;
        let got: Vec<_> = got.iter().map(|p| (&*p.path, &*p.block_name)).collect();
        assert_eq!(
            got,
            [("index.html", "index.html"), ("theme.css", "theme.css")]
        );
    }

    #[test]
    fn a_new_project_sends_nothing_and_is_not_refused() {
        let (_tmp, root) = root(&[("notes.txt", "x")]);
        let got = for_turn(&root, None, &asks("a hero in index.html"), &[], true);
        assert!(got.pages.sent.is_empty() && got.pages.refused.is_none());
    }

    #[test]
    fn only_the_page_the_turn_is_about_stops_it() {
        let big = "x".repeat(usize::try_from(od_runtime::pages::MAX_PAGE_BYTES).unwrap() + 1);
        let (_tmp, root) = root(&[("index.html", &big), ("about.html", "about")]);
        let first = for_turn(&root, None, &asks("darker"), &[], true);
        assert_eq!(first.pages.refused.unwrap().path, "index.html");
        let asked = for_turn(&root, None, &asks("what is this?"), &[], false);
        assert!(asked.pages.refused.is_none());
        assert_eq!(asked.not_shown, ["index.html"]);
        let other = for_turn(&root, None, &asks("about.html, darker"), &[], true);
        assert!(other.pages.refused.is_none());
        assert_eq!(other.pages.sent[0].path, "about.html");
        assert_eq!(other.not_shown, ["index.html"]);
    }
}
