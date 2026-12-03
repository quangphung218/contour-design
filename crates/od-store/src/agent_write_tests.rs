//! An agent writes a page straight to disk (its shell: no store call, no
//! lock) between the moment a restore, an edit or a write of the store
//! read the page and the moment it moves its own bytes into place
//! ([`crate::files::agent_hook`]). What the agent wrote is never lost:
//! it is the page still (the operation is refused as a conflict) or it is
//! kept in the page's history before the page is written over.

use crate::data_dir::DataDir;
use crate::error::StoreError;
use crate::files::agent_hook;
use crate::store::Store;
use od_contracts::CreateProjectRequest;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::FileTypeExt;
use std::path::PathBuf;

const PAGE: &str = "index.html";
const AGENT: &str = "<p>agent</p>";

fn unwrap<T, E: std::fmt::Display>(res: Result<T, E>) -> T {
    res.unwrap_or_else(|e| panic!("{e}"))
}

struct Case {
    store: Store,
    project: String,
    dir: PathBuf,
    /// The version holding `<p>one</p>`; the page holds `<p>two</p>`.
    one: String,
    two: String,
    _tmp: tempfile::TempDir,
}

impl Case {
    fn new() -> Self {
        let tmp = unwrap(tempfile::tempdir());
        let store = unwrap(Store::open(DataDir::new(tmp.path())));
        let (project, _) = unwrap(store.create_project(CreateProjectRequest {
            name: "p".into(),
            ..CreateProjectRequest::default()
        }));
        let dir = unwrap(store.project_root(&project)).dir;
        let mut case = Self {
            store,
            project: project.id,
            dir,
            one: String::new(),
            two: String::new(),
            _tmp: tmp,
        };
        case.write(PAGE, "<p>one</p>");
        case.write(PAGE, "<p>two</p>");
        let versions = unwrap(case.store.list_versions(&case.project, PAGE)).versions;
        let id_of = |text: &str| {
            versions
                .iter()
                .find(|v| {
                    case.store
                        .read_version(&case.project, PAGE, &v.id)
                        .is_ok_and(|(_, t)| t == text)
                })
                .map(|v| v.id.clone())
                .unwrap_or_else(|| panic!("no version holds {text}"))
        };
        case.one = id_of("<p>one</p>");
        case.two = id_of("<p>two</p>");
        case
    }

    fn write(&self, name: &str, text: &str) {
        unwrap(
            self.store
                .write_file(&self.project, name, text.as_bytes(), true, None),
        );
    }

    /// The agent writes `bytes` at `name` once the store is about to move
    /// its own write of `name` into place.
    fn agent_writes(&self, name: &str, bytes: &'static [u8]) {
        self.agent_writes_each(name, 1, move |_| bytes.to_vec());
    }

    /// The agent writes `bytes(n)` at `name`, the `n`th of the next
    /// `times` writes of `name` by the store (it keeps writing).
    fn agent_writes_each(
        &self,
        name: &str,
        times: usize,
        mut bytes: impl FnMut(usize) -> Vec<u8> + Send + 'static,
    ) {
        let path = self.dir.join(name);
        let mut n = 0;
        agent_hook::arm(&path.clone(), times, move || {
            n += 1;
            unwrap(fs::write(&path, bytes(n)));
        });
    }

    /// The agent does `act` on the path of `name` at that moment.
    fn agent_does(&self, name: &str, act: impl FnOnce(&std::path::Path) + Send + 'static) {
        let path = self.dir.join(name);
        let mut act = Some(act);
        agent_hook::arm(&path.clone(), 1, move || {
            if let Some(act) = act.take() {
                act(&path);
            }
        });
    }

    /// The agent deletes `name` at that moment.
    fn agent_deletes(&self, name: &str) {
        self.agent_does(name, |path| unwrap(fs::remove_file(path)));
    }

    fn page(&self) -> Vec<u8> {
        fs::read(self.dir.join(PAGE)).unwrap_or_default()
    }

    /// Whether a version of the page's history holds `text`.
    fn kept(&self, text: &str) -> bool {
        unwrap(self.store.list_versions(&self.project, PAGE))
            .versions
            .iter()
            .filter_map(|v| self.store.read_version(&self.project, PAGE, &v.id).ok())
            .any(|(_, t)| t == text)
    }

    /// The agent's write ran: the case raced what it means to.
    fn raced(&self) {
        for name in [PAGE, "made.html", "style.css"] {
            assert!(
                !agent_hook::armed(&self.dir.join(name)),
                "the agent's write at {name} never ran"
            );
        }
    }
}

fn conflict<T: std::fmt::Debug>(res: Result<T, StoreError>) {
    assert!(
        matches!(res, Err(StoreError::Conflict(_))),
        "expected a conflict, got {res:?}"
    );
}

