//! `od`: with no subcommand (or `od daemon start`) runs the daemon; every
//! other subcommand is a thin client of the daemon's HTTP API.
//!
//! A library so the desktop app can answer the same client subcommands
//! when an agent calls it as `$OD_BIN` ([`main_with`], [`CLIENT_COMMANDS`]).

mod client;
mod design_system_cmd;
mod doctor_cmd;
mod exit;
mod export_cmd;
mod lint_cmd;
mod mcp_cmd;
mod media_cmd;
mod plugin_cmd;
mod skill_cmd;
mod tools_cmd;

use anyhow::Context;
use base64::Engine;
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use client::Client;
use od_contracts::{
    ChatRequest, CreateProjectRequest, CreateProjectResponse, CreateRunResponse,
    DuplicateProjectRequest, DuplicateProjectResponse, FileResponse, FilesResponse, ProjectKind,
    ProjectMetadata, ProjectResponse, ProjectsResponse, RunActionResponse, RunStatus, RunsResponse,
    TurnCheckpoint, WriteFileRequest,
};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

/// How long `od project duplicate` waits for the daemon: the copy's flush
/// syncs the whole disk (`od_store::files::flush_staged`), past 120 s on a
/// busy runner. As long as an export (`Client::post_download`).
const DUPLICATE_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, Parser)]
#[command(
    name = "od",
    version,
    about = "Contour: design with your agent, on your machine (daemon and CLI)"
)]
struct Cli {
    /// Daemon base URL for client commands.
    #[arg(
        long,
        global = true,
        env = "OD_DAEMON_URL",
        default_value = "http://127.0.0.1:7456"
    )]
    daemon_url: String,
    /// Print raw JSON responses.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run or query the daemon.
    #[command(subcommand)]
    Daemon(DaemonCommand),
    /// Manage projects.
    #[command(subcommand)]
    Project(ProjectCommand),
    /// Read and write project files.
    #[command(subcommand)]
    Files(FilesCommand),
    /// Start, watch and cancel agent runs.
    #[command(subcommand)]
    Run(RunCommand),
    /// Export a project file (HTML, PDF, PPTX, image) or the project (ZIP).
    Export(export_cmd::ExportArgs),
    /// Anti-slop lint of a project's HTML files; exit 1 at --fail-on.
    Lint(lint_cmd::LintArgs),
    /// MCP stdio server for coding agents; `od mcp install <agent>`.
    Mcp(mcp_cmd::McpArgs),
    /// Queued image, video and audio generation; models and templates.
    #[command(subcommand)]
    Media(media_cmd::MediaCommand),
    /// List, inspect, apply and validate plugins.
    #[command(subcommand)]
    Plugin(plugin_cmd::PluginCommand),
    /// Install skills from a local folder.
    #[command(subcommand)]
    Skill(skill_cmd::SkillCommand),
    /// Design systems: export their tokens.
    #[command(subcommand)]
    DesignSystem(design_system_cmd::DesignSystemCommand),
    /// Agent tools the skills call: connectors (none yet).
    #[command(subcommand)]
    Tools(tools_cmd::ToolsCommand),
    /// Check what Contour needs (daemon, data folder, agent, Chrome,
    /// ffmpeg, disk); exit 1 when something fails. `--json` for an issue.
    Doctor,
}

