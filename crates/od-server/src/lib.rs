//! HTTP API of the Contour daemon.
//!
//! Binds loopback by default. Binding elsewhere requires `OD_API_TOKEN`.
//! Browser requests pass the origin guard (spec 2.2).

pub mod cas;
pub mod doctor;
pub mod error;
pub mod guard;
pub mod lock;
pub mod logs;
pub mod request_id;
pub mod routes;
pub mod search;
pub mod skill_export;
pub mod slide_follow;
pub mod spawn;
pub mod state;
pub mod version_diff;

use anyhow::Context;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use od_content::{ContentRoots, ContentStore, RESOURCE_ROOT_ENV};
use od_store::{DataDir, Store};
use std::future::IntoFuture;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub use lock::{DaemonLock, LockError};
pub use routes::platform::Platform;
pub use state::{AppState, DEFAULT_HOST, DEFAULT_PORT, Preview, RunContext, ServerConfig, Stopped};

/// Request bodies up to 200 MiB (largest expected design asset).
const MAX_BODY_BYTES: usize = MAX_BODY_MB as usize * 1024 * 1024;
/// [`MAX_BODY_BYTES`] in MB, as a refused upload says it.
pub(crate) const MAX_BODY_MB: u64 = 200;

/// Lets the store tell an agent's page from one written outside the app
/// while a run goes (QA-127): the start of the earliest run of a project
/// that has not ended, from the registry (held weakly: the store outlives
/// no daemon).
fn tell_store_of_runs(state: &AppState) {
    let registry = Arc::downgrade(&state.runs.registry);
    state.store.set_live_runs(move |project| {
        registry
            .upgrade()?
            .list()
            .iter()
            .filter(|run| {
                run.meta().project_id.as_deref() == Some(project) && !run.status().is_terminal()
            })
            .map(|run| run.meta().created_at)
            .min()
    });
}

/// Builds the API router over `state`.
pub fn router(state: AppState) -> Router {
    use routes::{content, conversations, files, projects, raw, runs, system};
    tell_store_of_runs(&state);
    let api = Router::new()
        .route("/api/health", get(system::health))
        .route("/api/version", get(system::version))
        .route("/api/licenses/{name}", get(routes::licenses::get))
        .route("/api/browser", get(system::browser))
        .route("/api/projects", get(projects::list).post(projects::create))
        .route(
            "/api/projects/{id}",
            get(projects::get)
                .patch(projects::update)
                .delete(projects::delete),
        )
        .route("/api/projects/{id}/duplicate", post(projects::duplicate))
        .route(
            "/api/projects/{id}/files",
            get(files::list).post(files::write),
        )
        .route(
            "/api/projects/{id}/files/{*path}",
            get(files::get).post(files::post).delete(files::delete),
        )
        .route("/api/projects/{id}/search", get(files::search))
        .route("/api/projects/{id}/upload", post(files::upload))
        .route(
            "/api/projects/{id}/drafts/{session}/release",
            post(files::release_drafts),
        )
        .route("/api/projects/{id}/raw/{*path}", get(raw::raw))
        .route("/api/projects/{id}/react/{*path}", get(raw::react))
        .route("/api/skills", get(content::list_skills))
        .route("/api/skills/{id}", get(content::get_skill))
        .route("/api/design-templates", get(content::list_design_templates))
        .route(
            "/api/design-templates/{id}",
            get(content::get_design_template),
        )
        .route(
            "/api/design-templates/{id}/example",
            get(content::get_design_template_example),
        )
        .route("/api/design-systems", get(content::list_design_systems))
        .route("/api/design-systems/{id}", get(content::get_design_system))
        .route("/api/craft", get(content::list_craft))
        .route("/api/craft/{id}", get(content::get_craft))
        .route(
            "/api/projects/{id}/conversations",
            get(conversations::list).post(conversations::create),
        )
        .route(
            "/api/projects/{id}/conversations/{cid}/messages",
            get(conversations::messages),
        )
        .route(
            "/api/projects/{id}/conversations/{cid}/messages/{mid}",
            axum::routing::put(conversations::put_message),
        )
        .route("/api/agents", get(runs::agents))
        .route("/api/agents/rescan", post(runs::rescan_agents))
        .route("/api/runs", get(runs::list).post(runs::create))
        .route("/api/runs/{id}", get(runs::get))
        .route("/api/runs/{id}/events", get(runs::events))
        .route("/api/runs/{id}/cancel", post(runs::cancel))
        .route("/api/runs/{id}/steer", post(runs::steer))
        .route("/api/runs/{id}/checkpoint", get(routes::checkpoints::get))
        .route(
            "/api/runs/{id}/checkpoint/file",
            get(routes::checkpoints::side_file),
        )
        .route(
            "/api/runs/{id}/checkpoint/diff",
            get(routes::checkpoints::side_diff),
        )
        .route(
            "/api/runs/{id}/checkpoint/points",
            get(routes::checkpoints::points),
        )
        .route(
            "/api/runs/{id}/checkpoint/compare",
            get(routes::checkpoints::points_compare),
        )
        .route(
            "/api/runs/{id}/checkpoint/keep",
            get(routes::checkpoints::keep_plan),
        )
        .route(
            "/api/runs/{id}/checkpoint/{side}/{scope}/{*path}",
            get(routes::checkpoints::compare_file),
        )
        .route(
            "/api/runs/{id}/checkpoint/at/{point}/{scope}/{*path}",
            get(routes::checkpoints::point_frame_file),
        )
        .route("/api/runs/{id}/undo", post(routes::checkpoints::undo))
        .route("/api/runs/{id}/redo", post(routes::checkpoints::redo))
        .route("/api/runs/{id}/keep", post(routes::checkpoints::keep))
        .merge(routes::ui::routes(&state.config.resource_root))
        .merge(routes::export::routes(&state))
        .merge(routes::file_ops::routes())
        .merge(routes::media::routes(&state))
        .merge(routes::comments::routes())
        .merge(routes::handoff::routes())
        .merge(routes::agent_w3::routes())
        .merge(routes::chat_ops::routes())
        .merge(routes::preview_tools::routes(&state))
        .merge(routes::w3::routes(&state))
        .merge(routes::library::routes())
        .merge(routes::manage::routes())
        .merge(routes::manual_edit::routes())
        .merge(routes::c2::routes())
        .merge(routes::agent_setup::routes());
    let api = routes::preview::mount(api, &state);
    let api = routes::platform::mount(api, &state);
    api.layer(axum::middleware::from_fn_with_state(
        state.clone(),
        guard::agent_writes,
    ))
    .layer(axum::middleware::from_fn_with_state(
        state.clone(),
        guard::origin_guard,
    ))
    .layer(axum::middleware::from_fn_with_state(
        state.clone(),
        guard::token_guard,
    ))
    .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
    .layer(axum::middleware::from_fn(request_id::tag))
    .with_state(state)
}

