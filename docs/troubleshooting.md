# Troubleshooting

Problems people hit, with the cause and the fix. If yours is not here,
collect diagnostics (Help ▸ Report Issue, or the daemon log in
`<data folder>/logs/daemon.log`, with `RUST_LOG=debug` for more) and open an
issue.

## First steps

1. Run `od doctor` in a terminal (or Settings ▸ About ▸ Check setup). It
   checks, one line each: the daemon runs and has the same version as `od`,
   the data folder takes a file, your agent CLI is on the login `PATH` and
   answers `--version` within 10 s, Chrome opens a blank page within 60 s,
   ffmpeg answers (MP4 only), which project folders macOS asks about, and
   at least 1 GB is free. A `✗` line says how to fix it; `!` is a warning
   and does not fail. The exit code is 1 when any line is `✗`.
   `od doctor --json` gives the same report to attach to an issue.
2. An error in the app ends with `(Ref: 1a2b3c4d)`: a failed export with
   the request's id, a failed run with the first characters of its run id.
   Put it in the issue. Every log line of that request or run carries the
   id, so `grep 1a2b3c4d <data folder>/logs/daemon.log` shows the whole
   chain (request, run, render, error). Help ▸ Report Issue and Export
   diagnostics put the lines of the last request or run that failed first;
   `curl -X POST 'http://127.0.0.1:<port>/api/diagnostics/summary?id=<ref>'`
   picks another one (a POST: it checks the agent CLIs, which a page
   elsewhere must not set off).

The log holds ids, paths, versions and error messages; never file contents,
prompts or keys.

## Running

### "an od daemon is already running at … on …" / "Contour can't open yet"

Each data folder has one daemon (`daemon.lock`). The CLI's message names
the URL of the daemon that owns the folder: an `od` daemon, or the desktop
app. Use that one, or stop it:

```bash
od daemon status                 # answers if a daemon listens on :7456
pkill -x od                      # stops od daemons; quit the desktop app from its menu
```

To run a second, independent daemon, give it its own data folder and port:
`OD_DATA_DIR=/tmp/contour-2 od daemon start --port 7460`.

