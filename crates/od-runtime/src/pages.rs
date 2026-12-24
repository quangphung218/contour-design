//! The project's files an API-key run is sent, and the check its answer
//! passes before it replaces one (#659). The model has no file tools: it
//! answers with a whole page, so it can keep only what the request showed
//! it. A page it was not shown, or one changed since, is never written
//! over; the run fails and says which.
//!
//! [`Pages::target`] alone decides what a block is. It compares the name
//! the answer wrote, never the file name made of it: `联系` and `关于` are
//! two names and one file name (`artifact.html`).

use crate::artifact::Artifact;
use od_contracts::artifact::{block_extension, identifier_for};
use od_contracts::{
    AgentEvent, FileNotSent, PAGE_CHANGED_CODE, PAGE_HOLDS_TAG_CODE, PAGE_NAME_SHARED_CODE,
    PAGE_NAME_TAKEN_CODE, PAGE_NOT_SENT_CODE, PAGE_TOO_LARGE_CODE, PAGE_UNREADABLE_CODE,
    PAGES_TOO_LARGE_CODE,
};
use od_fs::at::Dir;
use od_fs::nofollow::{TreeError, read_file_under};
use od_store::paths::{as_on_disk, is_html_name, is_ignored_dir_name};
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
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
    /// file with no read permission.
    Unreadable,
    /// Its bytes are not UTF-8.
    NotText,
}

/// Reads `rel` in the project folder `root`: no link below it followed, no
/// wait on a FIFO, at most [`MAX_PAGE_BYTES`].
#[must_use]
pub fn read_page(root: &Path, rel: &str) -> PageRead {
    match read_file_under(root, Path::new(rel), MAX_PAGE_BYTES) {
        Ok(Some(file)) => String::from_utf8(file.bytes).map_or(PageRead::NotText, PageRead::Text),
        // Not opened: nothing there, or something that is no regular file.
        Ok(None) => match std::fs::symlink_metadata(root.join(rel)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => PageRead::Missing,
            _ => PageRead::Unreadable,
        },
        Err(TreeError::TooLarge) => PageRead::TooLarge,
        Err(TreeError::Io(_)) => PageRead::Unreadable,
    }
}

/// Reads the file `rel` that a request only shows, never one an answer
/// replaces: as [`read_page`], and a file that is no text by its content is
/// [`PageRead::NotText`], however large it is or whatever it is called.
#[must_use]
pub fn read_text(root: &Path, rel: &str) -> PageRead {
    match read_page(root, rel) {
        PageRead::Text(text) if is_binary(text.as_bytes()) => PageRead::NotText,
        // A photo of 5 MB is no better sent when it is made smaller.
        PageRead::TooLarge if starts_binary(root, rel) => PageRead::NotText,
        read => read,
    }
}

/// How each file of a kind starts that may hold only text bytes: PDF, ZIP
/// (Office), GIF.
const BINARY_STARTS: [&[u8]; 3] = [b"%PDF-", b"PK\x03\x04", b"GIF8"];

/// Whether `bytes`, a file or its start, are no text: a NUL, bytes that are
/// not UTF-8 (a letter cut at the end is), or the start of a binary format.
fn is_binary(bytes: &[u8]) -> bool {
    bytes.contains(&0)
        || BINARY_STARTS.iter().any(|start| bytes.starts_with(start))
        || std::str::from_utf8(bytes).is_err_and(|e| e.error_len().is_some())
}

/// [`is_binary`] of the first 8 KB of the file `rel`; false when it cannot
/// be read. No link below `root` is followed, no FIFO waited on.
#[must_use]
pub fn starts_binary(root: &Path, rel: &str) -> bool {
    let start = || -> std::io::Result<Vec<u8>> {
        let (dir, name) = Dir::parent_of(root, Path::new(rel))?;
        let mut start = Vec::new();
        dir.open_read(name)?.take(8192).read_to_end(&mut start)?;
        Ok(start)
    };
    start().is_ok_and(|bytes| is_binary(&bytes))
}

/// The most files and folders looked at for the pages of a name.
pub const MAX_FILES: usize = 20_000;

