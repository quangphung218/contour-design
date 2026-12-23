use crate::comment_pages::{Around, SlideFollow, history_current};
use crate::data_dir::DataDir;
use crate::db;
use crate::error::{Result, StoreError};
use crate::files::Removal;
use crate::files::{self, Over, ProjectRoot};
use crate::paths::{is_html_name, is_safe_id, validate_project_path};
use crate::versions::{self, NewVersion};
use od_contracts::{
    CreateProjectRequest, CreateVersionRequest, DuplicateProjectResponse, FileVersion,
    FileVersionsResponse, Project, ProjectFile, ProjectManifest, PromptSource,
    UpdateProjectRequest, UploadedFile, VersionSource,
};
use od_fs::trash::Bin;
use rusqlite::Connection;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Relative path of the self-describing manifest inside each project.
pub const PROJECT_MANIFEST_PATH: &str = ".open-design/project.json";

const MAX_NAME_CHARS: usize = 160;

/// A project being made off the list: `<data>/projects/.copying-<id>`,
/// renamed to `<id>` in the transaction that adds its row (#439).
const STAGING_PREFIX: &str = ".copying-";

/// In a staged project until its row is committed: a `<id>` folder that
/// holds it and has no row is a copy cut short between the rename and the
/// commit ([`Store::sweep_unfinished_copies`]).
const STAGED_MARK: &str = ".contour-copying";

/// A project name as stored: control characters out (a line break or a
/// tab as a space), trimmed, at most [`MAX_NAME_CHARS`]; `None` when
/// nothing is left (#443).
fn clean_name(raw: &str) -> Option<String> {
    let kept: String = raw
        .chars()
        .filter_map(|c| match c {
            c if c.is_control() && c.is_whitespace() => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect();
    let name = truncate_chars(kept.trim(), MAX_NAME_CHARS);
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

/// How a new project gets its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Naming {
    /// As asked.
    Given,
    /// As asked, with ` (2)`, ` (3)`… when a project has it: chosen in the
    /// transaction that adds the row, so two copies at once never share one.
    FreeCopy,
}

/// Counts a long store task while it runs ([`Store::long_work_running`]).
struct Working<'a>(&'a AtomicUsize);

impl Drop for Working<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Project metadata plus files on disk. Thread-safe; every method blocks, so
/// async callers should use `spawn_blocking`.
#[derive(Debug)]
pub struct Store {
    data: DataDir,
    conn: Mutex<Connection>,
    /// Serializes version-history read-modify-write cycles.
    versions_lock: Mutex<()>,
    /// The daemon is closing: a copy in progress stops ([`Self::stop_long_work`]).
    stopping: AtomicBool,
    /// Copies in progress ([`Self::long_work_running`]).
    long_work: AtomicUsize,
    /// Where a delete the user asked for goes (#449): the system's trash,
    /// or what `OD_TRASH_DIR` names ([`default_bin`]).
    bin: Arc<dyn Bin>,
    /// When the earliest run still going in a project started
    /// ([`Self::set_live_runs`]): a page kept before a write is the agent's
    /// when it changed since ([`Self::kept`], QA-127).
    live_runs: std::sync::RwLock<Option<LiveRuns>>,
    /// Whether a turn from before `messages.run_incomplete` left work, as
    /// its events said the last time the Projects poll read them (#522):
    /// message id → left work. A finished turn's events never change, so
    /// each is read once; only the turns the last poll showed are kept.
    pub(crate) leftover_read: Mutex<std::collections::HashMap<String, bool>>,
    /// The most a turn's checkpoint may hold its run back at the start
    /// ([`crate::checkpoints::BUDGET`]; tests set it, #525).
    pub(crate) checkpoint_budget: std::time::Duration,
}

/// What [`Store::set_live_runs`] was given: the start (ms since the epoch)
/// of the earliest run of a project that has not ended, `None` when none.
#[derive(Clone)]
struct LiveRuns(Arc<StartedFn>);

/// The question [`LiveRuns`] holds: a project's id → its earliest run's start.
type StartedFn = dyn Fn(&str) -> Option<i64> + Send + Sync;

impl std::fmt::Debug for LiveRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveRuns")
    }
}

/// The trash of a store just opened: `OD_TRASH_DIR` when set; in a test
/// build (the feature `test-trash`, taken only as a dev-dependency) a
/// folder in the data dir, so no test puts a file in the user's Trash;
/// else the system's.
fn default_bin(data: &DataDir) -> Arc<dyn Bin> {
    if std::env::var_os(od_fs::trash::TRASH_DIR_ENV).is_none()
        && (cfg!(test) || cfg!(feature = "test-trash"))
    {
        return Arc::new(od_fs::trash::FolderBin::new(data.root().join(TEST_TRASH)));
    }
    od_fs::trash::from_env()
}

/// The folder in the data dir a test build's deletes go to.
pub const TEST_TRASH: &str = "test-trash";

impl Store {
    /// Creates the data layout and opens the database.
    ///
    /// # Errors
    /// Filesystem or SQLite errors.
    pub fn open(data: DataDir) -> Result<Self> {
        data.ensure()?;
        let conn = db::open(&data.db_path())?;
        let bin = default_bin(&data);
        let store = Self {
            bin,
            data,
            conn: Mutex::new(conn),
            versions_lock: Mutex::new(()),
            stopping: AtomicBool::new(false),
            long_work: AtomicUsize::new(0),
            live_runs: std::sync::RwLock::new(None),
            leftover_read: Mutex::new(std::collections::HashMap::new()),
            checkpoint_budget: crate::checkpoints::BUDGET,
        };
        // Images a page write took but never put in its page (the daemon
        // stopped first) are drafts again, before the sweep looks.
        if let Err(e) = store.with_conn(|c| Ok(crate::drafts::give_back_unwritten(c)?)) {
            tracing::warn!(error = %e, "cannot give back draft images held by a write cut short");
        }
        // Images of drafts a page never released (it crashed) go after a
        // day; the projects opened meanwhile already leave them out.
        if let Err(e) = store.sweep_draft_uploads(crate::drafts::DRAFT_MAX_AGE_MS) {
            tracing::warn!(error = %e, "cannot sweep old draft images");
        }
        // What a write of the memory files cut short left (a temp file).
        if let Err(e) = crate::memory_index::MemoryFiles::in_data_dir(store.data.root()).recover() {
            tracing::warn!(error = %e, "memory folder not recovered");
        }
        Ok(store)
    }

    #[must_use]
    pub fn data_dir(&self) -> &DataDir {
        &self.data
    }

    /// Sends the user's deletes to `bin` from now on (tests: a
    /// [`od_fs::trash::NoBin`], a [`od_fs::trash::FolderBin`]).
    #[must_use]
    pub fn with_bin(mut self, bin: Arc<dyn Bin>) -> Self {
        self.bin = bin;
        self
    }

    /// Gives a turn's checkpoint at most `budget` before its run starts
    /// (tests: none, to see a turn go on without one).
    #[must_use]
    pub fn with_checkpoint_budget(mut self, budget: std::time::Duration) -> Self {
        self.checkpoint_budget = budget;
        self
    }

    /// Whether a run of `project_id` is going now, as the daemon told
    /// ([`Self::set_live_runs`]; none told: no).
    pub(crate) fn run_going(&self, project_id: &str) -> bool {
        let live = self
            .live_runs
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        live.and_then(|f| (f.0)(project_id)).is_some()
    }

    /// Where a delete the user asked for goes.
    pub(crate) fn bin(&self) -> &dyn Bin {
        &*self.bin
    }

    /// Tells the store how to learn when the earliest run still going in a
    /// project started (`None`: no run going there). The daemon's router
    /// sets it from its run registry; set again, the last one holds. With
    /// none, every page kept is [`manual`].
    pub fn set_live_runs(&self, started: impl Fn(&str) -> Option<i64> + Send + Sync + 'static) {
        *self
            .live_runs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(LiveRuns(Arc::new(started)));
    }

    /// The version a page found on disk is kept as before the store writes
    /// over it, or as History opens (QA-127). The store did not write it
    /// (its own writes are recorded as they land), so it came from outside:
    /// changed (`mtime_ms`) since a run of the project still going started,
    /// it is that run's agent's, an AI version; else (an import, an editor
    /// outside the app with no run going) a manual one, as in the original
    /// app. An editor outside used during a turn reads as the agent: the
    /// disk does not say who wrote.
    pub(crate) fn kept(&self, project_id: &str, mtime_ms: f64) -> NewVersion {
        let live = self
            .live_runs
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        #[allow(clippy::cast_precision_loss)] // ms since 1970 fit an f64 exactly
        let agents = live
            .and_then(|f| (f.0)(project_id))
            .is_some_and(|started| mtime_ms >= started as f64);
        if agents {
            NewVersion {
                source: Some(VersionSource::Ai),
                ..NewVersion::default()
            }
        } else {
            manual()
        }
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // A panic while holding the lock leaves SQLite consistent (each
        // statement is atomic), so recovering the guard is safe.
        self.conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn versions_guard(&self) -> MutexGuard<'_, ()> {
        self.versions_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether another holder has [`Self::versions_guard`] now (a test
    /// checks a batch keeps it).
    #[cfg(test)]
    pub(crate) fn versions_busy(&self) -> bool {
        self.versions_lock.try_lock().is_err()
    }

    /// Asks the long tasks in progress (a duplicate, a ZIP import) to stop
    /// at their next file and remove what they made: the daemon is closing
    /// and must not wait for them (#439). New ones stop at once.
    pub fn stop_long_work(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }

    /// Whether a long task still runs (it may be removing what it made).
    #[must_use]
    pub fn long_work_running(&self) -> bool {
        self.long_work.load(Ordering::SeqCst) > 0
    }

    /// For a long task, before each step: an error once the daemon closes.
    ///
    /// # Errors
    /// [`StoreError::Io`] (`Interrupted`) after [`Self::stop_long_work`].
    pub fn keep_going(&self) -> Result<()> {
        if self.stopping.load(Ordering::SeqCst) {
            return Err(StoreError::Io(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "Contour is closing; the project was not made",
            )));
        }
        Ok(())
    }

    fn working(&self) -> Working<'_> {
        self.long_work.fetch_add(1, Ordering::SeqCst);
        Working(&self.long_work)
    }

