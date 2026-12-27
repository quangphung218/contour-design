# Features

This page describes what Contour does, area by area. It is for anyone who wants the UI path to a feature and its CLI or API equivalent.

[parity.md](parity.md) scores each feature on this page. It has the evidence (code and e2e steps) for each row.

## Before you begin

- The commands on this page need a daemon on the default port.
- If you use a source checkout, replace `od` with `cargo run -q -p od-cli --bin od --`.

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

**Home** is where a design starts. To start a design, do these steps:

1. Type a brief on **Home**.
2. Press Enter. Contour creates the project and sends the first turn to the agent.

Home has these controls:

- **Output type** tabs on top of the brief box. The row shows Prototype, Slide deck, Mobile app, and Motion.
  **⋯** shows Website clone, Image, Video, and Audio. *API key required* marks a type with no provider key yet.
- **Start from** picker. It holds the design system, the template, and the working folder.
  It also suggests templates that fit the brief.
- **"+" menu** and **@ search**. They attach files, plugins, skills, and MCP servers as context.
- **Start from a template**: cards with a picture, for the output type you picked.
  Click a card to start from that template. Its sample brief goes in the box if you typed nothing.
  Press Enter to create. Click the card again, or pick another output type, to remove the template and its sample brief.
  A brief that you typed stays. **All templates** opens the Templates page.
  Home shows 4 cards, or 12 before you have a project.
- Wireframes, documents, and WebGL pages are templates. HyperFrames is a template of the Motion type.
  To find one, press Cmd/Ctrl+K and type its type or its name.
- **Continue where you left off**: your recent projects, each with its state.

The left sidebar groups the screens:

- **Create**: Home, Projects, Templates.
- **Library**: Design systems, Skills, Plugins, Media.
- **Automate**: Automations, Integrations.

**Settings** is at the bottom of the sidebar.

Contour shows the result of a run in these places:

- In the Studio chat.
- As a desktop notification and a sound, when the window is hidden.
- On the project card. **Failed** stays on the card until the next run.
- For automations, on the last run of the routine and in its history.

**Projects** (left sidebar) shows every project as a grid or a list.
Each card shows one status: Done, Running, Needs you, Failed, Stopped, or Not started.
A project without a page shows its brief on the cover.
One row of filter chips filters by type and by status. Each chip shows its count.
You can rename, duplicate, delete, and sort projects. The **Last opened** sort puts the projects that you opened last first.
To delete several projects at once, choose **Select** in the **⋯** menu of a card. Esc leaves select mode.
**Cmd/Ctrl+K** searches projects and conversations. The search ignores accents and case: `cai dat` finds *Cài đặt*.

- **Delete** moves a project and its folder to the system Trash (Recycle Bin on Windows). You can put it back from there.
  A project opened from a folder only leaves the list. Its folder stays.
  If there is no Trash (a network volume, some Linux desktops), Contour asks before it deletes permanently.
- **Open a folder as a project**: use File ▸ Open Folder… (Cmd+O) in the desktop app.
  You can also use **Import ▾** ▸ **Open folder…** on Projects.
  Contour does not write its undo data in the folder. It keeps the data in `<data folder>/checkpoints/<project id>/`.
  An older version kept it in `<folder>/.checkpoints/`. Contour moves that folder to the data folder on the next turn.
  After that move, Contour never reads `<folder>/.checkpoints/` again.
  If Contour cannot read a saved file in it, it keeps that folder and still saves undo data for new turns.
- **Duplicate** and **Export ZIP** take every visible file, also from folders that the file panel does not show, such as `vendor` and `dist`.
  They leave out links, hidden folders, `node_modules`, `__pycache__` and `venv`. A message names what they leave out.
  They also leave out hidden files, such as `.env`, without a message.
  They also name a file that is moved, renamed or deleted during the copy.
  In a ZIP, that name can be in the file `NOT-IN-THIS-ZIP.txt`.
  In the app, a ZIP takes at most 1 GB of files. For a larger project, use `od export <project-id> --format zip`.
