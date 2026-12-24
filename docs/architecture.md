# Architecture

The codebase map. Read this first, then the `CLAUDE.md` of the subsystem you change.
Behaviour is in [`spec.md`](spec.md); settled decisions are in [`decisions.md`](decisions.md).
Anchors are path:function (or Type::method); tests are path::test_name.

## Processes

```
 desktop shell (Tauri) ─┐  in-process
 browser ───────────────┼── HTTP / SSE ── od-server (daemon) ──┬─ agent CLI child (one per run)
 od CLI, od mcp ────────┘   127.0.0.1                          ├─ Chrome / Edge (export only, CDP)
                                                               └─ PTYs, stdio MCP servers, ffmpeg
```

| Process | Started by | Talks over |
|---|---|---|
| Desktop shell `od-desktop` | the user | runs od-server in-process on `127.0.0.1:0`; webview opens that origin |
| Daemon `od daemon start` | `crates/od-cli/src/lib.rs:run_daemon` → `crates/od-server/src/lib.rs:serve` | `127.0.0.1:7456` (`DEFAULT_PORT`) unless `OD_HOST`/`OD_PORT` |
| od-ui (Leptos CSR, WASM) | served as static files by `crates/od-server/src/routes/ui.rs:routes` | same-origin `/api/*`, SSE, iframe `postMessage` (`od:*`) |
| Agent CLI child | `crates/od-runtime/src/process.rs:spawn`, own process group | stdout stream; calls back via `od` / `od mcp` with `OD_DAEMON_URL`, `OD_TOOL_TOKEN` |
| `od mcp` stdio server | the agent | daemon HTTP; finds it via `crates/od-mcp/src/locate.rs:daemon_urls` |
| Chrome renderer | `crates/od-render-cdp/src/lib.rs:Session::launch` | CDP, headless, throwaway profile |