    /// Runs `f` with the raw connection. For tests and future crates.
    pub fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        f(&self.conn())
    }

    /// # Errors
    /// SQLite errors.
    pub fn list_projects(&self) -> Result<Vec<Project>> {
        db::list_projects(&self.conn())
    }

    /// [`Self::list_projects`] with each project's cover file
    /// ([`Project::entry_file`]) filled in.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn list_projects_with_entry(&self) -> Result<Vec<Project>> {
        let mut projects = self.list_projects()?;
        for p in &mut projects {
            let preferred = p.metadata.as_ref().and_then(|m| m.entry_file.clone());
            p.entry_file = self
                .project_root(p)
                .ok()
                .and_then(|root| root.cover_html(preferred.as_deref()));
        }
        Ok(projects)
    }

    /// # Errors
    /// [`StoreError::ProjectNotFound`] or SQLite errors.
    pub fn get_project(&self, id: &str) -> Result<Project> {
        if !is_safe_id(id) {
            return Err(StoreError::ProjectNotFound);
        }
        db::get_project(&self.conn(), id)?.ok_or(StoreError::ProjectNotFound)
    }

    /// Where the project's files live: its import folder, or
    /// `<data>/projects/<id>`.
    ///
    /// # Errors
    /// [`StoreError::InvalidId`] for an unsafe id.
    pub fn project_root(&self, project: &Project) -> Result<ProjectRoot> {
        if let Some(base) = project
            .metadata
            .as_ref()
            .and_then(|m| m.base_dir.as_deref())
            .map(Path::new)
            .filter(|p| p.is_absolute())
        {
            return Ok(ProjectRoot {
                dir: base.to_path_buf(),
                imported: true,
            });
        }
        if !is_safe_id(&project.id) {
            return Err(StoreError::InvalidId);
        }
        Ok(ProjectRoot {
            dir: self.data.projects_dir().join(&project.id),
            imported: false,
        })
    }

    fn write_manifest(&self, project: &Project) -> Result<()> {
        let root = self.project_root(project)?;
        if root.imported && !root.dir.is_dir() {
            // Never recreate a user folder (spec 3.2). SQLite stays the source
            // of truth; the manifest is rewritten on the next update.
            tracing::warn!(project = %project.id, "imported project folder is missing; manifest not written");
            return Ok(());
        }
        // The agent can make the folder a link (to one outside the
        // project): nothing is written there. SQLite stays the source of
        // truth.
        if crate::paths::through_link(
            &root.dir,
            PROJECT_MANIFEST_PATH
                .rsplit_once('/')
                .map_or(PROJECT_MANIFEST_PATH, |(dir, _)| dir),
        ) {
            tracing::warn!(project = %project.id, "the project's manifest folder is a link; manifest not written");
            return Ok(());
        }
        let manifest = ProjectManifest::from(project);
        let bytes = serde_json::to_vec_pretty(&manifest)?;
        // Through a temp file and a rename: a link at the manifest is
        // replaced, never written through; the folder is opened with no
        // link followed (one swapped in since the check is refused).
        root.ensure_exists()?;
        files::replace_atomic(&root.dir, PROJECT_MANIFEST_PATH, &bytes)
            .map_err(|e| e.in_folder(&root.dir))
    }

    /// Creates the row, a first conversation, the folder and its manifest.
    ///
    /// `metadata.baseDir` is accepted here (folder import); the HTTP layer
    /// rejects it from clients.
    ///
    /// # Errors
    /// [`StoreError::BadRequest`] for an empty name or unsafe/duplicate id.
    pub fn create_project(&self, req: CreateProjectRequest) -> Result<(Project, String)> {
        self.create_project_by(req, true)
    }

    /// [`Self::create_project`] for an automation's run: neither a setup
    /// step nor counted in Your usage ([`crate::usage::UsageMark::Automated`]).
    ///
    /// # Errors
    /// As [`Self::create_project`].
    pub fn create_automation_project(
        &self,
        req: CreateProjectRequest,
    ) -> Result<(Project, String)> {
        let (project, cid) = self.create_project_by(req, false)?;
        self.mark_usage(&project.id, crate::usage::UsageMark::Automated)?;
        Ok((project, cid))
    }

    /// `by_person`: someone made it, so it can be their first project
    /// (setup step [`od_contracts::SetupStep::Project`]).
    fn create_project_by(
        &self,
        req: CreateProjectRequest,
        by_person: bool,
    ) -> Result<(Project, String)> {
        self.insert_project(req, by_person, Naming::Given, None)
    }

    /// Adds the project's row and its folder in one transaction. `staged`:
    /// the name of a full folder in `projects/` ([`Self::create_project_staged`]),
    /// renamed to the project's own before the commit; else the folder is
    /// made empty.
    fn insert_project(
        &self,
        req: CreateProjectRequest,
        by_person: bool,
        naming: Naming,
        staged: Option<&str>,
    ) -> Result<(Project, String)> {
        let Some(name) = clean_name(&req.name) else {
            return Err(StoreError::BadRequest("name required".to_owned()));
        };
        let id = match req.id {
            Some(id) if is_safe_id(&id) => id,
            Some(_) => return Err(StoreError::BadRequest("invalid project id".to_owned())),
            None => new_id(),
        };
        let conversation_id = match req.conversation_id {
            Some(cid) if is_safe_id(&cid) => cid,
            Some(_) => return Err(StoreError::BadRequest("invalid conversation id".to_owned())),
            None => new_id(),
        };
        let now = crate::now_ms();
        let mut project = Project {
            id,
            name,
            skill_id: non_empty(req.skill_id),
            design_system_id: non_empty(req.design_system_id),
            pending_prompt: non_empty(req.pending_prompt),
            metadata: req.metadata,
            custom_instructions: non_empty(req.custom_instructions),
            created_at: now,
            updated_at: now,
            entry_file: None,
        };
        let root = self.project_root(&project)?;
        {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            if db::get_project(&tx, &project.id)?.is_some() {
                return Err(StoreError::BadRequest(
                    "project id already exists".to_owned(),
                ));
            }
            if naming == Naming::FreeCopy {
                let taken: Vec<String> = db::list_projects(&tx)?
                    .into_iter()
                    .map(|p| p.name)
                    .collect();
                project.name = free_copy_name(&project.name, &taken);
            }
            db::insert_project(&tx, &project)?;
            db::insert_conversation(&tx, &conversation_id, &project.id, now)?;
            // The media library is made on its own; it is nobody's first project.
            let media = project.metadata.as_ref().and_then(|m| m.intent.as_deref())
                == Some("media-library");
            if by_person && !media {
                crate::setup::insert(&tx, od_contracts::SetupStep::Project, now)?;
            }
            match staged {
                // The copy goes in place with its row: one never without
                // the other, but for a crash between (the mark tells).
                Some(staged) => od_fs::at::rename(
                    &self.data.projects_dir(),
                    Path::new(staged),
                    Path::new(&project.id),
                )?,
                None => root.ensure_exists()?,
            }
            // The manifest goes first: a folder that cannot be written to
            // (read-only, full disk) rolls the row back instead of leaving
            // a half project (QA-028).
            let done = self.write_manifest(&project).and_then(|()| {
                #[cfg(test)]
                test_hooks::before_commit(&project.id)?;
                Ok(tx.commit()?)
            });
            if let Err(err) = done {
                if !root.imported {
                    // Only the folder made (or moved) just above; never a
                    // user folder.
                    let _ =
                        od_fs::at::remove_tree(&self.data.projects_dir(), Path::new(&project.id));
                }
                return Err(err);
            }
        }
        if staged.is_some()
            && let Err(e) = od_fs::at::remove_file(&root.dir, Path::new(STAGED_MARK))
        {
            tracing::warn!(project = %project.id, error = %e, "the copy's mark stays");
        }
        Ok((project, conversation_id))
    }

    /// Makes a project off the list: `fill` writes its files into a hidden
    /// folder (`projects/.copying-<id>`, with the `*_staged` writes of
    /// [`files`], no sync per file) and may still change the request (its
    /// entry file); the folder is flushed once, then renamed into place in
    /// the transaction that adds the row (#439). Until then the project is
    /// in no list; a failure, or [`Self::stop_long_work`], removes the
    /// folder. A crash leaves it to [`Self::sweep_unfinished_copies`].
    ///
    /// # Errors
    /// `fill`'s, I/O, SQLite, or the stop's.
    pub fn create_project_staged<T>(
        &self,
        req: CreateProjectRequest,
        fill: impl FnOnce(&ProjectRoot, &mut CreateProjectRequest) -> Result<T>,
    ) -> Result<(Project, String, T)> {
        self.create_staged(req, true, Naming::Given, fill)
    }

    fn create_staged<T>(
        &self,
        mut req: CreateProjectRequest,
        by_person: bool,
        naming: Naming,
        fill: impl FnOnce(&ProjectRoot, &mut CreateProjectRequest) -> Result<T>,
    ) -> Result<(Project, String, T)> {
        let _working = self.working();
        self.keep_going()?;
        if clean_name(&req.name).is_none() {
            return Err(StoreError::BadRequest("name required".to_owned()));
        }
        let id = match req.id.take() {
            Some(id) if is_safe_id(&id) => id,
            Some(_) => return Err(StoreError::BadRequest("invalid project id".to_owned())),
            None => new_id(),
        };
        req.id = Some(id.clone());
        let projects = self.data.projects_dir();
        let staged = format!("{STAGING_PREFIX}{id}");
        // Made new (`mkdir`), never one there already, and the mark in it
        // opened from it: nothing written through a link.
        let top = od_fs::at::Dir::open(&projects, Path::new(""))?;
        top.make_dir(std::ffi::OsStr::new(&staged))?;
        let remove = || {
            if let Err(e) = top.remove_tree(std::ffi::OsStr::new(&staged)) {
                tracing::warn!(error = %e, "removing a copy that did not finish");
            }
        };
        let root = ProjectRoot {
            dir: projects.join(&staged),
            imported: false,
        };
        let filled = top
            .child(std::ffi::OsStr::new(&staged))
            .and_then(|dir| dir.new_file(std::ffi::OsStr::new(STAGED_MARK)))
            .map_err(StoreError::from)
            .and_then(|_| fill(&root, &mut req))
            .and_then(|out| {
                self.keep_going()?;
                files::flush_staged(&root.dir)?;
                Ok(out)
            });
        let out = match filled {
            Ok(out) => out,
            Err(e) => {
                remove();
                return Err(e);
            }
        };
        match self.insert_project(req, by_person, naming, Some(&staged)) {
            Ok((project, conversation_id)) => Ok((project, conversation_id, out)),
            Err(e) => {
                // Not renamed yet (refused before): still under its name.
                if fs::symlink_metadata(&root.dir).is_ok() {
                    remove();
                }
                Err(e)
            }
        }
    }

    /// At start-up, holding the data folder's lock: removes the copies a
    /// crash cut short ([`Self::create_project_staged`]): every
    /// `projects/.copying-*`, and a project folder that holds the copy's
    /// mark but has no row. Returns how many went.
    ///
    /// # Errors
    /// When `projects/` cannot be listed, or SQLite errors.
    pub fn sweep_unfinished_copies(&self) -> Result<usize> {
        let projects = self.data.projects_dir();
        let top = match od_fs::at::Dir::open(&projects, Path::new("")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            other => other?,
        };
        let mut removed = 0;
        for entry in fs::read_dir(&projects)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let cut_short = if name.starts_with(STAGING_PREFIX) {
                true
            } else {
                // A real folder (not a link) holding the mark, no row.
                entry.file_type()?.is_dir()
                    && is_safe_id(&name)
                    && fs::symlink_metadata(entry.path().join(STAGED_MARK)).is_ok()
                    && db::get_project(&self.conn(), &name)?.is_none()
            };
            if cut_short {
                match top.remove_tree(std::ffi::OsStr::new(&name)) {
                    Ok(()) => removed += 1,
                    Err(e) => tracing::warn!(folder = %name, error = %e, "a copy cut short stays"),
                }
            }
        }
        Ok(removed)
    }

    /// # Errors
    /// [`StoreError::ProjectNotFound`], [`StoreError::BadRequest`] for an
    /// empty name or a `baseDir` change.
    pub fn update_project(&self, id: &str, patch: UpdateProjectRequest) -> Result<Project> {
        let mut project = self.get_project(id)?;
        if let Some(name) = patch.name {
            let Some(name) = clean_name(&name) else {
                return Err(StoreError::BadRequest("name required".to_owned()));
            };
            project.name = name;
        }
        if let Some(v) = patch.skill_id {
            project.skill_id = non_empty(v);
        }
        if let Some(v) = patch.design_system_id {
            project.design_system_id = non_empty(v);
        }
        if let Some(v) = patch.pending_prompt {
            project.pending_prompt = non_empty(v);
        }
        if let Some(v) = patch.custom_instructions {
            project.custom_instructions = non_empty(v);
        }
        if let Some(metadata) = patch.metadata {
            let old_base = project.metadata.as_ref().and_then(|m| m.base_dir.clone());
            let new_base = metadata.as_ref().and_then(|m| m.base_dir.clone());
            if old_base != new_base {
                return Err(StoreError::BadRequest(
                    "baseDir can only be set by folder import".to_owned(),
                ));
            }
            project.metadata = metadata;
        }
        // `updated_at` orders Recent projects by the user's last send
        // (`mark_project_sent`): a rename or a metadata change keeps it,
        // and the reply carries the stored value, not the one read above.
        project.updated_at =
            db::update_project(&self.conn(), &project)?.ok_or(StoreError::ProjectNotFound)?;
        self.write_manifest(&project)?;
        Ok(project)
    }

    /// Records that the user sent a turn in project `id` at `at` (epoch
    /// ms), which moves it up Recent projects. Never moves it back: a
    /// queued message sent late keeps the time it was queued.
    ///
    /// # Errors
    /// [`StoreError::ProjectNotFound`] or SQLite errors.
    pub fn mark_project_sent(&self, id: &str, at: i64) -> Result<()> {
        if !db::mark_project_sent(&self.conn(), id, at)? {
            return Err(StoreError::ProjectNotFound);
        }
        Ok(())
    }

    /// Deletes a project the user asked to: a managed one's folder goes to
    /// the trash first, then its row (a trash that cannot take it is
    /// [`StoreError::TrashUnavailable`], the project still listed). An
    /// imported folder belongs to the user and stays where it is; only the
    /// row goes.
    ///
    /// # Errors
    /// [`StoreError::ProjectNotFound`], [`StoreError::TrashUnavailable`] or
    /// I/O errors.
    pub fn delete_project(&self, id: &str) -> Result<()> {
        self.delete_project_as(id, Removal::Trash(&*self.bin))
    }

    /// [`Self::delete_project`], a managed folder deleted for good: the user
    /// said so once the trash could not take it, or the app removes a
    /// project it made itself and could not finish.
    ///
    /// # Errors
    /// [`StoreError::ProjectNotFound`] or I/O errors.
    pub fn delete_project_permanently(&self, id: &str) -> Result<()> {
        self.delete_project_as(id, Removal::Permanent)
    }

    fn delete_project_as(&self, id: &str, how: Removal<'_>) -> Result<()> {
        let project = self.get_project(id)?;
        let root = self.project_root(&project)?;
        // A turn's checkpoint (its start, or its end once the run stopped)
        // writes in the folder under this lock: the delete waits for it,
        // and one taken after finds no project (#525).
        let lock = crate::checkpoints::project_lock(&root.dir);
        let _held = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let removed = self.delete_project_folder(id, &root, how);
        if removed.is_ok() {
            // Its turns' checkpoints are the app's data (#565): gone with it.
            self.remove_checkpoints(id);
        }
        removed
    }

    fn delete_project_folder(&self, id: &str, root: &ProjectRoot, how: Removal<'_>) -> Result<()> {
        if root.imported {
            db::delete_project(&self.conn(), id)?;
            return Ok(());
        }
        match how {
            Removal::Permanent => {
                db::delete_project(&self.conn(), id)?;
                match fs::remove_dir_all(&root.dir) {
                    Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                        return Err(err.into());
                    }
                    _ => {}
                }
            }
            Removal::Trash(bin) => {
                // The folder first: a trash that cannot take it leaves the
                // project as it was. A folder gone already (a delete whose
                // row could not go) lets the row go now.
                let projects = self.data.projects_dir();
                match od_fs::trash::to_trash(&projects, Path::new(id), bin) {
                    Ok(()) => {}
                    Err(od_fs::trash::TrashError::Unavailable(err)) => {
                        tracing::info!(project = %id, error = %err, "the trash cannot take the project");
                        return Err(StoreError::TrashUnavailable);
                    }
                    Err(od_fs::trash::TrashError::Failed(err))
                        if err.kind() == std::io::ErrorKind::NotFound => {}
                    // Its folder a link (an agent's shell made it one): the
                    // link goes, never what it points at.
                    Err(od_fs::trash::TrashError::Failed(err))
                        if err.kind() == std::io::ErrorKind::InvalidInput =>
                    {
                        od_fs::at::remove_file(&projects, Path::new(id))
                            .map_err(StoreError::from_file_io)?;
                    }
                    Err(od_fs::trash::TrashError::Failed(err)) => return Err(err.into()),
                }
                db::delete_project(&self.conn(), id)?;
            }
        }
        Ok(())
    }

    /// Copies the project's files ([`files::files_to_copy`]) under their own
    /// names and every page's version history (not the chat) into a new managed project, named `name` or `Copy of <name>`,
    /// with ` (2)`, ` (3)`… added when a project has that name already.
    ///
    /// # Errors
    /// [`StoreError::ProjectNotFound`] or I/O errors; a half-made copy is
    /// removed.
    pub fn duplicate_project(
        &self,
        id: &str,
        name: Option<&str>,
    ) -> Result<DuplicateProjectResponse> {
        let source = self.get_project(id)?;
        let source_root = self.project_root(&source)?;
        let wanted = name
            .and_then(clean_name)
            .unwrap_or_else(|| format!("Copy of {}", source.name.trim()));
        let mut metadata = source.metadata.clone();
        if let Some(m) = metadata.as_mut() {
            m.base_dir = None;
            m.imported_from = None;
        }
        let req = CreateProjectRequest {
            id: None,
            name: wanted,
            skill_id: source.skill_id.clone(),
            design_system_id: source.design_system_id.clone(),
            pending_prompt: None,
            metadata,
            custom_instructions: source.custom_instructions.clone(),
            conversation_id: None,
        };
        // Images of comments not sent yet are no part of the project.
        let drafts = self.unclaimed_draft_uploads(id)?;
        let copy = |target_root: &ProjectRoot, _: &mut CreateProjectRequest| {
            let copied = self.copy_files(&source_root, target_root, &drafts)?;
            self.keep_going()?;
            // The pages' version history comes along; the chat does not.
            let _guard = self.versions_guard();
            versions::copy_histories(
                &source_root.dir,
                &target_root.dir,
                versions::MAX_HISTORY_COPY_BYTES,
            )?;
            Ok(copied)
        };
        let (project, conversation_id, (copied_files, left_out)) =
            self.create_staged(req, true, Naming::FreeCopy, copy)?;
        if let Err(err) = self.mark_usage(&project.id, crate::usage::UsageMark::Copied) {
            let _ = self.delete_project_permanently(&project.id);
            return Err(err);
        }
        Ok(DuplicateProjectResponse {
            project,
            conversation_id,
            copied_files,
            left_out: od_contracts::left_out::LeftOut::of(left_out.into_names()),
        })
    }

    /// The files of a duplicate, but the images in `drafts`, into the
    /// staged `target`: the names copied, and what was left out.
    fn copy_files(
        &self,
        source: &ProjectRoot,
        target: &ProjectRoot,
        drafts: &std::collections::HashSet<String>,
    ) -> Result<(Vec<String>, files::LeftPaths)> {
        let list = files::files_to_copy(source)?;
        // Before the first byte: `target` or `build` can hold gigabytes.
        files::room_for(&target.dir, list.bytes())?;
        #[cfg(test)]
        test_hooks::listed(&source.dir);
        let mut left = list.left_out;
        let mut copied = Vec::new();
        // The sidecars made again, each from its file's manifest.
        let mut sidecars = std::collections::HashSet::new();
        let mut names = files::StagedNames::default();
        for file in list.files {
            if drafts.contains(&file.name) {
                continue;
            }
            self.keep_going()?;
            // A name no project path can be (`a\b.css`): told.
            if validate_project_path(&file.name).ok().as_deref() != Some(file.name.as_str()) {
                left.files.push(file.name);
                continue;
            }
            let mut bytes = Vec::new();
            match files::open_to_copy(source, &file.name) {
                Ok(Some(mut open)) => {
                    std::io::Read::read_to_end(&mut open, &mut bytes)
                        .map_err(StoreError::from_read_io)?;
                }
                // Not there since the list was made: deleted, its folder
                // renamed (it is in the project still), or made a link.
                // Which one cannot be known, so it is always told.
                Ok(None) => {
                    left.files.push(file.name);
                    continue;
                }
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                    left.files.push(file.name);
                    continue;
                }
                Err(err) => return Err(StoreError::from_read_io(err)),
            }
            let manifest = file.artifact_manifest.as_ref();
            match files::write_file_staged(target, &mut names, &file.name, &bytes, manifest) {
                Ok(_) => {
                    if manifest.is_some() {
                        sidecars.insert(format!("{}{}", file.name, files::ARTIFACT_SUFFIX));
                    }
                    copied.push(file.name);
                }
                // `Logo.png` beside `logo.png`, or a file `Vendor` beside
                // the folder `vendor` (Linux): one name for the app, so the
                // second is told, never written over the first.
                Err(StoreError::FileExists) => left.files.push(file.name),
                Err(StoreError::BadRequest(_) | StoreError::Io(_))
                    if names.as_on_disk(&file.name) != file.name =>
                {
                    left.files.push(file.name);
                }
                Err(err) => return Err(err),
            }
            #[cfg(test)]
            test_hooks::file_copied(self);
        }
        // One with no file beside it, too large, or no JSON object.
        let lost = std::mem::take(&mut left.sidecars).into_iter();
        left.files.extend(lost.filter(|s| !sidecars.contains(s)));
        Ok((copied, left))
    }

    pub(crate) fn root_for(&self, project_id: &str) -> Result<ProjectRoot> {
        self.project_root(&self.get_project(project_id)?)
    }

    /// # Errors
    /// [`StoreError::ProjectNotFound`] or I/O errors.
    pub fn list_files(&self, project_id: &str) -> Result<Vec<ProjectFile>> {
        files::list_files(&self.root_for(project_id)?)
    }

    /// Reads the project's text files for a search
    /// ([`crate::search::scan_text_files`]). Only finding the project
    /// touches the database; the reads hold no lock.
    ///
    /// # Errors
    /// [`StoreError::ProjectNotFound`], or the project folder cannot be listed.
    pub fn scan_text_files<T: Send>(
        &self,
        project_id: &str,
        cancel: &std::sync::atomic::AtomicBool,
        workers: usize,
        stop_after: usize,
        scan: &crate::search::ScanFile<'_, T>,
    ) -> Result<crate::search::Scanned<T>> {
        let root = self.root_for(project_id)?;
        crate::search::scan_text_files(&root, cancel, workers, stop_after, scan)
    }

    /// # Errors
    /// Project, path or I/O errors.
    pub fn read_file(&self, project_id: &str, name: &str) -> Result<(ProjectFile, Vec<u8>)> {
        files::read_file(&self.root_for(project_id)?, name)
    }

    /// Resolves a file for streaming without reading it.
    ///
    /// # Errors
    /// Project, path or I/O errors.
    pub fn stat_file(&self, project_id: &str, name: &str) -> Result<(ProjectFile, PathBuf)> {
        files::stat_file(&self.root_for(project_id)?, name)
    }

    /// # Errors
    /// Project, path, conflict or I/O errors.
    pub fn write_file(
        &self,
        project_id: &str,
        name: &str,
        bytes: &[u8],
        overwrite: bool,
        artifact_manifest: Option<&Value>,
    ) -> Result<ProjectFile> {
        self.write_file_followed(project_id, name, bytes, overwrite, artifact_manifest, None)
    }

    /// [`Self::write_file`] by a write the daemon sees (`od files write`):
    /// the comments on the slides of the page it writes over follow it,
    /// each from its own page, under the same lock ([`Self::follow_comments`]).
    ///
    /// # Errors
    /// As [`Self::write_file`].
    pub fn write_file_seen(
        &self,
        project_id: &str,
        name: &str,
        bytes: &[u8],
        overwrite: bool,
        artifact_manifest: Option<&Value>,
        follow: &SlideFollow<'_>,
    ) -> Result<ProjectFile> {
        self.write_file_followed(
            project_id,
            name,
            bytes,
            overwrite,
            artifact_manifest,
            Some(follow),
        )
    }

    fn write_file_followed(
        &self,
        project_id: &str,
        name: &str,
        bytes: &[u8],
        overwrite: bool,
        artifact_manifest: Option<&Value>,
        follow: Option<&SlideFollow<'_>>,
    ) -> Result<ProjectFile> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        // As the file is written: over `Logo.png` when sent as `logo.png`.
        let safe = crate::paths::sanitize_path(name)
            .ok()
            .map(|safe| crate::paths::as_on_disk(&root.dir, &safe));
        let existed = overwrite
            && safe
                .as_deref()
                .is_some_and(|safe| files::stat_file(&root, safe).is_ok());
        if let Some(safe) = &safe
            && records_version(safe, bytes)
        {
            versions::refuse_linked_history(&root.dir, safe)?;
        }
        let mut before = match &safe {
            Some(safe) if existed => self.away_before(&root, safe),
            _ => None,
        };
        // The pages the comments on its slides may stand on, before it.
        let mut around = match (&safe, follow) {
            (Some(safe), Some(_)) if existed && records_version(safe, bytes) => {
                let before = files::read_file(&root, safe)
                    .ok()
                    .and_then(|(_, b)| String::from_utf8(b).ok());
                Some(Around::of(&root, safe, before))
            }
            _ => None,
        };
        // What the page holds is kept in its history before it is written
        // over, as a restore and an edit do (decision #8): a change made
        // outside the app since its last version is not lost to the write.
        // A page is written over only while it holds what was kept: an
        // agent's shell writes it with no lock, and what it wrote meanwhile
        // is kept in turn (or the write refused, as above) before the page
        // is written.
        let mut was = match safe.as_deref().filter(|_| overwrite) {
            Some(safe) if existed => self.keep_page_before_write(&root, project_id, safe)?,
            // A new page: written only while still none is there.
            Some(safe) if is_html_name(safe) && !crate::paths::through_link(&root.dir, safe) => {
                Some(None)
            }
            _ => None,
        };
        let mut tries = 0;
        let file = loop {
            let (Some(safe), Some(held)) = (safe.as_deref(), &was) else {
                break files::write_file(&root, name, bytes, overwrite, artifact_manifest)?;
            };
            match files::write_file_if(&root, name, bytes, artifact_manifest, held.as_deref())? {
                Over::Written(file) => break file,
                Over::Moved(now) => {
                    tries += 1;
                    if tries >= MOVED_TRIES {
                        return Err(StoreError::Conflict(
                            "the page keeps changing; write it again".into(),
                        ));
                    }
                    // As before the first try: the pages around read
                    // before what the page holds now is kept.
                    if around.is_some() {
                        let page = now.clone().and_then(|b| String::from_utf8(b).ok());
                        around = Some(Around::of(&root, safe, page));
                    }
                    // Changed during this write: from outside, just now.
                    if let Some(now) = &now {
                        let kept = self.kept(project_id, now_f64());
                        versions::ensure_current_version(&root.dir, safe, utf8(now)?, kept)?;
                    }
                    if existed {
                        before = self.away_before(&root, safe);
                    }
                    was = Some(now);
                }
            }
        };
        self.forget_draft_row(project_id, &file.name);
        if !existed {
            self.forget_comments_at(&root, project_id, &file.name);
        }
        note_write(&root, &file.name, before.as_deref(), bytes);
        // Like the original app, every HTML save lands in the history.
        snapshot_written(&root, &file.name, bytes);
        if let (Some(around), Some(follow), Ok(after)) =
            (around, follow, std::str::from_utf8(bytes))
        {
            self.follow_comments(&root, project_id, &file.name, &around, after, follow);
        }
        Ok(file)
    }

    /// A new file at exactly `name` (see [`files::create_file_exact`]);
    /// HTML gets a baseline version like [`Store::write_file`].
    ///
    /// # Errors
    /// Project, path, conflict or I/O errors.
    pub fn create_file_exact(
        &self,
        project_id: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<ProjectFile> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        // The history of the page as written: `Pages/x.html` when sent
        // as `pages/x.html` (as `write_file`).
        if let Ok(exact) =
            validate_project_path(name).map(|exact| crate::paths::as_on_disk(&root.dir, &exact))
            && records_version(&exact, bytes)
        {
            versions::refuse_linked_history(&root.dir, &exact)?;
        }
        let file = files::create_file_exact(&root, name, bytes)?;
        self.forget_draft_row(project_id, &file.name);
        self.forget_comments_at(&root, project_id, &file.name);
        snapshot_written(&root, &file.name, bytes);
        Ok(file)
    }

    /// # Errors
    /// Project, path, conflict or I/O errors.
    pub fn rename_file(&self, project_id: &str, from: &str, to: &str) -> Result<ProjectFile> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        // A history that cannot follow is refused before the file moves;
        // undoing the move below stays for the errors only moving finds.
        // A file gone is not found, whatever its history (as a delete).
        // Both are the names on disk: `B.html` sent for `b.html` checks
        // the history of `b.html`, the target the name the file moves to.
        let from_rel = validate_project_path(from)
            .ok()
            .map(|from| crate::paths::as_on_disk(&root.dir, &from));
        let to_rel = from_rel.as_ref().and_then(|from| {
            crate::paths::sanitize_path(to)
                .ok()
                .map(|to| files::renamed_as(&root, from, &to))
        });
        let gone = || {
            matches!(
                files::stat_file(&root, from_rel.as_deref().unwrap_or(from)),
                Err(StoreError::FileNotFound)
            )
        };
        for name in [&from_rel, &to_rel].into_iter().flatten() {
            versions::refuse_linked_history(&root.dir, name).map_err(|err| {
                if gone() {
                    StoreError::FileNotFound
                } else {
                    err
                }
            })?;
        }
        let (old_name, file, sidecar_moved) = files::rename_file(&root, from, to)?;
        if let Err(err) =
            self.follow_renames(&root, project_id, &[(old_name.clone(), file.name.clone())])
        {
            // All or nothing: the file back at its old name, where what
            // is recorded by path still is.
            files::put_back(&root, &file.name, &old_name, sidecar_moved);
            return Err(err);
        }
        Ok(file)
    }

    /// Deletes a file the user asked to: to the trash (#449). A draft's
    /// image no comment took is the app's own and goes for good.
    ///
    /// # Errors
    /// Project, path or I/O errors; [`StoreError::TrashUnavailable`] with
    /// nothing changed.
    pub fn delete_file(&self, project_id: &str, name: &str) -> Result<()> {
        self.delete_file_as(project_id, name, false)
    }

    /// [`Self::delete_file`] for good: the user said so once the trash could
    /// not take it.
    ///
    /// # Errors
    /// Project, path or I/O errors.
    pub fn delete_file_permanently(&self, project_id: &str, name: &str) -> Result<()> {
        self.delete_file_as(project_id, name, true)
    }

    fn delete_file_as(&self, project_id: &str, name: &str, permanent: bool) -> Result<()> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        // Decided on the name the delete takes.
        let spelled = crate::paths::as_on_disk(&root.dir, &validate_project_path(name)?);
        // A record that cannot be read is no draft: the user's delete
        // still goes, to the trash.
        let draft = !permanent
            && self
                .with_conn(|c| Ok(crate::drafts::is_unclaimed(c, project_id, &spelled)?))
                .unwrap_or_else(|e| {
                    tracing::warn!(file = %spelled, error = %e, "cannot tell whether it is a draft image");
                    false
                });
        let how = if permanent || draft {
            Removal::Permanent
        } else {
            Removal::Trash(&*self.bin)
        };
        self.delete_file_held(&root, project_id, &spelled, how)
    }

    /// [`Self::delete_file`] for a caller holding [`Self::versions_guard`].
    pub(crate) fn delete_file_held(
        &self,
        root: &ProjectRoot,
        project_id: &str,
        name: &str,
        how: Removal<'_>,
    ) -> Result<()> {
        // A draft's image deleted (its x, Cancel), or found gone already
        // (the agent, Finder): no longer one to release, and a file put at
        // its path later is not taken for it. The comments on the file go
        // too (QA-100), and comments sent with it as an image lose it. It
        // is no longer the project's entry page, and its history closes:
        // neither goes to the next file at its name.
        let forget = |rel: &str| {
            let forgot = self.with_conn(|conn| {
                crate::drafts::forget(conn, project_id, rel)?;
                crate::comments::forget(conn, project_id, rel)?;
                forget_entry(conn, project_id, rel, false)
            });
            log_unforgotten(rel, forgot);
            close_history(root, rel);
        };
        match files::delete_file(root, name, how) {
            Ok(rel) => {
                forget(&rel);
                Ok(())
            }
            Err(StoreError::FileNotFound) => {
                forget(&crate::paths::as_on_disk(
                    &root.dir,
                    &validate_project_path(name)?,
                ));
                Err(StoreError::FileNotFound)
            }
            Err(e) => Err(e),
        }
    }

    /// What `name` holds before a write, read only when it carries the
    /// history of a page renamed to it ([`versions::note_write`] needs it).
    fn away_before(&self, root: &ProjectRoot, name: &str) -> Option<Vec<u8>> {
        if !versions::renamed_away(&root.dir, name) {
            return None;
        }
        files::read_file(root, name).ok().map(|(_, bytes)| bytes)
    }

    /// A file written at `path` that is not a draft's: a row a draft left
    /// there (its file gone outside the app) is no longer true. Called
    /// after the write, so an error is logged ([`log_unforgotten`]).
    fn forget_draft_row(&self, project_id: &str, path: &str) {
        let forgot = self.with_conn(|conn| Ok(crate::drafts::forget(conn, project_id, path)?));
        log_unforgotten(path, forgot);
    }

    /// A new file at `path` (none was there): comments left there by a
    /// file gone outside the app are not about it (QA-100).
    /// Nor does a history a page renamed to that name (not a page's) took
    /// along ([`versions::rename_store`]). Called after the write, so an
    /// error is logged ([`log_unforgotten`]).
    /// The caller holds [`Self::versions_guard`].
    fn forget_comments_at(&self, root: &ProjectRoot, project_id: &str, path: &str) {
        let forgot = self.with_conn(|conn| Ok(crate::comments::forget(conn, project_id, path)?));
        log_unforgotten(path, forgot);
        if !is_html_name(path) {
            close_history(root, path);
        }
    }

    /// What is recorded by path follows files renamed or moved: the
    /// comments sent on them (their pins and images, QA-099), the images
    /// of drafts, the project's entry file, and the histories. All or
    /// nothing: on an error none moved (the caller puts the files back).
    fn follow_renames(
        &self,
        root: &ProjectRoot,
        project_id: &str,
        pairs: &[(String, String)],
    ) -> Result<()> {
        self.with_conn(|conn| {
            let tx = conn.unchecked_transaction()?;
            crate::comments::renamed(&tx, project_id, pairs)?;
            crate::drafts::renamed(&tx, project_id, pairs)?;
            for (from, to) in pairs {
                tx.execute(
                    "UPDATE projects SET metadata_json = json_set(metadata_json, '$.entryFile', ?3) \
                     WHERE id = ?1 AND json_valid(metadata_json) \
                     AND json_extract(metadata_json, '$.entryFile') = ?2",
                    rusqlite::params![project_id, from, to],
                )?;
            }
            let mut moved: Vec<&(String, String)> = Vec::new();
            let undo = |moved: &[&(String, String)]| {
                for (from, to) in moved.iter().rev() {
                    let _ = versions::rename_store(&root.dir, to, from);
                }
            };
            for pair in pairs {
                match versions::rename_store(&root.dir, &pair.0, &pair.1) {
                    Ok(true) => moved.push(pair),
                    Ok(false) => {}
                    Err(err) => {
                        undo(&moved);
                        return Err(err);
                    }
                }
            }
            if let Err(err) = tx.commit() {
                undo(&moved);
                return Err(err.into());
            }
            Ok(())
        })
    }

    /// Overwrites the existing file at exactly `name` (never renamed by the
    /// sanitizer, so `My Deck.html` stays itself). An HTML file gets a
    /// manual version labelled `label`.
    ///
    /// # Errors
    /// Path errors, [`StoreError::FileNotFound`] when there is no such file
    /// (new files go through [`Store::write_file`]), non-UTF-8 HTML.
    pub fn replace_file(
        &self,
        project_id: &str,
        name: &str,
        bytes: &[u8],
        label: &str,
    ) -> Result<ProjectFile> {
        let root = self.root_for(project_id)?;
        // As on disk: `B.css` sent for `b.css` is that file (a page's edit
        // spells it again, under the lock).
        let safe = crate::paths::as_on_disk(&root.dir, &validate_project_path(name)?);
        if is_html_name(&safe) {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| StoreError::BadRequest("HTML must be UTF-8".to_owned()))?
                .to_owned();
            return self
                .edit_html::<StoreError>(project_id, &safe, label, |_| Ok(text.clone()))
                .map(|(file, _)| file);
        }
        let _guard = self.versions_guard();
        files::stat_file(&root, &safe)?;
        let before = self.away_before(&root, &safe);
        let file = files::write_file_exact(&root, &safe, bytes)?;
        self.forget_draft_row(project_id, &file.name);
        note_write(&root, &file.name, before.as_deref(), bytes);
        Ok(file)
    }

    /// The file `name` as an editor opens it (spelled as on disk): the
    /// bytes [`Self::replace_file_if`] compares for its save, read by the
    /// same function ([`files::read_regular`]), so a tag taken here is the
    /// one a save is checked against (#438).
    ///
    /// # Errors
    /// Project and path errors, [`StoreError::FileNotFound`], `BadRequest`
    /// for a link, a FIFO or a file too large.
    pub fn read_content(&self, project_id: &str, name: &str) -> Result<(ProjectFile, Vec<u8>)> {
        let root = self.root_for(project_id)?;
        let safe = crate::paths::as_on_disk(&root.dir, &validate_project_path(name)?);
        files::read_regular(&root, &safe)
    }

    /// [`Self::replace_file`] for an editor's save (#438): only once
    /// `check` passes on what the file holds now, read as
    /// [`Self::read_content`] reads it, under the lock every write of the
    /// store takes, so nothing the daemon writes lands between the compare
    /// and the write; what an agent's shell writes meanwhile is checked
    /// again, up to [`MOVED_TRIES`] times. A check that fails writes
    /// nothing. An HTML file is compared inside its edit: the page the
    /// history keeps before an edit may be recorded first, as for a slide
    /// move.
    ///
    /// # Errors
    /// As [`Self::replace_file`] and [`Self::read_content`]; whatever
    /// `check` returns.
    pub fn replace_file_if<E: From<StoreError>>(
        &self,
        project_id: &str,
        name: &str,
        bytes: &[u8],
        label: &str,
        mut check: impl FnMut(&[u8]) -> std::result::Result<(), E>,
    ) -> std::result::Result<ProjectFile, E> {
        let root = self.root_for(project_id)?;
        let safe = crate::paths::as_on_disk(&root.dir, &validate_project_path(name)?);
        if is_html_name(&safe) {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| StoreError::BadRequest("HTML must be UTF-8".to_owned()))?
                .to_owned();
            return self
                .edit_html::<E>(project_id, &safe, label, |now| {
                    check(now.as_bytes())?;
                    Ok(text.clone())
                })
                .map(|(file, _)| file);
        }
        let _guard = self.versions_guard();
        let (_, mut now) = files::read_regular(&root, &safe)?;
        let mut tries = 0;
        // An agent's shell writes the file with no lock: it is written only
        // while it holds what `check` passed on, else `check` is asked
        // again about what it holds now (a tag that no longer matches is
        // the caller's own refusal: an editor keeps an unsaved copy).
        let (file, before) = loop {
            check(&now)?;
            let before = self.away_before(&root, &safe);
            match files::write_file_exact_if(&root, &safe, bytes, Some(&now))? {
                Over::Written(file) => break (file, before),
                Over::Moved(None) => return Err(StoreError::FileNotFound.into()),
                Over::Moved(Some(moved)) => {
                    tries += 1;
                    if tries >= MOVED_TRIES {
                        return Err(StoreError::Conflict(
                            "the file keeps changing; save again".into(),
                        )
                        .into());
                    }
                    now = moved;
                }
            }
        };
        self.forget_draft_row(project_id, &file.name);
        note_write(&root, &file.name, before.as_deref(), bytes);
        Ok(file)
    }

    /// Writes `bytes` as a new file beside `name`, named after it
    /// (`notes (unsaved copy).md`, then `… 2`, `… 3`), never over a file
    /// there: an editor's save refused as changed since, when no window is
    /// left to show the conflict, keeps what was typed here (#438).
    ///
    /// # Errors
    /// Project, path or I/O errors.
    pub fn keep_unsaved_copy(
        &self,
        project_id: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<ProjectFile> {
        let root = self.root_for(project_id)?;
        let safe = crate::paths::as_on_disk(&root.dir, &validate_project_path(name)?);
        let (dir, base) = safe.rsplit_once('/').unwrap_or(("", safe.as_str()));
        let (stem, ext) = unsaved_copy_parts(base);
        for n in 1..=50u32 {
            let tail = if n == 1 {
                " (unsaved copy)".to_owned()
            } else {
                format!(" (unsaved copy {n})")
            };
            let file = format!("{stem}{tail}{ext}");
            let path = if dir.is_empty() {
                file
            } else {
                format!("{dir}/{file}")
            };
            match self.create_file_exact(project_id, &path, bytes) {
                Err(StoreError::FileExists) => {}
                other => return other,
            }
        }
        Err(StoreError::FileExists)
    }

    /// # Errors
    /// [`StoreError::ProjectNotFound`] or I/O errors.
    pub fn list_folders(&self, project_id: &str) -> Result<Vec<String>> {
        files::list_folders(&self.root_for(project_id)?)
    }

    /// # Errors
    /// Project, path, conflict or I/O errors.
    pub fn create_folder(&self, project_id: &str, path: &str) -> Result<String> {
        files::create_folder(&self.root_for(project_id)?, path)
    }

    /// Deletes a folder and closes the histories of the HTML files in it.
    ///
    /// # Errors
    /// Project, path or I/O errors.
    pub fn delete_folder(&self, project_id: &str, path: &str) -> Result<String> {
        self.delete_folder_as(project_id, path, Removal::Trash(&*self.bin))
    }

    /// [`Self::delete_folder`] for good: the user said so once the trash
    /// could not take it.
    ///
    /// # Errors
    /// As [`Self::delete_folder`].
    pub fn delete_folder_permanently(&self, project_id: &str, path: &str) -> Result<String> {
        self.delete_folder_as(project_id, path, Removal::Permanent)
    }

    fn delete_folder_as(&self, project_id: &str, path: &str, how: Removal<'_>) -> Result<String> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        let (rel, held) = files::delete_folder(&root, path, how)?;
        // The drafts' images in it went too: their rows go with them, or a
        // file put at one of those paths later would be taken for one. So
        // do the comments on its files, and the images in it from comments.
        let forgot = self.with_conn(|conn| {
            crate::drafts::forget_folder(conn, project_id, &rel)?;
            crate::comments::forget_folder(conn, project_id, &rel)?;
            forget_entry(conn, project_id, &rel, true)
        });
        log_unforgotten(&rel, forgot);
        for name in &held {
            close_history(&root, name);
        }
        Ok(rel)
    }

    /// Moves a folder with everything in it; the histories of its HTML
    /// files follow. Returns the new path and how many listed files moved.
    ///
    /// # Errors
    /// Project, path, conflict or I/O errors.
    pub fn move_folder(&self, project_id: &str, from: &str, to: &str) -> Result<(String, usize)> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        // The folder of all histories a link: refused before anything
        // moves. A page's own history folder a link is found as its
        // history follows, and the folder moves back. A folder gone is not
        // found, whatever the histories (as a delete).
        // As on disk: a folder that cannot follow goes back to `Pages`,
        // also when sent as `pages`.
        let from_rel = crate::paths::as_on_disk(&root.dir, &validate_project_path(from)?);
        versions::refuse_linked_history(&root.dir, &from_rel).map_err(|err| {
            if fs::symlink_metadata(root.dir.join(&from_rel)).is_ok_and(|m| m.is_dir()) {
                err
            } else {
                StoreError::FileNotFound
            }
        })?;
        let (rel, renamed) = files::move_folder(&root, from, to)?;
        if let Err(err) = self.follow_renames(&root, project_id, &renamed) {
            files::put_back(&root, &rel, &from_rel, false);
            return Err(err);
        }
        Ok((rel, renamed.len()))
    }

    /// Stores an upload; HTML uploads get a baseline version.
    ///
    /// # Errors
    /// Project, path or I/O errors.
    pub fn upload_file(
        &self,
        project_id: &str,
        dir: Option<&str>,
        original_name: &str,
        bytes: &[u8],
    ) -> Result<UploadedFile> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        self.upload_file_held(&root, project_id, dir, original_name, bytes)
    }

    /// [`Self::upload_file`] for a caller holding [`Self::versions_guard`].
    fn upload_file_held(
        &self,
        root: &ProjectRoot,
        project_id: &str,
        dir: Option<&str>,
        original_name: &str,
        bytes: &[u8],
    ) -> Result<UploadedFile> {
        let uploaded = files::upload_file(root, dir, original_name, bytes)?;
        // Its name is known only once written: a page whose history would be
        // refused (a linked history folder) goes again, as a write's would
        // not have been written.
        if records_version(&uploaded.name, bytes)
            && let Err(err) = versions::refuse_linked_history(&root.dir, &uploaded.name)
        {
            // Only while it holds what was written, read under the name
            // the delete takes: an agent's file put there since stays.
            let path = crate::paths::as_on_disk(&root.dir, &uploaded.path);
            if crate::drafts::holds(root, &path, &crate::drafts::content_ident(bytes))
                == crate::drafts::Holds::Same
            {
                let _ = files::delete_file(root, &path, Removal::Permanent);
            }
            return Err(err);
        }
        // Not a draft's until the caller records it so.
        self.forget_draft_row(project_id, &uploaded.path);
        self.forget_comments_at(root, project_id, &uploaded.path);
        snapshot_written(root, &uploaded.name, bytes);
        Ok(uploaded)
    }

    /// Stores several uploads under `dir`, all or nothing: one that fails
    /// (or, for the draft session `draft`, cannot be recorded as its) and
    /// those already stored are deleted again before the error is
    /// returned. An upload never overwrites, so a kept half would make
    /// Try again add `-1` copies (QA-105). Returns the files kept: with a
    /// `draft` released already, those deleted at once are left out
    /// ([`Self::record_draft_upload`]).
    ///
    /// # Errors
    /// As [`Self::upload_file`] and [`Self::record_draft_upload`].
    pub fn upload_files<N: AsRef<str>, B: AsRef<[u8]>>(
        &self,
        project_id: &str,
        dir: Option<&str>,
        uploads: &[(N, B)],
        draft: Option<&str>,
    ) -> Result<Vec<UploadedFile>> {
        self.upload_files_each(project_id, dir, uploads, draft, |_| {})
    }

    /// [`Self::upload_files`], calling `stored` with each upload's path
    /// once it is stored (and recorded or deleted again), so a test can
    /// act between two uploads of a batch as another request would.
    ///
    /// The whole batch, undo included, holds [`Self::versions_guard`]: no
    /// upload or write of the app takes a path the batch freed before it
    /// is done. Only a writer outside the app (the agent's shell, Finder)
    /// can, so the undo deletes a file only while it is still the content
    /// stored ([`crate::drafts::holds`]).
    pub(crate) fn upload_files_each<N: AsRef<str>, B: AsRef<[u8]>>(
        &self,
        project_id: &str,
        dir: Option<&str>,
        uploads: &[(N, B)],
        draft: Option<&str>,
        mut stored: impl FnMut(&str),
    ) -> Result<Vec<UploadedFile>> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        // Each stored file's path, and the bytes written there.
        let mut written: Vec<(String, &[u8])> = Vec::with_capacity(uploads.len());
        let mut kept = Vec::with_capacity(uploads.len());
        let outcome = uploads.iter().try_for_each(|(name, bytes)| {
            let bytes = bytes.as_ref();
            let f = self.upload_file_held(&root, project_id, dir, name.as_ref(), bytes)?;
            // Listed before it is recorded: one the record refuses goes too.
            written.push((f.path.clone(), bytes));
            let path = f.path.clone();
            match draft {
                Some(session)
                    if !self.record_draft_upload(
                        project_id,
                        session,
                        &f.path,
                        &crate::drafts::content_ident(bytes),
                    )? =>
                {
                    // Deleted at once: nothing of it to undo.
                    written.pop();
                }
                _ => kept.push(f),
            }
            stored(&path);
            Ok(())
        });
        match outcome {
            Ok(()) => Ok(kept),
            Err(err) => {
                self.undo_uploads_held(&root, project_id, &written);
                Err(err)
            }
        }
    }

    /// Deletes the files a failed batch stored, each only while it still
    /// holds the bytes written. The caller holds [`Self::versions_guard`].
    fn undo_uploads_held(&self, root: &ProjectRoot, project_id: &str, written: &[(String, &[u8])]) {
        for (path, bytes) in written {
            // Read under the name the delete takes ([`files::delete_file`]).
            let path = &crate::paths::as_on_disk(&root.dir, path);
            let ident = crate::drafts::content_ident(bytes);
            if crate::drafts::holds(root, path, &ident) != crate::drafts::Holds::Same {
                tracing::info!(file = %path, "a failed upload's path holds another file or none: kept");
                continue;
            }
            // The app's own undo: not the user's delete, never the trash.
            match self.delete_file_held(root, project_id, path, Removal::Permanent) {
                Ok(()) | Err(StoreError::FileNotFound) => {}
                Err(undo) => {
                    tracing::warn!(file = %path, error = %undo, "an upload that failed cannot be undone");
                }
            }
        }
    }

    /// Creates a project ([`Self::create_project`]) and runs `fill` on it
    /// (its id, its first conversation's), all or nothing: when `fill`
    /// fails the project is deleted again, so Try again does not leave a
    /// second, half-made one.
    ///
    /// # Errors
    /// As [`Self::create_project`], or what `fill` returns.
    pub fn create_project_with<T>(
        &self,
        req: CreateProjectRequest,
        fill: impl FnOnce(&Project, &str) -> Result<T>,
    ) -> Result<(Project, String, T)> {
        let (project, conversation_id) = self.create_project(req)?;
        match fill(&project, &conversation_id) {
            Ok(filled) => Ok((project, conversation_id, filled)),
            Err(err) => {
                if let Err(cleanup) = self.delete_project_permanently(&project.id) {
                    tracing::warn!(project = %project.id, error = %cleanup, "a project half made cannot be removed");
                }
                Err(err)
            }
        }
    }

    /// Lists a file's history, recording the current content as a baseline
    /// when the history is empty.
    ///
    /// # Errors
    /// [`StoreError::NotHtml`], [`StoreError::FileNotFound`] when neither the
    /// file nor a history exists.
    pub fn list_versions(&self, project_id: &str, name: &str) -> Result<FileVersionsResponse> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        // The history of the page on disk: `B.html` sent for `b.html` lists
        // that one, never starts a second one under the name sent.
        let safe = crate::paths::as_on_disk(&root.dir, &validate_project_path(name)?);
        if !is_html_name(&safe) {
            return Err(StoreError::NotHtml);
        }
        let working = match files::read_file(&root, &safe) {
            Ok(found) => Some(found),
            Err(StoreError::FileNotFound) => None,
            Err(err) => return Err(err),
        };
        let mut list = versions::list_versions(&root.dir, &safe)?;
        if list.is_empty()
            && let Some((file, bytes)) = &working
        {
            let text = utf8(bytes)?;
            let kept = self.kept(project_id, file.mtime);
            versions::ensure_current_version(&root.dir, &safe, text, kept)?;
            list = versions::list_versions(&root.dir, &safe)?;
        }
        // "Current" is the page on disk, not the last version recorded: an
        // agent writing it during a turn records its version at the end
        // (QA-128).
        if let Some((_, bytes)) = &working {
            versions::mark_page_current(&root.dir, &safe, &mut list, bytes);
        }
        let file = match working {
            Some((file, _)) => file,
            None => return Err(StoreError::FileNotFound),
        };
        Ok(FileVersionsResponse {
            file,
            versions: list,
        })
    }

    /// Snapshots the file's current bytes.
    ///
    /// # Errors
    /// [`StoreError::NotHtml`], file errors, or non-UTF-8 content.
    pub fn create_version(
        &self,
        project_id: &str,
        name: &str,
        req: CreateVersionRequest,
    ) -> Result<FileVersion> {
        self.create_version_followed(project_id, name, req, None)
    }

    /// [`Self::create_version`] after an agent's turn: an agent writes the
    /// file itself, and this is where the app learns what its turn
    /// changed. The comments on the page's slides follow it, each from its
    /// own page, under the same lock ([`Self::follow_comments`]).
    ///
    /// # Errors
    /// As [`Self::create_version`].
    pub fn create_version_seen(
        &self,
        project_id: &str,
        name: &str,
        req: CreateVersionRequest,
        follow: &SlideFollow<'_>,
    ) -> Result<FileVersion> {
        self.create_version_followed(project_id, name, req, Some(follow))
    }

    fn create_version_followed(
        &self,
        project_id: &str,
        name: &str,
        req: CreateVersionRequest,
        follow: Option<&SlideFollow<'_>>,
    ) -> Result<FileVersion> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        let name = crate::paths::as_on_disk(&root.dir, &validate_project_path(name)?);
        let (file, bytes) = files::read_file(&root, &name)?;
        if !is_html_name(&file.name) {
            return Err(StoreError::NotHtml);
        }
        // The page on disk before the turn is not known: the agent wrote it.
        let around = Around::of(&root, &file.name, None);
        let source = req.source.unwrap_or(VersionSource::Manual);
        let prompt_source = match source {
            VersionSource::Restore => Some(PromptSource::Restore),
            VersionSource::Manual => Some(PromptSource::Manual),
            _ if req.prompt.is_some() => Some(PromptSource::Manual),
            _ => None,
        };
        let after = utf8(&bytes)?;
        let version = versions::create_version(
            &root.dir,
            &file.name,
            after,
            NewVersion {
                prompt: req.prompt,
                prompt_source,
                source: Some(source),
                label: req.label,
                restore_from_version_id: None,
            },
        )?;
        if let Some(follow) = follow {
            self.follow_comments(&root, project_id, &file.name, &around, after, follow);
        }
        Ok(version)
    }

    /// # Errors
    /// [`StoreError::VersionNotFound`] and path errors.
    pub fn read_version(
        &self,
        project_id: &str,
        name: &str,
        version_id: &str,
    ) -> Result<(FileVersion, String)> {
        let root = self.root_for(project_id)?;
        let safe = crate::paths::as_on_disk(&root.dir, &validate_project_path(name)?);
        versions::read_version(&root.dir, &safe, version_id)
    }

    /// Writes the snapshot back to the file and records a restore version.
    ///
    /// # Errors
    /// [`StoreError::VersionNotFound`], path or I/O errors;
    /// [`StoreError::BadRequest`] when the file is not UTF-8 (it could not
    /// be kept in the history). On an error the file is as it was.
    pub fn restore_version(
        &self,
        project_id: &str,
        name: &str,
        version_id: &str,
        prompt: Option<String>,
    ) -> Result<(ProjectFile, FileVersion)> {
        self.restore_version_if(project_id, name, version_id, prompt, None)
    }

    /// [`Self::restore_version`], only while the file still reads as the
    /// version `expect` (when given): an undo never overwrites a change
    /// made since (an agent's write, another tab's edit). The page is
    /// written only while it holds what was compared and kept: an agent's
    /// shell that writes it meanwhile (no lock) is kept and compared in
    /// turn, up to [`MOVED_TRIES`] times.
    ///
    /// # Errors
    /// [`StoreError::Conflict`] when the file moved on; those of
    /// [`Self::restore_version`].
    pub fn restore_version_if(
        &self,
        project_id: &str,
        name: &str,
        version_id: &str,
        prompt: Option<String>,
        expect: Option<&str>,
    ) -> Result<(ProjectFile, FileVersion)> {
        self.restore_version_followed(project_id, name, version_id, prompt, expect, None)
    }

    /// [`Self::restore_version_if`] from History or a manual edit's undo:
    /// the comments on the page's slides follow it, each from its own
    /// page, under the same lock ([`Self::follow_comments`]). A comment
    /// made on the page restored is where it was made.
    ///
    /// # Errors
    /// As [`Self::restore_version_if`].
    pub fn restore_version_seen(
        &self,
        project_id: &str,
        name: &str,
        version_id: &str,
        prompt: Option<String>,
        expect: Option<&str>,
        follow: &SlideFollow<'_>,
    ) -> Result<(ProjectFile, FileVersion)> {
        self.restore_version_followed(project_id, name, version_id, prompt, expect, Some(follow))
    }

    fn restore_version_followed(
        &self,
        project_id: &str,
        name: &str,
        version_id: &str,
        prompt: Option<String>,
        expect: Option<&str>,
        follow: Option<&SlideFollow<'_>>,
    ) -> Result<(ProjectFile, FileVersion)> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        // One name for every step: the version read, the page kept and
        // written are those of `b.html` on disk when sent as `B.html`.
        let safe = crate::paths::as_on_disk(&root.dir, &validate_project_path(name)?);
        let (restored, content) = versions::read_version(&root.dir, &safe, version_id)?;
        let expected = match expect {
            Some(expect) => Some(versions::read_version(&root.dir, &safe, expect)?.1),
            None => None,
        };
        let (mut now, mut changed_at) = match files::read_file(&root, &safe) {
            Ok((file, now)) => (Some(now), file.mtime),
            Err(StoreError::FileNotFound) => (None, 0.0),
            Err(err) => return Err(err),
        };
        let mut tries = 0;
        // An agent's shell writes the page with no lock: the page is
        // written over only while it holds what was kept and compared.
        // Else what it holds now is kept and compared in turn.
        let (file, before, current) = loop {
            if let Some(expected) = &expected {
                let Some(now) = &now else {
                    return Err(StoreError::FileNotFound);
                };
                if now != expected.as_bytes() {
                    return Err(StoreError::Conflict(
                        "the file changed since this edit; reload to see it".into(),
                    ));
                }
            }
            // The history's current page before the one on disk is kept:
            // the page of the comments made before `page_digest`.
            let current = follow.and_then(|_| history_current(&root, &safe));
            // What the file holds now is kept in the history before it is
            // overwritten (as an edit does): a change made outside the app
            // since the last version is not lost to the restore. A page
            // that is not UTF-8 cannot be kept (a version holds text), so
            // it is not overwritten either.
            if let Some(now) = &now {
                let kept = self.kept(project_id, changed_at);
                versions::ensure_current_version(&root.dir, &safe, utf8(now)?, kept)?;
            }
            // Exact name: the file may carry characters the sanitizer
            // would rewrite (`My Page.html`), and restore must hit that
            // same file.
            match files::write_file_exact_if(&root, &safe, content.as_bytes(), now.as_deref())? {
                Over::Written(file) => break (file, now, current),
                Over::Moved(moved) => {
                    tries += 1;
                    if tries >= MOVED_TRIES {
                        return Err(StoreError::Conflict(
                            "the page keeps changing; try the restore again".into(),
                        ));
                    }
                    // Changed during this restore: from outside, just now.
                    now = moved;
                    changed_at = now_f64();
                }
            }
        };
        let manual_prompt = prompt.filter(|p| !p.trim().is_empty());
        let prompt_source = if manual_prompt.is_some() {
            PromptSource::Manual
        } else {
            PromptSource::Restore
        };
        let version = record_or_put_back(&root, &file.name, before.as_deref(), || {
            versions::create_version(
                &root.dir,
                &file.name,
                &content,
                NewVersion {
                    prompt: manual_prompt.or(restored.prompt),
                    prompt_source: Some(prompt_source),
                    source: Some(VersionSource::Restore),
                    label: None,
                    restore_from_version_id: Some(restored.id),
                },
            )
        })?;
        if let Some(follow) = follow {
            let around = Around {
                before: before.and_then(|b| String::from_utf8(b).ok()),
                current,
            };
            self.follow_comments(&root, project_id, &file.name, &around, &content, follow);
        }
        Ok((file, version))
    }
}

