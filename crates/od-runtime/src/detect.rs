//! Agent detection (spec 2.3): resolve the exact binary a run would spawn,
//! probe `--version`, then the help flags. Each probe is isolated, so one
//! broken CLI never empties the list. Nothing is cached on disk; the
//! daemon keeps results in memory ([`crate::agent_cache`]).

use crate::def::{DSH, RuntimeDef, SessionIdSource, StreamFormat};
use od_contracts::AgentInfo;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a `--version` or help probe may take.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// First executable named `bin` (then each fallback) on `path`.
#[must_use]
pub fn resolve_bin(def: &RuntimeDef, path: &OsStr) -> Option<PathBuf> {
    std::iter::once(def.bin)
        .chain(def.fallback_bins.iter().copied())
        .find_map(|name| find_bin(name, path))
}

/// The executable a CLI called `name` is started from: the first match on
/// `path`, as Windows names it there (`claude.exe`, `claude.cmd`), or
/// `name` itself when it is a path.
#[must_use]
pub fn find_bin(name: &str, path: &OsStr) -> Option<PathBuf> {
    find_in(name, path, cfg!(windows))
}

fn find_in(name: &str, path: &OsStr, windows: bool) -> Option<PathBuf> {
    if name.contains('/') || name.contains(std::path::MAIN_SEPARATOR) {
        let p = PathBuf::from(name);
        return is_executable(&p).then_some(p);
    }
    let names = file_names(name, windows);
    std::env::split_paths(path).find_map(|dir| {
        names
            .iter()
            .map(|n| dir.join(n))
            .find(|candidate| is_executable(candidate))
    })
}

/// What Windows can start without a shell; `.exe` first (the native
/// installers), then npm's `.cmd` shims.
const WINDOWS_EXTENSIONS: &[&str] = &["exe", "cmd", "bat", "com"];

/// The files `name` may be on disk: itself off Windows. On Windows the
/// name with each of [`WINDOWS_EXTENSIONS`], never the bare name: npm
/// installs a `sh` script called `claude` next to `claude.cmd`, and
/// Windows cannot run it.
fn file_names(name: &str, windows: bool) -> Vec<String> {
    if !windows {
        return vec![name.to_owned()];
    }
    let has_extension = Path::new(name)
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| WINDOWS_EXTENSIONS.iter().any(|w| w.eq_ignore_ascii_case(e)));
    if has_extension {
        return vec![name.to_owned()];
    }
    WINDOWS_EXTENSIONS
        .iter()
        .map(|e| format!("{name}.{e}"))
        .collect()
}

/// A regular file with an execute bit (any file off Unix).
#[must_use]
pub fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    true
}

/// Runs `bin args…` with `PATH = path` and `def`'s extra environment, as a
/// run would; `None` when it could not run or timed out. Exit status is
/// ignored: a CLI that rejects the flag still ran.
async fn probe(
    def: &RuntimeDef,
    bin: &Path,
    args: &[&str],
    path: &OsStr,
    timeout: Duration,
) -> Option<String> {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(args)
        .envs(def.extra_env.iter().copied())
        .env("PATH", path);
    let out = crate::process::probe_output(cmd, timeout).await.ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Some(text)
}

/// The first line `bin --version` (the agent's version flags) prints
/// within `timeout`, with `path` as `PATH`; `None` when it could not run,
/// printed nothing or timed out. For `od doctor`.
pub async fn version_line(
    def: &RuntimeDef,
    bin: &Path,
    path: &OsStr,
    timeout: Duration,
) -> Option<String> {
    probe(def, bin, def.version_args, path, timeout)
        .await?
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_owned)
}

/// Whether `--help` output lists `flag` as a whole word: `--thinking` is
/// not found in `--thinking-budget`, nor `--auto` in `--auto-share`.
fn help_has_flag(help: &str, flag: &str) -> bool {
    help.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .any(|word| word == flag)
}

