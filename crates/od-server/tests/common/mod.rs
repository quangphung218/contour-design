//! Shared harness for run tests: a real daemon on a loopback port, mock
//! agent CLIs (shell scripts) first on `PATH`, and a tiny SSE client.

#![allow(dead_code, unused_macros, clippy::unwrap_used)] // each test binary uses a subset

use od_content::{ContentRoots, ContentStore};
use od_contracts::{CreateProjectRequest, CreateProjectResponse, CreateRunResponse};
use od_runtime::EngineConfig;
use od_server::{AppState, RunContext, ServerConfig};
use od_store::{DataDir, Store};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The bundled content folder of this repository.
pub fn content_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content")
}

/// The config of a daemon on loopback with no token, resources at `resource_root`.
pub fn server_config(
    resource_root: PathBuf,
    ports: Vec<u16>,
    daemon_url: Option<String>,
) -> ServerConfig {
    ServerConfig {
        host: "127.0.0.1".to_owned(),
        ports,
        api_token: None,
        allowed_origins: Vec::new(),
        resource_root,
        daemon_url,
        mcp_daemon_url: true,
    }
}

/// An `AppState` of these parts, with a fresh preview and the platform from env.
pub fn assemble(
    store: Store,
    content: ContentStore,
    config: ServerConfig,
    runs: Arc<RunContext>,
) -> AppState {
    AppState {
        store: Arc::new(store),
        content: Arc::new(content),
        config: Arc::new(config),
        runs,
        preview: od_server::Preview::default(),
        platform: od_server::Platform::from_env(),
    }
}

/// A router state over a new store at `data`: content from `roots`,
/// resources at `resource_root`, port 7456 and no daemon URL, runs under
/// `data/runs` with the engine from env. No server listens.
pub fn state(data: &Path, roots: ContentRoots, resource_root: &Path) -> AppState {
    assemble(
        Store::open(DataDir::new(data)).unwrap(),
        ContentStore::load(roots),
        server_config(resource_root.to_path_buf(), vec![7456], None),
        Arc::new(RunContext::new(
            Arc::new(od_runs::Runs::new(data.join("runs"))),
            EngineConfig::from_env(),
        )),
    )
}

/// [`state`] under `tmp` as the UI routes see it: data in `tmp/data` (also
/// the user content root), no bundled content.
pub fn state_in(tmp: &Path) -> AppState {
    let data = tmp.join("data");
    let empty = tmp.join("no-content");
    state(
        &data,
        ContentRoots::bundled(&empty).with_user_root(&data),
        &empty,
    )
}

/// [`state_in`] whose deletes go to `bin` (a trash that is not there:
/// `od_fs::trash::NoBin`).
pub fn state_in_with_bin(tmp: &Path, bin: Arc<dyn od_fs::trash::Bin>) -> AppState {
    let data = tmp.join("data");
    let empty = tmp.join("no-content");
    assemble(
        Store::open(DataDir::new(&data)).unwrap().with_bin(bin),
        ContentStore::load(ContentRoots::bundled(&empty).with_user_root(&data)),
        server_config(empty.clone(), vec![7456], None),
        Arc::new(RunContext::new(
            Arc::new(od_runs::Runs::new(data.join("runs"))),
            EngineConfig::from_env(),
        )),
    )
}

/// Sends one request to `app`: a JSON body when `body` is given.
pub async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (axum::http::StatusCode, Vec<u8>) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let mut req = axum::http::Request::builder().method(method).uri(uri);
    let body = match body {
        Some(v) => {
            req = req.header(axum::http::header::CONTENT_TYPE, "application/json");
            axum::body::Body::from(v.to_string())
        }
        None => axum::body::Body::empty(),
    };
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    (
        status,
        res.into_body().collect().await.unwrap().to_bytes().to_vec(),
    )
}

pub fn json_of(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

/// `Renderer` methods that fail as `RenderError::Unsupported`, for a fake
/// renderer that does only what its test needs: `unsupported!(print_pdf);`
/// in its `impl Renderer`.
macro_rules! unsupported {
    (render_slides) => {
        fn render_slides<'a>(
            &'a self,
            _: &'a ::od_export::RenderTarget,
            _: ::od_export::DeckMode,
        ) -> ::futures_util::future::BoxFuture<'a, ::od_export::RenderResult<::od_export::Slides>>
        {
            Box::pin(async { Err(::od_export::RenderError::Unsupported("slides")) })
        }
    };
    (render_frames) => {
        fn render_frames<'a>(
            &'a self,
            _: &'a ::od_export::RenderTarget,
            _: ::od_export::FrameOptions,
            _: &'a ::std::path::Path,
        ) -> ::futures_util::future::BoxFuture<'a, ::od_export::RenderResult<::od_export::FrameSet>>
        {
            Box::pin(async { Err(::od_export::RenderError::Unsupported("frames")) })
        }
    };
    (print_pdf) => {
        fn print_pdf<'a>(
            &'a self,
            _: &'a ::od_export::RenderTarget,
            _: ::od_export::DeckMode,
        ) -> ::futures_util::future::BoxFuture<'a, ::od_export::RenderResult<::od_export::Printed>> {
            Box::pin(async { Err(::od_export::RenderError::Unsupported("pdf")) })
        }
    };
    (capture_page) => {
        fn capture_page<'a>(
            &'a self,
            _: &'a ::od_export::RenderTarget,
            _: ::od_export::CaptureOptions,
        ) -> ::futures_util::future::BoxFuture<'a, ::od_export::RenderResult<::od_export::Capture>> {
            Box::pin(async { Err(::od_export::RenderError::Unsupported("capture")) })
        }
    };
    ($($method:ident),+ $(,)?) => {
        $(common::unsupported!($method);)+
    };
}
#[allow(unused_imports)] // each test binary uses a subset
pub(crate) use unsupported;