/// The files of the project a block can replace ([`block_extension`]), of
/// [`project_files`].
#[must_use]
pub fn block_files(root: &Path, left: usize) -> Vec<String> {
    let mut files = project_files(root, left);
    files.retain(|f| block_extension(f).is_some());
    files
}

/// The files of the project, those nearest its top first: hidden files,
/// hidden and ignored folders left out, no link followed, `left` entries
/// read.
#[must_use]
pub fn project_files(root: &Path, mut left: usize) -> Vec<String> {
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
            } else {
                out.push(rel);
            }
        }
    }
    out
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn stem(path: &str) -> &str {
    path.rsplit_once('.').map_or(path, |(stem, _)| stem)
}

/// What is the same in all spellings of a name: case, and what stands
/// between its words (`About Us`, `about-us`). Letters of every script
/// stay, so two names never become one.
fn words(name: &str) -> String {
    let mut out = String::new();
    for c in od_contracts::name_key(name).chars() {
        if c.is_whitespace() || (c.is_ascii() && !c.is_ascii_alphanumeric()) {
            if !out.ends_with('-') {
                out.push('-');
            }
        } else {
            out.push(c);
        }
    }
    out.trim_matches('-').to_owned()
}

/// The name of the file `path`, without its folder, one for all spellings
/// ([`words`]), with the extension of a block that replaces it.
#[must_use]
pub fn name_of(path: &str) -> String {
    let ext = block_extension(path).unwrap_or("html");
    format!("{}.{ext}", words(stem(file_name(path))))
}

/// Whether the name of the file `path` holds something an identifier can;
/// `关于.html` does not, and every such name gives the same one.
#[must_use]
pub fn has_identifier(path: &str) -> bool {
    stem(file_name(path)).contains(|c: char| c.is_ascii_alphanumeric())
}

/// Whether the block `a` has a name. One with none is meant for no file: all
/// of them give `artifact.html`, so to refuse it for the one that made that
/// file would refuse every such answer after it.
fn is_named(a: &Artifact) -> bool {
    !words(a.label()).is_empty()
}

/// Whether the block `a` can be meant for the file `name` (a path, or the
/// end of one): it is called so in some spelling, or by the identifier made
/// of that name.
fn may_mean(a: &Artifact, name: &str) -> bool {
    let (label, ext) = (a.label(), block_extension(name));
    let given = block_extension(label);
    if !is_named(a) || ext.is_none() || (ext != block_extension(&a.file_name) && ext != given) {
        return false;
    }
    let called = words(if given.is_some() { stem(label) } else { label });
    (!called.is_empty() && called == words(stem(name)))
        || (label.is_ascii()
            && has_identifier(name)
            && identifier_for(label) == identifier_for(stem(name)))
}

/// Whether the block `a` is called as one that wrote the file `path` before.
fn wrote_before(a: &Artifact, earlier: &[String], path: &str) -> bool {
    let label = od_contracts::name_key(a.label());
    is_named(a)
        && block_extension(&a.file_name) == block_extension(path)
        && earlier.iter().any(|e| od_contracts::name_key(e) == label)
}

/// A page as the request shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SentPage {
    /// Its path in the project, spelled as on disk.
    pub path: String,
    /// The identifier the request gives for it. A block that carries it
    /// replaces `path`, in a folder or named as no identifier can be.
    pub identifier: String,
    /// What the blocks that wrote it before were called.
    pub earlier: Vec<String>,
    pub text: String,
}

impl SentPage {
    /// The file name of a block that carries its identifier.
    #[must_use]
    pub fn block_name(&self) -> String {
        let ext = block_extension(&self.path).unwrap_or("html");
        format!("{}.{ext}", self.identifier)
    }

    /// Whether a block with this `identifier`, which gives a file named
    /// `block`, is the new version of this page: only as the request spells
    /// it, by its identifier or by its path, and only as the same type of file.
    #[must_use]
    pub fn is_answered_by(&self, identifier: &str, block: &str) -> bool {
        let given = od_contracts::name_key(identifier.trim());
        block_extension(block) == block_extension(&self.block_name())
            && (given == od_contracts::name_key(&self.path)
                || given == od_contracts::name_key(&self.identifier))
    }