/// A restore (History, no version expected): the page is the version
/// restored, and what the agent wrote meanwhile is a version.
#[test]
fn a_restore_keeps_what_an_agent_wrote_meanwhile() {
    let case = Case::new();
    case.agent_writes(PAGE, AGENT.as_bytes());
    unwrap(
        case.store
            .restore_version(&case.project, PAGE, &case.one, None),
    );
    case.raced();
    assert!(case.kept(AGENT), "the agent's page is in no version");
    assert_eq!(case.page(), b"<p>one</p>");
}

/// An undo (restore while the page is the version expected): the page
/// moved on meanwhile, so the undo is refused and the agent's page stays.
#[test]
fn an_undo_is_refused_when_an_agent_wrote_meanwhile() {
    let case = Case::new();
    case.agent_writes(PAGE, AGENT.as_bytes());
    conflict(
        case.store
            .restore_version_if(&case.project, PAGE, &case.one, None, Some(&case.two)),
    );
    case.raced();
    assert_eq!(case.page(), AGENT.as_bytes());
}

/// A manual edit: the page moved on meanwhile, so the edit is made again
/// from the agent's page, which is kept as the version before it (the
/// edit's undo goes back to it).
#[test]
fn an_edit_is_made_again_on_what_an_agent_wrote_meanwhile() {
    let case = Case::new();
    case.agent_writes(PAGE, AGENT.as_bytes());
    let mut seen = Vec::new();
    let (_, _, previous) = unwrap(case.store.edit_html_tracked::<StoreError>(
        &case.project,
        PAGE,
        "Edit",
        &crate::comment_pages::SlideFollow {
            rebase: &|_, _, _, _| crate::comment_pages::Rebased::Kept,
            known: None,
        },
        |html| {
            seen.push(html.to_owned());
            Ok(format!("{html}<!--edited-->"))
        },
    ));
    case.raced();
    assert_eq!(seen, ["<p>two</p>", AGENT]);
    assert_eq!(case.page(), format!("{AGENT}<!--edited-->").as_bytes());
    let (_, text) = unwrap(case.store.read_version(&case.project, PAGE, &previous.id));
    assert_eq!(text, AGENT, "the edit's undo is not the agent's page");
}

/// An edit that checks the page it is made on (a slide move's tag): made
/// again on the agent's page, the check refuses, and nothing is written.
#[test]
fn an_edit_whose_check_refuses_the_agents_page_writes_nothing() {
    let case = Case::new();
    case.agent_writes(PAGE, AGENT.as_bytes());
    let res = case
        .store
        .edit_html::<StoreError>(&case.project, PAGE, "Edit", |html| {
            if html == "<p>two</p>" {
                Ok("<p>moved</p>".to_owned())
            } else {
                Err(StoreError::BadRequest("tag".into()))
            }
        });
    assert!(
        matches!(&res, Err(StoreError::BadRequest(m)) if m == "tag"),
        "{res:?}"
    );
    case.raced();
    assert_eq!(case.page(), AGENT.as_bytes());
    assert!(case.kept(AGENT), "the agent's page is in no version");
}

/// An agent that writes the page at every try: the edit gives up as a
/// conflict, and the page is the agent's last write.
#[test]
fn an_edit_gives_up_when_an_agent_keeps_writing() {
    let case = Case::new();
    case.agent_writes_each(PAGE, usize::MAX, |n| {
        format!("<p>agent {n}</p>").into_bytes()
    });
    conflict(
        case.store
            .edit_html::<StoreError>(&case.project, PAGE, "Edit", |html| {
                Ok(format!("{html}<!--edited-->"))
            }),
    );
    agent_hook::disarm(&case.dir.join(PAGE));
    assert_eq!(
        case.page(),
        format!("<p>agent {}</p>", crate::store::MOVED_TRIES).as_bytes()
    );
}

/// An edit whose page the agent deleted meanwhile writes nothing back.
#[test]
fn an_edit_writes_nothing_when_an_agent_deleted_the_page_meanwhile() {
    let case = Case::new();
    case.agent_deletes(PAGE);
    let res = case
        .store
        .edit_html::<StoreError>(&case.project, PAGE, "Edit", |html| {
            Ok(html.replace("two", "edited"))
        });
    assert!(matches!(res, Err(StoreError::FileNotFound)), "{res:?}");
    case.raced();
    assert!(
        !case.dir.join(PAGE).exists(),
        "the edit made the page again"
    );
}

/// A write over the page (the app's save, `od files write`): the page is
/// the bytes written, and what the agent wrote meanwhile is a version.
#[test]
fn a_write_keeps_what_an_agent_wrote_meanwhile() {
    let case = Case::new();
    case.agent_writes(PAGE, AGENT.as_bytes());
    case.write(PAGE, "<p>new</p>");
    case.raced();
    assert!(case.kept(AGENT), "the agent's page is in no version");
    assert_eq!(case.page(), b"<p>new</p>");
}