- **Import ZIP** (**Import ▾** on Projects, or File ▸ Import ZIP…): a Claude Design export becomes a project.
  Contour detects its entry HTML file. A ZIP can have at most 5,000 files, 25 MB for each file, and 100 MB in total.
- **Project instructions**: extra rules that Contour sends with every turn of that project.

```bash
od project create --name "Landing"        # prints "<project-id><TAB>Landing"
od project list
```

## Studio: chat

The left pane of a project talks to the agent. It has these features:

- Streaming text, thinking, tool rows, and Markdown. **Stop** cancels the run and every process that it started.
- The plan, thinking, and tool calls of a turn show as one task that you can collapse.
  They show in the order that the agent did them.
  The task shows its run time. The time counts up while the turn runs and stops when the turn is done.
  The reply and the files that the turn wrote stay outside the task.
- Several **conversations** per project. You can **fork** from any message.
- **Session modes** Design, Ask, and Plan, in a menu in the composer, and a todo list with a *step N/M* pill.
- The chat's **⋯** menu has rename, export, side chat, project memory, Design Jury, and collapse.
- **Composer**. In the composer, you can do these things:
  - Attach or paste files.
  - Reference another project or local code.
  - Pick a design system.
  - Use `@` mentions and slash commands (`/mcp`, `/search`).
  - Switch the agent or the model inline.
  - Queue messages and steer a running turn.
- **Question forms**, when the agent needs an answer.
- **Design Jury**: an optional critique pass after a run, with interrupt and replay.
  `OD_CRITIQUE_ENABLED` turns it on by default.
- **Project memory**: "Remember that…" saves facts that the agent sees next time. A toast confirms each save.
- After a run, a warning shows if the agent produced no deliverable.
- **Turn card**: each turn that finished is one card. It shows a small preview of the page after the turn, the turn number, the file and the run time.
  Click the file name to open it. **⋯** has **Download**, **Copy**, and **Fork from here**.
- **Undo this turn**: the arrow button on the card puts back every file that the turn added, changed, or deleted.
  This includes binary files. After an undo, the button changes to **Redo this turn**, which applies the turn again.
  If a file was edited after the turn, Contour keeps it and lists it as skipped.
  If every file was edited after the turn, Contour changes nothing and tells you so.
  Files that Contour cannot undo (larger than 25 MB, or saved in Contour) do not count for this rule.
  Contour keeps the bytes in `<data folder>/checkpoints/<project id>/`, not in the project folder.
  Where the disk supports it (APFS, Btrfs, XFS), the saved copy is a clone and uses no extra space.
  Contour does not save files larger than 25 MB. The dialog marks such a file as one that it cannot undo.
- **Compare** a turn: the button on the card shows a page before the turn (A) and after it (B).
  - To compare two turns, click the preview of each turn. Then click **Compare** in the bar above the message box.
    A is the page after the earlier turn, B the page after the later turn. **Clear** removes the marks.
  Compare reads the saved copies and writes nothing, so you can open it while an agent runs.
  - Compare opens on the page in the preview if the turn changed it. If not, it opens on the first page that the turn changed.
  - If the turn changed more than one page, select a page in **Page**.
  - If the turn changed only files that a page loads, such as a stylesheet or an image, Compare shows the page in the preview.
    Each side loads those files as they were on that side.
  - The tabs are the same as in version **Compare**: **Side by side**, **Overlay** (B on top of A), and **Source** (a line diff).
    The two sides use the device width of the Studio. They scroll together, unless the page is too large.
  - If the window is narrow, Compare shows one side. Use **A Before** and **B After** to change the side. **Overlay** shows both.
  - Under the sides, Compare lists the files that the turn changed. Each image file shows small A and B previews.
  - To compare other turns, select a version in **A** and in **B**. The list shows the newest turn first, for example "After turn 7".
    Contour keeps the last 20 turns. Then Compare lists the files that differ between the two versions.
  - A version that Contour did not save is in the list but you cannot select it. One line tells why, for example "Not saved: the project is over 512 MB."