/// Help flags of `def` that `bin` advertises; `None` when the help probe
/// could not run or timed out (a first exec can be slow: macOS scans a
/// new binary), so the caller can try again rather than keep "no flags".
pub async fn probe_capabilities(
    def: &RuntimeDef,
    bin: &Path,
    path: &OsStr,
    timeout: Duration,
) -> Option<Vec<String>> {
    if def.help_flags.is_empty() {
        return Some(Vec::new());
    }
    let help = probe(def, bin, def.help_args, path, timeout).await?;
    Some(
        def.help_flags
            .iter()
            .filter(|flag| help_has_flag(&help, flag))
            .map(|flag| (*flag).to_owned())
            .collect(),
    )
}

/// Help flags that `bin`'s version implies, for when its help probe failed:
/// a new major then still gets its own argv rather than the old one's.
pub async fn capabilities_from_version(
    def: &RuntimeDef,
    bin: &Path,
    path: &OsStr,
    timeout: Duration,
) -> Vec<String> {
    if !def.infers_flags_from_version() {
        return Vec::new();
    }
    probe(def, bin, def.version_args, path, timeout)
        .await
        .map(|version| def.flags_from_version(&version))
        .unwrap_or_default()
}

pub(crate) fn unavailable(def: &RuntimeDef, error: Option<String>) -> AgentInfo {
    AgentInfo {
        id: def.id.to_owned(),
        name: def.name.to_owned(),
        bin: def.bin.to_owned(),
        available: false,
        path: None,
        version: None,
        capabilities: Vec::new(),
        supports_resume: def.session != SessionIdSource::None,
        supports_steer: def.supports_steer(),
        error,
        needs_setup: false,
    }
}

/// Detects one agent with the daemon's own environment.
pub async fn detect(def: &RuntimeDef, path: &OsStr, byok_configured: bool) -> AgentInfo {
    detect_in(def, path, &[], byok_configured).await
}

/// Detects one agent. BYOK has no binary: it is available when a key is
/// configured (`byok_configured`). DeepSeek Harness also needs its
/// `open-design` profile to answer the compatibility probe; `env` (the
/// agents' base environment) says where the profile lives.
pub async fn detect_in(
    def: &RuntimeDef,
    path: &OsStr,
    env: &[(OsString, OsString)],
    byok_configured: bool,
) -> AgentInfo {
    if def.stream_format == StreamFormat::Byok {
        let mut info = unavailable(def, Some("no API key configured".to_owned()));
        if byok_configured {
            info.available = true;
            info.error = None;
        }
        return info;
    }
    let mut info = unavailable(def, None);
    let Some(bin) = resolve_bin(def, path) else {
        info.error = Some(format!("`{}` not found on PATH", def.bin));
        return info;
    };
    info.path = Some(bin.to_string_lossy().into_owned());
    // A probe that failed is tried once more: a new binary's first exec
    // can pass the limit on a loaded machine (macOS scans it).
    let (version, capabilities) = tokio::join!(
        async {
            match probe(def, &bin, def.version_args, path, PROBE_TIMEOUT).await {
                None => probe(def, &bin, def.version_args, path, PROBE_TIMEOUT).await,
                some => some,
            }
        },
        async {
            match probe_capabilities(def, &bin, path, PROBE_TIMEOUT).await {
                None => probe_capabilities(def, &bin, path, PROBE_TIMEOUT).await,
                some => some,
            }
        }
    );
    info.available = true;
    if def.id == DSH.id
        && let Err(e) = crate::dsh_companion::probe(&bin, path, env).await
    {
        info.available = false;
        info.needs_setup = true;
        info.error = Some(e.to_string());
    }
    info.version = version
        .as_deref()
        .and_then(|v| v.lines().map(str::trim).find(|l| !l.is_empty()))
        .map(str::to_owned);
    info.capabilities = capabilities.unwrap_or_default();
    info
}

