//! The environment an agent runs with (spec 2.3).

use crate::def::RuntimeDef;
use std::ffi::OsString;
use std::path::Path;

/// Per-run values exported as `OD_*`.
#[derive(Debug, Clone, Default)]
pub struct RunEnv<'a> {
    pub data_dir: Option<&'a Path>,
    pub daemon_url: Option<&'a str>,
    pub tool_token: Option<&'a str>,
    pub project_id: Option<&'a str>,
    pub project_dir: Option<&'a Path>,
    /// Path of the `od` binary, so the agent can call `od tools …`.
    pub od_bin: Option<&'a Path>,
    pub run_id: Option<&'a str>,
    /// HyperFrames CLI found for the run (`OD_HYPERFRAMES_BIN`), run by
    /// the agent as `"$OD_NODE_BIN" "$OD_HYPERFRAMES_BIN" lint …`.
    pub hyperframes_bin: Option<&'a Path>,
}

/// `base` minus every inherited `OD_*` key, with `PATH` replaced and the
/// run's `OD_*` values and the runtime's extras added. Dropping the whole
/// `OD_` family is what keeps `OD_API_TOKEN` (which would let the agent act
/// as the user) and stale values of another run away from the agent.
#[must_use]
pub fn agent_env(
    def: &RuntimeDef,
    base: &[(OsString, OsString)],
    path: &OsString,
    run: &RunEnv<'_>,
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = base
        .iter()
        .filter(|(k, _)| {
            let key = k.to_string_lossy();
            key != "PATH" && !key.starts_with("OD_")
        })
        .cloned()
        .collect();
    env.push(("PATH".into(), path.clone()));
    let mut set = |key: &str, value: Option<OsString>| {
        if let Some(v) = value {
            env.push((key.into(), v));
        }
    };
    set(
        "OD_DATA_DIR",
        run.data_dir.map(|p| p.as_os_str().to_owned()),
    );
    set("OD_DAEMON_URL", run.daemon_url.map(Into::into));
    set("OD_TOOL_TOKEN", run.tool_token.map(Into::into));
    set("OD_PROJECT_ID", run.project_id.map(Into::into));
    set(
        "OD_PROJECT_DIR",
        run.project_dir.map(|p| p.as_os_str().to_owned()),
    );
    set("OD_BIN", run.od_bin.map(|p| p.as_os_str().to_owned()));
    // Prompts call `"$OD_NODE_BIN" "$OD_BIN" …` (the original runs a JS
    // CLI under Node). `od` is native and skips an argument naming itself,
    // so both variables name the same binary (docs/decisions.md #6).
    set("OD_NODE_BIN", run.od_bin.map(|p| p.as_os_str().to_owned()));
    set("OD_RUN_ID", run.run_id.map(Into::into));
    set(
        "OD_HYPERFRAMES_BIN",
        run.hyperframes_bin.map(|p| p.as_os_str().to_owned()),
    );
    for (k, v) in def.extra_env {
        env.push(((*k).into(), (*v).into()));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::def::CLAUDE;

    #[test]
    fn api_token_never_reaches_the_agent() {
        let base = vec![
            ("OD_API_TOKEN".into(), "secret".into()),
            ("OD_STALE".into(), "x".into()),
            ("OD_HYPERFRAMES_BIN".into(), "/stale/hyperframes".into()),
            ("HOME".into(), "/home/u".into()),
            ("PATH".into(), "/usr/bin".into()),
        ];
        let env = agent_env(
            &CLAUDE,
            &base,
            &"/mock:/usr/bin".into(),
            &RunEnv {
                tool_token: Some("tok"),
                project_id: Some("p1"),
                od_bin: Some(Path::new("/app/od")),
                hyperframes_bin: Some(Path::new("/opt/hf/hyperframes")),
                ..RunEnv::default()
            },
        );
        let get = |k: &str| {
            env.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.to_string_lossy().into_owned())
        };
        assert_eq!(get("OD_API_TOKEN"), None);
        assert_eq!(get("OD_STALE"), None);
        assert_eq!(get("HOME").as_deref(), Some("/home/u"));
        assert_eq!(get("PATH").as_deref(), Some("/mock:/usr/bin"));
        assert_eq!(get("OD_TOOL_TOKEN").as_deref(), Some("tok"));
        assert_eq!(get("OD_BIN").as_deref(), Some("/app/od"));
        assert_eq!(get("OD_NODE_BIN").as_deref(), Some("/app/od"));
        assert_eq!(
            get("OD_HYPERFRAMES_BIN").as_deref(),
            Some("/opt/hf/hyperframes"),
            "the CLI found for the run, never an inherited value"
        );
        assert_eq!(get("CLAUDE_CODE_ENABLE_TODO_TOOLS").as_deref(), Some("1"));
        assert_eq!(
            get("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS").as_deref(),
            Some("1")
        );
    }
}