/// How many times a write over a page an agent's shell keeps changing
/// meanwhile is made again from what it holds now, before it gives up as
/// a conflict.
pub(crate) const MOVED_TRIES: usize = 3;

/// Records the version an operation returns after it wrote `name` (a
/// restore, an edit). The caller needs that version, so an error here is
/// not only logged ([`snapshot_written`]): the file goes back to `before`
/// (kept in the history already; `None`: there was no file) and the
/// error is reported, true, since the disk is as it was.
pub(crate) fn record_or_put_back<T>(
    root: &ProjectRoot,
    name: &str,
    before: Option<&[u8]>,
    record: impl FnOnce() -> Result<T>,
) -> Result<T> {
    record().inspect_err(|err| {
        let put_back = match before {
            Some(bytes) => files::write_file_exact(root, name, bytes).map(drop),
            None => files::delete_file(root, name, Removal::Permanent).map(drop),
        };
        if let Err(back) = put_back {
            tracing::warn!(file = name, error = %err, put_back = %back, "a page written cannot be recorded in its history, nor put back");
        }
    })
}

impl Store {
    /// Keeps the page at `safe` (spelled as on disk) in its history before a
    /// write over it ([`versions::ensure_current_version`]), as
    /// [`Self::kept`] says. Refused before the disk changes, so the page
    /// stays as it is: a page that is not UTF-8 (a version holds text, so
    /// it could not be kept), and a history that cannot record it (a link,
    /// a folder that cannot be written). A page that is a link, or under
    /// one, is left to the write, which refuses it. Returns what the write
    /// is to find there (`Some(None)`: no file), or `None` when the write
    /// compares nothing (not a page, a link).
    fn keep_page_before_write(
        &self,
        root: &ProjectRoot,
        project_id: &str,
        safe: &str,
    ) -> Result<Option<Option<Vec<u8>>>> {
        if !is_html_name(safe) || crate::paths::through_link(&root.dir, safe) {
            return Ok(None);
        }
        let (file, now) = match files::read_file(root, safe) {
            Ok(found) => found,
            // Gone since it was looked at: nothing to keep.
            Err(StoreError::FileNotFound) => return Ok(Some(None)),
            Err(err) => return Err(err),
        };
        let kept = self.kept(project_id, file.mtime);
        versions::ensure_current_version(&root.dir, safe, utf8(&now)?, kept)?;
        Ok(Some(Some(now)))
    }
}

