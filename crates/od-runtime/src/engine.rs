//! The run engine (spec 2.3, 5.4): one generic loop drives every runtime
//! definition — spawn, parse, steer, cancel, timeout, retry and resume
//! fallback — and writes everything into the run's event log.

use crate::byok::{self, ByokConfig, ByokRequest};
use crate::def::{
    ANTIGRAVITY, ArgvInput, MAX_PROMPT_ARG_BYTES, PermissionMode, PromptInput, RuntimeDef,
    SessionIdSource, StreamFormat,
};
use crate::guard::{ToolLoopGuard, ToolLoopLimits, Verdict};
use crate::in_flight::InFlightGate;
use crate::pages::{PageRefusal, Pages};
use crate::parse::{SessionContext, StreamParser, parser_for};
use crate::process::{self, KILL_GRACE, SpawnSpec};
use crate::{artifact, detect, pages, turn_files};
use od_contracts::{
    AgentEvent, FailureCategory, PROVIDER_NO_KEY_CODE, PROVIDER_SILENT_CODE, RUN_PROTOCOL_VERSION,
    RunChunkPayload, RunEndPayload, RunErrorPayload, RunRetryPayload, RunStartPayload, RunStatus,
    sse,
};
use od_runs::Run;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::ChildStdin;
use tokio::sync::{Notify, mpsc};

/// Longest stdout/stderr line kept; the rest of the line is dropped.
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// Automatic retries per run (spec 2.3).
pub const MAX_RETRIES: u32 = 1;
/// `end.error` of a run the daemon stopped as it shut down.
pub const SHUTDOWN_ERROR: &str = "the daemon stopped while this run was in progress";
const STDERR_TAIL_BYTES: usize = 16 * 1024;
/// After the agent exits, how long to wait for its pipes to close (a
/// background grandchild may hold them open).
const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(500);
/// After a protocol session completes and stdin closes, how long the agent
/// may take to exit before it is stopped (ACP agents wait for the next
/// prompt instead of exiting).
const EXIT_AFTER_COMPLETION: Duration = Duration::from_millis(500);
/// After a stream-json CLI's last `result` (Claude), how long it may take to
/// exit on its own before it is stopped: it exits once stdin closes, after
/// its session-end hooks and MCP servers, unless a background task keeps it
/// waiting (#391).
const EXIT_AFTER_RESULT: Duration = Duration::from_secs(5);
/// Silence allowed on top of the idle timeout while a tool call has no
/// result yet: a foreground command may run that long without printing.
/// Claude Code's Bash tool stops one after 10 minutes at most
/// (`BASH_MAX_TIMEOUT_MS`, 600000 by default).
pub const OPEN_TOOL_GRACE: Duration = Duration::from_secs(600);
/// Default [`EngineConfig::probe_retry_after`].
const PROBE_RETRY_AFTER: Duration = Duration::from_secs(60);

/// Engine-wide settings.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// `PATH` used to find agents and passed to them.
    pub path: OsString,
    /// Environment the agent env is built from.
    pub base_env: Vec<(OsString, OsString)>,
    /// Overrides every runtime's idle timeout (tests).
    pub idle_timeout: Option<Duration>,
    /// Wait between SIGTERM and SIGKILL.
    pub kill_grace: Duration,
    /// First retry delay; doubled for rate limits, capped at 8 s.
    pub retry_base: Duration,
    pub tool_loop: ToolLoopLimits,
    /// Limit of the help probe that finds a CLI's optional flags.
    pub probe_timeout: Duration,
    /// After a failed help probe, runs go without optional flags for this
    /// long before the CLI is probed again.
    pub probe_retry_after: Duration,
    /// How long a protocol agent may take to exit once its turn completed
    /// and stdin closed, before it is stopped (tests on a loaded machine
    /// give it longer).
    pub exit_after_completion: Duration,
    /// [`EXIT_AFTER_RESULT`]; shorter in tests.
    pub exit_after_result: Duration,
    /// [`OPEN_TOOL_GRACE`]; shorter in tests.
    pub open_tool_grace: Duration,
    /// Shell asked again for its `PATH` when the agents are rescanned (the
    /// desktop app); `None` keeps `path` as it is.
    pub login_shell: Option<OsString>,
    /// A rescan without a login shell adds the usual install folders
    /// (`~/.local/bin`, Homebrew…). Off (`OD_RESCAN_INSTALL_DIRS=0`) for
    /// tests that must not find the agents installed on the machine.
    pub rescan_install_dirs: bool,
}

/// Turns [`EngineConfig::rescan_install_dirs`] off when `0`.
pub const RESCAN_INSTALL_DIRS_ENV: &str = "OD_RESCAN_INSTALL_DIRS";

impl EngineConfig {
    /// The daemon's own `PATH` and environment.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            path: std::env::var_os("PATH").unwrap_or_default(),
            base_env: std::env::vars_os().collect(),
            idle_timeout: None,
            kill_grace: KILL_GRACE,
            retry_base: Duration::from_millis(500),
            tool_loop: ToolLoopLimits::default(),
            probe_timeout: detect::PROBE_TIMEOUT,
            probe_retry_after: PROBE_RETRY_AFTER,
            exit_after_completion: EXIT_AFTER_COMPLETION,
            exit_after_result: EXIT_AFTER_RESULT,
            open_tool_grace: OPEN_TOOL_GRACE,
            login_shell: None,
            rescan_install_dirs: std::env::var_os(RESCAN_INSTALL_DIRS_ENV).is_none_or(|v| v != "0"),
        }
    }

    /// The desktop app's search path: [`crate::login_path::agent_path`]
    /// (the login shell's `PATH`), asked again when the agents are
    /// rescanned.
    pub async fn with_login_path(self) -> Self {
        Self {
            path: crate::login_path::agent_path().await,
            login_shell: crate::login_path::default_shell(),
            ..self
        }
    }

    /// `dir` first on `PATH` (tests put mock CLIs there).
    #[must_use]
    pub fn with_path_prefix(mut self, dir: &Path) -> Self {
        let mut parts = vec![dir.to_path_buf()];
        parts.extend(std::env::split_paths(&self.path));
        self.path = std::env::join_paths(parts).unwrap_or(self.path);
        self
    }
}

/// Everything one run needs.
#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub run: Arc<Run>,
    pub def: &'static RuntimeDef,
    pub cwd: PathBuf,
    pub prompt: String,
    /// Prompt carrying the full transcript, used when resuming fails and the
    /// engine silently starts a fresh session.
    pub fallback_prompt: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    /// Codex service tier (Settings ▸ Service tier).
    pub service_tier: Option<String>,
    /// A user-chosen executable (Settings ▸ Advanced, e.g. `CODEX_BIN`);
    /// the one on `PATH` when it is not executable.
    pub bin: Option<PathBuf>,
    pub extra_dirs: Vec<PathBuf>,
    pub resume_session_id: Option<String>,
    pub permission: PermissionMode,
    /// The agent's environment (see [`crate::env::agent_env`]).
    pub env: Vec<(OsString, OsString)>,
    pub project_id: Option<String>,
    /// Provider settings for [`crate::def::BYOK`]; ignored by CLI runtimes.
    pub byok: Option<ByokConfig>,
    /// The project's pages an API-key run was sent: its answer replaces
    /// no other ([`crate::pages`]). CLI runtimes read the files themselves.
    pub pages: Pages,
    /// External MCP servers for this run (see [`McpLaunch`]).
    pub mcp: McpLaunch,
    /// The key of this turn's follow-up markers (`<od-next>`), shown only
    /// in its prompt; `None` when the prompt asks for none.
    pub next_step_key: Option<String>,
}

/// How the run's external MCP servers reach the agent: extra argv (Claude
/// `--mcp-config <file>`) and the ACP `session/new` `mcpServers`. Env-based
/// wiring (OpenCode) travels in [`LaunchSpec::env`].
#[derive(Debug, Clone, Default)]
pub struct McpLaunch {
    pub args: Vec<String>,
    pub acp_servers: Vec<serde_json::Value>,
}

/// How a run ended, for whoever persists messages and sessions.
#[derive(Debug, Clone, PartialEq)]
pub struct RunOutcome {
    pub status: RunStatus,
    /// The session to resume next turn, if any.
    pub session_id: Option<String>,
    /// Whether the final attempt continued a stored session.
    pub resumed: bool,
    /// A stored session was rejected; the caller should forget it.
    pub resume_failed: bool,
    /// Concatenated assistant text.
    pub text: String,
    pub exit_code: Option<i32>,
    pub failure_category: Option<FailureCategory>,
}

/// Why a steer was refused (spec 2.3: 409 with one of these reasons).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SteerError {
    #[error("run not found")]
    NotFound,
    #[error("runtime_unsupported")]
    RuntimeUnsupported,
    #[error("run_terminal")]
    RunTerminal,
    #[error("stdin_closed")]
    StdinClosed,
}