/// Finds bundled content: `OD_RESOURCE_ROOT`, then `content/` next to the
/// executable (or one level up), the working directory, and the source tree.
#[must_use]
pub fn resolve_resource_root() -> PathBuf {
    if let Some(root) = std::env::var_os(RESOURCE_ROOT_ENV).filter(|v| !v.is_empty()) {
        return PathBuf::from(root);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        candidates.push(exe_dir.join("content"));
        candidates.push(exe_dir.join("../content"));
        candidates.push(exe_dir.join("../../content"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("content"));
    }
    let source_tree = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content");
    candidates
        .into_iter()
        .find(|c| c.join("skills").is_dir())
        .unwrap_or(source_tree)
}

/// Options for [`serve`].
#[derive(Debug, Clone)]
pub struct ServeOptions {
    pub host: String,
    pub port: u16,
    pub data_dir: DataDir,
    pub resource_root: PathBuf,
    pub api_token: Option<String>,
    pub allowed_origins: Vec<String>,
    /// Agents are found on the login shell's `PATH`, as in the desktop
    /// app ([`od_runtime::EngineConfig::with_login_path`]): its
    /// `<app> daemon start`. `od` keeps the `PATH` it was started with.
    pub login_path: bool,
}

impl ServeOptions {
    /// Defaults from the environment: `OD_DATA_DIR`, `OD_RESOURCE_ROOT`,
    /// `OD_API_TOKEN`, `OD_ALLOWED_ORIGINS`.
    #[must_use]
    pub fn from_env(host: String, port: u16) -> Self {
        Self {
            host,
            port,
            data_dir: DataDir::from_env(),
            resource_root: resolve_resource_root(),
            api_token: std::env::var("OD_API_TOKEN").ok().filter(|t| !t.is_empty()),
            allowed_origins: std::env::var("OD_ALLOWED_ORIGINS")
                .unwrap_or_default()
                .split(',')
                .map(|o| o.trim().trim_end_matches('/').to_owned())
                .filter(|o| !o.is_empty())
                .collect(),
            login_path: false,
        }
    }
}

fn is_loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Restores runs from `<data>/runs`: in-flight runs of a crashed daemon
/// are ended as failed, their leftover process groups killed, and their
/// assistant messages marked failed. A run whose `end` was already in its
/// log keeps it, and its turn is recorded as it ended.
///
/// Takes the data dir's [`DaemonLock`]: only the sole daemon on a folder may
/// treat its running runs as orphans.
///
/// # Errors
/// When the runs folder cannot be listed.
pub async fn open_runs(store: &Store, _lock: &DaemonLock) -> anyhow::Result<Arc<od_runs::Runs>> {
    let dir = store.data_dir().runs_dir();
    // Start-up, before any request: no span to keep (tests/spawn_in_span.rs).
    let (runs, report) = tokio::task::spawn_blocking(move || od_runs::Runs::load(dir))
        .await?
        .context("loading runs")?;
    for (run_id, orphan) in &report.interrupted {
        if let Some(orphan) = orphan
            && od_runtime::process::reap_orphan(orphan.pgid, orphan.bin.as_deref())
        {
            tracing::warn!(run = %run_id, pgid = orphan.pgid, "killed an orphaned agent");
        }
    }
    // Before the sweep below, which calls every turn still running failed.
    let recorded =
        routes::runs::record_runs_ended_on_disk(store, &runs, &report.ended_on_disk).await?;
    let failed = store.fail_interrupted_messages()?;
    // Their turns' checkpoints were never ended: none, and the bytes only
    // their starts held go (#525). Only those runs' projects are read.
    for run_id in report
        .interrupted
        .iter()
        .map(|(id, _)| id)
        .chain(&report.ended_on_disk)
    {
        store.settle_interrupted_checkpoint(run_id);
    }
    // No run of this folder goes on now: their look folders a crash left
    // go, and the copies it cut short (#443, #439).
    let looks = routes::runs::sweep_look_dirs(
        &std::env::temp_dir(),
        |id| runs.get(id).is_some(),
        routes::runs::LOOK_MAX_AGE,
    );
    let copies = store.sweep_unfinished_copies().unwrap_or_else(|e| {
        tracing::warn!(error = %e, "cannot sweep the copies a crash cut short");
        0
    });
    tracing::info!(
        runs = report.loaded,
        interrupted = report.interrupted.len(),
        ended_on_disk = recorded,
        messages_failed = failed,
        look_folders_removed = looks,
        copies_removed = copies,
        "restored runs"
    );
    Ok(Arc::new(runs))
}

/// Resolves on Ctrl-C, or on Unix on SIGINT or SIGTERM (what launchd,
/// systemd and `kill` send). The handlers are in place once this returns.
///
/// # Errors
/// When a signal handler cannot be installed.
pub fn shutdown_signal() -> std::io::Result<impl std::future::Future<Output = ()>> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut int = signal(SignalKind::interrupt())?;
        let mut term = signal(SignalKind::terminate())?;
        Ok(async move {
            tokio::select! {
                _ = int.recv() => {}
                _ = term.recv() => {}
            }
        })
    }
    #[cfg(not(unix))]
    Ok(async {
        let _ = tokio::signal::ctrl_c().await;
    })
}

