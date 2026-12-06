use crate::error::{ApiErr, ApiResult};
use od_content::ContentStore;
use od_preview::{EditKeys, PreviewScopes, ProjectEvents};
use od_runs::{Run, Runs};
use od_runtime::agent_cache::AgentCache;
use od_runtime::{EngineConfig, RunEngine, ToolTokens};
use od_store::{Store, StoreError};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};
use tokio_util::task::TaskTracker;

/// Default daemon port, shared with the CLI.
pub const DEFAULT_PORT: u16 = 7456;
pub const DEFAULT_HOST: &str = "127.0.0.1";

/// Daemon settings resolved at startup.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: String,
    /// Ports browsers may legitimately use as the origin (the bound port,
    /// plus `OD_WEB_PORT` when set). Filled in after binding.
    pub ports: Vec<u16>,
    /// Required when binding outside loopback.
    pub api_token: Option<String>,
    /// Extra browser origins from `OD_ALLOWED_ORIGINS`.
    pub allowed_origins: Vec<String>,
    pub resource_root: PathBuf,
    /// This daemon's base URL, exported to agents as `OD_DAEMON_URL`.
    pub daemon_url: Option<String>,
    /// `<exe> mcp` (Integrations ▸ Install) gets `--daemon-url` for this
    /// daemon. False in the desktop app: its port changes per launch, and
    /// its `mcp` finds the running app from `daemon.lock`.
    pub mcp_daemon_url: bool,
}

/// Run registry, engine and per-run tool tokens.
#[derive(Debug)]
pub struct RunContext {
    pub registry: Arc<Runs>,
    pub engine: RunEngine,
    /// `GET /api/agents` answers from it (`od_runtime::agent_cache`).
    pub agents: Arc<AgentCache>,
    pub tokens: ToolTokens,
    /// Runs canceled after registering but before their agent launched.
    pending_cancels: Mutex<HashSet<String>>,
    /// Unlaunched runs [`Self::stop_all`] stopped itself: they ended because
    /// the daemon is shutting down, not by the user (UI-008). A run the
    /// user stopped first is not in it and stays canceled.
    shutdown_cut: Mutex<HashSet<String>>,
    /// Launch and finalize tasks of chat runs: shutdown waits for them so
    /// each turn is recorded as it ended.
    pub tasks: TaskTracker,
    /// Cancelled when the daemon starts to stop: the event streams that
    /// never end on their own (memory, a project's files) end then, so the
    /// shutdown does not wait the whole drain for an open tab (QA-092).
    stopping: CancellationToken,
    /// How long [`Self::stop_all`] waits: [`STOP_ALL_LIMIT`].
    stop_limit: Duration,
}

/// What [`RunContext::stop_all`] left behind.
#[must_use = "a run still writing keeps the data folder's lock (`DaemonLock::release_after`)"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// Every run ended and its turn is recorded.
    All,
    /// The limit passed first: some run, or a task recording one, may still
    /// write the data folder. `in_flight` counts the engine's runs only (0
    /// with a launch or finalize task still going).
    Left { in_flight: usize },
}

/// How long shutdown waits for stopped runs: the abort line's grace, then
/// SIGTERM's, then a little for the store.
const STOP_ALL_LIMIT: Duration = Duration::from_secs(8);

impl RunContext {
    #[must_use]
    pub fn new(registry: Arc<Runs>, engine: EngineConfig) -> Self {
        Self {
            registry,
            engine: RunEngine::new(engine),
            agents: Arc::default(),
            tokens: ToolTokens::default(),
            pending_cancels: Mutex::default(),
            shutdown_cut: Mutex::default(),
            tasks: TaskTracker::new(),
            stopping: CancellationToken::new(),
            stop_limit: STOP_ALL_LIMIT,
        }
    }

    /// [`Self::stop_all`] waits `limit` instead of [`STOP_ALL_LIMIT`], so a
    /// test of a run that never ends does not wait the real limit.
    #[must_use]
    pub fn with_stop_limit(mut self, limit: Duration) -> Self {
        self.stop_limit = limit;
        self
    }