/// Live control handle of an in-flight run.
#[derive(Debug)]
struct Active {
    def: &'static RuntimeDef,
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    cancel: Notify,
    canceled: AtomicBool,
    /// Stopped because the daemon is shutting down (Contour quit), not by
    /// Stop: the run ends canceled as [`FailureCategory::AppQuit`], so the
    /// chat says Contour was quit, not that the connection was lost
    /// (QA-114).
    closing: AtomicBool,
    pgid: AtomicI32,
    /// Steer lines written to stdin, over every attempt.
    steers: AtomicUsize,
}

/// A run's task, from [`RunEngine::launch`] until it is dropped. A task
/// that panics leaves `drive` before any `end`: the run would stay running,
/// with nothing to stop and SSE readers waiting for an `end` that never
/// comes. Dropped on that panic, this stops the agent's group, then ends
/// the run failed. A task dropped without a panic (the runtime shutting
/// down) ends nothing: the next start-up ends the run as a daemon restart.
struct RunTask {
    engine: RunEngine,
    run: Arc<Run>,
    active: Arc<Active>,
}

/// The `end` error of a run whose task panicked.
const PANIC_ERROR: &str = "the run stopped on an internal error";

impl RunTask {
    /// Ends the run failed (unless it had ended) and drops it from the
    /// engine's runs, in that order, as the normal path does: a Stop in
    /// between finds it still in flight.
    fn end_after_panic(engine: &RunEngine, run: &Run) {
        if !run.status().is_terminal() {
            tracing::warn!(reason = PANIC_ERROR, "run failed");
            run.set_process(None, None);
            run.emit_error(PANIC_ERROR, None);
            run.finish(RunEndPayload {
                status: RunStatus::Failed,
                code: None,
                signal: None,
                terminal_at: od_runs::now_ms(),
                artifact_paths: Vec::new(),
                resumable: false,
                retryable: true,
                failure_category: None,
                error: Some(PANIC_ERROR.to_owned()),
                error_code: None,
                error_params: Vec::new(),
            });
        }
        engine.active().remove(run.id());
    }
}

impl Drop for RunTask {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.engine.active().remove(self.run.id());
            return;
        }
        // Still set only while an agent's group is live (an attempt
        // clears it once the group is released).
        let pgid = self.active.pgid.swap(0, Ordering::SeqCst);
        if pgid > 0
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            #[cfg(test)]
            test_hooks::note_signaled(self.run.id(), pgid);
            let (engine, run) = (self.engine.clone(), Arc::clone(&self.run));
            let grace = engine.config().kill_grace;
            rt.spawn(tracing::Instrument::instrument(
                async move {
                    process::terminate_group(pgid, grace).await;
                    process::release_group(pgid);
                    Self::end_after_panic(&engine, &run);
                },
                tracing::Span::current(),
            ));
            return;
        }
        Self::end_after_panic(&self.engine, &self.run);
    }
}

/// Panics on purpose at a named point of a run's task, for the run whose
/// id is that point's name: tests of what a panic leaves behind.
#[cfg(test)]
pub(crate) mod test_hooks {
    pub(crate) const AT_START: &str = "panic-at-start";
    pub(crate) const AFTER_SPAWN: &str = "panic-after-spawn";
    pub(crate) const AFTER_DRIVE: &str = "panic-after-drive";

    pub(crate) fn panic_at(run_id: &str, point: &str) {
        assert!(run_id != point, "test hook: panic at {point}");
    }

    /// [`AFTER_SPAWN`], once the agent says it is up (a `ready` file in
    /// its cwd), so what it started is there to be stopped.
    pub(crate) fn panic_after_spawn(run_id: &str, cwd: &std::path::Path) {
        if run_id == AFTER_SPAWN {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !cwd.join("ready").exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        panic_at(run_id, AFTER_SPAWN);
    }

    /// The groups a panicked run's task signaled as it was dropped, with
    /// the run's id.
    static SIGNALED: std::sync::Mutex<Vec<(String, i32)>> = std::sync::Mutex::new(Vec::new());

    pub(crate) fn note_signaled(run_id: &str, pgid: i32) {
        SIGNALED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((run_id.to_owned(), pgid));
    }

    /// The groups noted for runs of the id `run_id`.
    #[cfg(unix)]
    pub(crate) fn signaled(run_id: &str) -> Vec<i32> {
        SIGNALED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(id, _)| id == run_id)
            .map(|(_, pgid)| *pgid)
            .collect()
    }
}

/// Runs agents. Cheap to clone.
#[derive(Debug, Clone)]
pub struct RunEngine {
    /// Swapped whole when a rescan changes `path`.
    config: Arc<RwLock<Arc<EngineConfig>>>,
    active: Arc<Mutex<HashMap<String, Arc<Active>>>>,
    /// Keyed by the resolved binary; an upgrade in place changes its stamp.
    capabilities: Arc<Mutex<HashMap<PathBuf, StampedProbe>>>,
    /// Project runs' time windows, so overlapping runs keep their files apart.
    turn_windows: turn_files::Windows,
}

/// Modification time and size of a binary, to notice it was replaced.
type BinStamp = (std::time::SystemTime, u64);

/// A probe result and the stamp of the binary it was taken from.
type StampedProbe = (Option<BinStamp>, Probed);

/// What the help probe of one binary gave.
#[derive(Debug, Clone)]
enum Probed {
    Flags(Vec<String>),
    /// It failed (timed out, could not run) at this time; the flags are
    /// what its `--version` implies instead.
    Failed(std::time::Instant, Vec<String>),
}

impl RunEngine {
    #[must_use]
    pub fn new(config: EngineConfig) -> Self {
        Self {
            config: Arc::new(RwLock::new(Arc::new(config))),
            active: Arc::default(),
            capabilities: Arc::default(),
            turn_windows: turn_files::Windows::default(),
        }
    }