The desktop app keeps one copy per user: opening it again (the Dock, Finder,
a copy on a disk image) shows the running window. A copy that is still
quitting (its agents stopping) or restarting after Update now holds the
folder for a few seconds; a new launch waits up to 12 s for it. The app
recognises its own copy by `daemon-app.url`, the URL it last recorded
beside `daemon.lock` (`daemon.lock.app` up to 0.2.0-beta.40: still read,
and removed once the app records its URL). When something else holds the
folder, mostly `od daemon start`, the app says "Contour can't open yet"
("Chưa mở được Contour"): stop that daemon and open the app again.
"Contour is already open" means another copy of the app kept the folder
past those 12 s. The log (`<data folder>/logs/daemon.log`, line "the data
folder is held") has the URL and the folder. A copy started with its own
`OD_DATA_DIR` runs beside the app, as before.

### Port 7456 is in use

Another program holds the port. Start on another one with
`od daemon start --port 7460` (or `OD_PORT=7460`) and point clients at it
with `--daemon-url http://127.0.0.1:7460`. `make dev` expects 7456 because
`trunk serve` proxies there.

### The UI is blank or shows "UI bundle not found"

The Linux `.deb` and AppImage of 0.2.0-beta.2 and earlier open on this
page: update to a newer release. From source, the daemon serves
`crates/od-ui/dist` (or `OD_UI_DIST`). Build it:

```bash
make ui-dist
```

After pulling UI changes, rebuild it: `rm -rf crates/od-ui/dist && make ui-dist`.

### My projects are gone after the rename

They are not. The first start of Contour moves
`~/Library/Application Support/open-design-rs` (Linux:
`~/.local/share/open-design-rs`; Windows: `%HOME%\.local\share\open-design-rs`)
to `.../contour`, and on macOS and Linux leaves a symlink at the old name
(Windows gets no link: an old build started again there sees an empty
folder, so run only Contour after the move). If the old folder was
itself a symlink (data on another drive), the link is moved and `contour`
points at the same place. Check:

```bash
ls -la ~/Library/Application\ Support/ | grep -E "contour|open-design-rs"
```

If both folders exist as real folders (the new one was created before the
move could happen), Contour uses `contour` and leaves `open-design-rs`
untouched. Quit Contour and every `od` daemon, then move the projects
yourself or start once with `OD_DATA_DIR` pointing at the old folder. On
Windows, builds started without `HOME` kept their data in `.od` inside the
folder they were started from; Contour does not move that one.

### Settings says app-config.json cannot be read

`<data folder>/app-config.json` is a link, a FIFO, larger than 4 MB or not a
JSON object. Settings then show their defaults, onboarding does not open,
and Contour saves nothing over the file, so what it held stays. Fix the
file, or move it away and set Settings again.

`media-config.json` (media provider keys) follows the same rule, with its own
notice above every page. An MCP token file that cannot be read is not
written over either: signing in or saving answers an error.

### "The Trash is not available here; nothing was deleted"

Deleting a project, file or folder moves it to the system Trash (Recycle
Bin on Windows). Some places have none: a network volume, another disk, a
Linux desktop without a trash folder. Contour then deletes nothing and asks
**Delete permanently?** Answer it only if you do not need the files back.
`od` and MCP deletes show the error and offer no permanent delete.

A project opened from a folder (Open Folder, or the folder button) leaves
that folder where it is: delete removes it from the list only.

### "Changed elsewhere since you opened it"

The Markdown or sketch editor saw a newer copy of the file on disk: the
agent or another window wrote it after you opened it. **Reload** shows the
new copy and drops what you typed; **Save anyway** writes your text over it.
When you leave before choosing, Contour keeps your text in a copy next to
the file, such as `notes (unsaved copy).md`, and says so.

### "… is no longer supported. Pick another agent."

Your settings, a chat or a routine names an agent CLI that Contour removed
in 0.2.0-beta.85 (DeepSeek Harness, DeepSeek TUI, Reasonix, Trae, Grok
Build, Codebuddy, MiMo, AtomCode, Vibe, Kilo, Hermes). Pick another agent in
Settings ▸ Models & providers, the composer or the routine form. Nothing in
the config is rewritten until you do.

## Ubuntu and other Linux

### The window is blank or white (Wayland, NVIDIA)

WebKitGTK's DMA-BUF renderer fails on some GPU drivers, mostly NVIDIA
under Wayland. Start Contour with it turned off:

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 od-desktop
```

If that works, make it stick for the app menu: copy the menu entry and
edit its `Exec` line.

```bash
cp /usr/share/applications/Contour.desktop ~/.local/share/applications/
sed -i 's|^Exec=|Exec=env WEBKIT_DISABLE_DMABUF_RENDERER=1 |' ~/.local/share/applications/Contour.desktop
```

Still blank: try `WEBKIT_DISABLE_COMPOSITING_MODE=1` as well, or log in with
"Ubuntu on Xorg" from the login screen's gear menu.

### The AppImage does not start: "dlopen(): error loading libfuse.so.2"

AppImages need FUSE 2: `sudo apt install libfuse2` on Ubuntu 22.04,
`sudo apt install libfuse2t64` on 24.04. Or run it without FUSE:
`APPIMAGE_EXTRACT_AND_RUN=1 ./Contour_<version>_amd64.AppImage`. The
`.deb` has neither problem.

### The AppImage quits at start: "Couldn't open libGLESv2.so.2"

The AppImage brings WebKitGTK but uses the system's OpenGL libraries, and
a minimal install may lack OpenGL ES: `sudo apt install libgles2`. The
`.deb` pulls in everything it needs.

### `apt install` says "unable to locate package" or "is not a .deb"

Give `apt` a path, with `./` in front: `sudo apt install ./Contour_<version>_amd64.deb`.
Without it, `apt` searches its repositories for a package of that name.

## Windows

### "Windows protected your PC" when opening the installer

The `.msi` is not signed yet, so Microsoft Defender SmartScreen does not
know it. Click **More info**, check that the file is
`Contour_<version>_x64_en-US.msi` from the Releases page (compare it with
`SHA256SUMS`: `Get-FileHash .\Contour_<version>_x64_en-US.msi`), then
**Run anyway**. If the file's Properties show "This file came from another
computer", tick **Unblock** first.

### The installer fails or rolls back

Run it again with a log, from an administrator PowerShell:
`msiexec /i Contour_<version>_x64_en-US.msi /l*v contour-install.log`. Search
the log for `Return value 3`; the lines above it name the failing step.
Installing needs administrator rights (Contour installs for all users).

### The window is blank or white

Contour draws its window with Microsoft Edge WebView2. Windows 10 and 11
have it; the installer downloads it otherwise, which needs a connection.
Check Settings ▸ Apps ▸ Installed apps for **Microsoft Edge WebView2
Runtime**; if it is missing, install the Evergreen runtime from Microsoft
and open Contour again. The app log is in
`%APPDATA%\contour\logs\daemon.log`.

## Agents

### No agent is detected

Detection looks for the binary on the daemon's `PATH`. In a terminal,
`which claude` (or `codex`, …) must print a path.

- Desktop app started from Finder or the Ubuntu app menu: Contour reads
  `PATH` from your login shell (`$SHELL -il`). Put the agent's folder on
  `PATH` in `~/.zprofile` or `~/.zshrc` (macOS), `~/.profile` or
  `~/.bashrc` (Ubuntu), quit the app and open it again.
- Windows: Contour looks for `claude.exe`, `claude.cmd` and the like (not
  the extensionless `claude` npm also writes) on `Path`, including the
  user and system `Path` in the registry, so an agent installed after you
  signed in is found. It also looks in `%USERPROFILE%\.local\bin` and
  `%APPDATA%\npm`. In PowerShell, `Get-Command claude` must print a path.
- Installed it while Contour was open: press **Refresh** on the agent
  picker. Nothing is cached.
- Check what the daemon sees: `curl -s http://127.0.0.1:7456/api/agents`.

### A run hangs

The agent is probably waiting for a permission prompt that nobody answers:
in **Ask first** mode, agents other than Claude get no self-approve flag.
Stop the run, switch Settings ▸ Permissions back to **Automatic**, or answer
in the agent's own terminal. The run log is in
`<data folder>/runs/<run-id>/events.jsonl`.

### The agent says it is not signed in

Contour uses the agent's own login. Run the agent once in a terminal
(`claude`, `codex login`, …) and sign in there.

### MCP does not connect after an upgrade

Up to 0.2.0-beta.4, Integrations ▸ Install registered
`<app> mcp --daemon-url http://127.0.0.1:<port>` in Claude Code and Codex,
with the port the app had that day. The app gets a new port at every
launch, so that line pointed at nothing after a restart.

In releases after 0.2.0-beta.5 the old line works with no change: when nothing
answers at `--daemon-url` (or `OD_DAEMON_URL`) within 1 s, `mcp` uses the
running app's URL from `<data folder>/daemon.lock` and says so on stderr
(`mcp: no daemon at …; using the running app's … from daemon.lock`).
The CLI's `od mcp` does the same from 0.2.0-beta.7, and without
`--daemon-url` or `OD_DAEMON_URL` it uses the URL in `daemon.lock`, and
the default port only when there is no `daemon.lock`.
Keep Contour open while the agent uses it.

Still failing? Press **Install** again in Integrations. It replaces the old
line with one that has no `--daemon-url`. Check what the agent has with
`claude mcp get contour` or in `~/.codex/config.toml`.

## Export

### "this export needs Chrome, Edge or Chromium"

PDF, image, PPTX and MP4 export render with the browser already installed.
Install Chrome, or point at a browser with `OD_CHROME_PATH`:

```bash
export OD_CHROME_PATH="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
```

### Export fails: Chrome "did not show the page within 60 s"

Chrome started but could not start its own sandbox, which happens when
Contour or `od` itself runs inside another sandbox (macOS `sandbox-exec`,
some containers). Chrome then prints `Failed to initialize sandbox` and
never renders. Only in that setup, let Chrome run without its sandbox:

```bash
OD_CHROME_NO_SANDBOX=1 od daemon start
```

**Security:** this turns off Chrome's sandbox, which isolates the HTML an
agent wrote while it is rendered. Set it only when the outer sandbox already
contains the process, never as a general fix. Contour never turns it on by
itself; without it, export fails with this error instead of hanging. If
Chrome cannot start at all, export fails with "cannot start": at once when the browser exits, within 30 s when it hangs before opening DevTools.

### MP4 export fails

It needs `ffmpeg` on `PATH`, in Homebrew's folder, or at `OD_FFMPEG_PATH`:
`brew install ffmpeg`.

### A PNG export says "image scaled to …% to fit" or "image cut at … px"

A PNG of a whole page is at most 20,000 px tall. A taller page is scaled
down to fit, to 50% at the least, so a page up to 40,000 px stays whole.
Past that the image stops at 40,000 px of the page, and the toast says
where. JPEG and WebP work the same way with 8,192 px (whole up to a
16,384 px page). For the whole page at full size, export PDF.

### The agent cannot run `"$OD_HYPERFRAMES_BIN" lint`

The HyperFrames template's checks (`lint`, `validate`, `inspect`) and
`transcribe`/`tts` need the HyperFrames CLI, which Contour does not ship.
Contour gives the agent the `hyperframes` it finds in Homebrew's folder, the
system folders or on `PATH`; to use another one, start Contour with its
path:

```sh
export OD_HYPERFRAMES_BIN="$HOME/tools/hyperframes/bin/hyperframes"
```

The path must be a file Contour can execute, because `od` runs it as is.
A bare `cli.mjs` or `cli.js` needs a `#!/usr/bin/env node` first line and
`chmod +x`; otherwise point at a wrapper that runs Node, such as the
`hyperframes` that `npm install -g` puts in npm's `bin` folder.

The film still renders to MP4 without it (`media generate`).

### A pasted video link does not download

The agent says why, then asks for the file. The usual reasons:

- **"Contour could not reach …: no network connection"**. A link needs the
  network, and so does the first download of yt-dlp from GitHub Releases.
  Attach the video file instead.
- **"points to this machine or its local network"**. Contour downloads
  reference videos from the internet only. Save the video and attach it.
- **Too long or too large**. A reference is at most 180 s and 200 MB. Cut
  or compress it, or say which part to follow.
- **"has SHA-256 …, not the … its release lists"**. The yt-dlp download did
  not match its checksum, so Contour removed it. Send the message again.

To use your own yt-dlp, install it on `PATH` (`brew install yt-dlp`) or set
`OD_YTDLP_PATH`. More in [features.md](features.md#media).

## Building

### `error: linker` / missing `webkit2gtk` on Linux

The desktop crate needs WebKitGTK. Run `scripts/linux-deps.sh`, or build
only the daemon: `cargo build -p od-cli`.

### `trunk: command not found` or `wasm32-unknown-unknown` missing

Run `make setup`: it adds the target and prints the trunk install command.

### Cargo uses a stale build from another worktree (E0432, E0609 on workspace crates)

Use `make`, which keeps one target dir per checkout, or export
`CARGO_TARGET_DIR="$HOME/.cache/odrs-target-$(basename "$PWD")"` before
calling `cargo` directly ([development.md](development.md#build-settings)).

### The machine runs out of memory during a build

Lower the parallelism: `CARGO_BUILD_JOBS=2 make check`.

### The release app is much larger than 130 MB

Its UI was built in debug mode (~76 MB of WASM instead of ~12 MB). Use
`make app-release`, which always runs `trunk build --release`, rather than
calling the Tauri CLI on an existing `crates/od-ui/dist`.

### e2e fails with "Executable doesn't exist" (Playwright)

Install the Playwright browser: `cd crates/od-ui/e2e && npx playwright install chromium`.

## macOS

### "“Contour” Not Opened" / "Apple could not verify “Contour” is free of malware"

Older macOS versions word it "Contour is damaged and can't be opened" or
"unidentified developer". The download is signed ad-hoc, not with an Apple
Developer ID, so Gatekeeper stops it the first time. The dialog offers
**Move to Trash** and **Done**: click **Done**. On macOS 15 and later, then
System Settings ▸ Privacy & Security ▸ **Open Anyway** and open it again
(Control-click ▸ Open no longer works there). On macOS 14 and earlier,
Control-click the app ▸ Open the first time. On any version:

```bash
xattr -dr com.apple.quarantine /Applications/Contour.app
```

### macOS keeps asking to allow Contour under App Management

Up to 0.2.0-beta.41, an export that needs Chrome started Chrome headless
as Contour's own process. Chrome, its helper apps or its updater then
tried to change an app bundle, and macOS charged that to Contour: it
denied the change and asked you to allow Contour under System Settings ▸
Privacy & Security ▸ App Management. Allowing it lasted only until the
next update: the download is not signed, so macOS sees each version as a
new app. (The data folder holds no app-like name either:
`daemon.lock.app` became `daemon-app.url` after 0.2.0-beta.40.)

Later versions ask macOS to start the Chrome, Edge or Chromium app itself
(as Finder would), so what it does is no longer charged to Contour. Still
asked? Check whether `OD_CHROME_PATH` names a file outside an `.app`
bundle (a script, a bare binary): such a browser still starts as
Contour's own process. Point it at the app's binary
(`…/Google Chrome.app/Contents/MacOS/Google Chrome`) instead.

A Chrome you installed but never opened (`brew install --cask
google-chrome`, say) also starts as Contour's own process: macOS would
hold it until you approve its first launch, and the export would wait.
Open Chrome once from Finder and choose Open; later exports start it the
other way. The same holds when macOS does not start Chrome within 20 s.

### `make install` refuses to replace the app

`/Applications/Contour.app` exists but has another bundle identifier than
`dev.contour.desktop`, so it is a different app. Move it away yourself if
you really want to replace it.