    /// Whether `a`, which is not its new version as the request spells it,
    /// may be meant for it. Just its name in a folder is a [`SharedName`]'s.
    fn may_be_meant_by(&self, a: &Artifact) -> bool {
        may_mean(a, &self.path)
            || (wrote_before(a, &self.earlier, &self.path) && !may_mean(a, file_name(&self.path)))
    }
}

/// A page the request says it could not show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsentPage {
    pub refusal: PageRefusal,
    /// What the blocks that wrote it before were called.
    pub earlier: Vec<String>,
}

impl UnsentPage {
    /// The model has no identifier for it, so it makes one up from the
    /// page's name.
    fn may_be_meant_by(&self, a: &Artifact) -> bool {
        let path = &self.refusal.path;
        may_mean(a, path)
            || may_mean(a, file_name(path))
            || wrote_before(a, &self.earlier, path)
            || od_contracts::name_key(a.label()) == od_contracts::name_key(path)
    }
}

/// The name of a page in a folder that the user gave this turn, or that
/// several such pages have: a block called just so could be a new version of
/// any of them, or a new page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedName {
    /// The name of the pages (`about.html`).
    pub name: String,
    /// What a block called so would give as its identifier.
    pub identifier: String,
    pub paths: Vec<String>,
}

impl SharedName {
    /// Whether one of its pages has no block of its own in the answer. When
    /// each has one, the block of just the name is a new page.
    fn is_open(&self, sent: &[SentPage], artifacts: &[Artifact]) -> bool {
        let answered = |path: &String| {
            let mut sent = sent.iter().filter(|p| p.path == *path);
            sent.any(|p| {
                let mut answers = artifacts.iter();
                answers.any(|a| p.is_answered_by(&a.identifier, &a.file_name))
            })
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

/// What to do when the answer was to be a new page. With no extension the
/// message names no file to make, and the turn is refused again.
const NEW_PAGE_ADVICE: &str =
    "If you asked for a new page, give it another name with its extension, such as contact.html.";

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
            PageRead::Unreadable | PageRead::NotText => PAGE_UNREADABLE_CODE,
            PageRead::Missing | PageRead::Text(_) => return None,
        };
        Some(Self::new(code, path))
    }

    #[must_use]
    pub fn new(code: &'static str, path: &str) -> Self {
        Self {
            code,
            path: path.to_owned(),
            paths: Vec::new(),
        }
    }

    /// The answer's file `called` may be a new version of `path`.
    fn taken(called: String, path: &str) -> Self {
        Self {
            code: PAGE_NAME_TAKEN_CODE,
            path: called,
            paths: vec![path.to_owned()],
        }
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
                 the page, or use a coding agent for it. {NEW_PAGE_ADVICE}"
            ),
            PAGES_TOO_LARGE_CODE => format!(
                "{page} did not fit in the request beside the other pages, so Contour kept it. \
                 Ask for one page at a time, and name {page} in your message. {NEW_PAGE_ADVICE}"
            ),
            PAGE_HOLDS_TAG_CODE => format!(
                "{page} contains the text `<artifact` or `</artifact`, which marks files in an \
                 answer, so Contour cannot replace it safely. Use a coding agent for it. \
                 {NEW_PAGE_ADVICE}"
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
                 it. Name {page} in your message and send it again. {NEW_PAGE_ADVICE}"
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
    /// Files the user gave that no block can make (`app.js`), sent or not:
    /// an answer called as one is no new file, except a page called as a
    /// file with no extension (`README`).
    pub to_read: Vec<String>,
    /// The page the request is about cannot be sent: the run ends before
    /// it asks the provider.
    pub refused: Option<PageRefusal>,
    /// An Ask or Plan turn: its answer writes no file.
    pub read_only: bool,
    /// The files the user gave that the request does not hold: the run says
    /// so before it asks the provider ([`AgentEvent::FilesNotSent`]).
    pub left_out: Vec<FileNotSent>,
    /// How many more there are.
    pub left_out_more: usize,
}

/// What a block of an answer becomes.
enum Target<'a> {
    /// The new version of this page.
    Page(&'a SentPage),
    /// A new file of this name.
    New(String),
}

impl Pages {
    /// What the run tells the user before its answer; `None`: nothing was
    /// left out, or the run is refused, which says why itself.
    #[must_use]
    pub fn notice(&self) -> Option<AgentEvent> {
        let tell = self.refused.is_none() && !self.left_out.is_empty();
        tell.then(|| AgentEvent::FilesNotSent {
            files: self.left_out.clone(),
            more: self.left_out_more,
        })
    }