    #[must_use]
    pub fn config(&self) -> Arc<EngineConfig> {
        Arc::clone(
            &self
                .config
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Asks the login shell for its `PATH` again, so an agent installed
    /// while the app runs (under a new nvm Node, say) is found, and adds the
    /// usual install folders (`~/.local/bin`…) a terminal-started daemon may
    /// lack. New folders go after the current `path`, which is never
    /// shortened. The login shell's own `PATH` goes first, as in a new
    /// Terminal (a newer nvm Node before the one the app started with); one
    /// that does not answer adds nothing. Probed help flags are dropped too
    /// (an agent may have been upgraded). True when `path` changed.
    pub async fn rescan_path(&self) -> bool {
        self.forget_capabilities();
        let login = match self.config().login_shell.clone() {
            Some(shell) => {
                let login = crate::login_path::login_shell_path(&shell).await;
                if login.is_none() {
                    tracing::warn!(shell = %shell.to_string_lossy(), "login shell gave no PATH; agent path kept");
                }
                login
            }
            None if !self.config().rescan_install_dirs => return false,
            // Windows: the registry's `Path` (an install since the app started).
            None => crate::login_path::registry_path().await,
        };
        let home = crate::login_path::home_dir();
        let mut config = self
            .config
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = match login {
            Some(login) => crate::login_path::merge(
                std::ffi::OsStr::new(&login),
                Some(&config.path.to_string_lossy()),
                home.as_deref(),
            ),
            None => crate::login_path::merge(&config.path, None, home.as_deref()),
        };
        if path == config.path {
            return false;
        }
        let mut next = EngineConfig::clone(&config);
        next.path = path;
        *config = Arc::new(next);
        true
    }

    fn active(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Active>>> {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Starts the run in the background; the handle yields its outcome.
    pub fn launch(&self, spec: LaunchSpec) -> tokio::task::JoinHandle<RunOutcome> {
        let active = Arc::new(Active {
            def: spec.def,
            stdin: tokio::sync::Mutex::new(None),
            cancel: Notify::new(),
            canceled: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            pgid: AtomicI32::new(0),
            steers: AtomicUsize::new(0),
        });
        self.active()
            .insert(spec.run.id().to_owned(), Arc::clone(&active));
        let engine = self.clone();
        // Every line the run logs carries its id, under the span of the
        // request that started it (`req{request_id=…}:run{run_id=…}`).
        let span = tracing::info_span!(
            "run",
            run_id = %spec.run.id(),
            agent = spec.def.id,
            project = spec.project_id.as_deref().unwrap_or(""),
        );
        tokio::spawn(tracing::Instrument::instrument(
            async move {
                let run_id = spec.run.id().to_owned();
                // Drops with the task: off the engine's runs, and ended if
                // the task panicked (nothing else would end it).
                let _task = RunTask {
                    engine: engine.clone(),
                    run: Arc::clone(&spec.run),
                    active: Arc::clone(&active),
                };
                // Every run, whatever its agent, leaves a start and an end
                // line in its span (QA-117); `finish` writes the end.
                tracing::info!(
                    resumed = spec.resume_session_id.is_some(),
                    model = spec.model.as_deref().unwrap_or("default"),
                    "run started"
                );
                // Project runs only: what the agent changes there is the turn's
                // result (spec L4); taken before the agent can write.
                // The window opens before the snapshot: whatever the agent
                // stamps falls inside it, and a run of the project that ends
                // during the walk keeps its window for this one.
                let turn = match spec.project_id.as_deref() {
                    Some(project) => {
                        let start = std::time::SystemTime::now();
                        let turn = engine.turn_windows.open(project, &run_id, start);
                        let cwd = spec.cwd.clone();
                        tokio::task::spawn_blocking(move || turn_files::Snapshot::take(&cwd))
                            .await
                            .ok()
                            .map(|before| turn.with_before(before))
                    }
                    None => None,
                };
                let outcome = engine.drive(spec, &active, turn).await;
                #[cfg(test)]
                test_hooks::panic_at(&run_id, test_hooks::AFTER_DRIVE);
                outcome
            },
            span,
        ))
    }

    /// Asks a run to stop: abort line (if the protocol has one), close
    /// stdin, SIGTERM the group, SIGKILL after the grace period. Returns
    /// false when the run is not in flight.
    pub fn cancel(&self, run_id: &str) -> bool {
        let Some(active) = self.active().get(run_id).cloned() else {
            return false;
        };
        active.canceled.store(true, Ordering::SeqCst);
        // `notify_one` keeps a permit if the loop is not waiting right now.
        active.cancel.notify_one();
        true
    }

    /// [`Self::cancel`] for every run in flight (daemon shutdown). Returns
    /// how many were asked to stop. They end canceled as
    /// [`FailureCategory::AppQuit`]: the chat says Contour was quit while
    /// they ran (QA-114), apart from a Stop (no category) and a crash
    /// ([`FailureCategory::DaemonRestart`], UI-008).
    pub fn cancel_all(&self) -> usize {
        let active: Vec<Arc<Active>> = self.active().values().cloned().collect();
        for run in &active {
            // A run the user already stopped stays theirs: it ends
            // `canceled`, not cut off by the shutdown.
            if !run.canceled.load(Ordering::SeqCst) {
                run.closing.store(true, Ordering::SeqCst);
            }
            run.canceled.store(true, Ordering::SeqCst);
            run.cancel.notify_one();
        }
        active.len()
    }

    /// Ends every run in flight at once, for a host that goes without
    /// waiting for [`Self::cancel_all`] (a test's daemon dropped mid-run,
    /// its runtime about to stop): each is marked stopped as by
    /// [`Self::cancel_all`], so no retry or later attempt spawns its agent
    /// again, then its live process group gets SIGKILL (Windows: its job is
    /// closed). The children are not waited for here: their tasks reap
    /// them, or the process exiting does. Nothing in the daemon calls it:
    /// a runtime that stops ends nothing (od-runtime invariant 10). Returns
    /// how many groups were killed.
    pub fn kill_all_now(&self) -> usize {
        self.cancel_all();
        let active: Vec<Arc<Active>> = self.active().values().cloned().collect();
        active
            .iter()
            .map(|run| run.pgid.load(Ordering::SeqCst))
            .filter(|&pgid| pgid > 0)
            .inspect(|&pgid| process::kill_group_now(pgid))
            .count()
    }

    /// Notes a file the app put in `project` (an upload), so a turn open
    /// now does not list it as the agent's (UI-012). See
    /// [`turn_files::Windows::note_placed`].
    pub fn note_placed(&self, project: &str, path: &str, len: u64, mtime_ms: f64) {
        self.turn_windows.note_placed(project, path, len, mtime_ms);
    }

    /// See [`crate::turn_files::Windows::note_saved`].
    pub fn note_saved(
        &self,
        project: &str,
        path: &str,
        prior: Option<(u64, f64)>,
        len: u64,
        mtime_ms: f64,
    ) {
        self.turn_windows
            .note_saved(project, path, prior, len, mtime_ms);
    }

    /// Runs whose agent is still being driven.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.active().len()
    }

    /// Writes one more user message to a live stream-json stdin.
    ///
    /// # Errors
    /// See [`SteerError`].
    pub async fn steer(&self, run: &Run, message: &str) -> Result<(), SteerError> {
        let active = self.active().get(run.id()).cloned();
        let Some(active) = active else {
            return Err(if run.status().is_terminal() {
                SteerError::RunTerminal
            } else {
                SteerError::NotFound
            });
        };
        if !active.def.supports_steer() {
            return Err(SteerError::RuntimeUnsupported);
        }
        if run.status().is_terminal() || active.canceled.load(Ordering::SeqCst) {
            return Err(SteerError::RunTerminal);
        }
        let mut stdin = active.stdin.lock().await;
        let Some(pipe) = stdin.as_mut() else {
            return Err(SteerError::StdinClosed);
        };
        let line = stream_json_user_line(message);
        if pipe.write_all(line.as_bytes()).await.is_err() || pipe.flush().await.is_err() {
            *stdin = None;
            return Err(SteerError::StdinClosed);
        }
        // Counted under the stdin lock: the turn's last `result` closes
        // stdin under it too, so a steer is counted or refused, never lost.
        active.steers.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    /// Drops every probed help flag, so the next run probes its binary
    /// again (Check again: an agent may have been upgraded).
    pub fn forget_capabilities(&self) {
        self.capabilities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    async fn capabilities_for(&self, def: &RuntimeDef, bin: &Path) -> Vec<String> {
        let key = tokio::fs::canonicalize(bin)
            .await
            .unwrap_or_else(|_| bin.to_path_buf());
        let stamp = tokio::fs::metadata(&key)
            .await
            .ok()
            .and_then(|meta| Some((meta.modified().ok()?, meta.len())));
        let cached = self
            .capabilities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .filter(|(seen, _)| *seen == stamp)
            .map(|(_, probed)| probed.clone());
        match cached {
            Some(Probed::Flags(flags)) => return flags,
            // A failed probe is not "no flags", but probing a CLI whose
            // `--help` hangs on every run would add its timeout to each.
            Some(Probed::Failed(at, flags)) if at.elapsed() < self.config().probe_retry_after => {
                return flags;
            }
            _ => {}
        }
        let config = self.config();
        let entry =
            match detect::probe_capabilities(def, bin, &config.path, config.probe_timeout).await {
                Some(flags) => Probed::Flags(flags),
                None => Probed::Failed(
                    std::time::Instant::now(),
                    detect::capabilities_from_version(def, bin, &config.path, config.probe_timeout)
                        .await,
                ),
            };
        let flags = match &entry {
            Probed::Flags(flags) | Probed::Failed(_, flags) => flags.clone(),
        };
        self.capabilities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key, (stamp, entry));
        flags
    }

    async fn drive(
        &self,
        spec: LaunchSpec,
        active: &Active,
        before: Option<turn_files::Turn>,
    ) -> RunOutcome {
        let run = &spec.run;
        #[cfg(test)]
        test_hooks::panic_at(run.id(), test_hooks::AT_START);
        let def = spec.def;
        let is_byok = def.stream_format == StreamFormat::Byok;
        let bin = if is_byok {
            None
        } else {
            spec.bin
                .clone()
                .filter(|b| detect::is_executable(b))
                .or_else(|| detect::resolve_bin(def, &self.config().path))
        };
        let shown_bin = match (&bin, &spec.byok) {
            (Some(b), _) => b.to_string_lossy().into_owned(),
            (None, Some(cfg)) if is_byok => cfg.label(),
            _ => def.bin.to_owned(),
        };
        run.emit_json(
            sse::START,
            &RunStartPayload {
                run_id: run.id().to_owned(),
                agent_id: def.id.to_owned(),
                bin: shown_bin,
                protocol_version: RUN_PROTOCOL_VERSION,
                cwd: Some(spec.cwd.to_string_lossy().into_owned()),
                project_id: spec.project_id.clone(),
                model: spec.model.clone(),
                reasoning: spec.reasoning.clone(),
                resumed: spec.resume_session_id.is_some(),
            },
        );
        // Once, not in each attempt: a retry sends the same files.
        if let Some(notice) = spec.pages.notice().filter(|_| is_byok) {
            run.emit_json(sse::AGENT, &notice);
        }
        let bin = match bin {
            Some(bin) => bin,
            None if is_byok => PathBuf::new(),
            None => {
                let message = format!("`{}` was not found on PATH", def.bin);
                return finish_turn(
                    &spec,
                    before.as_ref(),
                    Finish::failed(FailureCategory::SpawnFailed, message, None),
                    &[],
                )
                .await;
            }
        };
        let capabilities = if is_byok {
            Vec::new()
        } else {
            self.capabilities_for(def, &bin).await
        };

        let mut resume = spec.resume_session_id.clone();
        let mut prompt = spec.prompt.clone();
        let mut retries = 0u32;
        let mut resume_failed = false;
        loop {
            let session_id = match (def.session, &resume) {
                (_, Some(id)) => Some(id.clone()),
                (SessionIdSource::Minted, None) => Some(uuid::Uuid::new_v4().to_string()),
                (SessionIdSource::Captured | SessionIdSource::None, None) => None,
            };
            if def.prompt_input == PromptInput::Argv && prompt.len() > MAX_PROMPT_ARG_BYTES {
                let message = format!(
                    "the prompt is {} bytes, but {} takes it on the command line (at most {} \
                     bytes); reduce the skills or design-system context, or pick an agent that \
                     reads the prompt from stdin",
                    prompt.len(),
                    def.name,
                    MAX_PROMPT_ARG_BYTES
                );
                return finish_turn(
                    &spec,
                    before.as_ref(),
                    Finish::failed(FailureCategory::SpawnFailed, message, None),
                    &[],
                )
                .await;
            }
            let files = PromptFiles::stage(def);
            let mut args = def.build_args(&ArgvInput {
                model: spec.model.as_deref(),
                reasoning: spec.reasoning.as_deref(),
                service_tier: spec.service_tier.as_deref(),
                cwd: Some(&spec.cwd),
                extra_dirs: &spec.extra_dirs,
                resume_session_id: resume.as_deref(),
                new_session_id: session_id.as_deref(),
                permission: spec.permission,
                capabilities: &capabilities,
                prompt: Some(&prompt),
                log_file: files.log.as_deref(),
            });
            args.extend(spec.mcp.args.iter().cloned());
            let attempt = if is_byok {
                self.attempt_byok(&spec, active, &prompt).await
            } else {
                self.attempt(
                    &spec,
                    active,
                    SpawnSpec {
                        program: bin.clone(),
                        args,
                        cwd: spec.cwd.clone(),
                        env: spec.env.clone(),
                    },
                    &prompt,
                    resume.as_deref(),
                    files.log.as_deref(),
                )
                .await
            };
            drop(files);
            if attempt.resume_dropped {
                // Like a failed resume below, without a second spawn: the
                // stored session is not used again.
                tracing::info!(run = %run.id(), "agent cannot load sessions; started a fresh one");
                resume = None;
                resume_failed = true;
                // A retry below must send the whole transcript too.
                if let Some(full) = &spec.fallback_prompt {
                    prompt.clone_from(full);
                }
            }
            let session = attempt.session_id.clone().or(session_id);
            if attempt.canceled {
                let mut f = Finish::stopped(active, attempt.exit_code, attempt.signal.clone());
                f.session_id = session;
                f.resumed = resume.is_some();
                return finish_turn(&spec, before.as_ref(), f, &attempt.text_parts).await;
            }
            let failed = attempt.failure.is_some();
            if failed
                && resume.is_some()
                && !attempt.visible_output
                && attempt.mentions_any(def.resume_failure_markers)
            {
                // The stored session is gone: start over with the full
                // transcript, silently (spec 2.3).
                tracing::info!(run = %run.id(), "resume failed; reseeding a fresh session");
                resume = None;
                resume_failed = true;
                if let Some(full) = &spec.fallback_prompt {
                    prompt.clone_from(full);
                }
                continue;
            }
            if let Some((category, message)) = &attempt.failure {
                let transient = matches!(
                    category,
                    FailureCategory::RateLimit | FailureCategory::Transient
                );
                if transient && !attempt.visible_output && retries < MAX_RETRIES {
                    retries += 1;
                    let delay = retry_delay(self.config().retry_base, *category, retries);
                    tracing::info!(run = %run.id(), %message, ?delay, "retrying after a transient failure");
                    run.emit_json(
                        sse::RUN_RETRY_ATTEMPTED,
                        &RunRetryPayload {
                            retry_attempt_index: retries,
                            retry_max_attempts: MAX_RETRIES,
                            failure_category: Some(*category),
                            delay_ms: u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                        },
                    );
                    tokio::time::sleep(delay).await;
                    if active.canceled.load(Ordering::SeqCst) {
                        let f = Finish::stopped(active, None, None);
                        return finish_turn(&spec, before.as_ref(), f, &[]).await;
                    }
                    continue;
                }
            }
            for err in &attempt.held_errors {
                run.emit_json(sse::ERROR, err);
            }
            let mut attempt = attempt;
            if attempt.failure.is_none()
                && matches!(def.stream_format, StreamFormat::Plain | StreamFormat::Byok)
            {
                let pages = is_byok.then_some(&spec.pages);
                if let Err((message, cause)) = write_artifacts(run, &spec.cwd, pages, &mut attempt)
                {
                    run.emit_json(sse::ERROR, &cause.payload(&message));
                    attempt.cause = cause;
                    attempt.failure = Some((FailureCategory::AgentError, message));
                }
            }
            let mut f = match attempt.failure {
                Some((category, message)) => Finish::failed(category, message, attempt.exit_code),
                None => Finish::succeeded(attempt.exit_code),
            };
            f.cause = attempt.cause;
            f.signal = attempt.signal;
            f.session_id = session;
            f.resumed = resume.is_some();
            f.resume_failed = resume_failed;
            f.artifact_paths = attempt.written_files;
            return finish_turn(&spec, before.as_ref(), f, &attempt.text_parts).await;
        }
    }

    /// One process lifetime.
    async fn attempt(
        &self,
        spec: &LaunchSpec,
        active: &Active,
        spawn: SpawnSpec,
        prompt: &str,
        resume: Option<&str>,
        log_file: Option<&Path>,
    ) -> Attempt {
        let run = &spec.run;
        let def = spec.def;
        let mut att = Attempt::default();
        // Held until this attempt ends (see `crate::antigravity`).
        let _model_lock = match (
            def.id == ANTIGRAVITY.id,
            non_default(spec.model.as_deref()),
            log_file,
        ) {
            (true, Some(model), Some(log)) => Some(
                crate::antigravity::select_model(
                    crate::antigravity::settings_path(&home_of(&spec.env)),
                    model.to_owned(),
                    log.to_path_buf(),
                )
                .await,
            ),
            _ => None,
        };
        let mut parser: Box<dyn StreamParser> = parser_for(
            def.stream_format,
            &SessionContext {
                prompt: prompt.to_owned(),
                cwd: spec.cwd.clone(),
                model: spec.model.clone(),
                reasoning: spec.reasoning.clone(),
                resume_session_id: resume.map(str::to_owned),
                fallback_prompt: resume.and(spec.fallback_prompt.clone()),
                permission: spec.permission,
                acp_turn_end_completes: def.acp_turn_end_completes,
                mcp_servers: spec.mcp.acp_servers.clone(),
            },
        );
        let mut child = match process::spawn(&spawn) {
            Ok(c) => c,
            Err(err) => {
                att.failure = Some((
                    FailureCategory::SpawnFailed,
                    format!("could not start {}: {err}", spawn.program.display()),
                ));
                return att;
            }
        };
        let pgid = child.id().and_then(|p| i32::try_from(p).ok()).unwrap_or(0);
        active.pgid.store(pgid, Ordering::SeqCst);
        run.set_process(
            Some(pgid),
            Some(spawn.program.to_string_lossy().into_owned()),
        );
        #[cfg(test)]
        test_hooks::panic_after_spawn(run.id(), &spec.cwd);
        // Never the argv: some agents take the prompt there.
        tracing::info!(pid = pgid, bin = %spawn.program.display(), "agent process started");

        let (tx, mut rx) = mpsc::channel::<Line>(256);
        if let Some(out) = child.stdout.take() {
            tokio::spawn(read_lines(out, tx.clone(), Line::Stdout));
        }
        if let Some(err) = child.stderr.take() {
            tokio::spawn(read_lines(err, tx.clone(), Line::Stderr));
        }
        drop(tx);
        if let Some(mut stdin) = child.stdin.take() {
            let payload = match def.prompt_input {
                PromptInput::StreamJsonStdin => stream_json_user_line(prompt),
                PromptInput::TextStdin => prompt.to_owned(),
                PromptInput::AgyStdin => agy_user_line(prompt),
                // The protocol session writes its own requests; argv and
                // file prompts leave stdin empty.
                PromptInput::Rpc | PromptInput::Argv => String::new(),
            };
            let wrote =
                stdin.write_all(payload.as_bytes()).await.is_ok() && stdin.flush().await.is_ok();
            if wrote && def.prompt_input.keeps_stdin() {
                // Held open for steering until the turn ends, or for the
                // protocol until the prompt completes.
                *active.stdin.lock().await = Some(stdin);
            }
        }
        write_stdin(active, parser.take_writes()).await;

        let mut guard = ToolLoopGuard::new(self.config().tool_loop);
        let idle = self.config().idle_timeout.unwrap_or(def.idle_timeout);
        let tool_grace = self.config().open_tool_grace;
        // The silence allowed now, and when it runs out.
        let mut limit = idle;
        let mut deadline = tokio::time::Instant::now() + limit;
        // Each steer of this attempt asks for one more turn (and `result`).
        let steers_before = active.steers.load(Ordering::SeqCst);
        let exit_grace = if def.prompt_input == PromptInput::Rpc {
            self.config().exit_after_completion
        } else {
            self.config().exit_after_result
        };
        let mut events = Vec::new();
        let mut stop: Option<(FailureCategory, String)> = None;
        let mut exit: Option<std::process::ExitStatus> = None;
        let mut drain_deadline: Option<tokio::time::Instant> = None;
        let mut streams_open = true;
        let mut escalation: Option<tokio::task::JoinHandle<bool>> = None;
        // Set when the protocol completed and stdin was closed.
        let mut completion_deadline: Option<tokio::time::Instant> = None;
        let wait = child.wait();
        tokio::pin!(wait);

        loop {
            if !streams_open && exit.is_some() {
                break;
            }
            let sleep_until = drain_deadline.or(completion_deadline).unwrap_or(deadline);
            tokio::select! {
                line = rx.recv(), if streams_open => {
                    let Some(line) = line else {
                        streams_open = false;
                        continue;
                    };
                    match line {
                        Line::Stdout(text) => {
                            parser.line(&text, &mut events);
                            write_stdin(active, parser.take_writes()).await;
                            let verdicts = self
                                .apply_events(run, active, &mut att, &mut guard, &mut events)
                                .await;
                            if let Some(message) = verdicts
                                && stop.is_none() {
                                    stop = Some((FailureCategory::ToolLoop, message));
                                    let abort = parser.abort_line();
                                    escalation = Some(self.escalate(active, pgid, abort).await);
                                }
                            let steers = active.steers.load(Ordering::SeqCst) - steers_before;
                            let answered = def.prompt_input != PromptInput::StreamJsonStdin
                                || att.final_results > steers;
                            if parser.completed() && answered && !att.protocol_completed {
                                att.protocol_completed = true;
                                *active.stdin.lock().await = None;
                                completion_deadline =
                                    Some(tokio::time::Instant::now() + exit_grace);
                            }
                        }
                        Line::Stderr(text) => {
                            att.push_stderr(&text);
                            run.emit_json(sse::STDERR, &RunChunkPayload { chunk: format!("{text}\n") });
                        }
                    }
                    limit = if att.open_tools.is_empty() { idle } else { idle + tool_grace };
                    deadline = tokio::time::Instant::now() + limit;
                }
                status = &mut wait, if exit.is_none() => {
                    exit = Some(status.unwrap_or_else(|_| std::process::ExitStatus::default()));
                    drain_deadline = Some(tokio::time::Instant::now() + DRAIN_AFTER_EXIT);
                }
                () = active.cancel.notified(), if escalation.is_none() => {
                    att.canceled = true;
                    let abort = parser.abort_line();
                    escalation = Some(self.escalate(active, pgid, abort).await);
                }
                () = tokio::time::sleep_until(sleep_until) => {
                    if drain_deadline.is_some() {
                        // Exited; a grandchild still holds the pipes.
                        break;
                    }
                    if completion_deadline.take().is_some() {
                        // Done, but the agent waits for another prompt.
                        if escalation.is_none() {
                            escalation = Some(self.escalate(active, pgid, None).await);
                        }
                        continue;
                    }
                    if stop.is_none() && escalation.is_none() {
                        let message = format!("no output for {} s; stopping the agent", limit.as_secs());
                        stop = Some((FailureCategory::Timeout, message));
                        let abort = parser.abort_line();
                        escalation = Some(self.escalate(active, pgid, abort).await);
                    }
                    deadline = tokio::time::Instant::now() + limit;
                }
            }
        }
        parser.finish(&mut events);
        att.resume_dropped = parser.resume_dropped();
        let _ = self
            .apply_events(run, active, &mut att, &mut guard, &mut events)
            .await;
        *active.stdin.lock().await = None;
        if let Some(handle) = escalation {
            let _ = handle.await;
        }
        // The agent is gone but its group may not be (`cmd &`, a dev
        // server): the run owns those processes, so they end with it.
        if pgid > 0 && process::group_alive(pgid) {
            tracing::warn!(run = %run.id(), pgid, "agent left processes behind; stopping its group");
            process::terminate_group(pgid, self.config().kill_grace).await;
        }
        process::release_group(pgid);
        // Released: a later stop must not signal an id the OS may reuse.
        active.pgid.store(0, Ordering::SeqCst);
        run.set_process(None, None);
        let exit = exit.unwrap_or_default();
        att.exit_code = exit.code();
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            att.signal = exit.signal().map(signal_name);
        }
        if att.canceled {
            return att;
        }
        // A completed protocol session is stopped by us; its signal exit is
        // not a failure.
        att.failure = stop.or_else(|| att.classify_exit(exit.success() || att.protocol_completed));
        att
    }

    /// One BYOK call: the provider stream instead of a process.
    async fn attempt_byok(&self, spec: &LaunchSpec, active: &Active, prompt: &str) -> Attempt {
        let mut att = Attempt::default();
        let Some(config) = spec.byok.clone() else {
            att.fail_with(
                FailureCategory::SpawnFailed,
                "no API key is configured; add one in Settings".to_owned(),
                Cause {
                    code: Some(PROVIDER_NO_KEY_CODE.to_owned()),
                    params: Vec::new(),
                },
            );
            return att;
        };
        // Before the request: no answer can keep a page it does not show.
        if let Some(refusal) = &spec.pages.refused {
            att.fail_with(
                FailureCategory::AgentError,
                refusal.message(),
                Cause::page(refusal),
            );
            return att;
        }
        let (tx, mut rx) = mpsc::channel::<AgentEvent>(256);
        let mut task = tokio::spawn(byok::stream(
            ByokRequest {
                config,
                model: spec.model.clone(),
                prompt: prompt.to_owned(),
                read_only: spec.pages.read_only,
            },
            tx,
        ));
        let mut guard = ToolLoopGuard::new(self.config().tool_loop);
        let idle = self.config().idle_timeout.unwrap_or(spec.def.idle_timeout);
        let mut deadline = tokio::time::Instant::now() + idle;
        let mut events = Vec::new();
        let mut result = None;
        loop {
            tokio::select! {
                ev = rx.recv() => {
                    let Some(ev) = ev else {
                        // The stream task dropped its sender: it is done.
                        if result.is_none() {
                            result = Some((&mut task).await);
                        }
                        break;
                    };
                    deadline = tokio::time::Instant::now() + idle;
                    events.push(ev);
                    let _ = self
                        .apply_events(&spec.run, active, &mut att, &mut guard, &mut events)
                        .await;
                }
                joined = &mut task, if result.is_none() => {
                    result = Some(joined);
                }
                () = active.cancel.notified() => {
                    task.abort();
                    att.canceled = true;
                    return att;
                }
                () = tokio::time::sleep_until(deadline) => {
                    task.abort();
                    let seconds = idle.as_secs();
                    att.fail_with(
                        FailureCategory::Timeout,
                        format!("no output for {seconds} s; stopping the request"),
                        Cause {
                            code: Some(PROVIDER_SILENT_CODE.to_owned()),
                            params: vec![seconds.to_string()],
                        },
                    );
                    return att;
                }
            }
        }
        let failure = match result {
            Some(Ok(Ok(()))) | None => {
                byok::check_answer(&att.text_parts.concat(), spec.pages.read_only).err()
            }
            Some(Ok(Err(f))) => Some(f),
            Some(Err(join)) => Some(byok::ByokFailure {
                category: FailureCategory::AgentError,
                message: join.to_string(),
                code: None,
                params: Vec::new(),
            }),
        };
        if let Some(f) = failure {
            let cause = Cause {
                code: f.code.map(str::to_owned),
                params: f.params,
            };
            att.fail_with(f.category, f.message, cause);
        } else {
            att.failure = att.classify_exit(true);
        }
        att
    }

    /// Emits parsed events, applies Claude's stdin bookkeeping and the
    /// tool-loop guard. Returns a stop message when the guard says stop.
    async fn apply_events(
        &self,
        run: &Run,
        active: &Active,
        att: &mut Attempt,
        guard: &mut ToolLoopGuard,
        events: &mut Vec<AgentEvent>,
    ) -> Option<String> {
        let mut stop = None;
        for event in events.drain(..) {
            if event.is_visible_output() {
                att.visible_output = true;
            }
            match &event {
                AgentEvent::Error { message, code, .. } => {
                    att.error_text.push_str(message);
                    att.error_text.push('\n');
                    // Held until the attempt ends: a retried attempt's
                    // error is never shown.
                    att.held_errors.push(RunErrorPayload {
                        message: message.clone(),
                        code: code.clone(),
                        params: Vec::new(),
                    });
                    continue;
                }
                AgentEvent::Status {
                    session_id: Some(id),
                    ..
                } if active.def.session == SessionIdSource::Captured => {
                    att.session_id = Some(id.clone());
                }
                AgentEvent::TextDelta { delta } => att.text_parts.push(delta.clone()),
                AgentEvent::ToolInFlight { id, .. }
                    if !att.in_flight.admit(id, tokio::time::Instant::now()) =>
                {
                    continue;
                }
                AgentEvent::ToolResult { tool_use_id, .. } => {
                    att.open_tools.remove(tool_use_id);
                }
                AgentEvent::ToolUse { id, name, input } => {
                    att.open_tools.insert(id.clone());
                    if matches!(name.as_str(), "Write" | "Edit" | "MultiEdit")
                        && let Some(path) = input.get("file_path").and_then(Value::as_str)
                        && !att.written_files.iter().any(|p| p == path)
                    {
                        att.written_files.push(path.to_owned());
                    }
                }
                AgentEvent::TurnEnd { stop_reason }
                    if stop_reason != "tool_use"
                        && active.def.prompt_input == PromptInput::StreamJsonStdin =>
                {
                    // Turn over: close stdin so the CLI exits. Closing on
                    // `tool_use` would cut the answer short.
                    *active.stdin.lock().await = None;
                }
                AgentEvent::Usage {
                    stop_reason,
                    is_error,
                    ..
                } => {
                    if *is_error {
                        att.result_error = true;
                    }
                    // A turn's tool calls all have results by its end.
                    att.open_tools.clear();
                    let turn_over = *is_error || stop_reason.as_deref() != Some("tool_use");
                    if turn_over {
                        att.final_results += 1;
                    }
                    let steerable = active.def.prompt_input == PromptInput::StreamJsonStdin;
                    if steerable && turn_over {
                        *active.stdin.lock().await = None;
                    }
                }
                _ => {}
            }
            match guard.observe(&event) {
                Verdict::Continue => {}
                Verdict::Warn(warning) => {
                    run.emit_json(sse::AGENT, &event);
                    run.emit_json(sse::AGENT, &warning);
                    continue;
                }
                Verdict::Stop(warning) => {
                    run.emit_json(sse::AGENT, &event);
                    run.emit_json(sse::AGENT, &warning);
                    stop = Some("the agent kept repeating failing tool calls".to_owned());
                    continue;
                }
            }
            run.emit_json(sse::AGENT, &event);
        }
        stop
    }

    /// Spawns the stop sequence for the live attempt.
    async fn escalate(
        &self,
        active: &Active,
        pgid: i32,
        abort: Option<String>,
    ) -> tokio::task::JoinHandle<bool> {
        if let Some(line) = abort {
            let mut stdin = active.stdin.lock().await;
            if let Some(pipe) = stdin.as_mut() {
                let _ = pipe.write_all(line.as_bytes()).await;
                let _ = pipe.flush().await;
            }
            drop(stdin);
            let grace = self.config().kill_grace;
            if process::wait_group_gone(pgid, grace).await {
                return tokio::spawn(async { false });
            }
        }
        *active.stdin.lock().await = None;
        let grace = self.config().kill_grace;
        tokio::spawn(async move { process::terminate_group(pgid, grace).await })
    }
}

#[derive(Debug)]
enum Line {
    Stdout(String),
    Stderr(String),
}

async fn read_lines<R>(reader: R, tx: mpsc::Sender<Line>, wrap: fn(String) -> Line)
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match read_line_bounded(&mut reader, &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                while buf.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
                    buf.pop();
                }
                let text = String::from_utf8_lossy(&buf).into_owned();
                if tx.send(wrap(text)).await.is_err() {
                    break;
                }
            }
        }
    }
}