/// Now, as a file's `mtime` reads: the time of a page found changed during
/// a write of the store's (an agent's shell writes with no lock).
#[allow(clippy::cast_precision_loss)] // ms since 1970 fit an f64 exactly
pub(crate) fn now_f64() -> f64 {
    crate::now_ms() as f64
}

/// Whether writing `bytes` at `name` records a version: every HTML save
/// that is text.
fn records_version(name: &str, bytes: &[u8]) -> bool {
    is_html_name(name) && std::str::from_utf8(bytes).is_ok()
}

/// [`versions::note_write`] after a write that already changed the file:
/// a history that cannot follow is logged, not reported as the write
/// failing.
/// `notes.md` → (`notes`, `.md`); a sketch keeps its whole suffix
/// (`a.sketch.json` → (`a`, `.sketch.json`)), so its copy opens as one.
fn unsaved_copy_parts(base: &str) -> (&str, &str) {
    const SKETCH: &str = ".sketch.json";
    let at = if base.len() > SKETCH.len() && base.to_ascii_lowercase().ends_with(SKETCH) {
        base.len() - SKETCH.len()
    } else {
        match base.rfind('.') {
            Some(i) if i > 0 => i,
            _ => base.len(),
        }
    };
    base.split_at(at)
}

fn note_write(root: &ProjectRoot, name: &str, before: Option<&[u8]>, after: &[u8]) {
    if let Err(err) = versions::note_write(&root.dir, name, before, after) {
        tracing::warn!(file = name, error = %err, "the history of a page renamed away cannot follow a write");
    }
}

