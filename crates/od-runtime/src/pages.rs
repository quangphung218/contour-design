//! The project's files an API-key run is sent, and the check its answer
//! passes before it replaces one (#659). The model has no file tools: it
//! answers with a whole page, so it can keep only what the request showed
//! it. A page it was not shown, or one changed since, is never written
//! over; the run fails and says which.

use crate::artifact::Artifact;
use od_contracts::{
    PAGE_CHANGED_CODE, PAGE_NAME_SHARED_CODE, PAGE_NAME_TAKEN_CODE, PAGE_NOT_SENT_CODE,
    PAGE_TOO_LARGE_CODE, PAGE_UNREADABLE_CODE, PAGES_TOO_LARGE_CODE,
};
use od_fs::at::Dir;
use od_fs::nofollow::{TreeError, read_file_under};
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The largest page sent to a model. The answer holds the whole page
/// again: 200 kB is some 60,000 tokens, about what a model may put out.
pub const MAX_PAGE_BYTES: u64 = 200_000;

/// What a page of the project holds, for a request and for the check
/// before its answer replaces it: one function for both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageRead {
    Missing,
    Text(String),
    TooLarge,
    /// Something is there that cannot be sent: a link, a FIFO, a folder, a
    /// file with no read permission, bytes that are not UTF-8.
    Unreadable,
}

/// Reads `rel` in the project folder `root`: no link below it followed, no
/// wait on a FIFO, at most [`MAX_PAGE_BYTES`].
#[must_use]
pub fn read_page(root: &Path, rel: &str) -> PageRead {
    match read_file_under(root, Path::new(rel), MAX_PAGE_BYTES) {
        Ok(Some(file)) => {
            String::from_utf8(file.bytes).map_or(PageRead::Unreadable, PageRead::Text)
        }
        // Not opened: nothing there, or something that is no regular file.
        Ok(None) => match std::fs::symlink_metadata(root.join(rel)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => PageRead::Missing,
            _ => PageRead::Unreadable,
        },
        Err(TreeError::TooLarge) => PageRead::TooLarge,
        Err(TreeError::Io(_)) => PageRead::Unreadable,
    }
}

/// A page as the request shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentPage {
    /// Its path in the project, spelled as on disk.
    pub path: String,
    /// The identifier the request gives for it. A block that carries it
    /// replaces `path`, in a folder or named as no identifier can be.
    pub identifier: String,
    /// The file name that block gets ([`od_contracts::artifact`]).
    pub block_name: String,
    pub text: String,
}

impl SentPage {
    /// Whether `a` is a new version of this page: by its identifier, or by
    /// the page's own path, which a model may give in its place.
    fn is_answered_by(&self, a: &Artifact) -> bool {
        self.block_name == a.file_name || names_path(a, &self.path)
    }
}

/// Whether `a` gives a page's path as its identifier.
fn names_path(a: &Artifact, path: &str) -> bool {
    od_contracts::name_key(a.identifier.trim()) == od_contracts::name_key(path)
}

/// A page the request says it could not show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsentPage {
    pub refusal: PageRefusal,
    /// The file names a block meant for it may get: the model has no
    /// identifier for it, so it makes one up from the page's name.
    pub block_names: Vec<String>,
}

impl UnsentPage {
    fn is_answered_by(&self, a: &Artifact) -> bool {
        self.block_names.contains(&a.file_name) || names_path(a, &self.refusal.path)
    }
}

/// The name of a page in a folder that the user gave this turn, or that
/// several such pages have: a block called just so could be a new version of
/// any of them, or a new page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedName {
    /// The name of the pages (`about.html`).
    pub name: String,
    /// The file name a block of that name gets.
    pub block_name: String,
    pub paths: Vec<String>,
}

impl SharedName {
    fn is_answered_by(&self, a: &Artifact) -> bool {
        self.block_name == a.file_name || names_path(a, &self.name)
    }

    /// Whether one of its pages has no block of its own in the answer. When
    /// each has one, the block of just the name is a new page.
    fn is_open(&self, sent: &[SentPage], artifacts: &[Artifact]) -> bool {
        let answered = |path: &String| {
            let mut sent = sent.iter().filter(|p| p.path == *path);
            sent.any(|p| artifacts.iter().any(|a| p.is_answered_by(a)))
        };
        !self.paths.iter().all(answered)
    }

    /// The pages in one line, some of them when they are many.
    #[must_use]
    pub fn listed(&self) -> String {
        listed(&self.paths)
    }