/// Reads one line, keeping at most [`MAX_LINE_BYTES`] of it.
async fn read_line_bounded<R>(
    reader: &mut BufReader<R>,
    buf: &mut Vec<u8>,
) -> std::io::Result<usize>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut total = 0;
    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            return Ok(total);
        }
        let (take, done) = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => (i + 1, true),
            None => (chunk.len(), false),
        };
        let room = MAX_LINE_BYTES.saturating_sub(buf.len());
        buf.extend_from_slice(&chunk[..take.min(room)]);
        reader.consume(take);
        total += take;
        if done {
            return Ok(total);
        }
    }
}

/// Writes protocol lines to the live stdin; a broken pipe closes it.
async fn write_stdin(active: &Active, lines: Vec<String>) {
    if lines.is_empty() {
        return;
    }
    let mut stdin = active.stdin.lock().await;
    let Some(pipe) = stdin.as_mut() else {
        return;
    };
    for line in lines {
        if pipe.write_all(line.as_bytes()).await.is_err() {
            *stdin = None;
            return;
        }
    }
    if pipe.flush().await.is_err() {
        *stdin = None;
    }
}

/// Splits the answer's `<artifact>` blocks into files in `cwd` and reports
/// each as a `Write` tool call, so the chat and `artifactPaths` see them.
/// `pages`: what an API-key run was sent, the only pages it may replace.
fn write_artifacts(
    run: &Run,
    cwd: &Path,
    pages: Option<&Pages>,
    att: &mut Attempt,
) -> Result<(), (String, Cause)> {
    let artifacts = artifact::extract(&att.text_parts.concat());
    let failed = |e: std::io::Error| {
        (
            format!("could not write the artifact into the project: {e}"),
            Cause::default(),
        )
    };
    let paths: Vec<PathBuf> = match pages {
        Some(pages) => pages::write(cwd, &artifacts, pages)
            .map_err(|e| match e {
                pages::WriteError::Refused(refusal) => (refusal.message(), Cause::page(&refusal)),
                pages::WriteError::Io(e) => failed(e),
            })?
            .iter()
            .map(|rel| pages::full_path(cwd, rel))
            .collect(),
        None => artifact::persist(cwd, &artifacts).map_err(failed)?,
    };
    for (i, (a, path)) in artifacts.iter().zip(paths).enumerate() {
        let path = path.to_string_lossy().into_owned();
        let id = format!("artifact-{}", i + 1);
        run.emit_json(
            sse::AGENT,
            &AgentEvent::ToolUse {
                id: id.clone(),
                name: "Write".to_owned(),
                input: json!({"file_path": path, "title": a.title}),
            },
        );
        run.emit_json(
            sse::AGENT,
            &AgentEvent::ToolResult {
                tool_use_id: id,
                content: format!("wrote {}", a.file_name),
                is_error: false,
            },
        );
        if !att.written_files.contains(&path) {
            att.written_files.push(path);
        }
    }
    Ok(())
}