pub struct Daemon {
    pub tmp: tempfile::TempDir,
    pub base: String,
    pub data: PathBuf,
    pub mocks: PathBuf,
    pub state: AppState,
    pub http: reqwest::Client,
    /// Stops the server as Ctrl-C or SIGTERM stops `od daemon`.
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    served: Option<tokio::task::JoinHandle<std::io::Result<od_server::Stopped>>>,
}

pub struct Options {
    pub content_root: Option<PathBuf>,
    pub idle_timeout: Option<Duration>,
    pub kill_grace: Duration,
    pub extra_env: Vec<(String, String)>,
    /// Shell asked for `PATH` on `POST /api/agents/rescan`, as in the app.
    pub login_shell: Option<PathBuf>,
    /// A data folder that outlives this daemon (a restart over the same
    /// data), instead of a new one in its own temp folder.
    pub data: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            content_root: None,
            idle_timeout: None,
            kill_grace: od_runtime::process::KILL_GRACE,
            extra_env: Vec::new(),
            login_shell: None,
            data: None,
        }
    }
}

pub async fn daemon() -> Daemon {
    daemon_with(Options::default()).await
}

pub async fn daemon_with(opts: Options) -> Daemon {
    let tmp = tempfile::tempdir().unwrap();
    let data = opts.data.unwrap_or_else(|| tmp.path().join("data"));
    let mocks = tmp.path().join("mocks");
    std::fs::create_dir_all(&mocks).unwrap();
    let store = Store::open(DataDir::new(&data)).unwrap();
    let content_root = opts
        .content_root
        .unwrap_or_else(|| tmp.path().join("no-content"));
    let content = ContentStore::load(ContentRoots::bundled(&content_root).with_user_root(&data));
    let runs = od_server::open_runs(&store, &od_server::DaemonLock::acquire(&data).unwrap())
        .await
        .unwrap();
    let mut engine = EngineConfig::from_env();
    // Mocks and the system tools only: agent CLIs installed on this machine
    // (Homebrew, npm) are never found, not even for a `--version` probe.
    engine.path =
        std::env::join_paths([mocks.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    engine.idle_timeout = opts.idle_timeout;
    engine.login_shell = opts.login_shell.map(PathBuf::into_os_string);
    engine.kill_grace = opts.kill_grace;
    engine.retry_base = Duration::from_millis(50);
    // A mock's first exec can take seconds on a loaded Mac (it scans new
    // binaries); tests assert the flags the help probe finds.
    engine.probe_timeout = Duration::from_secs(60);
    engine.base_env.extend(
        opts.extra_env
            .into_iter()
            .map(|(k, v)| (k.into(), v.into())),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = assemble(
        store,
        content,
        server_config(
            content_root,
            vec![addr.port()],
            Some(format!("http://{addr}")),
        ),
        Arc::new(RunContext::new(Arc::clone(&runs), engine)),
    );
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let served = tokio::spawn(od_server::serve_until(listener, state.clone(), async {
        if stopped.await.is_err() {
            std::future::pending::<()>().await;
        }
    }));
    Daemon {
        tmp,
        base: format!("http://{addr}"),
        data,
        mocks,
        state,
        http: reqwest::Client::builder().no_proxy().build().unwrap(),
        stop: Some(stop),
        served: Some(served),
    }
}

/// Writes an executable mock CLI named `name` into the mocks folder.
pub fn write_mock(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

/// Shell that pulls the `--session-id`/`--resume` value into `$sid`.
pub const PARSE_SESSION: &str = r#"
sid=""; prev=""
for a in "$@"; do
  case "$prev" in --session-id|--resume) sid="$a";; esac
  prev="$a"
done
"#;

/// A mock's wait loop ends when the test that started it is gone: a test
/// killed (nextest's `terminate-after`, Ctrl-C) drops nothing, and its
/// agent, in a process group of its own, would poll a folder nobody
/// writes any more for good. Put it in every loop that waits on a file
/// (`tests/mock_loops.rs` checks).
pub const PARENT_ALIVE: &str = r#"kill -0 "$PPID" 2>/dev/null || exit 1"#;

/// Probe answers so detection and the help probe stay quick.
pub const PROBES: &str = r#"
case "$1" in --version) echo "mock 1.0"; exit 0;; esac
if [ "$1" = "-p" ] && [ "$2" = "--help" ]; then echo "--include-partial-messages"; exit 0; fi
if [ "$1" = "exec" ] && [ "$2" = "--help" ]; then echo "usage"; exit 0; fi
"#;

#[derive(Debug, Clone, PartialEq)]
pub struct SseEvent {
    pub id: u64,
    pub event: String,
    pub data: Value,
}

/// A test that ends or fails with a run still going (a failed assertion
/// skips its Stop) leaves no agent behind: each live group is killed at
/// once, before the temp folder goes. The daemon's own shutdown is not
/// awaited here (no `await` in `Drop`); `stop_serving` is for the tests of it.
impl Drop for Daemon {
    fn drop(&mut self) {
        self.state.runs.engine.kill_all_now();
    }
}

impl Daemon {
    /// Stops the server the way a signal stops `od daemon` and waits until
    /// `serve_until` returns.
    pub async fn stop_serving(&mut self) -> std::io::Result<()> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        match self.served.take() {
            Some(served) => served.await.unwrap().map(|_| ()),
            None => Ok(()),
        }
    }

    pub async fn post(&self, path: &str, body: &Value) -> reqwest::Response {
        self.http
            .post(format!("{}{path}", self.base))
            .json(body)
            .send()
            .await
            .unwrap()
    }

    pub async fn get_json(&self, path: &str) -> Value {
        self.http
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    pub async fn project(&self) -> (String, String) {
        let res: CreateProjectResponse = self
            .post(
                "/api/projects",
                &serde_json::to_value(CreateProjectRequest {
                    name: "Run test".into(),
                    ..CreateProjectRequest::default()
                })
                .unwrap(),
            )
            .await
            .json()
            .await
            .unwrap();
        (res.project.id, res.conversation_id)
    }

    pub async fn start(&self, body: Value) -> CreateRunResponse {
        let res = self.post("/api/runs", &body).await;
        let status = res.status();
        let text = res.text().await.unwrap();
        assert_eq!(status.as_u16(), 202, "{text}");
        serde_json::from_str(&text).unwrap()
    }

    /// Opens the run's SSE stream after `after`.
    pub async fn stream(&self, run_id: &str, after: Option<u64>) -> SseReader {
        let mut req = self
            .http
            .get(format!("{}/api/runs/{run_id}/events", self.base));
        if let Some(after) = after {
            req = req.header("Last-Event-ID", after.to_string());
        }
        let res = req.send().await.unwrap();
        assert_eq!(res.status().as_u16(), 200);
        SseReader {
            res,
            buf: String::new(),
        }
    }

    /// Every event of the run after `after`, until the stream closes.
    pub async fn events(&self, run_id: &str, after: Option<u64>) -> Vec<SseEvent> {
        let mut reader = self.stream(run_id, after).await;
        let mut out = Vec::new();
        let collect = async {
            while let Some(ev) = reader.next().await {
                out.push(ev);
            }
        };
        tokio::time::timeout(Duration::from_secs(30), collect)
            .await
            .expect("run did not end in time");
        out
    }

    /// Waits until the assistant message is no longer running.
    pub async fn settled_messages(&self, project: &str, conversation: &str) -> Vec<Value> {
        for _ in 0..200 {
            let body = self
                .get_json(&format!(
                    "/api/projects/{project}/conversations/{conversation}/messages"
                ))
                .await;
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            if messages.iter().all(|m| m["runStatus"] != json!("running")) {
                return messages;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("messages never settled");
    }
}

pub struct SseReader {
    res: reqwest::Response,
    buf: String,
}

impl SseReader {
    /// Reads any SSE response (not only a run's).
    pub fn new(res: reqwest::Response) -> Self {
        Self {
            res,
            buf: String::new(),
        }
    }

    pub async fn next(&mut self) -> Option<SseEvent> {
        loop {
            if let Some(end) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..end + 2).collect();
                let mut ev = SseEvent {
                    id: 0,
                    event: "message".into(),
                    data: Value::Null,
                };
                let mut data = String::new();
                let mut has_data = false;
                for line in block.lines() {
                    if let Some(v) = line.strip_prefix("id:") {
                        ev.id = v.trim().parse().unwrap_or(0);
                    } else if let Some(v) = line.strip_prefix("event:") {
                        v.trim().clone_into(&mut ev.event);
                    } else if let Some(v) = line.strip_prefix("data:") {
                        data.push_str(v.strip_prefix(' ').unwrap_or(v));
                        has_data = true;
                    }
                }
                if !has_data {
                    continue; // keepalive comment
                }
                ev.data = serde_json::from_str(&data).unwrap();
                return Some(ev);
            }
            match self.res.chunk().await.ok()? {
                Some(bytes) => self.buf.push_str(&String::from_utf8_lossy(&bytes)),
                None => return None,
            }
        }
    }
}

pub fn agent_payloads(events: &[SseEvent]) -> Vec<Value> {
    events
        .iter()
        .filter(|e| e.event == "agent")
        .map(|e| e.data.clone())
        .collect()
}

pub fn end_of(events: &[SseEvent]) -> &Value {
    &events
        .last()
        .filter(|e| e.event == "end")
        .expect("stream ends with `end`")
        .data
}

pub fn pid_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../od-runtime/tests/fixtures")
        .join(rel)
}