    fn refusal(&self) -> PageRefusal {
        PageRefusal {
            code: if self.paths.len() == 1 {
                PAGE_NAME_TAKEN_CODE
            } else {
                PAGE_NAME_SHARED_CODE
            },
            path: self.name.clone(),
            paths: self.paths.clone(),
        }
    }
}

/// Paths a refusal lists.
const MAX_LISTED: usize = 5;

fn listed(paths: &[String]) -> String {
    let mut list = paths[..paths.len().min(MAX_LISTED)].join(", ");
    if paths.len() > MAX_LISTED {
        list.push_str(", …");
    }
    list
}

/// Why a page is not replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRefusal {
    /// `error.code`.
    pub code: &'static str,
    /// The page.
    pub path: String,
    /// The pages called `path`, when it is a [`SharedName`].
    pub paths: Vec<String>,
}

impl PageRefusal {
    /// The refusal of a page [`read_page`] could not give (`None`: it did,
    /// or there is none).
    #[must_use]
    pub fn of(path: &str, read: &PageRead) -> Option<Self> {
        let code = match read {
            PageRead::TooLarge => PAGE_TOO_LARGE_CODE,
            PageRead::Unreadable => PAGE_UNREADABLE_CODE,
            PageRead::Missing | PageRead::Text(_) => return None,
        };
        Some(Self {
            code,
            path: path.to_owned(),
            paths: Vec::new(),
        })
    }

    /// `error.params`: the page, then those of a shared name.
    #[must_use]
    pub fn params(&self) -> Vec<String> {
        let mut out = vec![self.path.clone()];
        if !self.paths.is_empty() {
            out.push(listed(&self.paths));
        }
        out
    }

    /// The refusal in English (the CLI, the log); the UI words `code`.
    #[must_use]
    pub fn message(&self) -> String {
        let page = &self.path;
        match self.code {
            PAGE_TOO_LARGE_CODE => format!(
                "{page} is too large to send to the model, so Contour did not replace it. Split \
                 the page, or use a coding agent for it. If you asked for a new page, give it \
                 another name."
            ),
            PAGES_TOO_LARGE_CODE => format!(
                "{page} did not fit in the request beside the other pages, so Contour kept it. \
                 Ask for one page at a time, and name {page} in your message. If you asked for a \
                 new page, give it another name."
            ),
            PAGE_NAME_TAKEN_CODE => format!(
                "The answer is called {page}, which can be a new version of {} or a new page, so \
                 Contour saved nothing. Retry, or give a new page another name.",
                listed(&self.paths)
            ),
            PAGE_NAME_SHARED_CODE => format!(
                "Several pages are called {page}: {}. The answer did not say which one it is, so \
                 Contour changed none. Name one by its path, or give a new page another name.",
                self.params().pop().unwrap_or_default()
            ),
            PAGE_CHANGED_CODE => format!(
                "{page} changed while the model answered, so Contour kept your version. Retry to \
                 send the model the new one."
            ),
            PAGE_NOT_SENT_CODE => format!(
                "The answer would replace {page}, which the model did not see, so Contour kept \
                 it. Name {page} in your message and send it again."
            ),
            _ => format!(
                "Contour cannot read {page} to send it to the model, so it did not replace the \
                 page."
            ),
        }
    }
}

/// What an API-key run knows of the project's pages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pages {
    pub sent: Vec<SentPage>,
    /// Pages the request says it could not show: an answer that would
    /// replace one ends with that cause.
    pub unsent: Vec<UnsentPage>,
    /// Names an answer must not use alone.
    pub shared: Vec<SharedName>,
    /// The page the request is about cannot be sent: the run ends before
    /// it asks the provider.
    pub refused: Option<PageRefusal>,
    /// An Ask or Plan turn: its answer writes no file.
    pub read_only: bool,
}

/// Why an answer was not written.
#[derive(Debug)]
pub enum WriteError {
    Refused(PageRefusal),
    Io(std::io::Error),
}

impl From<std::io::Error> for WriteError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// A block's file, ready beside the page it replaces.
struct Staged<'a> {
    dir: Dir,
    tmp: OsString,
    name: OsString,
    rel: String,
    /// What the page held when it was sent; `None`: no such page.
    was: Option<&'a str>,
    /// The `error.code` when there is one the model was not sent.
    unsent: &'static str,
    placed: bool,
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if !self.placed {
            let _ = self.dir.remove_file(&self.tmp);
        }
    }
}