/// One Antigravity stream-json `user` event (`encodeAntigravityStdinPrompt`).
#[must_use]
pub fn agy_user_line(text: &str) -> String {
    let mut line = json!({"event": "user", "message": {"content": text}}).to_string();
    line.push('\n');
    line
}

fn non_default(value: Option<&str>) -> Option<&str> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "default")
}

/// `HOME` of the agent's environment, else the daemon's.
fn home_of(env: &[(OsString, OsString)]) -> PathBuf {
    env.iter()
        .find(|(k, _)| k == "HOME")
        .map(|(_, v)| PathBuf::from(v))
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_default()
}

/// The agent's own log file for this attempt (Antigravity), removed when
/// dropped.
#[derive(Debug, Default)]
struct PromptFiles {
    log: Option<PathBuf>,
}

impl PromptFiles {
    fn stage(def: &RuntimeDef) -> Self {
        let mut files = Self::default();
        if def.id == ANTIGRAVITY.id {
            files.log = Some(std::env::temp_dir().join(format!(
                "od-{}-agy.log-{}",
                def.id,
                uuid::Uuid::new_v4()
            )));
        }
        files
    }
}

impl Drop for PromptFiles {
    fn drop(&mut self) {
        if let Some(path) = &self.log {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// One stream-json user message line.
#[must_use]
pub fn stream_json_user_line(text: &str) -> String {
    let mut line = json!({
        "type": "user",
        "message": {"role": "user", "content": [{"type": "text", "text": text}]}
    })
    .to_string();
    line.push('\n');
    line
}

/// What the UI words a failure from: the `code` and `params` of its
/// `error` and `end`. Empty for a message shown as it is.
#[derive(Debug, Clone, Default)]
struct Cause {
    code: Option<String>,
    params: Vec<String>,
}

impl Cause {
    fn page(refusal: &PageRefusal) -> Self {
        Self {
            code: Some(refusal.code.to_owned()),
            params: refusal.params(),
        }
    }

    fn payload(&self, message: &str) -> RunErrorPayload {
        RunErrorPayload {
            message: message.to_owned(),
            code: self.code.clone(),
            params: self.params.clone(),
        }
    }
}

#[derive(Debug, Default)]
struct Attempt {
    canceled: bool,
    /// The protocol session reported the prompt complete.
    protocol_completed: bool,
    visible_output: bool,
    held_errors: Vec<RunErrorPayload>,
    error_text: String,
    stderr_tail: String,
    session_id: Option<String>,
    /// The protocol opened a fresh session instead of the stored one.
    resume_dropped: bool,
    text_parts: Vec<String>,
    written_files: Vec<String>,
    result_error: bool,
    exit_code: Option<i32>,
    signal: Option<String>,
    failure: Option<(FailureCategory, String)>,
    /// Of `failure`.
    cause: Cause,
    /// Spaces `tool_in_flight` updates in time.
    in_flight: InFlightGate,
    /// Tool calls without a result yet: the silence allowed grows by
    /// [`EngineConfig::open_tool_grace`] while there is one.
    open_tools: HashSet<String>,
    /// `usage` events that closed a turn (error, or not `tool_use`).
    final_results: usize,
}

impl Attempt {
    /// Fails the attempt; its error is held until the attempt ends.
    fn fail_with(&mut self, category: FailureCategory, message: String, cause: Cause) {
        self.error_text.push_str(&message);
        self.held_errors.push(cause.payload(&message));
        self.failure = Some((category, message));
        self.cause = cause;
    }

    fn push_stderr(&mut self, line: &str) {
        self.stderr_tail.push_str(line);
        self.stderr_tail.push('\n');
        if self.stderr_tail.len() > STDERR_TAIL_BYTES {
            let mut cut = self.stderr_tail.len() - STDERR_TAIL_BYTES;
            while !self.stderr_tail.is_char_boundary(cut) {
                cut += 1;
            }
            self.stderr_tail.drain(..cut);
        }
    }

    fn mentions_any(&self, markers: &[&str]) -> bool {
        markers
            .iter()
            .any(|m| self.stderr_tail.contains(m) || self.error_text.contains(m))
    }

    fn classify_exit(&self, success: bool) -> Option<(FailureCategory, String)> {
        if success && !self.result_error && self.held_errors.is_empty() {
            return None;
        }
        let evidence = format!("{}\n{}", self.error_text, self.stderr_tail);
        let message = self
            .held_errors
            .last()
            .map(|e| e.message.clone())
            .or_else(|| stderr_message(&self.stderr_tail))
            .unwrap_or_else(|| match self.exit_code {
                Some(code) => format!("agent exited with code {code}"),
                None => "agent was terminated by a signal".to_owned(),
            });
        Some((classify(&evidence), message))
    }
}

/// The line of a failed agent's stderr that says what went wrong. With
/// `at …` frames (a Node crash), the last line before the first frame that
/// is not part of the trace: Node prints the error's fields (`{ code: … }`)
/// and its own version after the frames. Otherwise the last line that is
/// not part of a trace (Python ends with its exception).
fn stderr_message(stderr: &str) -> Option<String> {
    let lines: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
    let head = lines
        .iter()
        .position(|l| l.trim().starts_with("at "))
        .filter(|&first| first > 0)
        .map_or(&lines[..], |first| &lines[..first]);
    head.iter()
        .rev()
        .find(|l| !is_trace_line(l))
        .or(lines.last())
        .map(|l| l.trim().to_owned())
}

/// A stack frame (`    at f (file:1:2)`, Python's `  File "…", line 1`,
/// any indented line) or a bare source location (`file:///cli.js:4123`).
fn is_trace_line(line: &str) -> bool {
    let t = line.trim();
    line.starts_with([' ', '\t'])
        || t.starts_with("at ")
        || (!t.contains(' ')
            && t.rsplit(':')
                .next()
                .is_some_and(|n| n.parse::<u32>().is_ok()))
}

/// Transient vs. permanent, from error text and stderr.
#[must_use]
pub fn classify(evidence: &str) -> FailureCategory {
    let lower = evidence.to_lowercase();
    let any = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));
    if any(&[
        "rate limit",
        "rate_limit",
        "429",
        "too many requests",
        "overloaded",
    ]) {
        FailureCategory::RateLimit
    } else if any(&[
        "econnreset",
        "etimedout",
        "econnrefused",
        "socket hang up",
        "network error",
        "connection reset",
        "stream disconnected",
        "503",
        "502",
        "504",
        "service unavailable",
    ]) {
        FailureCategory::Transient
    } else {
        FailureCategory::AgentError
    }
}

/// `base` (×2 for rate limits) doubled per retry, capped at 8 s, ±20 %.
#[must_use]
pub fn retry_delay(base: Duration, category: FailureCategory, attempt: u32) -> Duration {
    let base = if category == FailureCategory::RateLimit {
        base * 2
    } else {
        base
    };
    let doubled = base.saturating_mul(1 << attempt.saturating_sub(1).min(5));
    let capped = doubled.min(Duration::from_secs(8));
    // Jitter from the clock's sub-second noise; no RNG dependency needed.
    let noise = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() % 400);
    let factor = 0.8 + f64::from(noise) / 1000.0;
    capped.mul_f64(factor)
}