/// Detects every built-in agent (and BYOK) concurrently.
pub async fn detect_all(path: OsString, byok_configured: bool) -> Vec<AgentInfo> {
    detect_all_in(path, Vec::new(), byok_configured).await
}

/// [`detect_all`] with the agents' base environment (see [`detect_in`]).
pub async fn detect_all_in(
    path: OsString,
    env: Vec<(OsString, OsString)>,
    byok_configured: bool,
) -> Vec<AgentInfo> {
    let env = std::sync::Arc::new(env);
    let tasks: Vec<_> = crate::def::ALL
        .into_iter()
        .map(|def| {
            let path = path.clone();
            let env = std::sync::Arc::clone(&env);
            tokio::spawn(async move { detect_in(def, &path, &env, byok_configured).await })
        })
        .collect();
    let mut out = Vec::with_capacity(tasks.len());
    for (task, def) in tasks.into_iter().zip(crate::def::ALL) {
        match task.await {
            Ok(info) => out.push(info),
            Err(err) => out.push(unavailable(def, Some(format!("probe failed: {err}")))),
        }
    }
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_help_flag_matches_only_as_a_whole_word() {
        let help = "  --thinking-budget <n>  budget\n  --auto, -a  approve\n  [--standalone]";
        assert!(!super::help_has_flag(help, "--thinking"));
        assert!(super::help_has_flag(help, "--auto"));
        assert!(super::help_has_flag(help, "--standalone"));
        assert!(super::help_has_flag("--thinking=true", "--thinking"));
    }

    use super::*;

    #[test]
    fn windows_looks_for_the_exe_and_the_npm_shim() {
        assert_eq!(file_names("claude", false), ["claude"]);
        assert_eq!(
            file_names("claude", true),
            ["claude.exe", "claude.cmd", "claude.bat", "claude.com"]
        );
        assert_eq!(file_names("claude.CMD", true), ["claude.CMD"]);
        // A dot in the name is not an extension Windows runs.
        assert_eq!(
            file_names("cursor-agent.v2", true)[0],
            "cursor-agent.v2.exe"
        );
    }

    /// npm's global folder on Windows: `claude` (a `sh` script), `claude.cmd`
    /// and `claude.ps1`. Only the `.cmd` can be started. Runs on every OS:
    /// the files are executable, so only the Windows naming decides.
    #[test]
    fn finds_the_cmd_shim_not_the_sh_script() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["claude", "claude.cmd", "claude.ps1"] {
            let file = dir.path().join(name);
            std::fs::write(&file, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let path = dir.path().as_os_str();
        assert_eq!(
            find_in("claude", path, true),
            Some(dir.path().join("claude.cmd"))
        );
        assert_eq!(
            find_in("claude", path, false),
            Some(dir.path().join("claude"))
        );
        assert_eq!(find_in("codex", path, true), None);
    }

    /// Amp's bundle names its native `ws` add-ons by the CI path they were
    /// built at (`/home/runner/…`) and stats them at startup. On macOS
    /// `/home` is an autofs mount, so the `--version` probe at every launch
    /// asked for network-volume access. The probe runs with Amp's env,
    /// which turns those add-ons off, as a run does.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_version_probe_gets_the_agents_env() {
        use crate::def::AMP;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("amp");
        std::fs::write(
            &bin,
            "#!/bin/sh\necho \"ws:${WS_NO_BUFFER_UTIL:-}:${WS_NO_UTF_8_VALIDATE:-}\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let info = detect(&AMP, dir.path().as_os_str(), false).await;
        assert_eq!(info.version.as_deref(), Some("ws:1:1"), "{info:?}");
        let env = crate::env::agent_env(
            &AMP,
            &[],
            &OsString::from("/usr/bin"),
            &crate::env::RunEnv::default(),
        );
        for key in ["WS_NO_BUFFER_UTIL", "WS_NO_UTF_8_VALIDATE"] {
            assert!(env.iter().any(|(k, v)| k == key && v == "1"), "{key}");
        }
    }
}