Guards between them:
- One daemon per data dir: `daemon.lock` (`crates/od-server/src/lock.rs:DaemonLock::acquire`, `DaemonLock::record_url`).
- The desktop app also writes `daemon-app.url` (`apps/desktop/src/data_lock.rs:record_app_url`) so a new launch can wait for its own quitting copy.
- Origin and token checks: `crates/od-server/src/guard.rs:origin_guard`, `token_guard` (`OD_API_TOKEN` is required for a non-loopback bind). `agent_writes` marks a request sent with a run's own `OD_TOOL_TOKEN` (`od`, `od mcp` send it): its store writes are that turn's for Undo (#525), never refused.
- Desktop IPC is granted only to the daemon origin: `apps/desktop/src/main.rs:ui_capability`, `allowed_navigation`.
- Child processes (agents, PTYs, MCP servers) are killed as a tree: process group on Unix, Job Object on Windows (`od-job`).

## Crates

| Crate | Owns | Internal deps |
|---|---|---|
| `od-contracts` | serde DTOs shared by daemon, CLI, UI | none |
| `od-store` | `app.sqlite`, project folders, file history, safe paths, drafts ledger, data dir | contracts, fs |
| `od-runs` | run registry: event ring, `events.jsonl`, `state.json`, SSE replay | contracts |
| `od-job` | process-tree kill (POSIX groups, Windows Job Objects) | none |
| `od-runtime` | agent definitions, detection, spawn, stream parsers, run engine, BYOK | contracts, fs, job, runs, store |
| `od-content` | index of skills, templates, design systems, craft, plugins; prompt assembly | contracts, fs |
| `od-fs` | file access in folders an agent can write: no link followed, no FIFO waited on (`nofollow`); one lock per user root, tagged read and compare-and-write, crash-safe remove and put of a tree (install, replace, restore) and start-up `recover` (`user_store`); a user's file or folder moved to the system trash, no link followed (`trash`, #449) | none |
| `od-preview` | bridge injection, CSP, preview scopes, file watcher events, lint | contracts, render-cdp, store |
| `od-export` | browser-free export (HTML, ZIP, PDF/PPTX from images), `Renderer` trait | contracts |
| `od-render-cdp` | `Renderer` over CDP with the installed Chrome; ffmpeg | export |
| `od-term` | PTY terminal tabs | job |
| `od-automation` | local cron routines | none |
| `od-media` | media generation with user keys, `media-config.json` | none |
| `od-mcp-client` | external MCP servers for agents, OAuth PKCE | job |
| `od-mcp` | `od mcp` stdio server, `od mcp install` | store |
| `od-server` | axum HTTP API (`router`, `serve`) | all of the above except od-cli and od-job (transitive) |
| `od-cli` | the `od` binary: daemon start and API client | server, runtime, store, … |
| `od-ui-model` | UI state with no browser (chat turns, settings, i18n, mention); tested natively | contracts |
| `od-ui-core` | UI shell every screen uses: the `Shell` context, the daemon API and SSE, tasks, icons, menus, focus, leave guard | contracts, ui-model; talks HTTP |
| `od-ui-library` | Library screens: plugins and skills, design systems, media, the manage lists | contracts, ui-model, ui-core |
| `od-ui-studio` | the Studio: chat, composer, preview and its tools, files, comments, edit mode | contracts, ui-model, ui-core |
| `od-ui` | Leptos CSR WASM app (built with trunk): router, mount, Home, Settings; re-exports `od-ui-model` | contracts, ui-model, ui-core, ui-library, ui-studio |
| `od-testkit` | tests only (a dev-dependency): proptest set-up, file names alike by case, folding, NFD; Windows reserved, 255 bytes | none |
| `apps/desktop` | Tauri shell, in-process daemon, menus, dialogs, updater | cli, server, runtime, store, … |

Subsystem notes: [od-ui](../crates/od-ui/CLAUDE.md), [od-server](../crates/od-server/CLAUDE.md),
[od-runtime](../crates/od-runtime/CLAUDE.md), [od-store](../crates/od-store/CLAUDE.md),
[od-render-cdp](../crates/od-render-cdp/CLAUDE.md), [apps/desktop](../apps/desktop/CLAUDE.md).

## Main flow

### 1. Install and first run

- Data dir: `crates/od-store/src/data_dir.rs:DataDir::from_env` (`OD_DATA_DIR`, else the platform data dir).
- Desktop: `apps/desktop/src/main.rs:main` opens a splash window → `start_daemon`
  → `data_lock::acquire_waiting` → `Store::open` (migrations in `crates/od-store/src/db.rs:migrate`).
  Then `ContentStore::load` → bind `127.0.0.1:0` → `data_lock::record` → `od_server::router`
  → `ui_capability(origin)` → the window navigates to the daemon URL.
- CLI: `crates/od-cli/src/lib.rs:run_daemon` → `crates/od-server/src/lib.rs:serve`
  (`DaemonLock::acquire` → `Store::open` → `ContentStore::load` → bind → `record_url` → `open_runs`).
- UI first run: `crates/od-ui/src/app/onboarding.rs:Onboarding`.

### 2. Connect an agent

- UI: `crates/od-ui-core/src/shell.rs:Shell::reload_agents` (`GET /api/agents`), `Shell::rescan_agents`;
  picker `crates/od-ui/src/app/onboarding.rs:AgentPicker`; choice saved by `Shell::save_config`.
- Server: `crates/od-server/src/routes/runs.rs:agents` → `crates/od-runtime/src/agent_cache.rs:AgentCache::detect_all`
  → `detect.rs:detect_in`
  → `resolve_bin` (PATH, plus the login-shell PATH from `EngineConfig::with_login_path`).
  `AgentCache` keeps its answers in memory, per agent, keyed by PATH, the binary's path, link target, mtime and size.
  An answer from memory is followed by a background detection.
  `rescan` and `POST /api/agents/{id}/detect` probe at once.
  The first detection starts with the daemon (`detect_agents_early`).
- Connection test: `crates/od-server/src/routes/manage/settings.rs:test_connection`.

### 3. Create a design

- UI: `crates/od-ui/src/app/new_project.rs:NewProjectPanel` → `POST /api/projects`.
- Server: `crates/od-server/src/routes/projects.rs:create` → `crates/od-store/src/store.rs:Store::create_project`
  → a `projects` row and `<data>/projects/<id>/` (an imported folder keeps its own path in `baseDir`).

### 4. Stream a turn

1. UI: `crates/od-ui-studio/src/studio.rs:StudioCtx::send` → `send_at` → `POST /api/runs`.
2. `crates/od-server/src/routes/runs.rs:create` → `prepare_and_launch`.
3. Prompt: `crates/od-content/src/prompt.rs:compose_instructions`, `compose_user_message`;
   skill staging `crates/od-runtime/src/stage.rs:stage_skill`; env `crates/od-runtime/src/env.rs:agent_env`.
4. Spawn: `crates/od-runtime/src/engine.rs:RunEngine::launch` → `drive` → `attempt`
   → `crates/od-runtime/src/process.rs:spawn` (API-key runs: `attempt_byok`).
5. Parse: `crates/od-runtime/src/parse/mod.rs:parser_for` → `StreamParser::line`
   → `crates/od-runtime/src/engine.rs:apply_events`.
6. Events: `crates/od-runs/src/run.rs:Run::emit` (ring + `events.jsonl`; `write_state` on lifecycle).
7. Chat rows: `crates/od-server/src/routes/runs.rs:persist_run` → `crates/od-store/src/chat.rs:append_event_batch`.
8. SSE: `crates/od-server/src/routes/runs.rs:events` → `Run::subscribe` (resumes from `Last-Event-ID`).
9. UI: `crates/od-ui-studio/src/studio.rs:StudioCtx::attach` → `crates/od-ui-core/src/sse.rs:Sse::open`
   → `crates/od-ui-model/src/events.rs:decode_frame` → `crates/od-ui-model/src/chat.rs:AssistantTurn::apply`.
10. End of run: `crates/od-ui-studio/src/preview_tools.rs:check_deliverable`
    → `crates/od-server/src/routes/preview_tools.rs:deliverable` (read only). When the run ends, `entryFile` follows the page it
    delivered (`persist_run` → `preview_tools.rs:pin_entry`; rules in `crates/od-server/CLAUDE.md` #20).

### 5. Preview

- The agent writes files straight into the project folder.
- Watch: `crates/od-server/src/routes/preview.rs:events` → `crates/od-preview/src/events.rs:ProjectEvents::subscribe`.
- UI: `crates/od-ui-studio/src/studio.rs:StudioCtx::watch_project` → `StudioCtx::reload_preview`.
- The iframe (`crates/od-ui-studio/src/studio.rs:PreviewPane`) loads `/api/projects/{id}/raw/<path>?bridge=1`.
- Serve: `crates/od-server/src/routes/raw.rs:raw`, wrapped by `crates/od-server/src/routes/preview.rs:raw_bridge`
  → `crates/od-preview/src/inject.rs:inject_bridge_keyed` (injects `bridges/od-bridge.js` before author scripts).
- UI side of the bridge: `crates/od-ui-core/src/bridge.rs:post`, `decode`. Protocol: [`bridges/README.md`](../bridges/README.md).
- Manual writes (the edit panel, a text typed in the preview, a slide moved) go through `crates/od-store/src/edit.rs:Store::edit_html_tracked`
  as one manual version labelled with what changed (`crates/od-ui-model/src/manual_model.rs:version_label`).
  Slide order: `crates/od-ui-studio/src/deck.rs:ThumbRail` (drag, menu) → `move_slide`
  → `POST /api/projects/{id}/slides/move` with the `If-Match` of `GET …/slides/<path>`
  (`crates/od-server/src/routes/preview_tools.rs:move_slide_route`) → `crates/od-preview/src/slide_order.rs:move_slide`.
  A comment on a slide keeps the page it was made on (`page_digest`, `crates/od-store/src/comment_pages.rs`).
  Every write the daemon sees (move, restore, an agent's turn, `od files write`, source edit) finds
  the comment's slide on the page now by its bytes. Every read (list, prompt) does the same: `crates/od-server/src/slide_follow.rs:rebase`.

### 6. Export

- UI: `crates/od-ui-studio/src/export_menu.rs:run_export` → `POST /api/projects/{id}/export/{kind}`.
- Server: `crates/od-server/src/routes/export/mod.rs:routes` takes the daemon's one `CdpRenderer`
  (`crates/od-server/src/routes/platform/mod.rs:Platform::renderer`, shared with the media and PPTX routes).
  Handlers: `export_html`, `archive`, `export_pdf`, `export_image`, `export_pptx`.
  MP4 is in `crates/od-server/src/routes/media/mp4.rs:export_mp4`. A film already rendered into the project
  from the same source (`crates/od-server/src/routes/media/renders.rs:reusable`) is handed over, not captured again.
- No browser: `od-export` (standalone HTML, ZIP, PDF/PPTX from PNGs).
- Browser: `crates/od-export/src/renderer.rs:Renderer` → `crates/od-render-cdp/src/lib.rs:CdpRenderer`
  → `open_for` → `crates/od-render-cdp/src/warm.rs:Pool::lease` (the browser kept running, or
  `Session::launch` (`find_chrome`)). Then `Session::open` makes a browser context and tab of the export's own.
  The browser quits after 60 s without an export, and on `AppState::shutdown`.
- A project file that a script of the page loads: Chrome opens no file but the page.
  `crates/od-render-cdp/src/gate.rs:Gate` stops the request. The server reads the file from the project
  (`crates/od-server/src/routes/export/mod.rs:LiveSource`), and the gate answers with its bytes.
  A script cannot read these files with `fetch`, and it cannot connect to the network.
- A page can add content after it loads. `crates/od-render-cdp/src/lib.rs:Session::settle_page` waits until it is
  stable and scrolls through it (`src/watch.js`, `src/late.js`). The rule is in `docs/spec.md`, "Stable page".
  The `x-od-late-content` header tells the toast and `od export` that content may be missing.
- A standalone HTML file cannot hold what scripts load. `crates/od-export/src/script_refs.rs` finds those files,
  and the `x-od-missing-files` header names them for the toast and `od export`.
  Each place of the page gets only a file it can use (`crates/od-export/src/standalone.rs:AssetKind::takes`).
  The header also names each file that is left out for this reason.
- A file that the page uses and the project does not have: the export goes on without it.
  The `x-od-absent-files` header names it (`crates/od-server/src/routes/export/mod.rs:Scratch::naming_absent`).
  All still exports of a page send this header. MP4 does not send it.

## State: where it lives, who writes it

| State | Where | Writer |
|---|---|---|
| App config | `<data>/app-config.json` | `crates/od-server/src/routes/ui.rs:put_config` (merge patch under `CONFIG_LOCK`), `patch_config` |
| Secret configs (0600) | `agent-cli-env.json`, `mcp-config.json`, `mcp-tokens.json`, `media-config.json` | `crates/od-server/src/routes/manage/settings.rs`, `od-mcp-client`, `od-media` |
| Database | `<data>/app.sqlite` | `od-store` only (`crates/od-store/src/db.rs:migrate`) |
| Project files | `<data>/projects/<id>/` or the imported folder | the agent (direct), `Store::write_file`, `Store::upload_files`, manual edit |
| File history | `<project>/.file-versions/<hash>/manifest.json` + snapshots | `crates/od-store/src/versions.rs:create_version`, via `Store` |
| Turn checkpoints | `<data>/checkpoints/<project id>/` (`baseline.json`, `turns/<run>.json`, `objects/<sha256>`, `manifests/<sha256>.json`); an older `<project>/.checkpoints/` moves there once, on the next turn, and is never read after by any project of that folder (`moved` mark) | `crates/od-store/src/checkpoints.rs:begin_checkpoint`, `end_checkpoint`, `undo_turn`, `keep_point` |
| Drafts ledger | tables `draft_uploads`, `draft_sessions_released` | `crates/od-store/src/drafts.rs:record_draft_upload`, `release_draft_session`, `sweep_draft_uploads` |
| Unsent drafts in the UI | memory (`StudioCtx.comment_drafts`); chat composer text in `localStorage` | `crates/od-ui-studio/src/preview_comments.rs`, `crates/od-ui-studio/src/composer.rs:draft_key` |
| Run files | `<data>/runs/<id>/events.jsonl`, `state.json` | `od-runs` (`Run::emit`, `write_state`); read back by `Runs::load` (an `end` in the log wins over a `running` state: `LoadReport::ended_on_disk`, its turn recorded by `od-server` `open_runs`) |
| Daemon lock | `<data>/daemon.lock` | `DaemonLock::acquire`, `record_url` (CLI daemon and app) |
| App URL | `<data>/daemon-app.url` | desktop only, `apps/desktop/src/data_lock.rs:record_app_url` |
| MP4 render records | `<data>/media-renders/<project>.json` (film path → render key, sha256, source) | `crates/od-server/src/routes/media/renders.rs:note` (Motion render, MP4 export with `output`); `forget` on project delete |
| Downloaded MP4s | `<data>/mp4-cache/<sha256(render key, app version)>.mp4`, at most 1 GiB, film used longest ago removed first; a deleted project's films stay until then | `crates/od-server/src/routes/media/renders.rs:keep_film` (MP4 export download), read by `cached_film` |
| Chrome profiles | temp dir, one per browser start (kept running between renders, marked `od-warm` with the daemon's pid) | `crates/od-render-cdp/src/lib.rs:Profile::new`; cleaned by `sweep_stale_profiles` |

`localStorage` in od-ui holds UI state only (layout, tabs, unsent text). The daemon never reads it.

## Diagnostics

Nothing leaves the machine: the user copies or attaches what these give.

- Log: `crates/od-server/src/logs.rs:init` → stderr and, in the app or with
  `--log-file`/`OD_LOG_FILE`, `<data>/logs/daemon.log` (5 files of 5 MB). The
  file layer has its own field formatter (`PlainFields`), else span fields
  arrive with the console's ANSI colors.
- Request ids: `crates/od-server/src/request_id.rs:tag` (outermost layer of
  `router`) runs each request in a span `req{request_id, method, path}`. It
  answers with `x-od-request-id` and remembers the last request that failed.
  `crates/od-server/src/routes/runs.rs:persist_run` remembers the last run that failed (`remember_failed`).
  Work moved to its own task keeps the span. od-server spawns through
  `crates/od-server/src/spawn.rs` (`spawn_in_span`, `spawn_blocking_in_span`).
  `tests/spawn_in_span.rs` refuses a direct `tokio::spawn`/`spawn_blocking`
  outside its start-up list. `runs.rs` instruments its `TaskTracker` tasks.
  `crates/od-runtime/src/engine.rs:RunEngine::launch` adds `run{run_id, agent, project}`.
  In that span, `finish` logs a failed run's category, exit code and reason (one line, 300 characters).
  `crates/od-render-cdp/src/lib.rs` instruments the request interception
  tasks. The CDP handler outlives the export that started its browser, so it
  runs outside any request's span (`src/warm.rs:Warm::start`). Error answers log their code and message in the span
  (`crates/od-server/src/error.rs:log_answer`).
  - `crates/od-server/tests/request_id.rs::every_line_of_a_failed_export_carries_its_request_id`
  - `crates/od-server/tests/request_id.rs::a_runs_lines_carry_its_run_id_and_the_request_that_started_it`
  - `crates/od-server/tests/request_id.rs::a_spawned_tasks_lines_carry_the_request_id`
  - `crates/od-server/tests/spawn_in_span.rs::every_task_spawned_in_src_keeps_the_callers_span`
- UI: `crates/od-ui-core/src/api.rs:error_of` keeps the header in `HttpError.request_id`.
  `failure_with_ref` adds "(Ref: …)" to export failures. A failed run's status line
  shows its run id's first 8 characters (`crates/od-ui-studio/src/chat_view.rs:run_ref`).
- Report Issue `POST /api/diagnostics/summary` (`crates/od-server/src/routes/c2/help.rs:summary`)
  and Export diagnostics `POST /api/diagnostics/export`
  (`crates/od-server/src/routes/manage/diagnostics.rs:export`) take `?id=`.
  Without it, they take the last failed request or run. They put its lines first (`log_report`), and all lines pass `scrub_line`.
- `od doctor` (`crates/od-cli/src/doctor_cmd.rs`) and Settings ▸ About ▸ Check setup
  (`POST /api/doctor`) share `crates/od-server/src/doctor.rs`. `POST /api/doctor` is behind the origin guard,
  as it starts Chrome and the agents. It allows one run at a time. Each check takes its
  inputs as arguments and has a pass and a fail test there. Exit 1 on any `fail`.
  `od doctor` asks the daemon that answers to run the checks (`POST /api/doctor`, its own data folder and agents)
  and runs them itself only when none does.

## Content

`content/` (skills, templates, design systems, craft, plugins, prompt templates) is indexed at start
by `od-content`, together with user folders under `OD_DATA_DIR`. The desktop app bundles it.
Provenance and licenses are in [`NOTICE`](../NOTICE).