#[cfg(unix)]
fn signal_name(sig: i32) -> String {
    match sig {
        9 => "SIGKILL".to_owned(),
        15 => "SIGTERM".to_owned(),
        2 => "SIGINT".to_owned(),
        n => format!("signal {n}"),
    }
}

struct Finish {
    status: RunStatus,
    code: Option<i32>,
    signal: Option<String>,
    category: Option<FailureCategory>,
    error: Option<String>,
    cause: Cause,
    session_id: Option<String>,
    resumed: bool,
    resume_failed: bool,
    artifact_paths: Vec<String>,
}

impl Finish {
    fn base(status: RunStatus, code: Option<i32>) -> Self {
        Self {
            status,
            code,
            signal: None,
            category: None,
            error: None,
            cause: Cause::default(),
            session_id: None,
            resumed: false,
            resume_failed: false,
            artifact_paths: Vec::new(),
        }
    }

    fn succeeded(code: Option<i32>) -> Self {
        Self::base(RunStatus::Succeeded, code)
    }

    fn canceled(code: Option<i32>, signal: Option<String>) -> Self {
        let mut f = Self::base(RunStatus::Canceled, code);
        f.signal = signal;
        f
    }

    /// A run that was asked to stop: canceled by the user, or canceled as
    /// [`FailureCategory::AppQuit`] when the daemon is shutting down.
    fn stopped(active: &Active, code: Option<i32>, signal: Option<String>) -> Self {
        let mut f = Self::canceled(code, signal);
        if active.closing.load(Ordering::SeqCst) {
            f.category = Some(FailureCategory::AppQuit);
            f.error = Some(SHUTDOWN_ERROR.to_owned());
        }
        f
    }