/// What is recorded by path about `path` (a draft's row, comments, the
/// entry file) is forgotten after the disk changed: an error is logged,
/// not reported as the operation failing, since the file is written or
/// gone already and a retry would not do the same (a second upload, a
/// conflict, a 404). A row left over is about a file no longer there; a
/// draft's is kept from deleting another file by its `ident`.
fn log_unforgotten(path: &str, forgot: Result<()>) {
    if let Err(err) = forgot {
        tracing::warn!(file = path, error = %err, "what was recorded at a path changed on disk cannot be forgotten");
    }
}

/// The history of `name` closes after its file went (or a file that is
/// not it came): the disk changed already, so a history that cannot close
/// is logged, not reported as the operation failing.
fn close_history(root: &ProjectRoot, name: &str) {
    if let Err(err) = versions::mark_deleted(&root.dir, name) {
        tracing::warn!(file = name, error = %err, "the history of a file gone cannot close");
    }
}

/// The version every HTML save records ([`versions::ensure_current_version`]),
/// after the write: a linked history folder was refused before it, so what
/// fails here is logged, not reported as the write failing.
pub(crate) fn snapshot_written(root: &ProjectRoot, name: &str, bytes: &[u8]) {
    if is_html_name(name)
        && let Ok(text) = std::str::from_utf8(bytes)
        && let Err(err) = versions::ensure_current_version(&root.dir, name, text, manual())
    {
        tracing::warn!(file = name, error = %err, "a page written cannot be recorded in its history");
    }
}

