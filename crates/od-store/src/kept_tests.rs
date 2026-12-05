//! A page the store did not write, kept in its history (before a write, a
//! restore, an edit or a comment over it, or as History opens), is kept as
//! its writer was (QA-127): changed since a run of the project still going
//! started, the agent's (AI); else manual. And the version History marks
//! current is the one holding the page on disk, not the last recorded
//! (QA-128).

use crate::comment_pages::{Rebased, SlideFollow};
use crate::data_dir::DataDir;
use crate::error::StoreError;
use crate::files::agent_hook;
use crate::store::Store;
use od_contracts::{CreateProjectRequest, FileVersion, SlideAnchor, VersionSource};
use std::fs;
use std::path::PathBuf;

const PAGE: &str = "index.html";
const OUTSIDE: &str = "<p>agent v5</p>";

fn unwrap<T, E: std::fmt::Display>(res: Result<T, E>) -> T {
    res.unwrap_or_else(|e| panic!("{e}"))
}

/// The runs the store is told of ([`Store::set_live_runs`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runs {
    /// Never told (od-store alone, no daemon).
    Untold,
    /// No run going anywhere.
    None,
    /// A run going in another project only.
    Elsewhere,
    /// A run of the project started before the page changed outside.
    Before,
    /// A run of the project started after the page last changed.
    After,
}

const ALL: [Runs; 5] = [
    Runs::Untold,
    Runs::None,
    Runs::Elsewhere,
    Runs::Before,
    Runs::After,
];

impl Runs {
    /// The source a page changed outside before the store's operation
    /// is kept as.
    fn expected(self) -> VersionSource {
        if self == Self::Before {
            VersionSource::Ai
        } else {
            VersionSource::Manual
        }
    }
}

fn follow() -> SlideFollow<'static> {
    SlideFollow {
        rebase: &|_, _, _, _| Rebased::Kept,
        known: None,
    }
}