    fn failed(category: FailureCategory, message: String, code: Option<i32>) -> Self {
        let mut f = Self::base(RunStatus::Failed, code);
        f.category = Some(category);
        f.error = Some(message);
        f
    }
}

/// [`finish`], after adding the files the turn changed outside the write
/// tools (the run takes no events once it has ended).
async fn finish_turn(
    spec: &LaunchSpec,
    before: Option<&turn_files::Turn>,
    mut f: Finish,
    text_parts: &[String],
) -> RunOutcome {
    if let Some(before) = before {
        // Thousands of frames can come back: no quadratic `contains`.
        let mut seen: HashSet<String> = f.artifact_paths.iter().cloned().collect();
        for path in turn_files::report(&spec.run, &spec.cwd, before).await {
            if seen.insert(path.clone()) {
                f.artifact_paths.push(path);
            }
        }
    }
    if f.status == RunStatus::Succeeded
        && let Some(key) = &spec.next_step_key
    {
        // Before `end`: the run takes no events once it has ended.
        let suggestions = od_contracts::next_step::parse(&text_parts.concat(), key);
        if !suggestions.is_empty() {
            spec.run
                .emit_json(sse::AGENT, &AgentEvent::NextSteps { suggestions });
        }
    }
    finish(&spec.run, f, text_parts)
}

/// At most this many characters of a failure's reason go to the log.
const LOGGED_REASON_CHARS: usize = 300;