/// The project's entry file is `path` (or under folder `path`, `folder`),
/// gone: it no longer names one, so the cover falls back
/// ([`files::ProjectRoot::cover_html`]) rather than to the next file put
/// at that name.
fn forget_entry(
    conn: &rusqlite::Connection,
    project_id: &str,
    path: &str,
    folder: bool,
) -> Result<()> {
    let pattern = if folder {
        format!("{}/", path.trim_end_matches('/'))
    } else {
        path.to_owned()
    };
    // `length` of SQLite itself: `substr` counts characters, Rust's `len`
    // bytes (`Ảnh/` is 4 of one, 6 of the other).
    conn.execute(
        "UPDATE projects SET metadata_json = json_remove(metadata_json, '$.entryFile') \
         WHERE id = ?1 AND json_valid(metadata_json) AND CASE WHEN ?3 \
         THEN substr(json_extract(metadata_json, '$.entryFile'), 1, length(?2)) = ?2 \
         ELSE json_extract(metadata_json, '$.entryFile') = ?2 END",
        rusqlite::params![project_id, pattern, folder],
    )?;
    Ok(())
}

pub(crate) fn manual() -> NewVersion {
    NewVersion {
        source: Some(VersionSource::Manual),
        prompt_source: Some(PromptSource::Manual),
        ..NewVersion::default()
    }
}

