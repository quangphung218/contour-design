# Getting started

This guide helps you go from an empty machine to a first exported design in about 10
minutes. It is for people who use Contour. Each step tells you what you see.
If you are a contributor, read [development.md](development.md).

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

The releases are on the repository's
[Releases page](https://github.com/quangphung218/contour-design/releases):

| Platform | File | Notes |
|---|---|---|
| macOS 13.3 or later (Apple silicon and Intel) | `Contour_<version>_universal.dmg` | Open the `.dmg` and drag Contour to Applications. Builds without an Apple Developer ID need one extra step the first time: see [Open a build without Developer ID on macOS](#open-a-build-without-developer-id-on-macos). |
| Ubuntu 22.04 LTS or 24.04 LTS (x64) | `Contour_<version>_amd64.deb` or `Contour_<version>_amd64.AppImage` | `sudo apt install ./Contour_<version>_amd64.deb`, or run the AppImage. See [Install on Ubuntu](#install-on-ubuntu). Other x64 distributions with WebKitGTK 4.1 are best effort. |
| Windows 10 or 11 (x64) | `Contour_<version>_x64_en-US.msi` | Double-click it; the installer is unsigned, so SmartScreen asks once. See [Install on Windows](#install-on-windows). |

#### Open a build without Developer ID on macOS

The first time, macOS stops a build that has no signing certificate
("Apple could not verify Contour…"). Allow it one time. Later, Contour
opens normally.

**macOS 15 (Sequoia) and later.** On these versions, Control-click ▸ Open
does not get past this check. Do these steps:

1. Open Contour from Applications. When macOS refuses, click **Done**.
2. Open **System Settings ▸ Privacy & Security** and scroll to
   **Security**.
3. Next to "Contour was blocked to protect your Mac", click
   **Open Anyway**. Enter your password.
4. Open Contour again. In the dialog, click **Open Anyway**.

**macOS 13.3 to 14 (Sonoma).** Control-click (or right-click) Contour in
Applications ▸ **Open**. Then click **Open** in the dialog.

**Any version, from Terminal:**

```bash
xattr -dr com.apple.quarantine /Applications/Contour.app
```

#### Check a download

Each release has a `SHA256SUMS` file. Put it in the same folder as your download.
Then run the command for your system:

```bash
shasum -a 256 -c SHA256SUMS --ignore-missing    # macOS: your file prints "OK"
sha256sum -c SHA256SUMS --ignore-missing        # Linux
```

On Windows, run `Get-FileHash .\Contour_<version>_x64_en-US.msi`
(PowerShell). Compare the result with the line in `SHA256SUMS`.

On macOS, you can also check the signature of the app. The app is signed
ad-hoc, and the signature seals the whole app. Thus macOS keeps a
permission, such as Documents access, after you allow it one time:

```sh
codesign --verify --deep --strict --verbose=2 /Applications/Contour.app
# /Applications/Contour.app: valid on disk
# /Applications/Contour.app: satisfies its Designated Requirement
codesign -dv /Applications/Contour.app 2>&1 | grep -E 'Signature|Sealed'
# Signature=adhoc
# Sealed Resources version=2 …
```

If you see a different output, the app changed after the build. Download
it again.

#### Install on Ubuntu

Contour supports Ubuntu 22.04 LTS and 24.04 LTS on x64. Before each
release is published, it is installed and opened on both versions. Pick
one of the two files.

**The `.deb` (recommended).** `apt` installs WebKitGTK and GTK with it:

```bash
cd ~/Downloads
sudo apt install ./Contour_<version>_amd64.deb
```

Contour is then in the app menu (Graphics and Development). From a
terminal, start it with `od-desktop`. To update, install the newer `.deb`
in the same way. The `.deb` does not update itself; the AppImage does (see
[Updating](#updating)).

**The AppImage.** The AppImage needs no install, but it needs FUSE 2.
Ubuntu does not ship FUSE 2 by default:

```bash
sudo apt install libfuse2        # Ubuntu 22.04
sudo apt install libfuse2t64     # Ubuntu 24.04
chmod +x Contour_<version>_amd64.AppImage
./Contour_<version>_amd64.AppImage
```

If there is no FUSE (some containers and VMs), let the AppImage unpack itself:
`APPIMAGE_EXTRACT_AND_RUN=1 ./Contour_<version>_amd64.AppImage`.

**Uninstall.** `sudo apt remove contour` removes the app and its menu
entry. For the AppImage, delete the file. Your projects and settings stay
in `~/.local/share/contour`. To remove them, delete that folder too.

**Logs.** The log is `~/.local/share/contour/logs/daemon.log`.
Help ▸ Report Issue opens its folder. If you start Contour from a terminal
(`od-desktop`), the log also shows in that terminal.

**Agents.** When you open Contour from the app menu, it asks your login
shell for its `PATH` (`bash -il`, which reads `~/.profile` and `~/.bashrc`).
Thus Contour finds agents that you installed with nvm, npm, or the native
installers (`~/.local/bin`). PDF, image, and PPTX export use Google Chrome
or Chromium.

#### Install on Windows

Contour supports Windows 10 and 11 on x64. Before each release is
published, its installer is tested on clean Windows Server 2025 and 2022.
The test installs, opens, and uninstalls the app. These are the server
editions of Windows 11 and 10.

1. Download `Contour_<version>_x64_en-US.msi` and double-click it.
2. If Microsoft Defender SmartScreen says "Windows protected your PC",
   click **More info**. SmartScreen can show this because the installer is
   not signed yet.
3. Make sure that the app is `Contour_<version>_x64_en-US.msi`. Then
   click **Run anyway**.
4. Allow the installer to make changes. It installs for all users, in
   `C:\Program Files\Contour`. Contour is then in the Start menu.

The app uses Microsoft Edge WebView2. Windows 10 and 11 already have it.
If it is missing, the installer downloads it. To update, use Update now
([Updating](#updating)), or install the newer `.msi` in the same way.

To install with no questions (for a script or Intune), run this command
from an administrator PowerShell:

```powershell
msiexec /i Contour_<version>_x64_en-US.msi /qn /l*v contour-install.log
```

**Uninstall.** Go to Settings ▸ Apps ▸ Installed apps ▸ Contour ▸
**Uninstall**. Or run `msiexec /x Contour_<version>_x64_en-US.msi /qn`.
This removes the app and its Start menu entry. Your projects and settings
stay in `%APPDATA%\contour`. To remove them, delete that folder too.

**Logs.** The log is `%APPDATA%\contour\logs\daemon.log`.
Help ▸ Report Issue opens its folder. The installer writes a log only when
you ask for it with `/l*v <file>`, as in the command above.

**Agents.** Contour looks for `claude.exe`, `claude.cmd`, and similar files
on your `Path`. This includes folders that an installer added after you
signed in to Windows. Contour also looks in the usual install folders:

- `%USERPROFILE%\.local\bin` (the Claude Code installer)
- `%APPDATA%\npm` (`npm install -g`)

If you installed an agent while Contour is open, press **Check again** on
the first screen. PDF, image, and PPTX export use Microsoft Edge, which
Windows has, or Chrome.

### Build from source

#### Before you begin

You need Rust 1.92+, Node.js 20+, and `trunk`. `make setup` checks them.
It prints the command for each tool that is missing.

Run these commands:

```bash
git clone https://github.com/quangphung218/contour-design.git
cd contour-design
make setup
make app-release      # optimised Contour.app, about 10 minutes the first time
make install          # copies it to /Applications (macOS)
```

On Ubuntu, first run `scripts/linux-deps.sh` to install the build packages.
The desktop packages come from Tauri:

```bash
scripts/linux-deps.sh
make ui-release
(cd apps/desktop && npx --yes @tauri-apps/cli@2.12.4 build --bundles deb,appimage)
```

You can also run the daemon without the desktop app, and use the UI in your browser:

```bash
make run              # http://127.0.0.1:7456
```

### Updating

To look for a newer release, click Help ▸ Check for Updates (or
Settings ▸ About ▸ Check for updates). Contour then asks GitHub Releases
for the newest release, betas included. It asks only when you click.

In the app from a `.dmg`, the AppImage, or the `.msi`, a newer release
shows **Update now**. When you click it, this occurs:

1. Contour downloads the build of that release for your system and shows the
   percent. Cancel stops the download.
2. Contour installs the build only if its signature matches the updater
   key of Contour. If the download fails or does not match, Contour
   installs nothing and tells you why. View release still opens the
   release page.
3. **Restart** opens the new version. On Windows, the installer closes
   Contour and opens it again.

Nothing downloads before you click Update now. The `.deb` and builds from
source cannot replace themselves. For them, the dialog says so and shows
View release. Install the new `.deb`, or run `git pull` and build again.
A release built without the updater key has no `latest.json`. In that
case, Update now tells you to download it from the release page.

## 2. Connect an agent

Contour does not call a model itself. It controls a coding agent that is
installed on your machine. The agent writes the files into the project
folder.

1. Install an agent. For Claude Code, run
   `npm install -g @anthropic-ai/claude-code`.
2. In a terminal, run the agent one time and sign in. For Claude Code, run
   `claude`.
3. Open Contour. The first screen, **Choose your coding agent**, lists each
   agent that Contour found. Each one shows **Installed** and its version.
4. Pick one and press **Continue**.

**You see:** Home, with the brief box ready.

If you installed an agent while Contour was open, press **Check again**.
An agent that is missing shows an **Install guide** with the command to copy.

Contour knows 15 agent CLIs. This table shows the common ones:

| Agent | Command on `PATH` |
|---|---|
| Claude Code | `claude` |
| Codex CLI | `codex` |
| Cursor Agent | `cursor-agent` |
| GitHub Copilot CLI | `copilot` |
| OpenCode | `opencode-cli`, then `opencode` |
| Qwen Code | `qwen` |

Four more agents speak ACP (Kimi, Kiro, Devin for Terminal, Gemini CLI).
[features.md](features.md#agents) lists the other agents, such as Amp,
Aider, and Pi.

**No agent?** Choose **API key** on the first screen (or **Use an API key
instead**). Then paste a key for Anthropic, OpenAI, Azure OpenAI, or one
of the other 28 provider presets. In this mode, the model answers with one
HTML file and uses no tools.

To change the agent or model later, open **Settings ▸ Models & providers**.
To check the connection, press **Test**.

## 3. Make your first design

1. On **Home**, type a brief in the box under *Let's create a prototype*.
   For example, type *"Landing page for a tea shop, warm colours"*.
2. Optional: pick the output type (**Prototype**, **Slide deck**,
   **Mobile app**, **Motion**, or more under **⋯**), a design system, and a template.
3. Press **Enter** or **Create**.

**You see:** the Studio, with these parts:

- The chat on the left shows the plan and the reply of the agent while it works.
- The preview in the middle shows *The agent is working*. When the agent
  writes the first HTML file, the preview shows the page.
- The file list is on the right.
- When the turn ends, the chat shows **Done** and the files that the agent wrote.

**Have a video to copy?** Pick **Motion**, then attach the video or paste
its link. Ask for a film like it. A link needs the network, because
Contour downloads it with yt-dlp ([details](features.md#media)).

## 4. Change it: comment or edit

**Ask the agent with a comment.**

1. Press **Add comment** in the bar above the preview. The bar shows
   *Click an element to comment*.
2. Click the element.
3. Type what to change and press **Add comment**. Above the composer,
   *1 comment goes with your next message* shows.
4. Press **Send** there, or write a message and send it.

**You see:** the next turn of the agent. The preview loads again with the change.

**Change it yourself.** Press **Edit** in the bar above the preview.

- Click an element to pick it. A strip under the page shows the controls that
  fit the element, such as colour, font, and size.
- Point at a colour or a font to see it on the page before you choose it.
- For equal cards that stand next to each other, choose **This card** or all
  of them.
- Double-click a text to type in it. Press Enter or Esc to save it.
- Change more than one element, then press **Save** once.
- For the attributes and the HTML, press **All properties**.

**You see:** the change in the preview immediately. Contour writes it back
to the source file.

**Go back to an earlier version.** Press **History** (the clock button) in
the top bar. Open a version and restore it. Contour keeps each agent write,
manual edit, and restore.

## 5. Export

1. Press **Export** at the top right.
2. Pick a format, for example **HTML (single file)**.

**You see:** *Exported index.html*. In the desktop app, a Save dialog first
asks where to put the file.

The menu also has these formats: ZIP, PDF, images (PNG, JPEG, WebP),
PowerPoint (images or editable shapes), MP4, and Markdown. PDF, images,
PowerPoint, and MP4 need Chrome, Edge, or Chromium. MP4 also needs
`ffmpeg`. For more information, see [features.md](features.md#export).

## Find your way around

These are the main parts of the app:

- **Sidebar.** **Create**: Home, Projects, Templates. **Library**: Design
  systems, Skills, Plugins, Media. **Automate**: Automations, Integrations.
  **Settings** is at the bottom.
- **Run results.** A run that finishes or fails shows its result in its
  chat. It also shows on its project card (**Failed** stays until the next run).
  For an automation, it shows on the last run of the routine in **Automations**.
  If the window is hidden, you also get a desktop notification.
- **Search or run a command.** Press Cmd/Ctrl+K to find a project, a
  conversation, or a command. Accents and case do not matter.
- **Desktop menu.** File ▸ New Design (Cmd/Ctrl+N), New Conversation
  (Shift+Cmd/Ctrl+N), Open Folder…, and Import ZIP…. View ▸ Back (Cmd+[) and
  Forward (Cmd+]), or Alt+← and Alt+→ on Windows and Linux.
- **Delete.** A deleted project, file, or folder goes to the system Trash
  (Recycle Bin on Windows). Thus you can restore it.
- **Side chat.** Open it from the chat's ⋯ menu, or from the round button at
  the bottom right of the preview when the chat is hidden. It sends a question
  to the same agent in a separate chat. The main chat stays as it is.
- **Settings.** Models & providers, permissions, appearance (light, dark,
  system), language (20), notifications, project locations, rules, memory,
  and About. MCP servers are on **Integrations**. Media providers are on
  **Media**.

## Where your work lives

Contour keeps projects, runs, and settings in one data folder:

| OS | Folder |
|---|---|
| macOS | `~/Library/Application Support/contour` |
| Linux | `$XDG_DATA_HOME/contour` (default `~/.local/share/contour`) |
| Windows | `%APPDATA%\contour` |

To use a different folder, set `OD_DATA_DIR`. Help ▸ Show Data Folder opens
the folder.

If you used Contour when its name was *Nét*, the first start moves the old
`open-design-rs` folder to `contour`. It does not copy or delete anything.
On macOS and Linux, it also leaves a link at the old path. Thus an older
build still finds the data. On Windows, there is no link.

Old builds kept the data folder in these locations:

- macOS and Linux: next to the new folder.
- Windows, when `HOME` was set: `%HOME%\.local\share\open-design-rs`.
- Windows, without `HOME`: `.od` in the folder that the build started from.
  Contour does not move this folder. To use it, point `OD_DATA_DIR` at it.

## Run the installed app's daemon without its window

This section is for QA and for agents that test the real app while you
have the app open. The binary of the app takes `od`'s `daemon start` and
`daemon status`. It then runs only the daemon:

- It takes the same flags and environment as `od`. `od`'s `--json` and
  `--daemon-url` can come before `daemon`.
- No window opens, no Dock icon shows, and it does not touch the open app.
- It finds the agents as the app does. It looks on the `PATH` of your login
  shell (on Windows, the `Path` in the registry) and in the usual install
  folders. It does not use only the `PATH` of the terminal that started it.

Give it its own data folder with `OD_DATA_DIR`. If you do not, it uses the
folder of the app. Then it refuses to start while the app is open ("an od
daemon is already running at …").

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

`--port 0` picks a free port. When the daemon listens, its URL is in
`<data>/daemon.lock` (`od --daemon-url <url> …`, `GET <url>/api/health`).
The daemon serves the bundled skills and templates of the app. Ctrl-C or
`kill` stops it and the agents that it runs.

On Windows, the app has no console, so it prints nothing.
`--log-file` writes `<data>/logs/daemon.log`. `Stop-Process` stops the
daemon, but it does not stop its agents first.

## Next

- Every feature, step by step: [features.md](features.md)
- Something not working: [troubleshooting.md](troubleshooting.md)
- How Contour compares with OpenDesign: [parity.md](parity.md)