    /// Stops every live run the way Stop does (abort line, SIGTERM to the
    /// process group, SIGKILL after the grace) and waits until each has
    /// ended and its turn is recorded (canceled as `app_quit`; a run the
    /// user had stopped already stays canceled with no category), or the limit passes.
    /// [`Stopped::Left`] when the limit passed: a run (or its finalize
    /// writing the store) may still be writing the data folder.
    pub async fn stop_all(&self) -> Stopped {
        self.stopping.cancel();
        {
            let mut pending = self.pending_cancels();
            self.engine.cancel_all();
            for run in self.registry.list() {
                if !run.status().is_terminal()
                    && !self.engine.cancel(run.id())
                    // Registered but not launched yet: the launch step ends
                    // it. Already in `pending`: the user pressed Stop first.
                    && pending.insert(run.id().to_owned())
                {
                    self.shutdown_cut().insert(run.id().to_owned());
                }
            }
        }
        self.tasks.close();
        let done = async {
            self.tasks.wait().await;
            while self.engine.in_flight() > 0 {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        };
        if tokio::time::timeout(self.stop_limit, done).await.is_ok() {
            return Stopped::All;
        }
        // The wait ran out, whatever `in_flight` says: a launch or finalize
        // task the tracker holds is no engine run.
        let in_flight = self.engine.in_flight();
        tracing::warn!(in_flight, "runs still ending at shutdown");
        Stopped::Left { in_flight }
    }

    /// Stop (`POST /api/runs/{id}/cancel`): a run in the engine is asked to
    /// stop; one registered but not launched yet is ended by its launch
    /// step. A finished run is left as it is.
    pub fn stop(&self, run: &Run) {
        let mut pending = self.pending_cancels();
        if !self.engine.cancel(run.id()) && !run.status().is_terminal() {
            pending.insert(run.id().to_owned());
        }
    }

    /// Stops every run of `project` that has not ended, as Stop does, and
    /// waits until each has ended or `limit` passes. A run started while it
    /// waits is stopped too, as soon as a look finds it (every 25 ms), not
    /// once the runs stopped before it have ended: its agent would write
    /// into the project meanwhile. Returns how many were still going when
    /// the limit passed.
    ///
    /// Ended means its agent's process group is gone (the engine ends a run
    /// after `terminate_group`); its turn may still be being recorded.
    pub async fn stop_project(&self, project: &str, limit: Duration) -> usize {
        let deadline = tokio::time::Instant::now() + limit;
        let mut asked: HashSet<String> = HashSet::new();
        loop {
            let live: Vec<Arc<Run>> = self
                .registry
                .list()
                .into_iter()
                .filter(|run| {
                    run.meta().project_id.as_deref() == Some(project) && !run.status().is_terminal()
                })
                .collect();
            if live.is_empty() {
                return 0;
            }
            for run in &live {
                if asked.insert(run.id().to_owned()) {
                    self.stop(run);
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return live.len();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// How many runs have not ended: launching, running or stopping, in
    /// any project, started from the chat, `od` or MCP alike. Quitting
    /// the desktop app asks first while any does (QA-114).
    #[must_use]
    pub fn running(&self) -> usize {
        self.registry
            .list()
            .iter()
            .filter(|run| !run.status().is_terminal())
            .count()
    }

    /// Resolves once the daemon starts to stop ([`Self::stop_all`]). An
    /// endless response (an event stream a tab keeps open) ends with it.
    pub fn stopping(&self) -> WaitForCancellationFutureOwned {
        self.stopping.clone().cancelled_owned()
    }

    /// Whether the shutdown, not the user, stopped the unlaunched `run`
    /// (asked once, by its launch step).
    pub fn cut_by_shutdown(&self, run: &str) -> bool {
        self.shutdown_cut().remove(run)
    }

    fn shutdown_cut(&self) -> MutexGuard<'_, HashSet<String>> {
        self.shutdown_cut
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Cancel requests for runs not yet in the engine. Lock it around
    /// `engine.cancel` / `engine.launch` so neither side misses the other.
    pub fn pending_cancels(&self) -> MutexGuard<'_, HashSet<String>> {
        self.pending_cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Preview scopes and the per-project event hub (watchers and
/// `conversation-created`), shared by every route.
#[derive(Clone, Default)]
pub struct Preview {
    pub scopes: Arc<PreviewScopes>,
    pub edit_keys: Arc<EditKeys>,
    pub events: Arc<ProjectEvents>,
    /// Projects whose first preview is already recorded, so the preview's
    /// many reloads skip the database (Settings ▸ About ▸ Your usage).
    pub previewed: Arc<Mutex<HashSet<String>>>,
}

impl Preview {
    pub fn previewed(&self) -> MutexGuard<'_, HashSet<String>> {
        self.previewed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// How long a shutdown waits for a copy in progress to stop at its next
/// file and remove what it wrote (#439).
const LONG_WORK_LIMIT: Duration = Duration::from_secs(5);

/// Waits until the store's long tasks (a duplicate, a ZIP import), asked
/// to stop, ended and removed their folder, or `limit` passed: the data
/// folder's lock is let go only after, so the next daemon never sweeps a
/// folder still being written.
async fn long_work_ended(store: &Store, limit: Duration) {
    let ended = async {
        while store.long_work_running() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    if tokio::time::timeout(limit, ended).await.is_err() {
        tracing::warn!("a copy still runs at shutdown");
    }
}

/// Shared handler state.
#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub content: Arc<ContentStore>,
    pub config: Arc<ServerConfig>,
    pub runs: Arc<RunContext>,
    pub preview: Preview,
    /// Terminal tabs and the other platform routes' state.
    pub platform: crate::routes::platform::Platform,
}

impl AppState {
    /// Ends what the daemon started that would outlive it: running agents
    /// (stopped as by Stop, their turns recorded as canceled with
    /// `app_quit`: Contour was quit, QA-114) and the
    /// terminal tabs' shells and their jobs, and the browser kept running
    /// between exports. Call once the server stopped serving. The runs'
    /// [`Stopped`]: the terminal tabs write nothing in the data folder.
    pub async fn shutdown(&self) -> Stopped {
        self.store.stop_long_work();
        let (stopped, (), (), ()) = tokio::join!(
            self.runs.stop_all(),
            self.platform.terminals.close_all(),
            self.platform.renderer.close_browsers(),
            long_work_ended(&self.store, LONG_WORK_LIMIT)
        );
        stopped
    }

    /// Runs blocking store work off the async runtime.
    pub async fn blocking<T, F>(&self, f: F) -> ApiResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&Store) -> Result<T, StoreError> + Send + 'static,
    {
        let store = Arc::clone(&self.store);
        // A run's agent asked for it: what it writes is its turn's (#525).
        let agent = crate::guard::agent_run();
        // In the request's span: a store error logged there keeps its id.
        crate::spawn::spawn_blocking_in_span(move || {
            od_store::checkpoints::as_agent(agent.as_deref(), || f(&store))
        })
        .await
        .map_err(|e| ApiErr::internal(format!("worker failed: {e}")))?
        .map_err(ApiErr::from)
    }
}