- **Keep this one** in Compare keeps one side. After the turn, the project is on B. After an undo, it is on A.
  - If the project is already on that side, Contour writes nothing and closes Compare.
  - **Keep this one** on A does the same as **Undo this turn**. On B, it does the same as **Redo this turn**.
  - If a file changed after the turn, Contour lists the file before it writes. That file stays as it is.
    To continue, click **Keep, leave these files**.
  - If Contour leaves some files as they are, Compare stays open. It lists them under **Left as they are:** with the reason.
- If A and B are other versions, **Keep this one** puts the project back to that version as a new turn.
  - Before it writes, Contour lists the files it leaves as they are, with the reason.
    For example, a file that changed after the last turn stays as it is. To continue, click **Keep, leave these files**.
  - After the keep, Compare closes. If another file changed after Contour asked, Compare stays open and lists only that file.
  - If an agent runs in the project, Contour writes nothing and shows "Wait for the agent to finish."
  - To go back, undo the new turn.
- **Keep this one** is off in these cases:
  - An agent runs in the project. Compare shows "Wait for the agent to finish."
  - A keep, an undo, or a redo of the turn is in progress.
  - Contour has no saved copy of a file on that side.
    The side shows "This version is not available.", or the file list marks the file "could not be restored".

```bash
od run start --project <project-id> --agent claude --message "Landing page for a tea shop" --watch
od run watch <run-id>      # NDJSON events, exits 0 when the run succeeds
od run cancel <run-id>
```

## Studio: preview and editing

The middle pane shows the design in a sandboxed iframe. The iframe reloads when a file changes.

- **One bar** on top of the pane holds the file tabs, the device switch, the view, the tools, zoom, History, and Export.
  If the pane is too narrow, the bar wraps to a second row under the tabs.
- **Preview / Code** toggle, with syntax highlighting.
- Device sizes (Desktop, Tablet, Mobile), zoom, and reload.
  **Desktop** lays the page out at 1280 px. In a narrower pane, Contour scales the page down to fit, never up.
  The zoom button in the bar gives the zoom.
- Screenshot to the clipboard or to the chat.
- **Comment** mode: pin a comment on an element. Contour attaches it to the next turn.
  The Comments tab shows anchored, stale, and lost comments, with images.
- **Draw** on top of the preview (pen, box, text, undo/redo).
- **Edit** mode: click an element. A strip under the page shows its kind and the four controls that fit that kind.
  **All properties** opens 14 style properties, the layers, the attributes, the HTML, and **Extract CSS**.
  A colour control shows at most seven colours of the page. Click **+** for the others and for a colour code.
  Point at a colour, a font, or an alignment to see it on the page. Nothing changes until you click. Set sizes and spaces on a ruler.
  For equal cards that stand next to each other, choose if a change goes to one card or to all of them.
  The strip also names the boxes around the element. Click a name, or press Alt+Up, to pick that box. Alt+Down goes back.
  For an image, the strip shows the pictures of the project.
  A picked section has handles on the page for the space above and below it.
  A changed control shows its old value. Click that value to put back only this control.
  "Hard to read here" means that the contrast is less than 4.5, or less than 3 for large text.
  For a background, Contour examines the texts on it.
  Double-click a text to type in the page. Contour writes the text back to the source file as a version.
  If the source does not have the element, for example because a script makes it, Contour says so.
  Click **Ask the AI** to write a request for it in the chat.
  You can change more than one element. **Save** writes all changes in one step, and one **Undo** takes them back.
  **Discard** drops the changes that are not saved.
  If the page keeps its own value, the control says "Not changed". Click **Change it** to write the value with `!important`.
  If an element holds child tags, the text edit answers 409 with the reason.
- **Tweaks** (controls that the artifact declares), and **palette swap** with 5 presets.
- **Anti-slop lint**: it finds purple gradients, emoji icons, default indigo, and similar patterns.
  The lint also checks the accessibility of the rendered page. In a deck, it checks each slide.
  It checks text contrast, images without `alt`, unnamed buttons, links, and fields, heading order, and small targets.