    /// What the block `a` of `artifacts` becomes, after those that go to
    /// `staged`. It replaces a page only when it is called just as the
    /// request says ([`SentPage::is_answered_by`]). A name that may mean a
    /// file that is there in another way is refused, and the file named: of
    /// the pages the request tells of, then of the whole project. Every other
    /// block, and one with no name, is a new file, under a name no file has.
    fn target(
        &self,
        root: &Path,
        a: &Artifact,
        artifacts: &[Artifact],
        staged: &[String],
    ) -> Result<Target<'_>, PageRefusal> {
        let mut sent = self.sent.iter();
        if let Some(page) = sent.find(|p| p.is_answered_by(&a.identifier, &a.file_name)) {
            return if staged.contains(&page.path) {
                // Twice in one answer.
                Err(PageRefusal::taken(page.block_name(), &page.path))
            } else {
                Ok(Target::Page(page))
            };
        }
        // Else `app.js` would make `app-js.html`, and the turn look done. A
        // name with no extension (`README`) is what a new page is called;
        // `README.md` of it would be its new version, not saved as one.
        let called = od_contracts::name_key(a.label().trim());
        let is_called = |path: &&String| {
            (file_name(path).contains('.') || !is_html_name(&a.file_name))
                && (called == od_contracts::name_key(path)
                    || called == od_contracts::name_key(file_name(path)))
        };
        if let Some(path) = self.to_read.iter().find(is_called) {
            return Err(PageRefusal::taken(a.label().trim().to_owned(), path));
        }
        let there = |rel: &str| std::fs::symlink_metadata(root.join(rel)).is_ok();
        // `Index.html` there is the page `index.html` would replace.
        let named = as_on_disk(root, &a.file_name);
        if there(&named) && may_mean(a, &named) {
            return Err(self.refusal_of(a, &named));
        }
        if let Some(page) = self.unsent.iter().find(|u| u.may_be_meant_by(a)) {
            return Err(page.refusal.clone());
        }
        let mut shared = self.shared.iter().filter(|s| may_mean(a, &s.name));
        if let Some(shared) = shared.find(|s| s.is_open(&self.sent, artifacts)) {
            return Err(shared.refusal());
        }
        if let Some(page) = self.sent.iter().find(|p| p.may_be_meant_by(a)) {
            return Err(self.refusal_of(a, &page.path));
        }
        let files = block_files(root, MAX_FILES);
        if let Some(path) = files.iter().find(|path| may_mean(a, path)) {
            return Err(self.refusal_of(a, path));
        }
        // Two names can give one file name.
        let (base, ext) = a
            .file_name
            .rsplit_once('.')
            .unwrap_or((&a.file_name, "html"));
        let free = |name: &String| {
            !there(&as_on_disk(root, name))
                && !staged.contains(name)
                && !artifacts.iter().any(|a| a.file_name == *name)
        };
        if !there(&named) && !staged.contains(&named) {
            return Ok(Target::New(named));
        }
        let mut numbered = (2_u32..).map(|n| format!("{base}-{n}.{ext}"));
        Ok(Target::New(numbered.find(free).unwrap_or(named)))
    }