pub(crate) fn utf8(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes)
        .map_err(|_| StoreError::BadRequest("HTML file is not valid UTF-8".to_owned()))
}

pub(crate) fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

/// `wanted`, or `wanted (2)`, `wanted (3)`… the first no project in
/// `taken` has (compared by [`crate::paths::name_key`]: case and Unicode
/// form ignored): two cards never show one name.
fn free_copy_name(wanted: &str, taken: &[String]) -> String {
    use crate::paths::name_key;
    // ` (2)` is never cut off by the length cap.
    let numbered = |n: usize| {
        let suffix = format!(" ({n})");
        let room = MAX_NAME_CHARS.saturating_sub(suffix.chars().count());
        format!("{}{suffix}", truncate_chars(wanted, room).trim_end())
    };
    let taken: std::collections::HashSet<String> =
        taken.iter().map(|n| name_key(n.trim())).collect();
    std::iter::once(wanted.to_owned())
        .chain((2..).map(numbered))
        .find(|name| !taken.contains(&name_key(name)))
        .unwrap_or_else(|| wanted.to_owned())
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Test-only failure points, keyed by thread.
#[cfg(test)]
pub(crate) mod test_hooks {
    use crate::error::{Result, StoreError};
    use std::cell::Cell;

    thread_local! {
        static FAIL_BEFORE_COMMIT: Cell<bool> = const { Cell::new(false) };
        /// Files a duplicate copies before the daemon closes (`None`: never).
        static STOP_AFTER: Cell<Option<usize>> = const { Cell::new(None) };
        /// Files it copied after the daemon asked it to stop.
        static COPIED_AFTER_STOP: Cell<usize> = const { Cell::new(0) };
        /// Run on the source's folder once its files are listed.
        static ONCE_LISTED: Cell<Option<fn(&std::path::Path)>> = const { Cell::new(None) };
    }

    /// A duplicate on this thread asks the store to stop after `files`
    /// files; [`copied_after_stop`] counts what it copied after.
    pub(crate) fn stop_after(files: usize) {
        STOP_AFTER.with(|s| s.set(Some(files)));
        COPIED_AFTER_STOP.with(|c| c.set(0));
    }

    /// The next duplicate on this thread runs `change` on the source's
    /// folder after it listed its files.
    pub(crate) fn once_listed(change: fn(&std::path::Path)) {
        ONCE_LISTED.with(|d| d.set(Some(change)));
    }

    pub(super) fn listed(source: &std::path::Path) {
        if let Some(change) = ONCE_LISTED.with(Cell::take) {
            change(source);
        }
    }

    pub(crate) fn copied_after_stop() -> usize {
        COPIED_AFTER_STOP.with(Cell::get)
    }

    pub(super) fn file_copied(store: &super::Store) {
        STOP_AFTER.with(|s| match s.get() {
            Some(0) => COPIED_AFTER_STOP.with(|c| c.set(c.get() + 1)),
            Some(n) => {
                s.set(Some(n - 1));
                if n == 1 {
                    store.stop_long_work();
                }
            }
            None => {}
        });
    }

    /// The next project made on this thread fails after its folder is in
    /// place and before its row is committed.
    pub(crate) fn fail_before_commit() {
        FAIL_BEFORE_COMMIT.with(|f| f.set(true));
    }

    pub(super) fn before_commit(_id: &str) -> Result<()> {
        if FAIL_BEFORE_COMMIT.with(|f| f.replace(false)) {
            return Err(StoreError::BadRequest(
                "test: failed before the commit".to_owned(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use od_contracts::CreateProjectRequest;

    #[test]
    fn an_unsaved_copy_keeps_the_kind_of_its_file() {
        assert_eq!(unsaved_copy_parts("notes.md"), ("notes", ".md"));
        assert_eq!(unsaved_copy_parts("a.Sketch.JSON"), ("a", ".Sketch.JSON"));
        assert_eq!(unsaved_copy_parts("ghi chú.v2.md"), ("ghi chú.v2", ".md"));
        assert_eq!(unsaved_copy_parts(".env"), (".env", ""));
        assert_eq!(unsaved_copy_parts("README"), ("README", ""));
        assert_eq!(unsaved_copy_parts(".sketch.json"), (".sketch", ".json"));
    }

    /// The undo of a page renamed away, its history closed by a delete
    /// (a page made again outside the app since): the history stays closed.
    #[cfg(unix)]
    #[test]
    fn undoing_a_rename_away_does_not_open_a_deleted_pages_history() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let s = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
        let (project, _) = s
            .create_project(CreateProjectRequest {
                name: "p".into(),
                ..CreateProjectRequest::default()
            })
            .unwrap_or_else(|e| panic!("{e}"));
        let p = project.id.clone();
        for (name, text) in [("a.html", "<p>old</p>"), ("b.html", "<p>b</p>")] {
            s.write_file(&p, name, text.as_bytes(), true, None)
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let root = s.project_root(&project).unwrap_or_else(|e| panic!("{e}"));
        s.delete_file(&p, "a.html")
            .unwrap_or_else(|e| panic!("{e}"));
        fs::write(root.dir.join("a.html"), b"<p>agent new</p>").unwrap_or_else(|e| panic!("{e}"));
        let digest = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(b"b.html"));
        // Its folder read-only: the manifest (written through a temp file
        // and a rename) cannot be replaced.
        let history = root.dir.join(versions::VERSION_ROOT).join(&digest[..24]);
        let mode = |m| fs::set_permissions(&history, fs::Permissions::from_mode(m));
        mode(0o555).unwrap_or_else(|e| panic!("{e}"));
        let pairs = [
            ("a.html".to_owned(), "a.md".to_owned()),
            ("b.html".to_owned(), "y.html".to_owned()),
        ];
        let res = s.follow_renames(&root, &p, &pairs);
        mode(0o755).unwrap_or_else(|e| panic!("{e}"));
        assert!(res.is_err());
        let v = versions::ensure_current_version(&root.dir, "a.html", "<p>agent new</p>", manual())
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(v.version, 1, "the deleted page's history came back");
    }

    /// The second history cannot follow: the first one, moved already,
    /// goes back, so no history sits under a name its file does not have.
    #[cfg(unix)]
    #[test]
    fn histories_moved_before_one_that_cannot_follow_go_back() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let s = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
        let (project, _) = s
            .create_project(CreateProjectRequest {
                name: "p".into(),
                ..CreateProjectRequest::default()
            })
            .unwrap_or_else(|e| panic!("{e}"));
        let p = project.id.clone();
        for name in ["a.html", "b.html"] {
            s.write_file(&p, name, b"<p>x</p>", true, None)
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let root = s.project_root(&project).unwrap_or_else(|e| panic!("{e}"));
        // Its folder read-only: the manifest (written through a temp file
        // and a rename) cannot be replaced.
        let history = |name: &str| {
            let digest = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(name.as_bytes()));
            root.dir.join(versions::VERSION_ROOT).join(&digest[..24])
        };
        let mode = |m| fs::set_permissions(history("b.html"), fs::Permissions::from_mode(m));
        mode(0o555).unwrap_or_else(|e| panic!("{e}"));
        let pairs = [
            ("a.html".to_owned(), "x.html".to_owned()),
            ("b.html".to_owned(), "y.html".to_owned()),
        ];
        let res = s.follow_renames(&root, &p, &pairs);
        mode(0o755).unwrap_or_else(|e| panic!("{e}"));
        assert!(res.is_err());
        for (name, len) in [("a.html", 1), ("b.html", 1), ("x.html", 0), ("y.html", 0)] {
            let list = versions::list_versions(&root.dir, name).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(list.len(), len, "{name}");
        }
    }
}