struct Case {
    store: Store,
    project: String,
    dir: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Case {
    fn new(runs: Runs) -> Self {
        let tmp = unwrap(tempfile::tempdir());
        let store = unwrap(Store::open(DataDir::new(tmp.path())));
        let (project, _) = unwrap(store.create_project(CreateProjectRequest {
            name: "p".into(),
            ..CreateProjectRequest::default()
        }));
        let dir = unwrap(store.project_root(&project)).dir;
        let id = project.id.clone();
        if runs != Runs::Untold {
            store.set_live_runs(move |p| match runs {
                Runs::Before if p == id => Some(0),
                Runs::After if p == id => Some(i64::MAX),
                Runs::Elsewhere if p != id => Some(0),
                _ => None,
            });
        }
        Self {
            store,
            project: project.id,
            dir,
            _tmp: tmp,
        }
    }

    fn write(&self, text: &str) {
        unwrap(
            self.store
                .write_file(&self.project, PAGE, text.as_bytes(), true, None),
        );
    }

    /// Written outside the store (an agent's shell, an editor).
    fn outside(&self, text: &str) {
        unwrap(fs::write(self.dir.join(PAGE), text));
    }

    fn versions(&self) -> Vec<FileVersion> {
        unwrap(self.store.list_versions(&self.project, PAGE)).versions
    }

    fn text_of(&self, v: &FileVersion) -> String {
        unwrap(self.store.read_version(&self.project, PAGE, &v.id)).1
    }

    /// The source of the version holding `text`.
    fn source_of(&self, text: &str) -> VersionSource {
        self.versions()
            .iter()
            .find(|v| self.text_of(v) == text)
            .map(|v| v.source)
            .unwrap_or_else(|| panic!("no version holds {text}"))
    }

    /// The text of the version marked current, if any.
    fn current(&self) -> Option<String> {
        let list = self.versions();
        let current: Vec<&FileVersion> = list.iter().filter(|v| v.current).collect();
        assert!(current.len() <= 1, "two versions current: {list:?}");
        current.first().map(|v| self.text_of(v))
    }

    fn id_of(&self, text: &str) -> String {
        self.versions()
            .iter()
            .find(|v| self.text_of(v) == text)
            .map(|v| v.id.clone())
            .unwrap_or_else(|| panic!("no version holds {text}"))
    }

    /// The agent writes `text` once the store is about to move its own
    /// write into place (`files::agent_hook`): found there, the page is
    /// kept again and the operation made again from it.
    fn agent_writes_meanwhile(&self, text: &'static str) {
        let path = self.dir.join(PAGE);
        agent_hook::arm(&path.clone(), 1, move || unwrap(fs::write(&path, text)));
    }
}

/// History opens on a page with no history yet (an agent's first page,
/// or an imported one): its first version is kept as its writer was.
#[test]
fn history_opened_keeps_the_page_as_its_writer_was() {
    for runs in ALL {
        let case = Case::new(runs);
        case.outside(OUTSIDE);
        assert_eq!(case.source_of(OUTSIDE), runs.expected(), "{runs:?}");
        assert_eq!(case.current().as_deref(), Some(OUTSIDE), "{runs:?}");
    }
}

/// A write over a page changed outside keeps it first, as its writer was.
#[test]
fn a_write_keeps_the_page_changed_outside_as_its_writer_was() {
    for runs in ALL {
        let case = Case::new(runs);
        case.write("<p>one</p>");
        case.outside(OUTSIDE);
        case.write("<p>mine</p>");
        assert_eq!(case.source_of(OUTSIDE), runs.expected(), "{runs:?}");
        assert_eq!(
            case.source_of("<p>mine</p>"),
            VersionSource::Manual,
            "{runs:?}"
        );
    }
}

/// A restore over a page changed outside keeps it first, as its writer
/// was (QA-127: "Agent v9" kept as Manual 11 ms before `v4 restore`).
#[test]
fn a_restore_keeps_the_page_changed_outside_as_its_writer_was() {
    for runs in ALL {
        let case = Case::new(runs);
        case.write("<p>one</p>");
        case.outside(OUTSIDE);
        let one = case.id_of("<p>one</p>");
        unwrap(case.store.restore_version(&case.project, PAGE, &one, None));
        assert_eq!(case.source_of(OUTSIDE), runs.expected(), "{runs:?}");
    }
}

/// An edit (a slide move, a source edit) over a page changed outside keeps
/// it first, as its writer was: the version its undo goes back to.
#[test]
fn an_edit_keeps_the_page_changed_outside_as_its_writer_was() {
    for runs in ALL {
        let case = Case::new(runs);
        case.write("<p>one</p>");
        case.outside(OUTSIDE);
        let (_, _, previous) = unwrap(case.store.edit_html_tracked::<StoreError>(
            &case.project,
            PAGE,
            "Edit",
            &follow(),
            |html| Ok(format!("{html}<!--edited-->")),
        ));
        assert_eq!(previous.source, runs.expected(), "{runs:?}");
        assert_eq!(case.text_of(&previous), OUTSIDE);
    }
}

/// A comment on a slide keeps the page on disk first, as its writer was.
#[test]
fn a_comment_keeps_the_page_changed_outside_as_its_writer_was() {
    const DECK: &str = "<section class=\"slide\"><h1>agent</h1></section>";
    for runs in ALL {
        let case = Case::new(runs);
        case.write("<section class=\"slide\"><h1>one</h1></section>");
        case.outside(DECK);
        let root = unwrap(case.store.root_for(&case.project));
        let anchor = SlideAnchor {
            slide: 0,
            selector: "h1".into(),
        };
        let (_, page) =
            case.store
                .place_commented(&root, &case.project, PAGE, anchor, None, &follow());
        assert!(page.is_some(), "{runs:?}: no page for the comment");
        assert_eq!(case.source_of(DECK), runs.expected(), "{runs:?}");
    }
}

/// A store operation over the page, each of the three that keeps it again
/// when an agent wrote it meanwhile (od-store invariant 18).
type Op = (&'static str, fn(&Case));

fn racing_ops() -> [Op; 3] {
    [
        ("write", |c| c.write("<p>mine</p>")),
        ("restore", |c| {
            let one = c.id_of("<p>one</p>");
            unwrap(c.store.restore_version(&c.project, PAGE, &one, None));
        }),
        ("edit", |c| {
            unwrap(c.store.edit_html_tracked::<StoreError>(
                &c.project,
                PAGE,
                "Edit",
                &follow(),
                |html| Ok(format!("{html}<!--edited-->")),
            ));
        }),
    ]
}

/// The page changed by the agent during the store's own write, restore or
/// edit (the retry of od-store invariant 18) changed just now: the agent's
/// while a run goes, else manual.
#[test]
fn a_page_changed_during_a_write_is_kept_as_its_writer_was() {
    const MEANWHILE: &str = "<p>agent meanwhile</p>";
    // A run that started "after" the page changed cannot have started
    // after a change made during the operation: only `Before` reads it as
    // the agent's, and `After` (a start in the future) does not.
    for runs in ALL {
        let ops = racing_ops();
        for (name, op) in ops {
            let case = Case::new(runs);
            case.write("<p>one</p>");
            case.write("<p>two</p>");
            case.agent_writes_meanwhile(MEANWHILE);
            op(&case);
            assert!(
                !agent_hook::armed(&case.dir.join(PAGE)),
                "{name}: the agent's write never ran"
            );
            assert_eq!(
                case.source_of(MEANWHILE),
                runs.expected(),
                "{name} {runs:?}"
            );
        }
    }
}

/// "Current" is the version holding the page on disk (QA-128), in every
/// case of {the history's current holds it, an older one does, none does,
/// the current is from before digests} × {a run going, none}.
#[test]
fn the_current_version_is_the_page_on_disk() {
    for runs in [Runs::Untold, Runs::Before] {
        // The history's current holds the page.
        let case = Case::new(runs);
        case.write("<p>one</p>");
        case.write("<p>two</p>");
        assert_eq!(case.current().as_deref(), Some("<p>two</p>"), "{runs:?}");

        // None does: the agent wrote the page since; every Restore is open.
        case.outside(OUTSIDE);
        assert_eq!(case.current(), None, "{runs:?}");
        assert_eq!(
            case.versions().len(),
            2,
            "{runs:?}: listing records nothing"
        );

        // An older one does: it is current, not the last recorded.
        case.outside("<p>one</p>");
        assert_eq!(case.current().as_deref(), Some("<p>one</p>"), "{runs:?}");

        // Two hold it (a restore of v1 is v3): the history's current.
        let one = case.id_of("<p>one</p>");
        case.write("<p>two</p>");
        let (_, restored) = unwrap(case.store.restore_version(&case.project, PAGE, &one, None));
        let list = case.versions();
        let current: Vec<&FileVersion> = list.iter().filter(|v| v.current).collect();
        assert_eq!(current.len(), 1, "{runs:?}");
        assert_eq!(current[0].id, restored.id, "{runs:?}");
        case.outside(OUTSIDE);
        case.outside("<p>one</p>");
        let list = case.versions();
        let current: Vec<&FileVersion> = list.iter().filter(|v| v.current).collect();
        assert_eq!(
            current[0].id, restored.id,
            "{runs:?}: of two alike, the history's current"
        );
    }
}

/// A history from before digests (`contentDigest` missing): its current
/// version is compared by its snapshot.
#[test]
fn a_current_version_from_before_digests_is_compared_by_its_snapshot() {
    for runs in [Runs::Untold, Runs::Before] {
        let case = Case::new(runs);
        case.write("<p>one</p>");
        let history = unwrap(fs::read_dir(case.dir.join(crate::versions::VERSION_ROOT)))
            .map(|e| unwrap(e).path())
            .find(|p| p.is_dir())
            .unwrap_or_else(|| panic!("no history folder"));
        let manifest = history.join("manifest.json");
        let mut json: serde_json::Value =
            unwrap(serde_json::from_slice(&unwrap(fs::read(&manifest))));
        for entry in json["entries"].as_array_mut().into_iter().flatten() {
            entry.as_object_mut().map(|e| e.remove("contentDigest"));
        }
        unwrap(fs::write(&manifest, unwrap(serde_json::to_vec(&json))));
        assert!(
            case.versions()[0].content_digest.is_none(),
            "the digest went"
        );

        assert_eq!(case.current().as_deref(), Some("<p>one</p>"), "{runs:?}");
        case.outside(OUTSIDE);
        assert_eq!(case.current(), None, "{runs:?}");
    }
}

/// A run that started after the page's last change on disk but before the
/// agent changed it during the store's operation: that change is the
/// run's (its time is the moment it was found, not the page's time before).
#[test]
fn a_change_during_a_write_after_the_run_started_is_the_agents() {
    const MEANWHILE: &str = "<p>agent meanwhile</p>";
    let ops = racing_ops();
    for (name, op) in ops {
        let case = Case::new(Runs::Untold);
        case.write("<p>one</p>");
        case.write("<p>two</p>");
        std::thread::sleep(std::time::Duration::from_millis(20));
        let started = crate::now_ms();
        case.store.set_live_runs(move |_| Some(started));
        case.agent_writes_meanwhile(MEANWHILE);
        op(&case);
        assert!(
            !agent_hook::armed(&case.dir.join(PAGE)),
            "{name}: the agent's write never ran"
        );
        assert_eq!(case.source_of(MEANWHILE), VersionSource::Ai, "{name}");
    }
}