/// A failure's reason for the log: one line, cut to
/// [`LOGGED_REASON_CHARS`].
fn logged_reason(message: &str) -> String {
    let line: String = message.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(LOGGED_REASON_CHARS) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

fn finish(run: &Run, f: Finish, text_parts: &[String]) -> RunOutcome {
    if f.status == RunStatus::Failed {
        // In the run's span: `grep <run ref> daemon.log` gives why it
        // failed. The reason is the one the user reads under the turn (the
        // agent's error line, or ours), on one line and cut; never the
        // prompt or the agent's reply.
        tracing::warn!(
            category = ?f.category,
            exit_code = ?f.code,
            signal = ?f.signal,
            reason = %f.error.as_deref().map(logged_reason).unwrap_or_default(),
            "run failed"
        );
    } else {
        tracing::info!(
            status = ?f.status,
            exit_code = ?f.code,
            signal = ?f.signal,
            files = f.artifact_paths.len(),
            "run ended"
        );
    }
    if f.status == RunStatus::Failed
        && let Some(message) = &f.error
    {
        // Spawn and guard failures have no agent error of their own. One with
        // a code was told already, with it (`Attempt::fail_with`).
        if f.cause.code.is_none()
            && matches!(
                f.category,
                Some(
                    FailureCategory::SpawnFailed
                        | FailureCategory::Timeout
                        | FailureCategory::ToolLoop
                )
            )
        {
            run.emit_error(message, None);
        }
    }
    run.finish(RunEndPayload {
        status: f.status,
        code: f.code,
        signal: f.signal,
        terminal_at: od_runs::now_ms(),
        artifact_paths: f.artifact_paths,
        resumable: f.session_id.is_some() && f.status != RunStatus::Succeeded,
        retryable: f.status == RunStatus::Failed,
        failure_category: f.category,
        error: f.error,
        error_code: f.cause.code,
        error_params: f.cause.params,
    });
    RunOutcome {
        status: f.status,
        session_id: f.session_id,
        resumed: f.resumed,
        resume_failed: f.resume_failed,
        // The stored message and the next turns' transcript: no markers.
        text: od_contracts::next_step::strip(&text_parts.concat()).into_owned(),
        exit_code: f.code,
        failure_category: f.category,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use od_runs::{RunMeta, Runs};

    /// Launches run `id` of Claude, looked for on `path` only.
    fn launch_claude(
        tmp: &Path,
        id: &str,
        path: &Path,
    ) -> (RunEngine, Arc<Run>, tokio::task::JoinHandle<RunOutcome>) {
        let runs = Runs::new(tmp.join("runs"));
        let (run, _) = runs
            .create_or_reuse(RunMeta {
                run_id: id.into(),
                agent_id: "claude".into(),
                ..RunMeta::default()
            })
            .unwrap();
        let mut config = EngineConfig::from_env();
        config.path = path.as_os_str().to_owned();
        config.kill_grace = Duration::from_millis(500);
        let engine = RunEngine::new(config);
        let handle = engine.launch(LaunchSpec {
            run: Arc::clone(&run),
            def: &crate::def::CLAUDE,
            cwd: tmp.to_path_buf(),
            prompt: "go".into(),
            fallback_prompt: None,
            model: None,
            reasoning: None,
            service_tier: None,
            bin: None,
            extra_dirs: Vec::new(),
            resume_session_id: None,
            permission: PermissionMode::Auto,
            env: vec![("PATH".into(), path.as_os_str().to_owned())],
            project_id: None,
            byok: None,
            pages: Pages::default(),
            mcp: McpLaunch::default(),
            next_step_key: None,
        });
        (engine, run, handle)
    }

    /// Every event of `run`, until its `end`. The limit only stops a hung
    /// test: it covers the help probe of the fake agent (up to
    /// `detect::PROBE_TIMEOUT` twice), which took over 5 s with the whole
    /// suite running, and the 10 s `panic_after_spawn` waits for `ready`.
    async fn events_until_end(run: &Arc<Run>) -> Vec<od_runs::RunEvent> {
        let mut sub = run.subscribe(0);
        let mut out = Vec::new();
        tokio::time::timeout(Duration::from_secs(30), async {
            while let Some(ev) = sub.next().await {
                out.push((*ev).clone());
            }
        })
        .await
        .expect("no end within 30 s");
        out
    }

    fn ends(events: &[od_runs::RunEvent]) -> Vec<RunEndPayload> {
        events
            .iter()
            .filter(|e| e.event == sse::END)
            .map(|e| serde_json::from_value(e.data.clone()).unwrap())
            .collect()
    }

    /// A run whose task panics still ends, failed, within 5 s, and leaves
    /// the engine: a Stop then finds nothing in flight.
    #[tokio::test]
    async fn a_run_whose_task_panics_still_ends_failed() {
        let tmp = tempfile::tempdir().unwrap();
        let (engine, run, handle) = launch_claude(tmp.path(), test_hooks::AT_START, tmp.path());
        let events = events_until_end(&run).await;
        let ends = ends(&events);
        assert_eq!(ends.len(), 1, "{events:?}");
        assert_eq!(ends[0].status, RunStatus::Failed);
        assert_eq!(ends[0].error.as_deref(), Some(PANIC_ERROR));
        assert!(ends[0].retryable);
        assert!(
            events
                .iter()
                .any(|e| e.event == sse::ERROR && e.data["message"] == PANIC_ERROR),
            "{events:?}"
        );
        assert_eq!(run.status(), RunStatus::Failed);
        assert!(handle.await.unwrap_err().is_panic());
        assert_eq!(engine.in_flight(), 0);
        assert!(!engine.cancel(run.id()));
    }

    /// A panic after the run ended adds nothing: one `end`, the run's own,
    /// and no error of ours.
    #[tokio::test]
    async fn a_panic_after_the_end_adds_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        // Nothing on this PATH: the run ends failed, the agent not found.
        let (engine, run, handle) = launch_claude(tmp.path(), test_hooks::AFTER_DRIVE, tmp.path());
        let events = events_until_end(&run).await;
        assert!(handle.await.unwrap_err().is_panic());
        let ends = ends(&events);
        assert_eq!(ends.len(), 1, "{events:?}");
        assert_eq!(ends[0].failure_category, Some(FailureCategory::SpawnFailed));
        assert!(
            !events.iter().any(|e| e.data["message"] == PANIC_ERROR),
            "{events:?}"
        );
        assert_eq!(engine.in_flight(), 0);
    }

    /// A panic while the agent runs stops its whole group before the run
    /// ends (invariant 1): no agent keeps writing after the chat says the
    /// turn is over.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_panic_with_the_agent_running_stops_its_group() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let pids = tmp.path().join("pids");
        let script = format!(
            "#!/bin/sh\nPATH=/bin:/usr/bin\nfor a in \"$@\"; do case \"$a\" in --help|--version) exit 0;; esac; done\n\
             sleep 300 &\necho \"$$ $!\" > \"{pids}\"\ntouch \"{ready}\"\nsleep 300\n",
            pids = pids.display(),
            ready = tmp.path().join("ready").display(),
        );
        let claude = bin.join("claude");
        std::fs::write(&claude, script).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (engine, run, handle) = launch_claude(tmp.path(), test_hooks::AFTER_SPAWN, &bin);
        let events = events_until_end(&run).await;
        assert!(handle.await.unwrap_err().is_panic());
        assert_eq!(ends(&events)[0].error.as_deref(), Some(PANIC_ERROR));
        let pids: Vec<i32> = std::fs::read_to_string(&pids)
            .unwrap()
            .split_whitespace()
            .map(|p| p.parse().unwrap())
            .collect();
        assert_eq!(pids.len(), 2);
        // The leader is the group: gone, and the job it left with it.
        assert!(
            !process::group_alive(pids[0]),
            "the agent's group outlived its run"
        );
        let bg_alive = std::process::Command::new("kill")
            .args(["-0", &pids[1].to_string()])
            .status()
            .unwrap()
            .success();
        assert!(!bg_alive, "a process the agent started outlived its run");
        assert_eq!(engine.in_flight(), 0);
        let state = std::fs::read_to_string(run.dir().join("state.json")).unwrap();
        assert!(state.contains("\"pgid\": null"), "{state}");
    }

    /// The group of an agent that ended is released, and its id is no
    /// longer the run's: a panic after that signals nothing, as the OS may
    /// have given that id to another process meanwhile.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_panic_after_the_agent_ended_signals_no_group() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let pid = tmp.path().join("pid");
        let script = format!(
            "#!/bin/sh\nPATH=/bin:/usr/bin\nfor a in \"$@\"; do case \"$a\" in --help|--version) exit 0;; esac; done\n\
             echo \"$$\" > \"{pid}\"\nexit 0\n",
            pid = pid.display(),
        );
        let claude = bin.join("claude");
        std::fs::write(&claude, script).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (engine, run, handle) = launch_claude(tmp.path(), test_hooks::AFTER_DRIVE, &bin);
        let events = events_until_end(&run).await;
        assert!(handle.await.unwrap_err().is_panic());
        assert_eq!(ends(&events).len(), 1, "{events:?}");
        // The agent ran: its group had an id the drop could have signaled.
        let pgid: i32 = std::fs::read_to_string(&pid)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(pgid > 0);
        assert_eq!(
            test_hooks::signaled(test_hooks::AFTER_DRIVE),
            Vec::<i32>::new()
        );
        assert_eq!(engine.in_flight(), 0);
    }

    #[test]
    fn a_logged_reason_is_one_short_line() {
        assert_eq!(logged_reason("agent says\n  no"), "agent says no");
        let long = "é".repeat(LOGGED_REASON_CHARS + 50);
        let cut = logged_reason(&long);
        assert_eq!(cut.chars().count(), LOGGED_REASON_CHARS + 1);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn classification() {
        assert_eq!(
            classify("API Error: 429 Too Many Requests"),
            FailureCategory::RateLimit
        );
        assert_eq!(classify("read ECONNRESET"), FailureCategory::Transient);
        assert_eq!(classify("invalid model"), FailureCategory::AgentError);
    }

    #[test]
    fn a_crash_reads_as_its_error_not_its_stack_frame() {
        // As Node 26 prints it: after the frames come the error's fields
        // and `Node.js v…`, neither of which says what went wrong.
        let node = include_str!("../tests/fixtures/node-crash.stderr");
        assert_eq!(
            stderr_message(node).as_deref(),
            Some("Error: ENOSPC: no space left on device, write")
        );
        let bare = "file:///opt/claude-code/cli.js:4123\n\
                    Error: ENOSPC: no space left on device, write\n    \
                    at Object.writeSync (node:fs:927:3)\n";
        assert_eq!(
            stderr_message(bare).as_deref(),
            Some("Error: ENOSPC: no space left on device, write")
        );
        let python = "Traceback (most recent call last):\n  File \"x.py\", line 1, in <module>\nValueError: bad key\n";
        assert_eq!(
            stderr_message(python).as_deref(),
            Some("ValueError: bad key")
        );
        assert_eq!(
            stderr_message("Invalid API key · Please run /login\n\n").as_deref(),
            Some("Invalid API key · Please run /login")
        );
        // Nothing but frames: the last one beats no message at all.
        assert_eq!(
            stderr_message("    at a (x.js:1:1)\n").as_deref(),
            Some("at a (x.js:1:1)")
        );
        assert_eq!(stderr_message("\n"), None);
    }

    #[test]
    fn retry_delay_doubles_for_rate_limit_and_caps() {
        let base = Duration::from_millis(500);
        let d = retry_delay(base, FailureCategory::Transient, 1);
        assert!(d >= Duration::from_millis(400) && d <= Duration::from_millis(600));
        let r = retry_delay(base, FailureCategory::RateLimit, 1);
        assert!(r >= Duration::from_millis(800) && r <= Duration::from_millis(1200));
        assert!(retry_delay(base, FailureCategory::Transient, 9) <= Duration::from_millis(9600));
    }
}