/// Opens the store, indexes content, binds and serves until Ctrl-C or
/// SIGTERM, then stops the running agents and ends the terminal tabs' shells.
///
/// # Errors
/// Refuses a non-loopback bind without `OD_API_TOKEN`; store, bind and I/O
/// errors.
pub async fn serve(opts: ServeOptions) -> anyhow::Result<()> {
    if !is_loopback_host(&opts.host) && opts.api_token.is_none() {
        anyhow::bail!("binding to {} requires OD_API_TOKEN", opts.host);
    }
    let started = std::time::Instant::now();
    let mut lock = DaemonLock::acquire(opts.data_dir.root())?;
    let listener = tokio::net::TcpListener::bind((opts.host.as_str(), opts.port))
        .await
        .with_context(|| format!("binding {}:{}", opts.host, opts.port))?;
    let local = listener.local_addr()?;
    // Before the daemon is announced: a signal right after is not missed.
    let stop = shutdown_signal()?;
    // The store (then the runs it ends), the content index and the agents'
    // `PATH` need nothing of each other: started together.
    let data_dir = opts.data_dir.clone();
    let roots = ContentRoots::bundled(&opts.resource_root).with_user_root(opts.data_dir.root());
    let lock_ref = &lock;
    let (store_and_runs, content, engine) = tokio::join!(
        async move {
            // Start-up, before any request: no span to keep (tests/spawn_in_span.rs).
            let store = tokio::task::spawn_blocking(move || Store::open(data_dir))
                .await?
                .context("opening the data store")?;
            let runs = open_runs(&store, lock_ref).await?;
            anyhow::Ok((store, runs))
        },
        // Start-up, before any request: no span to keep (tests/spawn_in_span.rs).
        tokio::task::spawn_blocking(move || ContentStore::load(roots)),
        async {
            let engine = od_runtime::EngineConfig::from_env();
            if opts.login_path {
                engine.with_login_path().await
            } else {
                engine
            }
        },
    );
    let (store, runs) = store_and_runs?;
    let content = content?;
    // Announced once the store is migrated: a client (or the next daemon,
    // tests/daemon_lock.rs) that sees the URL finds the DB ready.
    lock.record_url(&format!("http://{local}"))
        .context("recording the daemon url")?;
    let mut ports = vec![local.port()];
    if let Some(web) = std::env::var("OD_WEB_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        && web != local.port()
    {
        ports.push(web);
    }
    let state = AppState {
        store: Arc::new(store),
        content: Arc::new(content),
        config: Arc::new(ServerConfig {
            host: opts.host.clone(),
            ports,
            api_token: opts.api_token,
            allowed_origins: opts.allowed_origins,
            resource_root: opts.resource_root,
            daemon_url: Some(format!("http://{local}")),
            mcp_daemon_url: true,
        }),
        runs: Arc::new(RunContext::new(Arc::clone(&runs), engine)),
        preview: Preview::default(),
        platform: Platform::from_env(),
    };
    let _flusher = runs.spawn_flusher();
    routes::runs::detect_agents_early(&state);
    tracing::info!(
        url = %format!("http://{local}"),
        data_dir = %opts.data_dir.root().display(),
        startup_ms = started.elapsed().as_millis(),
        "od daemon listening"
    );
    serve_holding(listener, state, lock, stop).await?;
    Ok(())
}

/// [`serve_until`], holding `lock` (the data folder's) until every run
/// ended: a run still writing when the shutdown gives up keeps it until
/// this process exits ([`DaemonLock::release_after`]).
///
/// # Errors
/// I/O errors from serving.
pub async fn serve_holding(
    listener: tokio::net::TcpListener,
    state: AppState,
    lock: DaemonLock,
    stop: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let stopped = serve_until(listener, state, stop).await?;
    lock.release_after(stopped);
    Ok(())
}

/// How long the server waits, after the runs stopped, for open responses
/// (event streams of runs started meanwhile, slow downloads) to finish.
const DRAIN_LIMIT: Duration = Duration::from_secs(5);

/// Serves `state` on `listener` until `stop` resolves, then stops the
/// running agents at once, drains open responses for up to a few seconds
/// and ends what else the daemon started (terminal tabs).
///
/// The runs stop before the drain: a run's event stream stays open until
/// the run ends, so draining first would let the agent keep working.
/// Returns the last stop's [`Stopped`] (after the drain: a run started
/// meanwhile counts).
///
/// # Errors
/// I/O errors from serving.
pub async fn serve_until(
    listener: tokio::net::TcpListener,
    state: AppState,
    stop: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<Stopped> {
    let (stopped_tx, stopped_rx) = tokio::sync::oneshot::channel::<()>();
    let runs = Arc::clone(&state.runs);
    let store = Arc::clone(&state.store);
    let graceful = async move {
        stop.await;
        // A copy in progress stops at its next file instead of holding
        // the process (and `daemon.lock`) until it ends (#439).
        store.stop_long_work();
        // What it leaves is asked again below, after the drain.
        let _ = runs.stop_all().await;
        let _ = stopped_tx.send(());
    };
    let app = router(state.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let server = axum::serve(listener, app)
        .with_graceful_shutdown(graceful)
        .into_future();
    let drain_over = async {
        if stopped_rx.await.is_err() {
            // The server ended without a stop: nothing to time out.
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(DRAIN_LIMIT).await;
    };
    let served = tokio::select! {
        served = server => served,
        () = drain_over => {
            tracing::warn!("responses still open at shutdown; closing them");
            Ok(())
        }
    };
    let stopped = state.shutdown().await;
    served.map(|()| stopped)
}
