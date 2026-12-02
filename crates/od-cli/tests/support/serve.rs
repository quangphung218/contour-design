//! The daemon's router in this test process, on a loopback port, for the
//! tests that call it through `od` (MCP, tools) and read its state.

#![allow(dead_code)] // each test binary uses a subset

use od_content::{ContentRoots, ContentStore};
use od_server::{AppState, RunContext, ServerConfig};
use od_store::{DataDir, Store};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Serves the router over a new store at `data` (runs opened as the daemon
/// opens them, under its lock), content from `roots`, resources at
/// `resource_root`, runs on `engine`. Returns its URL and its state.
pub async fn serve(
    data: &Path,
    roots: ContentRoots,
    resource_root: PathBuf,
    engine: od_runtime::EngineConfig,
) -> (String, AppState) {
    let store = Store::open(DataDir::new(data)).unwrap();
    let runs = od_server::open_runs(&store, &od_server::DaemonLock::acquire(data).unwrap())
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = AppState {
        store: Arc::new(store),
        content: Arc::new(ContentStore::load(roots)),
        config: Arc::new(ServerConfig {
            host: "127.0.0.1".to_owned(),
            ports: Vec::new(),
            api_token: None,
            allowed_origins: Vec::new(),
            resource_root,
            daemon_url: Some(url.clone()),
            mcp_daemon_url: true,
        }),
        runs: Arc::new(RunContext::new(runs, engine)),
        preview: od_server::Preview::default(),
        platform: od_server::Platform::from_env(),
    };
    let app = od_server::router(state.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, state)
}