- **Version history** per file (AI, manual, restore), with restore.
  A write over a page keeps the text that it replaced as a version.
  **Compare** shows two versions side by side, overlaid with a slider, or as a source diff.
  You can restore either version from there.
- **Decks**: thumbnail rail and speaker notes.
  You can present in the tab, in fullscreen, in a new tab, or in presenter mode.
- Viewers for Markdown (Editor/Split/Preview), images, PDF, Office files, video, audio, and `.jsx`/`.tsx` React components.
- **Finalize** writes a `DESIGN.md` package.
  **Hand off** builds a prompt for another editor or framework, or continues in the CLI.

```bash
od lint <project-id> [file] --fail-on p1    # exit 1 on findings at p1 or worse
```

## Files, tabs and terminal

- **File panel**: the column on the right. **Files** in the bar shows the file count and opens or closes the column.
  The column starts closed for 3 files or fewer. Contour keeps your choice for each project.
- The file panel has a tree, breadcrumb, upload, drag and drop, and paste as a file.
  It also has folders, move, download as ZIP, copy path, and delete (to the Trash, as for projects).
  You can group files by kind.
- **New sketch** and **new document** (Markdown from a template).
- **Markdown and sketch editors** save as you type, but never over a newer file.
  If the agent or another window wrote the file after you opened it, the editor shows *Changed elsewhere*.
  The editor then offers **Reload** or **Save anyway**.
  If you leave before you choose, Contour keeps your text in `<name> (unsaved copy)`.
- **Tabs** for files, with a "+" launcher, a Cmd/Ctrl+P quick switcher, and Cmd/Ctrl+1…9.
- **Find in project** (Cmd/Ctrl+Shift+F) searches the text of every file.
  It ignores case and accents, and it has whole-word and regex options.
  A result opens the file at its line or shows the element in the preview.
- **Terminal tab** (`>_`): your shell (or `OD_TERMINAL_SHELL`) in the project folder.
  A bundled xterm.js renders it. Full-screen programs such as `vim` and `htop` work.
  If you switch tabs or reload, the shell continues to run and Contour replays the scrollback.
  If you close the tab, Contour stops the full process tree.

```bash
od files write <project-id> index.html --content "<h1>Hi</h1>"
od files list <project-id>
```

## Export

To export, use Export (top right of the preview) or `od export <project-id> [file] --format <format>`.
By default, files go to the current folder. `--out -` writes to stdout.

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

An image or a PDF of a page includes what the page adds within 2 seconds after it loads, or when you scroll it.
The export stops waiting after 10 seconds, or when the page grew by five windows. If the page was still adding content then, the message says that content may be missing.

If the page uses a file that the project does not have, Contour exports the page without it.
A note names the file, in the app and in the output of `od export`. An MP4 export has no such note.

The UI also exports Markdown and saves a project as a template.

If you download the same MP4 again and nothing in the film changed, Contour gives you the earlier render immediately.
These films stay in `<data folder>/mp4-cache`. This cache holds at most 1 GB and removes the least recently used film first.

In the table, "Chrome" means Chrome, Edge, or Chromium at its standard path, or `OD_CHROME_PATH`.
If there is no such browser, those formats fail with `this export needs Chrome, Edge or Chromium`.
Contour never downloads a browser ([decisions.md](decisions.md) §2).

## Design systems, templates, plugins and skills

- **Design systems**: 152 bundled packages, plus your own. You can do these things:
  - Create one from a brand description, a URL, a GitHub repo, a file, or a pasted `DESIGN.md`.
  - Watch the phased generation.
  - Review it (Looks good / Needs work).
  - Browse the kit (Showcase, Tokens, `DESIGN.md`).
  - Upload fonts and logos.
  - Set a default for new chats.
  - Download it, or edit it with the agent.
