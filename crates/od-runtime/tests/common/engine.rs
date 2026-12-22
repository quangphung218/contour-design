//! The harness of the engine tests: mock agent CLIs (shell scripts) first
//! on the engine's `PATH`, a project folder, and the run's events.

#![cfg(unix)]
#![allow(dead_code)] // each test binary uses a subset

use od_runs::{RunEvent, RunMeta, Runs};
use od_runtime::def::RuntimeDef;
use od_runtime::{EngineConfig, LaunchSpec, PermissionMode, RunEngine};
use serde_json::Value;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// A launch of `def` as `run` in `cwd` with `prompt` and `env`, every
/// other choice left at its default (Auto, no model, no resume).
pub fn launch_spec(
    run: Arc<od_runs::Run>,
    def: &'static RuntimeDef,
    cwd: &Path,
    prompt: &str,
    env: Vec<(OsString, OsString)>,
) -> LaunchSpec {
    LaunchSpec {
        run,
        def,
        cwd: cwd.to_path_buf(),
        prompt: prompt.into(),
        fallback_prompt: None,
        model: None,
        reasoning: None,
        service_tier: None,
        bin: None,
        extra_dirs: Vec::new(),
        resume_session_id: None,
        permission: PermissionMode::Auto,
        env,
        project_id: None,
        byok: None,
        pages: od_runtime::pages::Pages::default(),
        mcp: od_runtime::McpLaunch::default(),
        next_step_key: None,
    }
}

/// Writes an executable mock CLI named `name` into `dir`.
pub fn write_mock(dir: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub struct Harness {
    pub tmp: tempfile::TempDir,
    pub mocks: PathBuf,
    pub project: PathBuf,
    /// `HOME` of the runs that ask for it.
    pub home: PathBuf,
    pub engine: RunEngine,
    pub runs: Runs,
}

/// A test that ends or fails with a run going leaves no agent behind.
impl Drop for Harness {
    fn drop(&mut self) {
        self.engine.kill_all_now();
    }
}

impl Harness {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let mocks = tmp.path().join("mocks");
        let project = tmp.path().join("project");
        let home = tmp.path().join("home");
        for d in [&mocks, &project, &home] {
            std::fs::create_dir_all(d).unwrap();
        }
        let mut config = EngineConfig::from_env().with_path_prefix(&mocks);
        config.kill_grace = Duration::from_millis(500);
        config.retry_base = Duration::from_millis(10);
        // A hang shows up as a failed run, not a stuck test. No test here
        // waits for it: 30 s, as 5 s failed up to 7 of these tests at once
        // in `make check` on a loaded Mac, where a dozen mocks written at
        // the same moment are scanned on their first exec before they
        // print anything.
        config.idle_timeout = Some(Duration::from_secs(30));
        // A mock shell reading EOF can take over the 500 ms default on a
        // loaded machine; the lingering-agent test still sees SIGTERM.
        config.exit_after_completion = Duration::from_secs(3);
        let runs = Runs::new(tmp.path().join("runs"));
        Self {
            engine: RunEngine::new(config),
            tmp,
            mocks,
            project,
            home,
            runs,
        }
    }

    pub fn log(&self) -> PathBuf {
        self.tmp.path().join("mock.log")
    }

    pub fn log_text(&self) -> String {
        std::fs::read_to_string(self.log()).unwrap_or_default()
    }

    /// A launch of `def` in the project, as run `id`: `PATH` and `MOCK_LOG`
    /// set, then `extra_env`.
    pub fn launch(
        &self,
        id: &str,
        def: &'static RuntimeDef,
        extra_env: Vec<(OsString, OsString)>,
    ) -> LaunchSpec {
        let (run, _) = self
            .runs
            .create_or_reuse(RunMeta {
                run_id: id.into(),
                agent_id: def.id.into(),
                ..RunMeta::default()
            })
            .unwrap();
        let mut env: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), self.engine.config().path.clone()),
            ("MOCK_LOG".into(), self.log().into()),
        ];
        env.extend(extra_env);
        launch_spec(run, def, &self.project, "Build a landing page", env)
    }

    /// Mock log lines: JSON frames as their method (`<response>` for a
    /// reply), other lines verbatim.
    pub fn log_entries(&self) -> Vec<String> {
        std::fs::read_to_string(self.log())
            .unwrap_or_default()
            .lines()
            .map(|l| match serde_json::from_str::<Value>(l) {
                Ok(v) => v["method"].as_str().unwrap_or("<response>").to_owned(),
                Err(_) => l.to_owned(),
            })
            .collect()
    }

    pub fn log_frames(&self) -> Vec<Value> {
        std::fs::read_to_string(self.log())
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }
}

pub async fn events_of(run: &Arc<od_runs::Run>) -> Vec<Arc<RunEvent>> {
    let mut sub = run.subscribe(0);
    let mut out = Vec::new();
    while let Some(ev) = sub.next().await {
        out.push(ev);
    }
    out
}