#[derive(Debug, Subcommand)]
enum RunCommand {
    /// Start a run; prints the run id (or, with --watch, its events).
    Start {
        #[arg(long)]
        project: String,
        /// Agent id: claude or codex.
        #[arg(long, default_value = "claude")]
        agent: String,
        #[arg(long)]
        message: String,
        #[arg(long)]
        conversation: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        skill: Option<String>,
        /// Idempotency key: the same key returns the same run.
        #[arg(long)]
        client_request_id: Option<String>,
        /// Stream the run's events as NDJSON until it ends.
        #[arg(long)]
        watch: bool,
    },
    /// Stream a run's events as NDJSON until it ends.
    Watch {
        id: String,
        /// Resume after this event id.
        #[arg(long)]
        after: Option<u64>,
    },
    /// Cancel a run (the whole process tree is stopped).
    Cancel { id: String },
    /// List runs, newest first.
    List {
        #[arg(long)]
        project: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum DaemonCommand {
    /// Run the daemon in the foreground.
    Start(StartArgs),
    /// Check whether a daemon answers at --daemon-url.
    Status,
}

#[derive(Debug, Clone, Args)]
struct StartArgs {
    #[arg(long, env = "OD_HOST", default_value = od_server::DEFAULT_HOST)]
    host: String,
    #[arg(long, env = "OD_PORT", default_value_t = od_server::DEFAULT_PORT)]
    port: u16,
    /// Also write the log, and any panic, to `<data>/logs/daemon.log`
    /// (rolled over at 5 MB, 5 files kept). Same as `OD_LOG_FILE=1`.
    #[arg(long)]
    log_file: bool,
}

#[derive(Debug, Subcommand)]
enum ProjectCommand {
    /// Create a project.
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        skill: Option<String>,
        #[arg(long)]
        design_system: Option<String>,
        /// prototype, deck, template, image, video, audio or other.
        #[arg(long)]
        kind: Option<String>,
    },
    /// List projects, newest first.
    List,
    /// Show one project.
    Info { id: String },
    /// Delete a project and its folder.
    Delete { id: String },
    /// Copy a project's files into a new project.
    Duplicate {
        id: String,
        #[arg(long)]
        name: Option<String>,
    },
    /// Undo every file one agent turn changed (its run id), or redo it.
    /// A file changed since the turn is left and listed.
    UndoTurn {
        run_id: String,
        /// Put the turn again after an undo.
        #[arg(long)]
        redo: bool,
    },
}

#[derive(Debug, Subcommand)]
enum FilesCommand {
    /// List files, newest first.
    List { project: String },
    /// Print a file to stdout (or --out).
    Read {
        project: String,
        path: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Write a file from --content, --from, or stdin.
    Write {
        project: String,
        path: String,
        #[arg(long, conflicts_with = "from")]
        content: Option<String>,
        #[arg(long)]
        from: Option<PathBuf>,
        /// Fail instead of replacing an existing file.
        #[arg(long)]
        no_overwrite: bool,
    },
    /// Delete a file.
    Delete { project: String, path: String },
    /// Find text in every file of a project (case and accents folded, as
    /// the app's search): one `path:line:col: text` line per match.
    Search {
        project: String,
        query: String,
        /// Match case and accents exactly.
        #[arg(long)]
        case: bool,
        /// Whole words only.
        #[arg(long)]
        word: bool,
        /// The query is a regular expression (never accent-folded).
        #[arg(long)]
        regex: bool,
        /// Only paths matching this glob (`*.css`, `pages/*.html`).
        #[arg(long)]
        glob: Option<String>,
        /// At most this many matches (default 500, at most 1000).
        #[arg(long)]
        limit: Option<usize>,
    },
}

/// The client subcommands the desktop app answers as `<app> <command> …`.
/// The daemon (`daemon start`, no subcommand) and `mcp` are left out: the
/// app answers `daemon …` through [`main_code_with`] (its bundled content)
/// and serves `mcp` itself.
pub const CLIENT_COMMANDS: &[&str] = &[
    "project",
    "files",
    "run",
    "export",
    "lint",
    "media",
    "plugin",
    "skill",
    "design-system",
    "tools",
    "doctor",
];

/// The subcommand `od` would run for `args` (program name left out): the
/// first argument past `od`'s global flags (`--json`, `--daemon-url <url>`,
/// `--daemon-url=<url>`), which `od` takes before the subcommand too. The
/// desktop app routes `<app> --json daemon status` by it. `None` when only
/// global flags are given or after `--`.
#[must_use]
pub fn subcommand(args: &[OsString]) -> Option<&std::ffi::OsStr> {
    let cli = Cli::command();
    let globals: Vec<&clap::Arg> = cli.get_arguments().filter(|a| a.is_global_set()).collect();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let Some(text) = arg.to_str() else {
            return Some(arg);
        };
        if text == "--" {
            return None;
        }
        // Long flags only: `od` has no short global flag.
        let Some(long) = text.strip_prefix("--") else {
            return Some(arg);
        };
        let (long, inline_value) = match long.split_once('=') {
            Some((long, _)) => (long, true),
            None => (long, false),
        };
        match globals.iter().find(|a| a.get_long() == Some(long)) {
            Some(a) if a.get_action().takes_values() && !inline_value => {
                rest.next();
            }
            Some(_) => {}
            None => return Some(arg),
        }
    }
    None
}

/// `args` (with the program name first) minus a second argument naming
/// this same executable. Agent prompts call `"$OD_NODE_BIN" "$OD_BIN" …`
/// (the original's `node od.js …`); Contour points both variables at its
/// native binary, so the binary sees itself as its first argument.
#[must_use]
pub fn strip_self_arg(mut args: Vec<OsString>) -> Vec<OsString> {
    let Ok(exe) = std::env::current_exe() else {
        return args;
    };
    if args.get(1).is_some_and(|a| same_file(Path::new(a), &exe)) {
        args.remove(1);
    }
    args
}

/// `od "$OD_HYPERFRAMES_BIN" lint …`: the HyperFrames design template
/// runs its CLI through `"$OD_NODE_BIN"` (the original's Node), which is
/// `od`. When the first argument is the CLI `OD_HYPERFRAMES_BIN` names,
/// runs it with the rest and returns its exit code (1 when it cannot
/// start); `None` for any other command line.
fn run_hyperframes(args: &[OsString]) -> Option<u8> {
    // `od_render_cdp::hyperframes_cli::HYPERFRAMES_BIN_ENV`.
    let bin = std::env::var_os("OD_HYPERFRAMES_BIN").filter(|v| !v.is_empty())?;
    let first = args.get(1)?;
    if !same_file(Path::new(first), Path::new(&bin)) {
        return None;
    }
    let status = std::process::Command::new(first).args(&args[2..]).status();
    Some(match status {
        Ok(s) => s.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1),
        Err(err) => {
            eprintln!("od: cannot run {}: {err}", Path::new(first).display());
            1
        }
    })
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The `od` command line (for `--help` and the content contract test).
#[must_use]
pub fn command() -> clap::Command {
    Cli::command()
}

/// Runs `od` with `args` (program name first), after [`strip_self_arg`].
pub fn main_with(args: Vec<OsString>) -> ExitCode {
    ExitCode::from(main_code(args))
}

/// [`main_with`] as the number the process exits with: 0, the code of an
/// [`exit::Exit`] (2 for a task still running, 66 for a plugin
/// capability), else 1. The desktop app exits with it as is.
#[must_use]
pub fn main_code(args: Vec<OsString>) -> u8 {
    main_code_with(args, AppDaemon::default())
}

/// What the desktop app's `<app> daemon start` changes in `od`'s daemon.
#[derive(Debug, Default)]
pub struct AppDaemon {
    /// Content served instead of what [`od_server::resolve_resource_root`]
    /// finds: the app bundle's.
    pub resource_root: Option<PathBuf>,
    /// Agents found on the login shell's `PATH`, as by the app's window
    /// ([`od_server::ServeOptions::login_path`]).
    pub login_path: bool,
}

/// [`main_code`], with `daemon start` changed as `app` says: the desktop
/// app's `<app> daemon start`.
#[must_use]
pub fn main_code_with(args: Vec<OsString>, app: AppDaemon) -> u8 {
    let args = strip_self_arg(args);
    if let Some(code) = run_hyperframes(&args) {
        return code;
    }
    let matches = Cli::command().get_matches_from(args);
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    // `od mcp` tells a URL someone gave (flag or env) from the default:
    // only the default gives way to the running app's `daemon.lock`.
    let daemon_url_given = !matches!(
        matches.value_source("daemon_url"),
        None | Some(clap::parser::ValueSource::DefaultValue)
    );
    // Client commands run by hand (no flag, no env) reach the running app
    // through `daemon.lock` when the default URL has no daemon, as `mcp`.
    let client = || Client::new(&client_daemon_url(&cli.daemon_url, daemon_url_given));
    let result = match cli.command {
        None => run_daemon(
            StartArgs {
                host: std::env::var("OD_HOST")
                    .unwrap_or_else(|_| od_server::DEFAULT_HOST.to_owned()),
                port: std::env::var("OD_PORT")
                    .ok()
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(od_server::DEFAULT_PORT),
                log_file: false,
            },
            app,
        ),
        Some(Command::Daemon(DaemonCommand::Start(args))) => run_daemon(args, app),
        Some(Command::Daemon(DaemonCommand::Status)) => {
            client().and_then(|c| daemon_status(&c, cli.json))
        }
        Some(Command::Project(cmd)) => client().and_then(|c| project(&c, cmd, cli.json)),
        Some(Command::Files(cmd)) => client().and_then(|c| files(&c, cmd, cli.json)),
        Some(Command::Run(cmd)) => client().and_then(|c| run(&c, cmd, cli.json)),
        Some(Command::Export(args)) => client().and_then(|c| export_cmd::run(&c, args, cli.json)),
        Some(Command::Lint(args)) => client().and_then(|c| lint_cmd::run(&c, args, cli.json)),
        Some(Command::Mcp(args)) => {
            let given = daemon_url_given.then_some(cli.daemon_url.as_str());
            return mcp_cmd::run(args, &cli.daemon_url, given, cli.json);
        }
        Some(Command::Media(cmd)) => client().and_then(|c| media_cmd::run(&c, cmd, cli.json)),
        Some(Command::Plugin(cmd)) => client().and_then(|c| plugin_cmd::run(&c, cmd, cli.json)),
        Some(Command::Skill(cmd)) => client().and_then(|c| skill_cmd::run(&c, cmd, cli.json)),
        Some(Command::DesignSystem(cmd)) => {
            client().and_then(|c| design_system_cmd::run(&c, cmd, cli.json))
        }
        Some(Command::Doctor) => return doctor_cmd::run(&cli.daemon_url, cli.json),
        Some(Command::Tools(cmd)) => tools_cmd::run(cmd),
    };
    exit_code(result)
}

/// The daemon a client command talks to: `url` when someone gave it (flag
/// or env) or it answers, else the running app's from `<data>/daemon.lock`.
fn client_daemon_url(url: &str, given: bool) -> String {
    if given {
        return url.to_owned();
    }
    let data = od_store::DataDir::from_env();
    let lock = std::fs::read_to_string(data.root().join(od_server::lock::LOCK_FILE)).ok();
    pick_daemon_url(url, lock.as_deref(), daemon_answers)
}

/// `url`, unless `lock` names another daemon and `url` does not answer.
fn pick_daemon_url(url: &str, lock: Option<&str>, answers: impl FnOnce(&str) -> bool) -> String {
    match lock.map(str::trim).filter(|l| !l.is_empty() && *l != url) {
        Some(lock) if !answers(url) => lock.to_owned(),
        _ => url.to_owned(),
    }
}

/// Whether a daemon answers `GET <url>/api/health` within
/// [`od_mcp::locate::HEALTH_WITHIN`].
fn daemon_answers(url: &str) -> bool {
    let Ok(http) = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(od_mcp::locate::HEALTH_WITHIN)
        .build()
    else {
        return false;
    };
    http.get(format!("{}/api/health", url.trim_end_matches('/')))
        .send()
        .is_ok_and(|res| res.status().is_success())
}

/// The exit code of a command's result; prints its error.
fn exit_code(result: anyhow::Result<()>) -> u8 {
    match result {
        Ok(()) => 0,
        Err(err) => match err.downcast_ref::<exit::Exit>() {
            Some(e) => {
                if !e.printed {
                    eprintln!("error: {}", e.message);
                }
                e.code
            }
            None => {
                eprintln!("error: {err:#}");
                1
            }
        },
    }
}

fn run_daemon(args: StartArgs, app: AppDaemon) -> anyhow::Result<()> {
    let mut options =
        od_server::logs::with_console(|| od_server::ServeOptions::from_env(args.host, args.port));
    if let Some(root) = app.resource_root {
        options.resource_root = root;
    }
    options.login_path = app.login_path;
    let to_file = args.log_file || od_server::logs::file_from_env();
    od_server::logs::init(to_file.then(|| options.data_dir.root()));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the async runtime")?;
    runtime.block_on(od_server::serve(options))
}

fn print_json<T: serde::Serialize>(value: &T) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn daemon_status(client: &Client, json: bool) -> anyhow::Result<()> {
    let health: od_contracts::HealthResponse = client.get_json(&["api", "health"])?;
    if json {
        return print_json(&health);
    }
    println!("running {} (version {})", client.base(), health.version);
    Ok(())
}

fn print_project_line(p: &od_contracts::Project) {
    println!("{}\t{}", p.id, p.name);
}

fn project(client: &Client, cmd: ProjectCommand, json: bool) -> anyhow::Result<()> {
    match cmd {
        ProjectCommand::Create {
            name,
            id,
            skill,
            design_system,
            kind,
        } => {
            let metadata = kind
                .map(|k| {
                    serde_json::from_value::<ProjectKind>(serde_json::Value::String(k.clone()))
                        .with_context(|| format!("unknown project kind {k:?}"))
                        .map(|kind| ProjectMetadata {
                            kind: Some(kind),
                            ..ProjectMetadata::default()
                        })
                })
                .transpose()?;
            let req = CreateProjectRequest {
                id,
                name,
                skill_id: skill,
                design_system_id: design_system,
                metadata,
                ..CreateProjectRequest::default()
            };
            let res: CreateProjectResponse =
                client.send_json("POST", &["api", "projects"], &req)?;
            if json {
                return print_json(&res);
            }
            print_project_line(&res.project);
        }
        ProjectCommand::List => {
            let res: ProjectsResponse = client.get_json(&["api", "projects"])?;
            if json {
                return print_json(&res);
            }
            res.projects.iter().for_each(print_project_line);
        }
        ProjectCommand::Info { id } => {
            let res: ProjectResponse = client.get_json(&["api", "projects", &id])?;
            if json {
                return print_json(&res);
            }
            let p = &res.project;
            println!("id:            {}", p.id);
            println!("name:          {}", p.name);
            println!("skill:         {}", p.skill_id.as_deref().unwrap_or("-"));
            println!(
                "design system: {}",
                p.design_system_id.as_deref().unwrap_or("-")
            );
            println!("created:       {}", p.created_at);
            println!("updated:       {}", p.updated_at);
        }
        ProjectCommand::Delete { id } => {
            let res: serde_json::Value = client.send_empty("DELETE", &["api", "projects", &id])?;
            if json {
                return print_json(&res);
            }
            println!("deleted {id}");
        }
        ProjectCommand::Duplicate { id, name } => {
            let res: DuplicateProjectResponse = client.send_json_for(
                "POST",
                &["api", "projects", &id, "duplicate"],
                &DuplicateProjectRequest { name },
                DUPLICATE_TIMEOUT,
            )?;
            if let Some(left) = &res.left_out {
                eprintln!("note: not in the copy: {}", left.list(left.paths.len()));
            }
            if json {
                return print_json(&res);
            }
            print_project_line(&res.project);
        }
        ProjectCommand::UndoTurn { run_id, redo } => {
            let action = if redo { "redo" } else { "undo" };
            let res: TurnCheckpoint =
                client.send_empty("POST", &["api", "runs", &run_id, action])?;
            if json {
                return print_json(&res);
            }
            print_turn_undone(&res, redo);
        }
    }
    Ok(())
}

/// What `od project undo-turn` did: each file taken back (or put again),
/// then each one left, with why.
fn print_turn_undone(res: &TurnCheckpoint, redo: bool) {
    let skipped: std::collections::HashSet<&str> =
        res.skipped.iter().map(|s| s.path.as_str()).collect();
    let done = if redo { "redone" } else { "undone" };
    for change in &res.changes {
        if !skipped.contains(change.path.as_str()) {
            let kind = match change.kind {
                od_contracts::ChangeKind::Added => "added",
                od_contracts::ChangeKind::Modified => "modified",
                od_contracts::ChangeKind::Deleted => "deleted",
            };
            println!("{done}   {kind:<8} {}", change.path);
        }
    }
    for s in &res.skipped {
        let why = serde_json::to_value(s.reason)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        println!("skipped  {:<8} {} ({why})", "", s.path);
    }
}

/// `["api","projects",id,"files", ...path segments]`.
fn file_segments<'a>(project: &'a str, path: &'a str) -> Vec<&'a str> {
    let mut segs = vec!["api", "projects", project, "files"];
    segs.extend(path.split('/').filter(|s| !s.is_empty()));
    segs
}

fn files(client: &Client, cmd: FilesCommand, json: bool) -> anyhow::Result<()> {
    match cmd {
        FilesCommand::List { project } => {
            let res: FilesResponse = client.get_json(&["api", "projects", &project, "files"])?;
            if json {
                return print_json(&res);
            }
            for f in &res.files {
                println!("{}\t{}", f.size, f.name);
            }
        }
        FilesCommand::Read { project, path, out } => {
            let bytes = client.get_bytes(&file_segments(&project, &path))?;
            match out {
                Some(out) => std::fs::write(&out, &bytes)
                    .with_context(|| format!("writing {}", out.display()))?,
                None => std::io::stdout().write_all(&bytes)?,
            }
        }
        FilesCommand::Write {
            project,
            path,
            content,
            from,
            no_overwrite,
        } => {
            let bytes = match (content, from) {
                (Some(c), _) => c.into_bytes(),
                (None, Some(file)) => {
                    std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?
                }
                (None, None) => {
                    let mut buf = Vec::new();
                    std::io::stdin().read_to_end(&mut buf)?;
                    buf
                }
            };
            let (content, encoding) = match String::from_utf8(bytes) {
                Ok(text) => (text, od_contracts::ContentEncoding::Utf8),
                Err(e) => (
                    base64::engine::general_purpose::STANDARD.encode(e.as_bytes()),
                    od_contracts::ContentEncoding::Base64,
                ),
            };
            let req = WriteFileRequest {
                name: path,
                content,
                encoding,
                overwrite: Some(!no_overwrite),
                artifact_manifest: None,
            };
            let res: FileResponse =
                client.send_json("POST", &["api", "projects", &project, "files"], &req)?;
            if json {
                return print_json(&res);
            }
            println!("wrote {} ({} bytes)", res.file.name, res.file.size);
        }
        FilesCommand::Search {
            project,
            query,
            case,
            word,
            regex,
            glob,
            limit,
        } => {
            let limit = limit.map(|n| n.to_string());
            let mut params: Vec<(&str, &str)> = vec![("q", query.as_str())];
            for (key, on) in [("case", case), ("word", word), ("regex", regex)] {
                if on {
                    params.push((key, "1"));
                }
            }
            if let Some(g) = glob.as_deref() {
                params.push(("glob", g));
            }
            if let Some(n) = limit.as_deref() {
                params.push(("limit", n));
            }
            let res: od_contracts::files::SearchResponse =
                client.get_json_query(&["api", "projects", &project, "search"], &params)?;
            if json {
                return print_json(&res);
            }
            for hit in &res.hits {
                println!("{}:{}:{}: {}", hit.path, hit.line, hit.col, hit.preview);
            }
            if res.truncated {
                eprintln!(
                    "showing the first {} matches; narrow the search (--glob) or raise --limit",
                    res.hits.len()
                );
            }
        }
        FilesCommand::Delete { project, path } => {
            let res: serde_json::Value =
                client.send_empty("DELETE", &file_segments(&project, &path))?;
            if json {
                return print_json(&res);
            }
            println!("deleted {path}");
        }
    }
    Ok(())
}

fn run(client: &Client, cmd: RunCommand, json: bool) -> anyhow::Result<()> {
    match cmd {
        RunCommand::Start {
            project,
            agent,
            message,
            conversation,
            model,
            skill,
            client_request_id,
            watch,
        } => {
            let req = ChatRequest {
                agent_id: agent,
                message,
                project_id: project,
                conversation_id: conversation,
                client_request_id,
                skill_id: skill,
                model,
                ..ChatRequest::default()
            };
            let res: CreateRunResponse = client.send_json("POST", &["api", "runs"], &req)?;
            if watch {
                return watch_run(client, &res.run_id, None);
            }
            if json {
                return print_json(&res);
            }
            println!("{}", res.run_id);
        }
        RunCommand::Watch { id, after } => return watch_run(client, &id, after),
        RunCommand::Cancel { id } => {
            let res: RunActionResponse =
                client.send_empty("POST", &["api", "runs", &id, "cancel"])?;
            if json {
                return print_json(&res);
            }
            println!("{id}\t{}", res.status.as_str());
        }
        RunCommand::List { project } => {
            let query: Vec<(&str, &str)> = project
                .as_deref()
                .map(|p| ("projectId", p))
                .into_iter()
                .collect();
            let res: RunsResponse = client.get_json_query(&["api", "runs"], &query)?;
            if json {
                return print_json(&res);
            }
            for r in &res.runs {
                println!("{}\t{}\t{}", r.id, r.status.as_str(), r.agent_id);
            }
        }
    }
    Ok(())
}

/// Prints each SSE event as one NDJSON line `{id, event, data}`. Fails when
/// the run did not succeed.
fn watch_run(client: &Client, id: &str, after: Option<u64>) -> anyhow::Result<()> {
    let mut status = None;
    client.stream_events(id, after, |ev| {
        if ev.event == "end" {
            status = ev
                .data
                .get("status")
                .and_then(|s| serde_json::from_value::<RunStatus>(s.clone()).ok());
        }
        let mut out = std::io::stdout().lock();
        writeln!(out, "{}", serde_json::to_string(&ev)?)?;
        out.flush()?;
        Ok(())
    })?;
    match status {
        Some(RunStatus::Succeeded) => Ok(()),
        Some(other) => anyhow::bail!("run {}", other.as_str()),
        None => anyhow::bail!("stream closed before the run ended"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    /// A client command missing here makes the desktop app open its window
    /// instead of answering `$OD_BIN <command>` (beta.11 shipped `tools`
    /// that way).
    #[test]
    fn the_desktop_app_answers_every_client_command() {
        for sub in Cli::command().get_subcommands() {
            let name = sub.get_name();
            if matches!(name, "daemon" | "mcp" | "help") {
                continue;
            }
            assert!(
                CLIENT_COMMANDS.contains(&name),
                "{name} is not in CLIENT_COMMANDS"
            );
        }
    }

    /// `<app> --json daemon status` opened a second window: the desktop
    /// looked at the first argument only. Each line also agrees with the
    /// subcommand clap itself runs.
    #[test]
    fn the_subcommand_comes_after_the_global_flags() {
        let url = "http://127.0.0.1:5001";
        let cases: &[(&[&str], Option<&str>)] = &[
            (&["daemon", "status"], Some("daemon")),
            (&["--json", "daemon", "status"], Some("daemon")),
            (&["--daemon-url", url, "daemon", "status"], Some("daemon")),
            (
                &["--daemon-url=http://x:1", "daemon", "start"],
                Some("daemon"),
            ),
            (
                &["--json", "--daemon-url", url, "files", "list", "p"],
                Some("files"),
            ),
            (
                &["--daemon-url", "daemon", "project", "list"],
                Some("project"),
            ),
            (&["project", "--json", "list"], Some("project")),
            (&["--json"], None),
            (&["--daemon-url", url], None),
            (&[], None),
        ];
        for (args, want) in cases {
            let os: Vec<OsString> = args.iter().map(OsString::from).collect();
            assert_eq!(subcommand(&os).and_then(|s| s.to_str()), *want, "{args:?}");
            let mut argv = vec![OsString::from("od")];
            argv.extend(os);
            let matches = Cli::command().try_get_matches_from(argv).unwrap();
            assert_eq!(matches.subcommand_name(), *want, "clap on {args:?}");
        }
        // Not a global flag: the first argument, as before (the window).
        let os: Vec<OsString> = ["--verbose", "daemon"].iter().map(OsString::from).collect();
        assert_eq!(subcommand(&os).and_then(|s| s.to_str()), Some("--verbose"));
        let os: Vec<OsString> = ["--", "daemon"].iter().map(OsString::from).collect();
        assert_eq!(subcommand(&os), None);
    }

    #[test]
    fn exit_codes_keep_their_number() {
        assert_eq!(exit_code(Ok(())), 0);
        assert_eq!(
            exit_code(Err(exit::Exit::new(2, "still running").into())),
            2
        );
        assert_eq!(exit_code(Err(exit::Exit::new(66, "capability").into())), 66);
        assert_eq!(exit_code(Err(anyhow::anyhow!("other"))), 1);
    }

    /// "Copy to Claude Code" warns about a skill that runs `od <command>`;
    /// its list of commands is every top-level command of `od`.
    #[test]
    fn the_contour_tools_warning_knows_every_od_command() {
        let mut ours: Vec<String> = Cli::command()
            .get_subcommands()
            .map(|c| c.get_name().to_owned())
            .filter(|n| n != "help")
            .collect();
        ours.sort();
        let mut listed: Vec<String> = od_contracts::OD_COMMANDS
            .iter()
            .map(|&c| c.to_owned())
            .collect();
        listed.sort();
        assert_eq!(listed, ours, "update od_contracts::OD_COMMANDS");
    }

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_silent_default_url_gives_way_to_daemon_lock() {
        let default = "http://127.0.0.1:7456";
        let lock = Some("http://127.0.0.1:5001\n");
        assert_eq!(
            pick_daemon_url(default, lock, |_| false),
            "http://127.0.0.1:5001"
        );
        assert_eq!(pick_daemon_url(default, lock, |_| true), default);
        assert_eq!(pick_daemon_url(default, None, |_| false), default);
        assert_eq!(pick_daemon_url(default, Some(" "), |_| false), default);
        let mut asked = false;
        assert_eq!(
            pick_daemon_url(default, Some(default), |_| {
                asked = true;
                false
            }),
            default
        );
        assert!(!asked, "no health check when the lock names the same URL");
    }

    #[test]
    fn file_paths_split_into_segments() {
        assert_eq!(
            file_segments("p", "a/b c.html"),
            ["api", "projects", "p", "files", "a", "b c.html"]
        );
    }
}