- **Design tokens**: Tokens ▸ Export ▾ copies or downloads the tokens of a design system
  (`GET /api/design-systems/:id/tokens?format=…`). It has these formats:
  - W3C Design Tokens (`tokens.json`, which Style Dictionary reads).
  - A Tailwind v4 `@theme` file.
  - A Tailwind v3 preset.
  - Figma variables JSON.

  A pasted `tokens.json` or Figma variables JSON makes a new design system.
  The hand-off prompt of a project carries the `tokens.json` of its design system.
- **Templates**: 173 design templates with live previews and filters.
  112 come from OpenDesign `e03d5c2`, and 61 were made for Contour.
  There are also image and video prompt templates (Copy prompt) and your saved templates.
- **Plugins**: list and detail pages, Use and Remix, and input forms.
  You can add a plugin from a prompt, a link, or a folder.
- **Skills**: 169 bundled skills. You can create, edit, or override them under the data folder.

```bash
od plugin list
od plugin apply <plugin-id> -i name=value     # prints the brief a run gets; exit 66 when a capability is missing
```

## Agents

Contour runs a coding agent that is installed on the machine. It calls a model directly only in BYOK mode.

| Agent | Command on `PATH` |
|---|---|
| Claude Code | `claude` |
| Codex CLI | `codex` |
| Cursor Agent | `cursor-agent` |
| GitHub Copilot CLI | `copilot` |
| OpenCode | `opencode-cli`, then `opencode` |
| Qwen Code | `qwen` |