/// A write over a page that was not there when it looked: the agent made
/// it meanwhile, and that page is a version.
#[test]
fn a_write_keeps_a_page_an_agent_made_meanwhile() {
    let case = Case::new();
    let name = "made.html";
    case.agent_writes(name, AGENT.as_bytes());
    unwrap(
        case.store
            .write_file(&case.project, name, b"<p>new</p>", true, None),
    );
    case.raced();
    let kept = unwrap(case.store.list_versions(&case.project, name))
        .versions
        .iter()
        .filter_map(|v| case.store.read_version(&case.project, name, &v.id).ok())
        .any(|(_, t)| t == AGENT);
    assert!(kept, "the agent's page is in no version");
    assert_eq!(unwrap(fs::read(case.dir.join(name))), b"<p>new</p>");
}

/// The agent wrote bytes that are not UTF-8: no version can hold them,
/// so the write and the restore are refused and its page stays.
#[test]
fn what_an_agent_wrote_that_cannot_be_kept_is_not_written_over() {
    const RAW: &[u8] = b"<p>\xff</p>";
    let case = Case::new();
    case.agent_writes(PAGE, RAW);
    let res = case
        .store
        .write_file(&case.project, PAGE, b"<p>new</p>", true, None);
    assert!(res.is_err(), "the write went over bytes no version holds");
    case.raced();
    assert_eq!(case.page(), RAW);

    let case = Case::new();
    case.agent_writes(PAGE, RAW);
    let res = case
        .store
        .restore_version(&case.project, PAGE, &case.one, None);
    assert!(res.is_err(), "the restore went over bytes no version holds");
    case.raced();
    assert_eq!(case.page(), RAW);
}

/// An editor's save of a file that is not a page (no history): saved only
/// while the file is what its check passed on; the agent's file is
/// checked again, and a tag that no longer matches is the check's own
/// error (412: the editor keeps an unsaved copy).
#[test]
fn a_checked_save_asks_its_check_again_when_an_agent_wrote_meanwhile() {
    let case = Case::new();
    case.write("style.css", "a{}");
    case.agent_writes("style.css", b"b{}");
    let res = case.store.replace_file_if::<StoreError>(
        &case.project,
        "style.css",
        b"c{}",
        "Save",
        |now| {
            if now == b"a{}" {
                Ok(())
            } else {
                Err(StoreError::BadRequest("tag".into()))
            }
        },
    );
    assert!(
        matches!(&res, Err(StoreError::BadRequest(m)) if m == "tag"),
        "{res:?}"
    );
    case.raced();
    assert_eq!(unwrap(fs::read(case.dir.join("style.css"))), b"b{}");

    // A check that takes any file (`If-Match: *`) saves over it.
    let case = Case::new();
    case.write("style.css", "a{}");
    case.agent_writes("style.css", b"b{}");
    let mut seen = Vec::new();
    unwrap(case.store.replace_file_if::<StoreError>(
        &case.project,
        "style.css",
        b"c{}",
        "Save",
        |now| {
            seen.push(now.to_vec());
            Ok(())
        },
    ));
    case.raced();
    assert_eq!(seen, [b"a{}".to_vec(), b"b{}".to_vec()]);
    assert_eq!(unwrap(fs::read(case.dir.join("style.css"))), b"c{}");
}

/// The agent swaps the page for a link to a file outside, or for a FIFO:
/// the write cannot compare it, so it is refused, never waits on the FIFO,
/// and nothing outside is read or written.
#[cfg(unix)]
#[test]
fn a_page_swapped_for_a_link_or_a_fifo_meanwhile_is_not_written_over() {
    let case = Case::new();
    let outside = case._tmp.path().join("outside.html");
    unwrap(fs::write(&outside, "<p>two</p>"));
    let target = outside.clone();
    case.agent_does(PAGE, move |path| {
        unwrap(fs::remove_file(path));
        unwrap(std::os::unix::fs::symlink(&target, path));
    });
    let res = case
        .store
        .restore_version(&case.project, PAGE, &case.one, None);
    assert!(matches!(res, Err(StoreError::BadRequest(_))), "{res:?}");
    case.raced();
    assert_eq!(unwrap(fs::read(&outside)), b"<p>two</p>");
    assert!(unwrap(fs::symlink_metadata(case.dir.join(PAGE))).is_symlink());

    let case = Case::new();
    case.agent_does(PAGE, |path| {
        unwrap(fs::remove_file(path));
        unwrap(nix::unistd::mkfifo(path, nix::sys::stat::Mode::S_IRWXU));
    });
    let res = case
        .store
        .edit_html::<StoreError>(&case.project, PAGE, "Edit", |html| Ok(html.to_owned()));
    assert!(matches!(res, Err(StoreError::BadRequest(_))), "{res:?}");
    case.raced();
    assert!(
        unwrap(fs::symlink_metadata(case.dir.join(PAGE)))
            .file_type()
            .is_fifo()
    );
}