impl Staged<'_> {
    /// Refuses unless the page still holds what the model was sent.
    fn check(&self, root: &Path) -> Result<(), WriteError> {
        let now = read_page(root, &self.rel);
        let code = match (&now, self.was) {
            (PageRead::Missing, None) => return Ok(()),
            (PageRead::Text(now), Some(was)) if now == was => return Ok(()),
            (_, Some(_)) => PAGE_CHANGED_CODE,
            (_, None) => self.unsent,
        };
        Err(self.refused(code))
    }

    fn refused(&self, code: &'static str) -> WriteError {
        WriteError::Refused(PageRefusal {
            code,
            path: self.rel.clone(),
            paths: Vec::new(),
        })
    }

    /// Puts the file in place, checked again right before: an agent or an
    /// editor may have written the page since the first check.
    fn put(&mut self, root: &Path) -> Result<(), WriteError> {
        self.check(root)?;
        self.place()
    }

    /// Over the page the model was sent; as a new file, over nothing.
    fn place(&mut self) -> Result<(), WriteError> {
        if self.was.is_some() {
            self.dir.rename(&self.tmp, &self.dir, &self.name)?;
        } else {
            match self.dir.rename_new(&self.tmp, &self.dir, &self.name) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    return Err(self.refused(self.unsent));
                }
                // exFAT and some network shares have no such rename (it
                // moved nothing): the check just before says none is there.
                Err(_) => self.dir.rename(&self.tmp, &self.dir, &self.name)?,
                Ok(()) => {}
            }
        }
        self.placed = true;
        Ok(())
    }
}

/// Writes each artifact into the project folder `root`: over a page only
/// while it holds what the model was sent, else as a new file. Every file
/// is ready and checked before the first one is put in place, whole, by a
/// rename. Returns the paths written, project-relative: none for a turn
/// that is [`Pages::read_only`].
///
/// Not through `od_store::files`: what that writes is the app's, and
/// "Undo this turn" leaves it; this is the turn's own work.
///
/// # Errors
/// [`WriteError::Refused`] when a page there was not sent or changed since,
/// with nothing written (but the files put in place before one that changed
/// during the write); I/O errors.
pub fn write(
    root: &Path,
    artifacts: &[Artifact],
    pages: &Pages,
) -> Result<Vec<String>, WriteError> {
    if pages.read_only {
        return Ok(Vec::new());
    }
    let mut staged = stage(root, artifacts, pages)?;
    for one in &staged {
        one.check(root)?;
    }
    for one in &mut staged {
        one.put(root)?;
    }
    Ok(staged.iter().map(|one| one.rel.clone()).collect())
}

/// Each artifact's file, written beside the place it goes to.
fn stage<'a>(
    root: &Path,
    artifacts: &[Artifact],
    pages: &'a Pages,
) -> Result<Vec<Staged<'a>>, WriteError> {
    let mut staged = Vec::with_capacity(artifacts.len());
    for a in artifacts {
        let left = |p: &&SentPage| !staged.iter().any(|s: &Staged<'_>| s.rel == p.path);
        let mut sent = pages.sent.iter().filter(left);
        let page = sent.find(|p| p.is_answered_by(a));
        let rel = page.map_or_else(
            // `Index.html` there is the page `index.html` would replace.
            || od_store::paths::as_on_disk(root, &a.file_name),
            |p| p.path.clone(),
        );
        if page.is_none()
            && let Some(shared) = pages.shared.iter().find(|s| s.is_answered_by(a))
            && shared.is_open(&pages.sent, artifacts)
        {
            return Err(WriteError::Refused(shared.refusal()));
        }
        let mut unsent = pages.unsent.iter();
        let unsent = if page.is_some() || std::fs::symlink_metadata(root.join(&rel)).is_ok() {
            unsent.find(|u| u.refusal.path == rel)
        } else if let Some(meant) = unsent.find(|u| u.is_answered_by(a)) {
            // `about-us` is a new version of `About Us.html`, which it was
            // not shown: no new file beside that page.
            return Err(WriteError::Refused(meant.refusal.clone()));
        } else {
            None
        };
        let (dir, name) = Dir::parent_of(root, Path::new(&rel))?;
        let name = name.to_owned();
        let tmp = OsString::from(format!(".od-tmp-{}", uuid::Uuid::new_v4().simple()));
        // A rename asks nothing of the file it replaces: one made read-only
        // stays, and the rest of its permissions go on.
        let old = dir.open_read(&name).and_then(|f| f.metadata());
        let old = old.ok().map(|m| m.permissions());
        if old.as_ref().is_some_and(std::fs::Permissions::readonly) {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into());
        }
        let mut file = dir.new_file(&tmp)?;
        let one = Staged {
            dir,
            tmp,
            name,
            rel,
            was: page.map(|p| p.text.as_str()),
            unsent: unsent.map_or(PAGE_NOT_SENT_CODE, |u| u.refusal.code),
            placed: false,
        };
        file.write_all(a.content.as_bytes())?;
        if let Some(old) = old {
            file.set_permissions(old)?;
        }
        file.sync_data()?;
        drop(file);
        staged.push(one);
    }
    Ok(staged)
}

