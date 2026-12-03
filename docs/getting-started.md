# Getting started

This guide takes you from nothing to a first exported design in about 10
minutes. Each step says what you should see. It is for people using
Contour; contributors want [development.md](development.md).

## Contents

1. [Install Contour](#1-install-contour)
2. [Connect an agent](#2-connect-an-agent)
3. [Make your first design](#3-make-your-first-design)
4. [Change it: comment or edit](#4-change-it-comment-or-edit)
5. [Export](#5-export)
- [Find your way around](#find-your-way-around)
- [Where your work lives](#where-your-work-lives)
- [Run the installed app's daemon without its window](#run-the-installed-apps-daemon-without-its-window)
- [Next](#next)

## 1. Install Contour

### Download a release

Releases are published on the repository's
[Releases page](https://github.com/quangphung218/contour-design/releases):

| Platform | File | Notes |
|---|---|---|
| macOS 13.3 or later (Apple silicon and Intel) | `Contour_<version>_universal.dmg` | Open the `.dmg` and drag Contour to Applications. Builds without an Apple Developer ID need one extra step the first time: see [Open a build without Developer ID on macOS](#open-a-build-without-developer-id-on-macos). |
| Ubuntu 22.04 LTS or 24.04 LTS (x64) | `Contour_<version>_amd64.deb` or `Contour_<version>_amd64.AppImage` | `sudo apt install ./Contour_<version>_amd64.deb`, or run the AppImage. See [Install on Ubuntu](#install-on-ubuntu). Other x64 distributions with WebKitGTK 4.1 are best effort. |
| Windows 10 or 11 (x64) | `Contour_<version>_x64_en-US.msi` | Double-click it; the installer is unsigned, so SmartScreen asks once. See [Install on Windows](#install-on-windows). |

#### Open a build without Developer ID on macOS

A build without a signing certificate is stopped by macOS the first time
("Apple could not verify Contour…"). Allow it once; later launches open
normally.

**macOS 15 (Sequoia) and later.** Control-click ▸ Open no longer gets past
this check.

1. Open Contour from Applications. When macOS refuses, click **Done**.
2. Open **System Settings ▸ Privacy & Security** and scroll to
   **Security**. Next to "Contour was blocked to protect your Mac", click
   **Open Anyway** and enter your password.
3. Open Contour again and click **Open Anyway** in the dialog.

**macOS 13.3 to 14 (Sonoma).** Control-click (or right-click) Contour in
Applications ▸ **Open**, then **Open** in the dialog.

**Any version, from Terminal:**

```bash
xattr -dr com.apple.quarantine /Applications/Contour.app
```

#### Check a download

Every release has a `SHA256SUMS` file. Put it next to your download, then:

```bash
shasum -a 256 -c SHA256SUMS --ignore-missing    # macOS: your file prints "OK"
sha256sum -c SHA256SUMS --ignore-missing        # Linux
```

On Windows, compare `Get-FileHash .\Contour_<version>_x64_en-US.msi`
(PowerShell) with the line in `SHA256SUMS`.

On macOS you can also check the app's signature. It is signed ad-hoc, and
the signature seals the whole app, so macOS remembers a permission such as
Documents access once you allow it:

```sh
codesign --verify --deep --strict --verbose=2 /Applications/Contour.app
# /Applications/Contour.app: valid on disk
# /Applications/Contour.app: satisfies its Designated Requirement
codesign -dv /Applications/Contour.app 2>&1 | grep -E 'Signature|Sealed'
# Signature=adhoc
# Sealed Resources version=2 …
```

Any other output means the app changed after it was built: download it
again.

#### Install on Ubuntu

Ubuntu 22.04 LTS and 24.04 LTS on x64 are supported; every release is
installed and opened on both before it is published. Pick one of the two
files.

**The `.deb` (recommended).** `apt` pulls in WebKitGTK and GTK:

```bash
cd ~/Downloads
sudo apt install ./Contour_<version>_amd64.deb
```

Contour is then in the app menu (Graphics and Development) and starts
from a terminal as `od-desktop`. To update, install the newer `.deb` the
same way (the `.deb` does not update itself; the AppImage does, see
[Updating](#updating)).

**The AppImage.** No install, but it needs FUSE 2, which Ubuntu does not
ship by default:

```bash
sudo apt install libfuse2        # Ubuntu 22.04
sudo apt install libfuse2t64     # Ubuntu 24.04
chmod +x Contour_<version>_amd64.AppImage
./Contour_<version>_amd64.AppImage
```

Without FUSE (some containers and VMs), let it unpack itself instead:
`APPIMAGE_EXTRACT_AND_RUN=1 ./Contour_<version>_amd64.AppImage`.

**Uninstall.** `sudo apt remove contour` removes the app and its menu
entry; for the AppImage, delete the file. Your projects and settings stay
in `~/.local/share/contour`; delete that folder too to remove them.

**Logs.** `~/.local/share/contour/logs/daemon.log` (Help ▸ Report Issue
opens the folder). Started from a terminal (`od-desktop`), the log also
prints there.

**Agents.** Opened from the app menu, Contour asks your login shell for
its `PATH` (`bash -il`, which reads `~/.profile` and `~/.bashrc`), so
agents installed with nvm, npm or the native installers (`~/.local/bin`)
are found. PDF, image and PPTX export use Google Chrome or Chromium.

#### Install on Windows

Windows 10 and 11 on x64 are supported; every release's installer is
installed, opened and uninstalled on clean Windows Server 2025 and 2022
(the server editions of Windows 11 and 10) before it is published.

1. Download `Contour_<version>_x64_en-US.msi` and double-click it.
2. The installer is not signed yet, so Microsoft Defender SmartScreen may
   say "Windows protected your PC". Click **More info**, check that the
   app is `Contour_<version>_x64_en-US.msi`, then **Run anyway**.
3. Allow the installer to make changes (it installs for all users, in
   `C:\Program Files\Contour`). Contour is then in the Start menu.

The app uses Microsoft Edge WebView2, which Windows 10 and 11 already have;
if it is missing the installer downloads it. To update, use Update now
([Updating](#updating)) or install the newer `.msi` the same way.

To install without questions (a script, Intune), from an administrator
PowerShell:

```powershell
msiexec /i Contour_<version>_x64_en-US.msi /qn /l*v contour-install.log
```

**Uninstall.** Settings ▸ Apps ▸ Installed apps ▸ Contour ▸ **Uninstall**,
or `msiexec /x Contour_<version>_x64_en-US.msi /qn`. This removes the app
and its Start menu entry. Your projects and settings stay in
`%APPDATA%\contour`; delete that folder too to remove them.

**Logs.** `%APPDATA%\contour\logs\daemon.log` (Help ▸ Report Issue opens
the folder). The installer writes a log only when asked to, with
`/l*v <file>` as above.

**Agents.** Contour looks for `claude.exe`, `claude.cmd` and the like on
your `Path`, including folders an installer added since you signed in to
Windows, and in the usual install folders: `%USERPROFILE%\.local\bin`
(the Claude Code installer) and `%APPDATA%\npm` (`npm install -g`).
Installed an agent while Contour is open? Press **Check again** on the
first screen. PDF, image and PPTX export use Microsoft Edge, which Windows
has, or Chrome.

### Build from source

You need Rust 1.89+, Node.js 20+ and `trunk`. `make setup` checks them and
prints the command for anything missing.

```bash
git clone https://github.com/quangphung218/contour-design.git
cd contour-design
make setup
make app-release      # optimised Contour.app, about 10 minutes the first time
make install          # copies it to /Applications (macOS)
```

On Ubuntu, `scripts/linux-deps.sh` installs the build packages first, and
the desktop packages come from Tauri:

```bash
scripts/linux-deps.sh
make ui-release
(cd apps/desktop && npx --yes @tauri-apps/cli@2.12.4 build --bundles deb,appimage)
```

Or skip the desktop app and run the daemon with the UI in your browser:

```bash
make run              # http://127.0.0.1:7456
```

### Updating

Help ▸ Check for Updates (or Settings ▸ About ▸ Check for updates) asks
GitHub Releases for the newest release, betas included, only when you
click it. In the app from a `.dmg`, the AppImage or the `.msi`, a newer
release offers **Update now**:

1. Contour downloads that release's build for your system and shows the
   percent (Cancel stops it).
2. It installs the build only if its signature matches Contour's updater
   key. A download that fails or does not match installs nothing and says
   why; View release still opens the release page.
3. **Restart** opens the new version. On Windows the installer takes over,
   closes Contour and opens it again.

Nothing downloads before you click Update now. The `.deb` and builds from
source cannot replace themselves: the dialog says so and offers View
release (install the new `.deb`, or `git pull` and rebuild). A release
built without the updater key has no `latest.json`; Update now then says
to download it from the release page.

## 2. Connect an agent

Contour does not call a model itself. It drives a coding agent installed on
your machine, and the agent writes the files into the project folder.

1. Install an agent and sign in to it once in a terminal. For Claude Code:
   `npm install -g @anthropic-ai/claude-code`, then run `claude`.
2. Open Contour. The first screen, **Choose your coding agent**, lists every
   agent it found, each marked **Installed** with its version.
3. Pick one and press **Continue**.

**You see:** Home, with the brief box ready.

Installed an agent while Contour was open? Press **Check again**. An agent
that is missing shows an **Install guide** with the command to copy.

Contour knows 15 agent CLIs. The common ones:

| Agent | Command on `PATH` |
|---|---|
| Claude Code | `claude` |
| Codex CLI | `codex` |
| Cursor Agent | `cursor-agent` |
| GitHub Copilot CLI | `copilot` |
| OpenCode | `opencode-cli`, then `opencode` |
| Qwen Code | `qwen` |

Four more agents speak ACP (Kimi, Kiro, Devin for Terminal, Gemini CLI).
The rest, such as Amp, Aider and Pi, are listed in
[features.md](features.md#agents).

**No agent?** Choose **API key** on the first screen (or **Use an API key
instead**) and paste a key for Anthropic, OpenAI, Azure OpenAI or one of the
other 28 provider presets. The model then answers with one HTML file and
uses no tools.

To change the agent or model later, open **Settings ▸ Models & providers**
and press **Test** to check the connection.

## 3. Make your first design

1. On **Home**, type a brief in the box under *Let's create a prototype*,
   for example *"Landing page for a tea shop, warm colours"*.
2. Optional: pick the output type (**Prototype**, **Slide deck**, **Motion**,
   or more under **More**), a design system and a template.
3. Press **Enter** or **Create**.

**You see:** the Studio. The agent's plan and reply stream in the chat on
the left. The preview in the middle shows *The agent is working*, then the
page as soon as the first HTML file is written. The file list is on the
right. When the turn ends, the chat says **Done** with the files it wrote.

**Have a video to copy?** Pick **Motion**, attach the video or paste its
link, and ask for a film like it. A link needs the network: Contour
downloads it with yt-dlp ([details](features.md#media)).

## 4. Change it: comment or edit

**Ask the agent with a comment.**

1. Press **Add comment** in the preview toolbar. The bar says *Click an
   element to comment*.
2. Click the element, type what to change and press **Add comment**.
3. Above the composer, *1 comment goes with your next message* appears.
   Press **Send** there, or write a message and send it.

**You see:** the agent's next turn, and the preview reloads with the change.

**Change it yourself.** Open **Edit** in the preview toolbar:

- **Edit text**: click a text and type.
- **Edit element**: a layer tree and Content, Style, Attributes and HTML
  panels.

**You see:** the change in the preview at once. It is written back to the
source file.

**Go back to an earlier version.** Press **History** (the clock button) in
the top bar, open a version and restore it. Every agent write, manual edit
and restore is kept.

## 5. Export

1. Press **Export** at the top right.
2. Pick a format, for example **HTML (single file)**.

**You see:** *Exported index.html*. In the desktop app, a Save dialog asks
where to put it first.

The menu also has ZIP, PDF, images (PNG, JPEG, WebP), PowerPoint (images or
editable shapes), MP4 and Markdown. PDF, images, PowerPoint and MP4 need
Chrome, Edge or Chromium installed; MP4 also needs `ffmpeg`. Details in
[features.md](features.md#export).

## Find your way around

- **Sidebar.** **Create**: Home, Projects, Templates. **Library**: Design
  systems, Skills, Plugins, Media. **Automate**: Automations, Integrations.
  **Settings** is at the bottom.
- **Run results.** A finished or failed run shows in its chat, on its
  project card (**Failed** stays until the next run) and, for an automation,
  on the routine's last run in **Automations**. A hidden window also gets a
  desktop notification.
- **Search or run a command.** Press Cmd/Ctrl+K to find a project, a
  conversation or a command. Accents and case do not matter.
- **Desktop menu.** File ▸ New Design (Cmd/Ctrl+N), New Conversation
  (Shift+Cmd/Ctrl+N), Open Folder… and Import ZIP…; View ▸ Back (Cmd+[) and
  Forward (Cmd+]), Alt+← and Alt+→ on Windows and Linux.
- **Delete.** A deleted project, file or folder goes to the system Trash
  (Recycle Bin on Windows), so you can put it back.
- **Side chat.** The round button at the bottom right of the preview asks
  the same agent on the side; the main chat keeps its place.
- **Settings.** Models & providers, permissions, appearance (light, dark,
  system), language (20), notifications, project locations, rules, memory
  and About. MCP servers are on **Integrations**; media providers on
  **Media**.

## Where your work lives

Projects, runs and settings are in one data folder:

| OS | Folder |
|---|---|
| macOS | `~/Library/Application Support/contour` |
| Linux | `$XDG_DATA_HOME/contour` (default `~/.local/share/contour`) |
| Windows | `%APPDATA%\contour` |

Set `OD_DATA_DIR` to use another folder. Help ▸ Show Data Folder opens it.
If you used Contour when it was still called *Nét*, the first start moves
the old `open-design-rs` folder to `contour`; nothing is copied or deleted.
On macOS and Linux it also leaves a link at the old path, so an older build
still finds the data; on Windows there is no link. Old builds kept it next to the new
folder on macOS and Linux, and in `%HOME%\.local\share\open-design-rs` on
Windows when `HOME` was set. Without `HOME` they used `.od` in the folder
they were started from; that one is not moved, so point `OD_DATA_DIR` at it.

## Run the installed app's daemon without its window

For QA and agents that test the real app next to the one you have open:
the app's binary takes `od`'s `daemon start` (and `daemon status`) with
the same flags and environment (`od`'s `--json` and `--daemon-url` may
come before `daemon`), and then runs only the daemon. No window opens, no
Dock icon appears, and the open app is not touched. Give it a data folder
of its own with `OD_DATA_DIR`; without it, it uses the app's folder, and
refuses to start while the app is open ("an od daemon is already running
at …"). It finds the agents as the app does, on your login shell's `PATH`
(on Windows, the `Path` in the registry) and in the usual install folders,
not only on the `PATH` of the terminal that started it.

```sh
# macOS
OD_DATA_DIR=/tmp/contour-qa /Applications/Contour.app/Contents/MacOS/od-desktop daemon start --port 0
# Linux: /usr/bin/od-desktop (.deb), or the AppImage file itself
OD_DATA_DIR=/tmp/contour-qa od-desktop daemon start --port 0
```

```powershell
# Windows (PowerShell), from the install folder
$env:OD_DATA_DIR = "$env:TEMP\contour-qa"; .\od-desktop.exe daemon start --port 0 --log-file
```

`--port 0` picks a free port; the URL is in `<data>/daemon.lock` once the
daemon listens (`od --daemon-url <url> …`, `GET <url>/api/health`). It
serves the app's bundled skills and templates. Ctrl-C or `kill` stops it
and the agents it runs. On Windows the app has no console: nothing is
printed (`--log-file` writes `<data>/logs/daemon.log`), and
`Stop-Process` ends it without stopping its agents first.

## Next

- Every feature, step by step: [features.md](features.md)
- Something not working: [troubleshooting.md](troubleshooting.md)
- How Contour compares with OpenDesign: [parity.md](parity.md)
