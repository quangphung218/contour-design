# Features

A tour of what Contour does, area by area, with the UI path and the CLI or
API equivalent where there is one. Every feature here is scored in
[parity.md](parity.md), which has the evidence (code and e2e steps) for each
row. Commands assume a daemon on the default port; from a source checkout
replace `od` with `cargo run -q -p od-cli --bin od --`.

## Contents

- [Home and projects](#home-and-projects)
- [Studio: chat](#studio-chat)
- [Studio: preview and editing](#studio-preview-and-editing)
- [Files, tabs and terminal](#files-tabs-and-terminal)
- [Export](#export)
- [Design systems, templates, plugins and skills](#design-systems-templates-plugins-and-skills)
- [Agents](#agents)
- [Settings](#settings)
- [Media](#media)
- [Automations](#automations)
- [MCP](#mcp)
- [Desktop app](#desktop-app)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [CLI reference](#cli-reference)
- [Environment variables](#environment-variables)
- [Not in Contour](#not-in-contour)

## Home and projects

**Home** is where a design starts. Type a brief and press Enter: Contour
creates the project and sends the first turn to the agent.

- **Output type** chips: Prototype, Slide deck and Motion in the row; Website
  clone, Wireframe, Mobile app, Document, Image, Video, Audio, HyperFrames
  and WebGL under **More**.
- **Design system** and **template** pickers, plus a *Start from a
  template* gallery.
- **"+" menu** and **@ search** to attach files, plugins, skills and MCP
  servers as context.
- **Working directory** picker to point a project at an existing folder.
- **Designs** (your recent projects) and **Templates** tabs under the brief,
  and *Try an example* prompts.

The left sidebar groups the screens: **Create** (Home, Projects, Templates),
**Library** (Design systems, Skills, Plugins, Media) and **Automate**
(Automations, Integrations). **Settings** sits at the bottom. A run's
result shows where it happens: in the Studio chat, as a desktop notification
and sound when the window is hidden, on its project card (**Failed** stays
until the next run) and, for automations, on the routine's last run and
history.

**Projects** (left rail) lists every project as a grid or a list, each
card with its run status. Rename, duplicate, delete (also several at once),
filter and sort; **Cmd/Ctrl+K** searches projects and conversations. Search ignores
accents and case: `cai dat` finds *Cài đặt*.

- **Delete** moves a project and its folder to the system Trash (Recycle Bin
  on Windows), where you can put it back. A project opened from a folder
  only leaves the list; its folder stays. Where there is no Trash (a network
  volume, some Linux desktops), Contour asks before deleting permanently.

- **Open a folder as a project**: File ▸ Open Folder… (Cmd+O) in the
  desktop app, or the folder button on Projects.
- **Import ZIP**: a Claude Design export becomes a project; its entry HTML
  file is detected.
- **Project instructions**: extra rules sent with every turn of that project.

```bash
od project create --name "Landing"        # prints "<project-id><TAB>Landing"
od project list
```

## Studio: chat

The left pane of a project talks to the agent.

- Streaming text, thinking, tool rows and Markdown; **Stop** cancels the run
  and every process it started.
- A turn's plan, thinking and tool calls read as one foldable task, in the
  order the agent did them, with its run time (counting up while it runs,
  frozen once done); the reply and the files it wrote stay outside it.
- Several **conversations** per project; **fork** from any message.
- **Session modes** Ask, Plan and Design; a todo list with a *step N/M* pill.
- **Composer**: attach or paste files, reference another project or local
  code, pick a design system, `@` mentions, slash commands (`/mcp`,
  `/search`), switch agent or model inline, queue messages and steer a
  running turn.
- **Question forms** when the agent needs an answer.
- **Design Jury**: an optional critique pass after a run (`OD_CRITIQUE_ENABLED`
  turns it on by default), with interrupt and replay.
- **Project memory**: "Remember that…" saves facts the agent sees next time;
  a toast confirms each save.
- After a run, a warning appears when the agent produced no deliverable.
- **Undo this turn**: the run's summary puts back every file the turn added,
  changed or deleted, binary files too, and **Redo** applies it again. A
  file edited since the turn is kept and listed as skipped.

```bash
od run start --project <project-id> --agent claude --message "Landing page for a tea shop" --watch
od run watch <run-id>      # NDJSON events, exits 0 when the run succeeds
od run cancel <run-id>
```

## Studio: preview and editing

The right pane shows the design in a sandboxed iframe that reloads when a
file changes.

- **Preview / Code** toggle with syntax highlighting; device sizes Desktop,
  Tablet, Mobile; zoom; reload; screenshot to clipboard or to the chat.
- **Comment** mode: pin a comment on an element; it is attached to the next
  turn. The Comments tab shows anchored, stale and lost comments, with images.
- **Draw** on top of the preview (pen, box, text, undo/redo).
- **Manual edit**: a layer tree and Content, Style, Attributes and HTML
  panels write the change back to the source file. Elements that hold child
  tags or are generated by scripts answer 409 with the reason.
- **Inspect**, **Tweaks** (controls the artifact declares), **palette swap**
  with 5 presets, and the **anti-slop lint** (purple gradients, emoji icons,
  default indigo…). The lint also checks the rendered page's accessibility:
  text contrast, images without `alt`, unnamed buttons, links and fields,
  heading order and small targets, per slide in decks.
- **Version history** per file (AI, manual, restore) with restore. A write over
  a page keeps the text it replaced as a version. **Compare** two versions
  side by side, overlaid with a slider, or as a source diff, and restore
  either from there.
- **Decks**: thumbnail rail, speaker notes, present in the tab, fullscreen,
  a new tab or presenter mode.
- Viewers for Markdown (Editor/Split/Preview), images, PDF, Office files,
  video, audio and `.jsx`/`.tsx` React components.
- **Finalize** writes a `DESIGN.md` package; **Hand off** builds a prompt
  for another editor or framework, or continues in the CLI.

```bash
od lint <project-id> [file] --fail-on p1    # exit 1 on findings at p1 or worse
```

## Files, tabs and terminal

- **File panel**: tree, breadcrumb, upload, drag and drop, paste as a file,
  folders, move, download as ZIP, copy path, delete (to the Trash, as
  projects); group by kind.
- **New sketch** and **new document** (Markdown from a template).
- **Markdown and sketch editors** save as you type, but never over a newer
  file: when the agent or another window wrote it since you opened it, the
  editor says *Changed elsewhere* and offers **Reload** or **Save anyway**.
  Leaving before you choose keeps your text in `<name> (unsaved copy)`.
- **Tabs** for files, with a "+" launcher, Cmd/Ctrl+P quick switcher and
  Cmd/Ctrl+1…9.
- **Find in project** (Cmd/Ctrl+Shift+F) searches the text of every file,
  ignoring case and accents, with whole-word and regex options; a result
  opens the file at its line or shows the element in the preview.
- **Terminal tab** (`>_`): your shell (or `OD_TERMINAL_SHELL`) in the
  project folder, rendered by a bundled xterm.js. Full-screen programs such
  as `vim` and `htop` work. Switching tabs or reloading keeps the shell
  running and replays the scrollback; closing the tab stops the whole
  process tree.

```bash
od files write <project-id> index.html --content "<h1>Hi</h1>"
od files list <project-id>
```

## Export

Export (top right of the preview) or `od export <project-id> [file] --format <format>`.
Files go to the current folder by default; `--out -` writes to stdout.

| `--format` | Result | Needs |
|---|---|---|
| `html` | one self-contained HTML file (CSS, images, fonts inlined) | — |
| `zip` | the whole project (or `--root <folder>`) | — |
| `pdf` | raster PDF, one page per slide | Chrome |
| `pdf-vector` | vector PDF through the print pipeline | Chrome |
| `image` | PNG/JPEG of one slide (`--index`), the whole deck stacked, or the page; a page taller than 20,000 px (JPEG 8,192 px) is scaled to fit | Chrome |
| `pptx` | PowerPoint, one image per slide, speaker notes in each notes page | Chrome |
| `pptx-editable` | PowerPoint with native text boxes and shapes, speaker notes kept | Chrome |
| `mp4` | video from a HyperFrames composition, with its local `<audio>` tracks mixed in (Export ▸ MP4, `od export --format mp4` and `od media generate` alike) | Chrome, `ffmpeg`; 4.4 or newer for a film with 2 or more audio tracks |

The UI also exports Markdown and saves a project as a template.

Downloading the same MP4 again, with nothing in the film changed, hands over
the earlier render at once. Those films stay in `<data folder>/mp4-cache`,
at most 1 GB, the least recently used going first.

"Chrome" means Chrome, Edge or Chromium at its standard path, or
`OD_CHROME_PATH`. Without one, those formats fail with
`this export needs Chrome, Edge or Chromium`. Contour never downloads a
browser ([decisions.md](decisions.md) §2).

## Design systems, templates, plugins and skills

- **Design systems**: 152 bundled packages plus your own. Create one from a
  brand description, a URL, a GitHub repo, a file or a pasted `DESIGN.md`;
  watch the phased generation; review (Looks good / Needs work); browse the
  kit (Showcase, Tokens, `DESIGN.md`); upload fonts and logos; set a default
  for new chats; download or edit with the agent.
- **Design tokens**: Tokens ▸ Export ▾ copies or downloads a design system's
  tokens as W3C Design Tokens (`tokens.json`, which Style Dictionary reads),
  a Tailwind v4 `@theme` file, a Tailwind v3 preset or Figma variables JSON
  (`GET /api/design-systems/:id/tokens?format=…`). A pasted `tokens.json` or
  Figma variables JSON makes a new design system, and a project's hand-off
  prompt carries its design system's `tokens.json`.
- **Templates**: 173 design templates (112 from OpenDesign `e03d5c2`, 61 made for Contour) with live previews and filters, plus
  image and video prompt templates (Copy prompt) and your saved templates.
- **Plugins**: list and detail pages, Use and Remix, input forms, add from a
  prompt, a link or a folder.
- **Skills**: 169 bundled skills; create, edit or override them under the
  data folder.

```bash
od plugin list
od plugin apply <plugin-id> -i name=value     # prints the brief a run gets; exit 66 when a capability is missing
```

## Agents

Contour drives a coding agent installed on the machine; it calls a model
directly only in BYOK mode.

| Agent | Command on `PATH` |
|---|---|
| Claude Code | `claude` |
| Codex CLI | `codex` |
| Cursor Agent | `cursor-agent` |
| GitHub Copilot CLI | `copilot` |
| OpenCode | `opencode-cli`, then `opencode` |
| Qwen Code | `qwen` |

ACP agents: Kimi CLI (`kimi`), Kiro CLI (`kiro-cli`), Devin for Terminal
(`devin`), Gemini CLI (`gemini`,
[install](https://github.com/google-gemini/gemini-cli)). More CLIs (Aider,
Amp, Qoder, Pi, Antigravity) are listed in [parity.md](parity.md) row 174.

Eleven CLIs the original listed are not in Contour (DeepSeek Harness,
DeepSeek TUI, Reasonix, Trae, Grok Build, Codebuddy, MiMo, AtomCode, Vibe,
Kilo, Hermes): each was tested only against recordings. A config, chat or
routine that names one still opens; Settings, the composer and the routine
form say the agent is no longer supported, and a run with it is refused by
name until another agent is picked.

**Detection** runs each time the agent picker opens or `GET /api/agents` is
called: the daemon finds the binary on its `PATH`, runs `--version` and reads
`--help` for supported flags (5 seconds per command). Nothing is cached, so
after installing an agent press **Check again** in onboarding
(`POST /api/agents/rescan`). In the desktop app that also asks the login
shell for its `PATH` again, so an agent installed under a new nvm Node while
the app runs is found without a restart.

With no working agent (none installed, or the picked one failed its test),
onboarding puts Claude Code and Codex first, each with its install command
(Copy), its official setup page, the account it needs and how to sign in
once installed; on Windows the setup page instead of the command. Check
again (on Windows too) tests the
picked agent again and says so when it still finds nothing. Agents
not installed are folded under **Other agents**. The API key path comes with its
limit (one HTML file, no tools). In the desktop app, web links open in the
system browser. It also warns when no Chrome, Edge or Chromium is
found (`GET /api/browser`), since PDF, PPTX and image export need one;
nothing else is blocked.

```bash
curl -s http://127.0.0.1:7456/api/agents
```

The agent runs with the project folder as its working directory. The daemon
removes inherited `OD_*` variables (including `OD_API_TOKEN`) and sets the
run's own: `OD_PROJECT_DIR`, `OD_DAEMON_URL`, `OD_TOOL_TOKEN`, `OD_BIN`…

### Permissions

The default is **Automatic**, as in the original app: Claude runs with
`--permission-mode bypassPermissions` and other agents get their
self-approve flag. **Ask first** (Settings ▸ Permissions) gives Claude
`acceptEdits` only and drops the flag for the others. An agent waiting for an
approval nobody gives hangs until its timeout.

```bash
curl -s -X PUT http://127.0.0.1:7456/api/app-config \
  -H 'content-type: application/json' -d '{"agentPermissionMode":"ask"}'
```

### BYOK (API key)

Without an agent CLI, pick **API key (BYOK)**: the daemon calls the Anthropic
Messages API, an OpenAI-compatible `chat/completions` endpoint, or Azure
OpenAI, from 28 presets. The model has no tools and returns one HTML file.

```bash
curl -s -X PUT http://127.0.0.1:7456/api/app-config \
  -H 'content-type: application/json' \
  -d '{"byok":{"protocol":"anthropic","apiKey":"sk-ant-...","model":"claude-opus-5-5"}}'
```

- `protocol`: `anthropic`, `openai` (or `openai-compatible`), `azure`.
- Optional `baseUrl` for self-hosted endpoints and `maxTokens`.
- The key is stored in `<data folder>/app-config.json` (mode `0600`). The API
  never returns it and it is sent only to the configured endpoint.

## Settings

Settings (Cmd/Ctrl+,): agent and model (reasoning effort, service tier),
connection test, proxy and custom paths, BYOK, permissions, language (20),
theme, notifications (sound, desktop), project locations, global rules,
global memory (hooks, import, `MEMORY.md`) and About (version, diagnostics
export, reset onboarding). MCP servers are set up on **Integrations** and
media providers on **Media ▸ Providers**, where they are used.

## Media

Image, video and audio projects use your own keys for OpenAI Images, fal.ai,
ElevenLabs and MiniMax speech in Media ▸ Providers (or
`OD_OPENAI_API_KEY`, `OD_FAL_KEY`, `OD_ELEVENLABS_API_KEY`). The other
providers of the original (Volcengine, xAI, Gemini, ImageRouter, OpenRouter,
a custom image endpoint, Leonardo, FishAudio, SenseAudio, AIHubMix) and
Tavily research are not in Contour; their keys in an older
`media-config.json` are skipped when read and kept in the file. The chat shows
a progress row per task and an audio player. The **Library** collects every
generated or uploaded asset; *Chat to design* starts a project from one.

```bash
od media generate --help
```

**A video as the model for a Motion film.** Pick **Motion** on Home, then
attach a video or paste a link to one (YouTube, Vimeo, any `http(s)://`
page with a video) and ask for a film like it. The agent runs
`od media reference`, which breaks the video into its scenes, timing and
frames, and builds the film from that.

- A link needs the network. Contour downloads it with
  [yt-dlp](https://github.com/yt-dlp/yt-dlp) (MP4 or WebM, at most 720p)
  into the project's `reference/` folder.
- No yt-dlp installed? Contour downloads its official build once from
  yt-dlp's GitHub release and runs it only when its SHA-256 matches the
  release's checksum list.
- Links to this machine or its local network are refused. The video can be
  at most 200 MB and 180 s.
- Nothing is downloaded until you paste a link. Without a network, attach
  the file instead.

## Automations

**Automations** runs a prompt in a project on a local cron schedule, or on
**Run now**. Each run is a normal agent run in a new conversation named
after the routine, so it can be reviewed in the Studio.

- Schedules: 5-field cron (`minute hour day month weekday`, with `*`, lists,
  ranges, steps) or `@hourly`, `@daily`, `@weekly`, `@monthly`.
- A routine never overlaps itself: a run due while the previous one is still
  going is recorded as `skipped`.
- Missed runs are not caught up while the daemon is off.
- API: `GET/POST /api/routines`, `POST /api/routines/:rid/run`,
  `GET /api/routines/:rid/runs`.

## MCP

**Contour as an MCP server** for your coding agent (Claude Code, Codex,
Cursor): the agent reads and edits projects, runs lint and export through
the running daemon.

```bash
od mcp install claude --print      # show the command or config it would write
od mcp install claude              # register the "contour" server in Claude Code (drops an old "open-design" entry)
od mcp install cursor              # write ~/.cursor/mcp.json, keeping other servers
od mcp install claude --uninstall
```

`od mcp` with no arguments is that stdio server.

**Contour as an MCP client**: Settings ▸ MCP servers declares your stdio or
HTTP servers (env, headers, OAuth 2.1 when the server asks). The daemon tests
the connection, lists tools, and writes the enabled servers into the config
of each agent it spawns. Only Claude, ACP agents and OpenCode receive them,
as in the original app; ACP takes stdio servers only. Secrets live in `0600`
files under the data folder and the API returns them masked.

## Desktop app

- The daemon runs inside the app on a fresh loopback port each launch; no
  sidecar process.
- It shares the data folder with `od`. If an `od` daemon already owns it,
  the app says so and quits; stop `od` first.
- **File** ▸ New Design (Cmd+N, Home with the brief focused), New
  Conversation (Shift+Cmd+N, in a Studio), Open Folder… (Cmd+O), Import
  ZIP…; **View** ▸ Back (Cmd+[) and Forward (Cmd+]), Alt+← / Alt+→ on
  Windows and Linux, and a Mac mouse's back and forward buttons, all
  asking first when a comment is not sent; **Help** ▸ Documentation, Check for
  Updates… (below), Report Issue (copies a diagnostics summary with the last
  lines of the app log and opens the log folder), Show Data Folder, Keyboard
  Shortcuts (Cmd+/), Command Palette (Cmd+K).
- **Check for Updates** (Help menu, or Settings ▸ About ▸ Check for
  updates) asks GitHub Releases for the newest release, pre-releases
  included, and shows its version with View release (the release page,
  with notes and downloads), "You're up to date", or a short error (its
  own message when GitHub rate limits the network). Only that click
  calls out: the app never checks or updates on its own.
- **Update now** (that dialog, in the app from a `.dmg`, the AppImage or
  the `.msi`): downloads the release's build for this system (its
  `latest.json` on GitHub Releases), shows the percent with Cancel,
  installs it only when its minisign signature matches the updater key in
  `tauri.conf.json`, then offers Restart. A failed download, a release
  without `latest.json`, or a signature that does not match installs
  nothing and says which; View release stays. The `.deb` and dev builds
  get View release with a one-line hint.
- **Settings ▸ About ▸ Your usage** shows, from this machine only: how
  far first-run setup got (5 steps: app opened, agent found, agent or API
  key passed its test, first project, first preview; each recorded once,
  the first time, in a data folder made by 0.2.0-beta.8 or later; with the
  time from the first open to the first preview, or the next step, which
  the summary gives as where setup stopped; an automation's project is not
  a first project; an older data folder says "not recorded"), the
  median time from creating a project to its first preview, the share of
  projects exported (Export menu, MP4, screenshot PNG, ZIP) or with 3+
  chat turns (both for projects started empty since 0.2.0-beta.7: not
  imported, remixed, duplicated or from a saved template, nor the media
  library or an automation's per-run project), and the share of runs
  that failed, by cause (runs you stopped are listed apart).
  Copy summary puts them on the clipboard, with the version, OS and agent,
  to paste into the "Share your usage" thread in
  [GitHub Discussions](https://github.com/quangphung218/contour-design/discussions)
  (a bug goes in an issue, with steps to reproduce); the text is shown
  before you copy.
- Started from Finder or the Dock, the app takes `PATH` from your login
  shell (plus `~/.local/bin`, Homebrew, npm, bun, cargo) to find agents.
- Quitting stops every terminal shell and running agent. While agents are
  running (in any project, also runs started from `od` or MCP), quitting
  (⌘Q, the menu, the Dock), closing the window on Windows and Linux, or
  Restart after an update asks first, in the same dialog as work not
  saved: it says how many agents run, and Quit and stop agents (or
  Restart and stop agents) stops them; Cancel keeps them running. With
  work not saved too, the button says the drafts are dropped. Logging
  out, restarting or shutting down the Mac does not wait on running
  agents: they stop cleanly and Contour quits (work not saved still
  asks). Their turns then read "Stopped", with a line that Contour was
  quit while they ran; the files they wrote are kept and listed.
- The window follows the system theme and opens on a splash screen while
  the daemon starts.
- A Studio dialog keeps the keyboard: Tab and Shift+Tab move inside it, the
  page behind waits until it closes, and focus goes back to the button that
  opened it.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Cmd/Ctrl+, | Settings |
| Cmd/Ctrl+K | Search projects and conversations |
| Cmd/Ctrl+P | Quick switcher |
| Cmd/Ctrl+Shift+F | Find in project |
| Cmd/Ctrl+B | Collapse the rail |
| Cmd/Ctrl+T, Cmd/Ctrl+W | New tab, close tab |
| Ctrl+Tab, Ctrl+Shift+Tab, Cmd/Ctrl+1…9 | Switch tabs |
| Cmd/Ctrl+Shift+K | Continue in CLI |
| Enter, Shift+Enter | Send, new line |
| Cmd/Ctrl+Enter | Submit a comment |
| →, ←, PageUp/Down, Home, End, R | Deck navigation |
| Esc | Close a modal, leave present or a mode |

Help ▸ Keyboard Shortcuts (Cmd/Ctrl+/) shows the full list.

## CLI reference

Every command except `od` / `od daemon start` (and `od media reference`
without a project, `od media compare`, which read local files with the
installed ffmpeg) is a thin client of the HTTP API. `--json` prints JSON, `--daemon-url` (or `OD_DAEMON_URL`) picks the
daemon, `od <command> --help` lists the options.

| Command | Does |
|---|---|
| `od`, `od daemon start [--port N]` | run the daemon |
| `od daemon status` | check a daemon is answering |
| `od doctor [--json]` | check the daemon, data folder, agent CLI, Chrome, ffmpeg, macOS folder access and free disk; one line each with its fix, exit 1 on a failed check ([troubleshooting](troubleshooting.md#first-steps)) |
| `od project create\|list` | projects |
| `od project undo-turn <run-id>` | undo every file one agent turn changed, or redo it |
| `od files write\|list` | project files |
| `od files search <project> <query>` | find text in every file, one `path:line:col: text` line per match |
| `od run start\|watch\|cancel\|list` | agent runs |
| `od lint` | anti-slop lint, exit 1 on findings at `--fail-on` or worse |
| `od export` | export, see [Export](#export) |
| `od media generate\|wait\|cancel` | media tasks |
| `od media reference <video\|url> [--out <dir>] [--project <id>] [--timeout <s>]` | break a reference video (at most 200 MB, 180 s) into `facts.json` (length, size, fps, sound, scene cuts), `scenes/`, `grid/`, `contact-sheet.png` and `audio.m4a`; default folder `reference/<video name>`, or `reference/<name>-<extension>` when that one holds another film's reference (named in its `.od-reference` mark); `--out` must be new, empty or one it wrote for the same film (marked `.od-reference`). A second run into a folder another run is writing is refused until that one ends. With `--project` (or `OD_PROJECT_ID`) the daemon reads and writes in the project, else it runs here. An `http(s)` link is downloaded first with yt-dlp (MP4 or WebM, at most 720p) to `reference/<title>.mp4`, then read like a file; links to this machine or its local network are refused. yt-dlp is `OD_YTDLP_PATH`, else an installed one, else Contour's copy in `<data>/tools`, downloaded once from yt-dlp's GitHub release and checked against its `SHA2-256SUMS`. With `--project`, `--timeout <s>` stops waiting after that long with exit 2 and `still downloading`; the download goes on in the daemon, and the same command again waits for it instead of starting another. Needs `ffmpeg` and `ffprobe` |
| `od media compare <a> <b> [--points N] [--out <dir>]` | score two local videos 0–1 (SSIM) at N points (default 8) at the same share of their length; table, or JSON with `--json`; `--out` writes each pair side by side into a new, empty or earlier `--out` folder (marked `.od-compare`). Runs here, needs `ffmpeg` |
| `od plugin list\|info\|apply\|validate` | plugins |
| `od design-system tokens <id> [--format dtcg\|tailwind-v4\|tailwind-v3\|figma-variables] [--out <file>]` | a design system's tokens, printed or saved |
| `od mcp`, `od mcp install` | MCP server and installer |
| `od tools connectors list\|execute` | none yet: `list` is empty, `execute` fails |

## Environment variables

| Variable | Meaning | Default |
|---|---|---|
| `OD_DATA_DIR` | data folder (SQLite, projects, runs) | see [getting-started.md](getting-started.md#where-your-work-lives) |
| `OD_PORT`, `OD_HOST` | daemon address | `7456`, `127.0.0.1` |
| `OD_API_TOKEN` | token required when binding beyond loopback | — |
| `OD_ALLOWED_ORIGINS` | extra origins allowed to call the API, comma-separated | the daemon's own |
| `OD_DAEMON_URL` | daemon the client commands call | `http://127.0.0.1:7456` |
| `OD_RESOURCE_ROOT` | the `content/` folder (skills, templates, design systems) | next to the binary, then the source tree |
| `OD_UI_DIST` | built UI folder | `ui/` next to the binary, then `crates/od-ui/dist` |
| `OD_CHROME_PATH` | Chrome/Edge/Chromium for export | found automatically |
| `OD_RESCAN_INSTALL_DIRS` | `0`: Check again in a terminal-started daemon keeps its `PATH` instead of adding `~/.local/bin`, Homebrew and the other usual install folders (tests) | `1` |
| `OD_CHROME_NO_SANDBOX` | `1` starts Chrome without its own sandbox. **Security risk:** Chrome then renders agent-written HTML without isolation. Only for a Contour that already runs inside another sandbox (`sandbox-exec`, some containers), where Chrome cannot start its own; Contour never turns it on by itself | off |
| `OD_FFMPEG_PATH` | `ffmpeg` for MP4 | `PATH`, Homebrew |
| `OD_HYPERFRAMES_BIN` | HyperFrames CLI (`lint`, `validate`, `inspect`, `transcribe`, `tts`) the HyperFrames template runs; Contour renders MP4 without it. Passed to agent runs as `OD_HYPERFRAMES_BIN`; a path that names no file turns the CLI off instead of falling back | `hyperframes` in Homebrew's or the system folder, then on `PATH`; none: not set for the agent |
| `OD_YTDLP_PATH` | yt-dlp for a pasted video link (`od media reference <url>`) | Homebrew, then `PATH`, then Contour's checked copy in `<data>/tools` |
| `OD_TERMINAL_SHELL` | shell of terminal tabs | `$SHELL` |
| `OD_MEDIA_CONCURRENCY` | media tasks in parallel | `2` |
| `OD_OPENAI_API_KEY`, `OD_FAL_KEY`, `OD_ELEVENLABS_API_KEY` | media keys (or `media-config.json`) | — |
| `OD_CRITIQUE_ENABLED` | Design Jury on by default | off |
| `OD_WATCHER_USE_POLLING` | poll for file changes (network drives, Docker) | off |
| `OD_OPEN_COMMAND` | command that opens folders and links instead of Finder or `xdg-open` | per OS |
| `RUST_LOG` | log filter for the daemon and the app ([development.md](development.md#logs)) | `info` |
| `OD_LOG_FILE` | `1` makes the `od` daemon also write `<data>/logs/daemon.log` (the desktop app always does) | off |

## Not in Contour

Some parts of OpenDesign are deliberately left out because they need an
account, a cloud service or an online service of OpenDesign's own ([decisions.md](decisions.md)):
connectors (Composio), Orbit digests, Figma import, marketplace and registry,
the floating pet, the built-in browser tab, Web Clipper, xAI OAuth, team
spaces and sharing, deploy to Vercel/Cloudflare, cloud sign-in and
background auto-update (Check for Updates looks, and Update now installs, only when clicked). [parity.md](parity.md) marks them N/A.

Removed in 0.2.0-beta.85, each with its reason in [parity.md](parity.md):
GenUI surfaces, Crystallize and Live artifacts; eleven agent CLIs (see
[Agents](#agents)); ten media providers and Tavily research (see
[Media](#media)). Data they left in the data folder stays there, unread.