    /// Why `a` does not replace the file `path`, which it may be meant for.
    fn refusal_of(&self, a: &Artifact, path: &str) -> PageRefusal {
        if let Some(unsent) = self.unsent.iter().find(|u| u.refusal.path == path) {
            return unsent.refusal.clone();
        }
        if !self.sent.iter().any(|p| p.path == path) {
            return PageRefusal::new(PAGE_NOT_SENT_CODE, path);
        }
        let label = a.label();
        let called = match (block_extension(label), a.file_name.rsplit_once('.')) {
            (None, Some((_, ext))) => format!("{label}.{ext}"),
            _ => label.to_owned(),
        };
        PageRefusal::taken(called, path)
    }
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
            (_, None) => PAGE_NOT_SENT_CODE,
        };
        Err(self.refused(code))
    }

    fn refused(&self, code: &'static str) -> WriteError {
        WriteError::Refused(PageRefusal::new(code, &self.rel))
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
                    return Err(self.refused(PAGE_NOT_SENT_CODE));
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
    let mut staged: Vec<Staged<'a>> = Vec::with_capacity(artifacts.len());
    let mut taken: Vec<String> = Vec::new();
    for a in artifacts {
        let target = pages.target(root, a, artifacts, &taken);
        let (rel, was) = match target.map_err(WriteError::Refused)? {
            Target::Page(page) => (page.path.clone(), Some(page.text.as_str())),
            Target::New(rel) => (rel, None),
        };
        taken.push(rel.clone());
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
            was,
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
            text: text.into(),
            ..SentPage::default()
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

    fn unsent(path: &str, earlier: &[&str]) -> UnsentPage {
        UnsentPage {
            refusal: PageRefusal::of(path, &PageRead::TooLarge).unwrap(),
            earlier: earlier.iter().map(|n| (*n).to_owned()).collect(),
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
                unsent("About Us.html", &[]),
                unsent("vi/team.html", &["the-team"]),
            ],
            ..Pages::default()
        };
        let put = |id: &str| super::write(root, &page(id, "blind"), &pages);
        for (id, path) in [
            ("about-us", "About Us.html"),
            ("About Us.html", "About Us.html"),
            ("team", "vi/team.html"),
            ("The-Team", "vi/team.html"),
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
                identifier: "about".into(),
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

    /// What each block becomes beside the pages the request told of: the page
    /// it is called as in just the way the request says, a refusal that names
    /// the file it may be meant for, or a new file no other one has the name
    /// of.
    #[test]
    fn a_block_replaces_only_what_it_is_called_as() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("en")).unwrap();
        let there = [
            "关于.html",
            "Thơ.html",
            "About Us.html",
            "en/team.html",
            "en/other.html",
            "style.css",
            "th-2.html",
            "made.html",
            "Giới thiệu.html",
        ];
        for path in there {
            std::fs::write(root.join(path), "old").unwrap();
        }
        let made = SentPage {
            earlier: vec!["Bán hàng".into(), String::new()],
            ..sent("made.html", "made", "old")
        };
        let team = SentPage {
            earlier: vec!["team".into(), "crew".into()],
            ..sent("en/team.html", "en-team", "old")
        };
        let pages = shown(&[
            sent("关于.html", "artifact", "old"),
            sent("Thơ.html", "th", "old"),
            sent("About Us.html", "about-us", "old"),
            team,
            sent("style.css", "style", "a{}"),
            made,
        ]);
        let judged = |answer: &str, staged: &[&str]| {
            let blocks = extract(answer);
            let staged: Vec<String> = staged.iter().map(|s| (*s).to_owned()).collect();
            let a = blocks.last().unwrap();
            match pages.target(root, a, &blocks, &staged) {
                Ok(Target::Page(p)) => format!("= {}", p.path),
                Ok(Target::New(name)) => format!("+ {name}"),
                Err(r) => format!("{} {}", r.code, r.params().join(" / ")),
            }
        };
        let id = |id: &str| format!("<artifact identifier=\"{id}\" type=\"html\">x</artifact>");
        let css = |id: &str| format!("<artifact identifier=\"{id}\" type=\"css\">x</artifact>");
        let title = |t: &str| format!("<artifact title=\"{t}\" type=\"html\">x</artifact>");
        for (answer, is) in [
            // As the request says.
            (id("artifact"), "= 关于.html"),
            (id("关于.html"), "= 关于.html"),
            (id(" About-us "), "= About Us.html"),
            (id("en/team.html"), "= en/team.html"),
            (id("en-team"), "= en/team.html"),
            // In another way.
            (id("关于"), "PAGE_NAME_TAKEN 关于.html / 关于.html"),
            (title("artifact"), "+ artifact.html"),
            (
                title("about-us"),
                "PAGE_NAME_TAKEN about-us.html / About Us.html",
            ),
            (
                id("about_us"),
                "PAGE_NAME_TAKEN about_us.html / About Us.html",
            ),
            (id("en team"), "PAGE_NAME_TAKEN en team.html / en/team.html"),
            (id("crew"), "PAGE_NAME_TAKEN crew.html / en/team.html"),
            (
                title("bán hàng"),
                "PAGE_NAME_TAKEN bán hàng.html / made.html",
            ),
            (id("en-other"), "PAGE_NOT_SENT en/other.html"),
            (id("en/other.html"), "PAGE_NOT_SENT en/other.html"),
            // The identifier such a page gets, when it was not sent.
            (id("gi-i-thi-u"), "PAGE_NOT_SENT Giới thiệu.html"),
            // No page there is called so.
            (id("联系"), "+ artifact.html"),
            (id("thư"), "+ th.html"),
            (id("team"), "+ team.html"),
            (id("other"), "+ other.html"),
            (id("style"), "+ style.html"),
            // By its path, but as another type of file.
            (
                css("About Us.html"),
                "PAGE_NAME_TAKEN About Us.html / About Us.html",
            ),
            (css("style.css"), "= style.css"),
            // With no name: `关于.html` goes by `artifact`, and is not it.
            (id(""), "+ artifact.html"),
            (id("--"), "+ artifact.html"),
        ] {
            assert_eq!(judged(&answer, &[]), is, "{answer}");
        }
        let twice = id("en-team");
        assert_eq!(
            judged(&twice, &["en/team.html"]),
            "PAGE_NAME_TAKEN en-team.html / en/team.html"
        );
        // Under a name no file, no block before and no block of the answer has.
        std::fs::write(root.join("th.html"), "old").unwrap();
        assert_eq!(judged(&id("thư"), &[]), "+ th-3.html");
        assert_eq!(judged(&id("thư"), &["th-3.html"]), "+ th-4.html");
        assert_eq!(judged(&(id("th-3") + &id("thư")), &[]), "+ th-4.html");
        assert_eq!(judged(&id("联系"), &["artifact.html"]), "+ artifact-2.html");
    }

    /// The pages are named, five of them at most.
    #[test]
    fn a_name_several_pages_have_is_no_answer() {
        let tmp = tempfile::tempdir().unwrap();
        let folders = ["de", "en", "fr", "ja", "ko", "vi"];
        let pages = Pages {
            shared: vec![SharedName {
                name: "About Us.html".into(),
                identifier: "about-us".into(),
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
        assert_eq!(read_page(root, "index.html"), PageRead::NotText);
        std::fs::remove_file(root.join("index.html")).unwrap();
        std::fs::create_dir(root.join("index.html")).unwrap();
        assert_eq!(read_page(root, "index.html"), PageRead::Unreadable);
    }

    /// A text is known by its bytes, not its name or size: a letter cut by
    /// the end of what is looked at makes no text a binary.
    #[test]
    fn a_file_to_read_is_text_by_its_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let read = |bytes: &[u8]| {
            std::fs::write(tmp.path().join("f.txt"), bytes).unwrap();
            read_text(tmp.path(), "f.txt")
        };
        let text = "\u{feff}Gi\u{e1}\r\n";
        assert_eq!(read(text.as_bytes()), PageRead::Text(text.into()));
        assert_eq!(read(b""), PageRead::Text(String::new()));
        for bytes in [&b"a\0b"[..], b"caf\xe9", b"%PDF-1.7\n", b"PK\x03\x04"] {
            assert_eq!(read(bytes), PageRead::NotText, "{bytes:?}");
        }
        // The byte 8192, where the look at the start ends, is inside a letter.
        let cut = "x".to_owned() + &"\u{e1}".repeat(5_000);
        assert_eq!(read(cut.as_bytes()), PageRead::Text(cut));
        assert_eq!(read(b"\xff\xfea\0b\0"), PageRead::NotText, "UTF-16");
        let full = "x".repeat(usize::try_from(MAX_PAGE_BYTES).unwrap());
        assert_eq!(read(full.as_bytes()), PageRead::Text(full));
        let long = "x".to_owned() + &"\u{e1}".repeat(150_000);
        assert_eq!(read(long.as_bytes()), PageRead::TooLarge);
        let mut photo = vec![b'x'; 300_000];
        photo[9] = 0;
        assert_eq!(read(&photo), PageRead::NotText);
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