/// `path` under the project folder, as a `Write` call names it.
pub(crate) fn full_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .map(OsStr::new)
        .fold(root.to_path_buf(), |at, seg| at.join(seg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact::extract;

    fn page(identifier: &str, content: &str) -> Vec<Artifact> {
        extract(&format!(
            "<artifact identifier=\"{identifier}\" type=\"text/html\">{content}</artifact>"
        ))
    }

    fn sent(path: &str, identifier: &str, text: &str) -> SentPage {
        SentPage {
            path: path.into(),
            identifier: identifier.into(),
            block_name: format!("{identifier}.html"),
            text: text.into(),
        }
    }

    fn write(
        root: &Path,
        artifacts: &[Artifact],
        sent: &[SentPage],
    ) -> Result<Vec<String>, WriteError> {
        super::write(root, artifacts, &shown(sent))
    }

    fn shown(sent: &[SentPage]) -> Pages {
        Pages {
            sent: sent.to_vec(),
            ..Pages::default()
        }
    }

    /// A page saved after the files were checked, right before its own goes
    /// in place, stays: changed, and made where there was none.
    #[test]
    fn a_page_saved_during_the_write_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let path = root.join("index.html");
        let refused = |res: Result<(), WriteError>| code(res.map(|()| Vec::new()));
        std::fs::write(&path, "old").unwrap();
        let was = shown(&[sent("index.html", "index", "old")]);
        let mut staged = stage(root, &page("index", "new"), &was).unwrap();
        staged[0].check(root).unwrap();
        std::fs::write(&path, "saved").unwrap();
        assert_eq!(refused(staged[0].put(root)), PAGE_CHANGED_CODE);
        drop(staged);
        std::fs::remove_file(&path).unwrap();

        // Between the last check and the rename.
        let none = Pages::default();
        let mut staged = stage(root, &page("index", "new"), &none).unwrap();
        staged[0].check(root).unwrap();
        std::fs::write(&path, "made").unwrap();
        assert_eq!(refused(staged[0].place()), PAGE_NOT_SENT_CODE);
        drop(staged);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "made");
        assert_eq!(names(root), ["index.html"]);
    }

    /// The user reads why the model did not see the page, not to name it.
    #[test]
    fn a_page_that_could_not_be_sent_is_kept_with_its_cause() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("ref.html"), "mine").unwrap();
        let pages = Pages {
            unsent: vec![unsent("ref.html", &[])],
            ..Pages::default()
        };
        let res = super::write(tmp.path(), &page("ref", "blind"), &pages);
        assert_eq!(code(res), PAGE_TOO_LARGE_CODE);
    }

    fn unsent(path: &str, block_names: &[&str]) -> UnsentPage {
        UnsentPage {
            refusal: PageRefusal::of(path, &PageRead::TooLarge).unwrap(),
            block_names: block_names.iter().map(|n| (*n).to_owned()).collect(),
        }
    }

    /// A block meant for a page that was not sent makes no file beside it,
    /// by the name a block of it would get or by its path; a page of its
    /// own is made, and one that is there is judged as itself.
    #[test]
    fn an_answer_for_a_page_not_sent_makes_no_new_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("About Us.html"), "mine").unwrap();
        let pages = Pages {
            unsent: vec![
                unsent("About Us.html", &["about-us.html"]),
                unsent("vi/team.html", &["team.html", "vi-team.html"]),
            ],
            ..Pages::default()
        };
        let put = |id: &str| super::write(root, &page(id, "blind"), &pages);
        for (id, path) in [
            ("about-us", "About Us.html"),
            ("About Us.html", "About Us.html"),
            ("team", "vi/team.html"),
            ("vi-team", "vi/team.html"),
            ("vi/team.html", "vi/team.html"),
        ] {
            match put(id) {
                Err(WriteError::Refused(r)) => {
                    assert_eq!((r.code, &*r.path), (PAGE_TOO_LARGE_CODE, path), "{id}");
                }
                other => panic!("{id}: {other:?}"),
            }
        }
        assert_eq!(names(root), ["About Us.html"]);
        assert_eq!(put("contact").unwrap(), ["contact.html"]);
        std::fs::write(root.join("team.html"), "another").unwrap();
        assert_eq!(code(put("team")), PAGE_NOT_SENT_CODE);
    }

    /// Just the name of a page in a folder is that page or a new one: no
    /// answer, until each page of the name has a block of its own.
    #[test]
    fn the_name_of_a_page_in_a_folder_is_a_new_page_only_beside_its_own_block() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for dir in ["en", "vi"] {
            std::fs::create_dir(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("about.html"), "old").unwrap();
        }
        let pages = |of: &[&str]| Pages {
            sent: of
                .iter()
                .map(|d| sent(&format!("{d}/about.html"), &format!("{d}-about"), "old"))
                .collect(),
            shared: vec![SharedName {
                name: "about.html".into(),
                block_name: "about.html".into(),
                paths: of.iter().map(|d| format!("{d}/about.html")).collect(),
            }],
            ..Pages::default()
        };
        let put = |ids: &[&str], pages: &Pages| {
            let answer: Vec<Artifact> = ids.iter().flat_map(|id| page(id, "old")).collect();
            super::write(root, &answer, pages)
        };
        let (one, two) = (pages(&["en"]), pages(&["en", "vi"]));
        assert_eq!(code(put(&["about"], &one)), PAGE_NAME_TAKEN_CODE);
        assert_eq!(
            code(put(&["about", "en-about"], &two)),
            PAGE_NAME_SHARED_CODE
        );
        assert_eq!(names(root), ["en", "vi"]);
        for ids in [["about", "en-about"], ["en/about.html", "about"]] {
            let mut wrote = put(&ids, &one).unwrap();
            wrote.sort();
            assert_eq!(wrote, ["about.html", "en/about.html"]);
            std::fs::remove_file(root.join("about.html")).unwrap();
        }
        assert_eq!(
            put(&["about", "en-about", "vi-about"], &two).unwrap().len(),
            3
        );
    }

    /// The pages are named, five of them at most.
    #[test]
    fn a_name_several_pages_have_is_no_answer() {
        let tmp = tempfile::tempdir().unwrap();
        let folders = ["de", "en", "fr", "ja", "ko", "vi"];
        let pages = Pages {
            shared: vec![SharedName {
                name: "About Us.html".into(),
                block_name: "about-us.html".into(),
                paths: folders.map(|f| format!("{f}/About Us.html")).to_vec(),
            }],
            ..Pages::default()
        };
        for id in ["about-us", "about us.html"] {
            match super::write(tmp.path(), &page(id, "which"), &pages) {
                Err(WriteError::Refused(r)) => {
                    assert_eq!(r.code, PAGE_NAME_SHARED_CODE);
                    let [name, list] = &r.params()[..] else {
                        panic!("{:?}", r.params());
                    };
                    assert_eq!(name, "About Us.html");
                    assert!(list.starts_with("de/About Us.html, en/"), "{list}");
                    assert!(list.ends_with("ko/About Us.html, …"), "{list}");
                    assert!(r.message().contains(list));
                }
                other => panic!("{id}: {other:?}"),
            }
        }
        assert!(names(tmp.path()).is_empty());
    }

    #[test]
    fn a_read_only_turn_writes_no_file() {
        let tmp = tempfile::tempdir().unwrap();
        let pages = Pages {
            read_only: true,
            ..Pages::default()
        };
        let wrote = super::write(tmp.path(), &page("index", "new"), &pages).unwrap();
        assert!(wrote.is_empty() && names(tmp.path()).is_empty());
    }

    fn code(res: Result<Vec<String>, WriteError>) -> &'static str {
        match res {
            Err(WriteError::Refused(r)) => r.code,
            other => panic!("{other:?}"),
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_page_is_replaced_only_while_it_holds_what_was_sent() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("index.html"), "old").unwrap();
        let shown = [sent("index.html", "index", "old")];
        assert_eq!(
            write(root, &page("index", "new"), &shown).unwrap(),
            ["index.html"]
        );
        assert_eq!(
            std::fs::read_to_string(root.join("index.html")).unwrap(),
            "new"
        );
        // It holds "new" now, the model saw "old".
        assert_eq!(
            code(write(root, &page("index", "newer"), &shown)),
            PAGE_CHANGED_CODE
        );
        assert_eq!(
            std::fs::read_to_string(root.join("index.html")).unwrap(),
            "new"
        );
        std::fs::remove_file(root.join("index.html")).unwrap();
        assert_eq!(
            code(write(root, &page("index", "newer"), &shown)),
            PAGE_CHANGED_CODE
        );
        assert!(names(root).is_empty(), "no temp file stays");
    }

    #[test]
    fn a_page_not_sent_is_kept_and_nothing_else_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("About.html"), "mine").unwrap();
        let mut both = page("index", "new");
        both.extend(page("about", "blind"));
        assert_eq!(code(write(root, &both, &[])), PAGE_NOT_SENT_CODE);
        assert_eq!(names(root), ["About.html"]);
        assert_eq!(
            std::fs::read_to_string(root.join("About.html")).unwrap(),
            "mine"
        );
    }

    #[test]
    fn a_page_in_a_folder_is_replaced_where_it_is() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join("site")).unwrap();
        std::fs::write(root.join("site/My Page.htm"), "old").unwrap();
        let shown = [sent("site/My Page.htm", "my-page", "old")];
        assert_eq!(
            write(root, &page("my-page", "new"), &shown).unwrap(),
            ["site/My Page.htm"]
        );
        // By its path, as a model may name it.
        let shown = [sent("site/My Page.htm", "my-page", "new")];
        assert_eq!(
            write(root, &page("site/My Page.htm", "newer"), &shown).unwrap(),
            ["site/My Page.htm"]
        );
        assert_eq!(names(root), ["site"]);
        assert_eq!(names(&root.join("site")), ["My Page.htm"]);
    }

    #[test]
    fn a_page_that_cannot_be_sent_is_not_a_missing_one() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert_eq!(read_page(root, "index.html"), PageRead::Missing);
        let limit = usize::try_from(MAX_PAGE_BYTES).unwrap();
        std::fs::write(root.join("index.html"), "x".repeat(limit)).unwrap();
        assert!(matches!(read_page(root, "index.html"), PageRead::Text(_)));
        std::fs::write(root.join("index.html"), "x".repeat(limit + 1)).unwrap();
        assert_eq!(read_page(root, "index.html"), PageRead::TooLarge);
        std::fs::write(root.join("index.html"), [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(read_page(root, "index.html"), PageRead::Unreadable);
        std::fs::remove_file(root.join("index.html")).unwrap();
        std::fs::create_dir(root.join("index.html")).unwrap();
        assert_eq!(read_page(root, "index.html"), PageRead::Unreadable);
    }

    #[cfg(unix)]
    #[test]
    fn a_page_keeps_its_permissions_and_a_read_only_one_stays() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.html");
        let chmod =
            |m| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(m)).unwrap();
        std::fs::write(&path, "old").unwrap();
        chmod(0o640);
        let put = |was: &str| {
            let shown = [sent("index.html", "index", was)];
            write(tmp.path(), &page("index", "new"), &shown)
        };
        put("old").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
        chmod(0o440);
        assert!(matches!(put("new"), Err(WriteError::Io(_))));
        assert_eq!(names(tmp.path()), ["index.html"]);
    }

    #[cfg(unix)]
    #[test]
    fn neither_reads_nor_writes_through_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("index.html"), "keep me").unwrap();
        let root = tmp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let link = |to: &Path, at: &str| std::os::unix::fs::symlink(to, root.join(at)).unwrap();
        link(&outside.join("index.html"), "index.html");
        link(&outside, "site");
        for rel in ["index.html", "site/index.html"] {
            assert_eq!(read_page(&root, rel), PageRead::Unreadable, "{rel}");
        }
        assert_eq!(
            code(write(&root, &page("index", "new"), &[])),
            PAGE_NOT_SENT_CODE
        );
        let shown = [sent("site/index.html", "index", "keep me")];
        assert!(write(&root, &page("index", "new"), &shown).is_err());
        assert_eq!(
            std::fs::read_to_string(outside.join("index.html")).unwrap(),
            "keep me"
        );
        assert_eq!(names(&outside), ["index.html"]);
    }
}