Contour also runs these ACP agents: Kimi CLI (`kimi`), Kiro CLI (`kiro-cli`), Devin for Terminal (`devin`), and Gemini CLI
(`gemini`, [install](https://github.com/google-gemini/gemini-cli)).
[parity.md](parity.md) row 174 lists more CLIs (Aider, Amp, Qoder, Pi, Antigravity).

Eleven CLIs that OpenDesign listed are not in Contour, because each was tested only against recordings.
They are DeepSeek Harness, DeepSeek TUI, Reasonix, Trae, Grok Build, Codebuddy, MiMo, AtomCode, Vibe, Kilo, and Hermes.
A config, chat, or routine that names one of them still opens.
Settings, the composer, and the routine form say that the agent is no longer supported.
Contour refuses a run with that agent, by name, until another agent is picked.

**Detection** runs each time the agent picker opens or a client calls `GET /api/agents`.
For each agent, the daemon does these steps (5 seconds per command):

1. It finds the binary on its `PATH`.
2. It runs `--version`.
3. It reads `--help` for supported flags.

Nothing is cached. After you install an agent, press **Check again** in onboarding (`POST /api/agents/rescan`).
In the desktop app, this also asks the login shell for its `PATH` again.
Thus the app finds an agent that you install under a new nvm Node while the app runs, without a restart.

If no agent works (none is installed, or the picked one failed its test), onboarding shows these items:

- Claude Code and Codex first. Each shows its install command (Copy), its official setup page, and the account it needs.
  Each also shows how to sign in after you install it. On Windows, onboarding shows the setup page instead of the command.
- **Check again**, on Windows too. It tests the picked agent again. If it still finds nothing, it says so.
- Agents that are not installed, collapsed under **Other agents**.
- The API key path, with its limit (one HTML file, no tools).
- A warning if Contour finds no Chrome, Edge, or Chromium (`GET /api/browser`). PDF, PPTX, and image export need one.
  Nothing else is blocked.

In the desktop app, web links open in the system browser.

```bash
curl -s http://127.0.0.1:7456/api/agents
```

The agent runs with the project folder as its working directory.
The daemon removes inherited `OD_*` variables (including `OD_API_TOKEN`).
Then it sets the variables of the run: `OD_PROJECT_DIR`, `OD_DAEMON_URL`, `OD_TOOL_TOKEN`, `OD_BIN`, and others.

### Permissions

The default is **Automatic**, as in OpenDesign. Claude runs with `--permission-mode bypassPermissions`.
Other agents get their self-approve flag.
**Ask first** (Settings ▸ Permissions) gives Claude `acceptEdits` only and removes the flag for the other agents.
If an agent waits for an approval and nobody gives it, the agent stops until its timeout.

```bash
curl -s -X PUT http://127.0.0.1:7456/api/app-config \
  -H 'content-type: application/json' -d '{"agentPermissionMode":"ask"}'
```

### BYOK (API key)

If you have no agent CLI, pick **API key (BYOK)**. The daemon then calls one of these APIs, from 28 presets:

- The Anthropic Messages API.
- An OpenAI-compatible `chat/completions` endpoint.
- Azure OpenAI.

The model has no tools and returns one HTML file. To change a CSS, SVG or Markdown file, name it in the message or attach it.
To let the model read another text file (`.txt`, `.csv`, `.js`, `.json`), attach it or name it. The model cannot change this file.
Contour does not send images, PDF files, or Office files. The chat names each file that the model did not get, with the reason.
In Ask and Plan mode, Contour saves no file from the answer.

```bash
curl -s -X PUT http://127.0.0.1:7456/api/app-config \
  -H 'content-type: application/json' \
  -d '{"byok":{"protocol":"anthropic","apiKey":"sk-ant-...","model":"claude-opus-5-5"}}'
```

- `protocol`: `anthropic`, `openai` (or `openai-compatible`), or `azure`.
- Optional: `baseUrl` for self-hosted endpoints, and `maxTokens`.
- Contour stores the key in `<data folder>/app-config.json` (mode `0600`).
  The API never returns the key. Contour sends it only to the configured endpoint.

## Settings

Settings (Cmd/Ctrl+,) has these items:

- Agent and model (reasoning effort, service tier).
- Connection test.
- Proxy and custom paths.
- BYOK.
- Permissions.
- Language (20).
- Theme.
- Notifications (sound, desktop).
- Project locations.
- Global rules.
- Global memory (hooks, import, `MEMORY.md`).
- About (version, diagnostics export, reset onboarding).

You set up MCP servers on **Integrations** and media providers on **Media ▸ Providers**, where Contour uses them.

## Media

Image, video, and audio projects use your own keys for OpenAI Images, fal.ai, ElevenLabs, and MiniMax speech.
Set the keys in Media ▸ Providers, or in `OD_OPENAI_API_KEY`, `OD_FAL_KEY`, and `OD_ELEVENLABS_API_KEY`.

The other providers of OpenDesign and Tavily research are not in Contour.
These providers are Volcengine, xAI, Gemini, ImageRouter, OpenRouter, a custom image endpoint, Leonardo, FishAudio, SenseAudio, and AIHubMix.
If an older `media-config.json` has their keys, Contour skips them when it reads the file and keeps them in the file.

The chat shows a progress row for each task, and an audio player.
The **Library** collects every generated or uploaded asset. *Chat to design* starts a project from an asset.

```bash
od media generate --help
```

**A video as the model for a Motion film.** To make a film like a video, do these steps:

1. Pick **Motion** on Home.
2. Attach a video, or paste a link to a video (YouTube, Vimeo, any `http(s)://` page with a video).
3. Ask for a film like it.

The agent runs `od media reference`. This command breaks the video into its scenes, timing, and frames.
The agent then builds the film from that.

- A link needs the network.
  Contour downloads the video with [yt-dlp](https://github.com/yt-dlp/yt-dlp) (MP4 or WebM, at most 720p) into the `reference/` folder of the project.
- If yt-dlp is not installed, Contour downloads its official build once from the yt-dlp GitHub release.
  Contour runs it only when its SHA-256 matches the checksum list of the release.
- Contour refuses links to this machine or its local network. The video can be at most 200 MB and 180 s.
- Contour downloads nothing until you paste a link. If you have no network, attach the file instead.

## Automations

**Automations** runs a prompt in a project on a local cron schedule, or when you click **Run now**.
Each run is a normal agent run in a new conversation named after the routine. You can review it in the Studio.

- Schedules: 5-field cron (`minute hour day month weekday`, with `*`, lists, ranges, and steps).
  You can also use `@hourly`, `@daily`, `@weekly`, or `@monthly`.
- A routine never overlaps itself. If a run is due while the previous run continues, Contour records it as `skipped`.
- If the daemon is off when a run is due, Contour does not do that run later.
- API: `GET/POST /api/routines`, `POST /api/routines/:rid/run`, `GET /api/routines/:rid/runs`.

## MCP

**Contour as an MCP server** for your coding agent (Claude Code, Codex, Cursor).
The agent reads and edits projects, and runs lint and export, through the running daemon.

```bash
od mcp install claude --print      # show the command or config it would write
od mcp install claude              # register the "contour" server in Claude Code (drops an old "open-design" entry)
od mcp install cursor              # write ~/.cursor/mcp.json, keeping other servers
od mcp install claude --uninstall
```

`od mcp` with no arguments is that stdio server.

**Contour as an MCP client**: declare your stdio or HTTP servers in Settings ▸ MCP servers.
A server can have env, headers, and OAuth 2.1 when the server asks for it.
The daemon tests the connection and lists the tools.
Then it writes the enabled servers into the config of each agent that it starts.
Only Claude, ACP agents, and OpenCode receive them, as in OpenDesign. ACP takes only stdio servers.
Contour keeps the secrets in `0600` files under the data folder. The API returns them masked.

## Desktop app

- The daemon runs inside the app, on a new loopback port at each launch. There is no sidecar process.
- The app shares the data folder with `od`. If an `od` daemon already uses the data folder, stop `od` first.
  If you do not, the app tells you and quits.
- The app has these menus:
  - **File** ▸ New Design (Cmd+N, Home with the brief focused) and New Conversation (Shift+Cmd+N, in a Studio).
    It also has Open Folder… (Cmd+O) and Import ZIP….
  - **View** ▸ Back (Cmd+[) and Forward (Cmd+]). On Windows and Linux, use Alt+← and Alt+→.
    The back and forward buttons of a Mac mouse also work. All of them ask first if a comment is not sent.
  - **Help** ▸ Documentation, Check for Updates… (see below), Report Issue, Show Data Folder,
    Keyboard Shortcuts (Cmd+/), and Command Palette (Cmd+K).
    Report Issue copies a diagnostics summary with the last lines of the app log, and opens the log folder.
- **Check for Updates** (Help menu, or Settings ▸ About ▸ Check for updates) asks GitHub Releases for the newest release.
  Pre-releases are included. It shows one of these results:
  - The version, with View release (the release page, with notes and downloads).
  - "You're up to date".
  - A short error. If GitHub rate limits the network, the error has its own message.

  Only that click calls out. The app never checks for updates or updates on its own.
- **Update now** is in that dialog, in the app from a `.dmg`, the AppImage, or the `.msi`. It does these steps:
  1. It downloads the build of the release for this system (its `latest.json` on GitHub Releases).
  2. It shows the percent, with Cancel.
  3. It installs the build only when its minisign signature matches the updater key in `tauri.conf.json`.
  4. It offers Restart.

  If the download fails, the release has no `latest.json`, or the signature does not match, Contour installs nothing.
  It tells you which of these occurred, and View release stays. The `.deb` and dev builds get View release with a one-line hint.
- **Settings ▸ About ▸ Your usage** shows these values, from this machine only:
  - How far first-run setup got. Setup has 5 steps: app opened, agent found, agent or API key passed its test,
    first project, and first preview.
    Contour records each step once, the first time, in a data folder made by 0.2.0-beta.8 or later.
    An older data folder shows "not recorded". The project of an automation is not a first project.
    The value also shows the time from the first open to the first preview, or to the next step.
    The summary gives this next step as the place where setup stopped.
  - The median time from creating a project to its first preview.
  - The share of projects exported (Export menu, MP4, screenshot PNG, ZIP).
  - The share of projects with 3 or more chat turns.
  - The share of runs that failed, by cause. Runs that you stopped are listed separately.

  The two project shares count only projects started empty since 0.2.0-beta.7.
  They do not count projects that were imported, remixed, duplicated, or made from a saved template.
  They also do not count the media library or the per-run project of an automation.

  Copy summary puts these values on the clipboard, with the version, the OS, and the agent.
  Paste them into the "Share your usage" thread in [GitHub Discussions](https://github.com/quangphung218/contour-design/discussions).
  Report a bug in an issue, with steps to reproduce. Contour shows the text before you copy it.
- If you start the app from Finder or the Dock, it takes `PATH` from your login shell to find agents.
  It also adds `~/.local/bin`, Homebrew, npm, bun, and cargo.
- When you quit, the app stops every terminal shell and every running agent.
  If agents are running, the app asks first. This includes agents in any project, and runs started from `od` or MCP.
  The app asks when you quit (⌘Q, the menu, the Dock), close the window on Windows and Linux, or click Restart after an update.
  It uses the same dialog as for work that is not saved. The dialog shows how many agents run.
  Quit and stop agents (or Restart and stop agents) stops them. Cancel keeps them running.
  If there is also work that is not saved, the button says that the drafts are dropped.
- If you log out, restart, or shut down the Mac, Contour does not wait for running agents.
  The agents stop cleanly and Contour quits. The app still asks about work that is not saved.
  The turns of these agents then show "Stopped", with a line that says that Contour quit while they ran.
  Contour keeps the files that they wrote and lists them.
- The window follows the system theme. It opens on a splash screen while the daemon starts.
- A Studio dialog keeps the keyboard focus. Tab and Shift+Tab move inside the dialog.
  The page behind the dialog waits until the dialog closes. Then focus goes back to the button that opened the dialog.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Cmd/Ctrl+, | Settings |
| Cmd/Ctrl+K | Search projects and conversations |
| Cmd/Ctrl+P | Quick switcher |
| Cmd/Ctrl+Shift+F | Find in project |
| Cmd/Ctrl+B | Collapse the sidebar |
| Cmd/Ctrl+T, Cmd/Ctrl+W | New tab, close tab |
| Ctrl+Tab, Ctrl+Shift+Tab, Cmd/Ctrl+1…9 | Switch tabs |
| Cmd/Ctrl+Shift+K | Continue in CLI |
| Enter, Shift+Enter | Send, new line |
| Cmd/Ctrl+Enter | Submit a comment |
| →, ←, PageUp/Down, Home, End, R | Deck navigation |
| Esc | Close a modal, leave present or a mode |

Help ▸ Keyboard Shortcuts (Cmd/Ctrl+/) shows the full list.

## CLI reference

Most commands are thin clients of the HTTP API. These commands are the exceptions:

- `od` and `od daemon start`.
- `od media reference` without a project, and `od media compare`. They read local files with the installed ffmpeg.

The CLI has these general options:

- `--json` prints JSON.
- `--daemon-url` (or `OD_DAEMON_URL`) selects the daemon.
- `od <command> --help` lists the options of a command.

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

Contour leaves out some parts of OpenDesign on purpose.
They need an account, a cloud service, or an online service of OpenDesign's own ([decisions.md](decisions.md)).
[parity.md](parity.md) marks them N/A:

- Connectors (Composio).
- Orbit digests.
- Figma import.
- Marketplace and registry.
- The floating pet.
- The built-in browser tab.
- Web Clipper.
- xAI OAuth.
- Team spaces and sharing.
- Deploy to Vercel/Cloudflare.
- Cloud sign-in.
- Background auto-update. Check for Updates looks, and Update now installs, only when you click them.

Contour 0.2.0-beta.85 removed these parts. [parity.md](parity.md) gives the reason for each:

- GenUI surfaces, Crystallize, and Live artifacts.
- Eleven agent CLIs (see [Agents](#agents)).
- Ten media providers and Tavily research (see [Media](#media)).

Data that they left in the data folder stays there, and Contour does not read it.
