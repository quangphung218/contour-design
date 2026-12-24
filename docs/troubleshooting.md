# Troubleshooting

This page lists known problems, with the cause and the fix for each one.
It is for people who use or build Contour.

If your problem is not on this page, collect diagnostics and open an issue.
Use one of these sources:

- Help ▸ Report Issue.
- The daemon log in `<data folder>/logs/daemon.log`. For more detail, set
  `RUST_LOG=debug`.

## First steps

1. Run `od doctor` in a terminal (or Settings ▸ About ▸ Check setup).
   It checks these items, one line for each:
   - The daemon runs and has the same version as `od`.
   - The data folder takes a file.
   - Your agent CLI is on the login `PATH` and answers `--version` within 10 s.
   - Chrome opens a blank page within 60 s.
   - ffmpeg answers (MP4 only).
   - Which project folders macOS asks about.
   - At least 1 GB is free.

   A `✗` line tells you how to fix the problem. A `!` line is a warning,
   and it does not fail. If any line is `✗`, the exit code is 1.
   `od doctor --json` gives the same report, which you can attach to an issue.
2. Find the reference at the end of the error in the app, for example
   `(Ref: 1a2b3c4d)`. Put it in the issue.
   - For a failed export, the reference is the id of the request.
   - For a failed run, it is the first characters of the run id.

   Each log line of that request or run has the id. Thus
   `grep 1a2b3c4d <data folder>/logs/daemon.log` shows the whole chain
   (request, run, render, error).
3. If you need a different request or run, use the diagnostics summary.
   Help ▸ Report Issue and Export diagnostics put the lines of the last
   failed request or run first. To pick another one, run this command:
   `curl -X POST 'http://127.0.0.1:<port>/api/diagnostics/summary?id=<ref>'`.
   It is a POST because it checks the agent CLIs. A page on a different
   site must not start that check.

The log has ids, paths, versions, and error messages. It never has file
contents, prompts, or keys.

## Running

### "an od daemon is already running at … on …" / "Contour can't open yet"

**Cause:** each data folder has one daemon (`daemon.lock`). The message of
the CLI names the URL of the daemon that owns the folder. That daemon is
an `od` daemon or the desktop app.

**Fix:** use that daemon, or stop it:

```bash
od daemon status                 # answers if a daemon listens on :7456
pkill -x od                      # stops od daemons; quit the desktop app from its menu
```

To run a second, independent daemon, give it its own data folder and port:
`OD_DATA_DIR=/tmp/contour-2 od daemon start --port 7460`.

**How the desktop app uses the folder:**

- The desktop app keeps one copy for each user. If you open it again (the
  Dock, Finder, a copy on a disk image), it shows the running window.
- A copy can hold the folder for a few seconds while it quits (its agents
  stop) or restarts after Update now. A new launch waits up to 12 s for it.
- The app finds its own copy by `daemon-app.url`. This file has the URL
  that the app last recorded next to `daemon.lock`.
- Up to 0.2.0-beta.40, this file was `daemon.lock.app`. The app still reads
  `daemon.lock.app`, and removes it when the app records its URL.
- A copy started with its own `OD_DATA_DIR` runs next to the app, as before.

**If the app says "Contour can't open yet"** ("Chưa mở được Contour"),
a different process holds the folder. This is usually `od daemon start`.

1. Stop that daemon.
2. Open the app again.

**If the app says "Contour is already open"**, a different copy of the app
held the folder for more than those 12 s. The log has the URL and the
folder. Look in `<data folder>/logs/daemon.log` for the line "the data
folder is held".

### Port 7456 is in use

**Cause:** a different program holds the port.

**Fix:**

1. Start on a different port with `od daemon start --port 7460` (or
   `OD_PORT=7460`).
2. Point clients at it with `--daemon-url http://127.0.0.1:7460`.

`make dev` expects 7456, because `trunk serve` sends requests to that port.

### The UI is blank or shows "UI bundle not found"

**Cause:** the Linux `.deb` and AppImage of 0.2.0-beta.2 and earlier open
on this page. From source, the daemon serves `crates/od-ui/dist` (or
`OD_UI_DIST`), and that folder is not built.

**Fix:**

- For the Linux `.deb` or AppImage, update to a newer release.
- From source, build the UI:

  ```bash
  make ui-dist
  ```

- After you pull UI changes, build it again:
  `rm -rf crates/od-ui/dist && make ui-dist`.

### My projects are gone after the rename

Your projects are not gone. The first start of Contour moves the old folder
to `.../contour`. The old folder is in one of these locations:

- macOS: `~/Library/Application Support/open-design-rs`
- Linux: `~/.local/share/open-design-rs`
- Windows: `%HOME%\.local\share\open-design-rs`

On macOS and Linux, Contour leaves a symlink at the old name. Windows gets
no link. If you start an old build again on Windows, it sees an empty
folder. Thus, on Windows, run only Contour after the move.

If the old folder was a symlink itself (data on a different drive), Contour
moves the link. Then `contour` points at the same place.

**Check:**

```bash
ls -la ~/Library/Application\ Support/ | grep -E "contour|open-design-rs"
```

**Cause when both folders exist:** Contour created the new folder before it
could do the move. Both folders are real folders. Contour uses `contour`
and does not change `open-design-rs`.

**Fix:**

1. Quit Contour and each `od` daemon.
2. Move the projects yourself, or start one time with `OD_DATA_DIR` that
   points at the old folder.

On Windows, builds started without `HOME` kept their data in `.od`, in the
folder that they started from. Contour does not move that folder.

### Settings says app-config.json cannot be read

**Cause:** `<data folder>/app-config.json` is a link, a FIFO, larger than
4 MB, or not a JSON object. Then:

- Settings show their defaults.
- Onboarding does not open.
- Contour saves nothing over the file, so the file keeps its contents.

**Fix:** correct the file. Or move it to a different location and set
Settings again.

`media-config.json` (media provider keys) follows the same rule. It shows
its own notice above each page. Contour also does not write over an MCP
token file that it cannot read. If you sign in or save, you get an error.

### "The Trash is not available here; nothing was deleted"

**Cause:** when you delete a project, file, or folder, Contour moves it to
the system Trash (Recycle Bin on Windows). Some locations have no Trash: a
network volume, a different disk, or a Linux desktop without a trash
folder. Contour then deletes nothing and asks **Delete permanently?**

**Fix:** answer **Delete permanently?** only if you do not need the files
again. Deletes from `od` and MCP show the error and do not offer a
permanent delete.

A project opened from a folder (Open Folder, or Import ▾ on Projects) does
not move that folder. Delete removes it from the list only.

### "Changed elsewhere since you opened it"

**Cause:** the Markdown or sketch editor found a newer copy of the file on
disk. The agent or a different window wrote it after you opened it.

**Fix:** choose one of these options:

- **Reload** shows the new copy and discards what you typed.
- **Save anyway** writes your text over the new copy.

If you leave before you choose, Contour keeps your text in a copy next to
the file, such as `notes (unsaved copy).md`. It tells you about the copy.

### "… is no longer supported. Pick another agent."

**Cause:** your settings, a chat, or a routine names an agent CLI that
Contour removed in 0.2.0-beta.85. The removed agents are DeepSeek Harness,
DeepSeek TUI, Reasonix, Trae, Grok Build, Codebuddy, MiMo, AtomCode, Vibe,
Kilo, and Hermes.

**Fix:** pick a different agent in Settings ▸ Models & providers, the
composer, or the routine form. Contour does not change the config until
you do.

## Ubuntu and other Linux

### The window is blank or white (Wayland, NVIDIA)

**Cause:** the DMA-BUF renderer of WebKitGTK fails on some GPU drivers,
mostly NVIDIA under Wayland.

**Fix:**

1. Start Contour with the renderer turned off:

   ```bash
   WEBKIT_DISABLE_DMABUF_RENDERER=1 od-desktop
   ```

2. If that works, keep the setting for the app menu. Copy the menu entry
   and edit its `Exec` line:

   ```bash
   cp /usr/share/applications/Contour.desktop ~/.local/share/applications/
   sed -i 's|^Exec=|Exec=env WEBKIT_DISABLE_DMABUF_RENDERER=1 |' ~/.local/share/applications/Contour.desktop
   ```

3. If the window is still blank, also try `WEBKIT_DISABLE_COMPOSITING_MODE=1`.
   Or log in with "Ubuntu on Xorg" from the gear menu of the login screen.

### The AppImage does not start: "dlopen(): error loading libfuse.so.2"

**Cause:** AppImages need FUSE 2.

**Fix:** do one of these:

- On Ubuntu 22.04, run `sudo apt install libfuse2`.
- On 24.04, run `sudo apt install libfuse2t64`.
- Run the AppImage without FUSE:
  `APPIMAGE_EXTRACT_AND_RUN=1 ./Contour_<version>_amd64.AppImage`.

The `.deb` does not have either problem.

### The AppImage quits at start: "Couldn't open libGLESv2.so.2"

**Cause:** the AppImage brings WebKitGTK, but it uses the OpenGL libraries
of the system. A minimal install can lack OpenGL ES.

**Fix:** run `sudo apt install libgles2`. The `.deb` installs everything
that it needs.

### `apt install` says "unable to locate package" or "is not a .deb"

**Cause:** without `./` in front of the file name, `apt` searches its
repositories for a package with that name.

**Fix:** give `apt` a path that starts with `./`:
`sudo apt install ./Contour_<version>_amd64.deb`.

## Windows

### "Windows protected your PC" when opening the installer

**Cause:** the `.msi` is not signed yet, so Microsoft Defender SmartScreen
does not know it.

**Fix:**

1. If the Properties of the file show "This file came from another
   computer", tick **Unblock** first.
2. Click **More info**.
3. Make sure that the file is `Contour_<version>_x64_en-US.msi` from the
   Releases page. To compare it with `SHA256SUMS`, run
   `Get-FileHash .\Contour_<version>_x64_en-US.msi`.
4. Click **Run anyway**.

### The installer fails or rolls back

**Note:** The installer needs administrator rights, because Contour installs
for all users.

**Fix:**

1. From an administrator PowerShell, run the installer again with a log:
   `msiexec /i Contour_<version>_x64_en-US.msi /l*v contour-install.log`.
2. Search the log for `Return value 3`. The lines above it name the step
   that failed.

### The window is blank or white

**Cause:** Contour draws its window with Microsoft Edge WebView2. Windows
10 and 11 have it. If WebView2 is missing, the installer downloads it, and
that needs a connection.

**Fix:**

1. In Settings ▸ Apps ▸ Installed apps, look for **Microsoft Edge WebView2
   Runtime**.
2. If it is missing, install the Evergreen runtime from Microsoft.
3. Open Contour again.

The app log is in `%APPDATA%\contour\logs\daemon.log`.

## Agents

### No agent is detected

**Cause:** detection looks for the binary on the `PATH` of the daemon.
In a terminal, `which claude` (or `codex`, …) must print a path.

**Fix:** find your case:

- **Desktop app started from Finder or the Ubuntu app menu.** Contour
  reads `PATH` from your login shell (`$SHELL -il`).
  1. Put the folder of the agent on `PATH` in `~/.zprofile` or `~/.zshrc`
     (macOS), or in `~/.profile` or `~/.bashrc` (Ubuntu).
  2. Quit the app and open it again.
- **Windows.** Contour looks for `claude.exe`, `claude.cmd`, and similar
  files on `Path`. It does not use the `claude` file without an extension
  that npm also writes.
  - It reads the user and system `Path` in the registry. Thus it finds an
    agent that you installed after you signed in.
  - It also looks in `%USERPROFILE%\.local\bin` and `%APPDATA%\npm`.
  - In PowerShell, `Get-Command claude` must print a path.
- **You installed the agent while Contour was open.** Press **Refresh** on
  the agent picker. Contour does not cache the result.
- **Check what the daemon sees.** Run
  `curl -s http://127.0.0.1:7456/api/agents`.

### A run hangs

**Cause:** the agent is probably waiting for a permission prompt, and no
one answers it. In **Ask first** mode, agents other than Claude get no
self-approve flag.

**Fix:**

1. Stop the run.
2. Set Settings ▸ Permissions back to **Automatic**, or answer the prompt
   in the terminal of the agent.

The run log is in `<data folder>/runs/<run-id>/events.jsonl`.

### The agent says it is not signed in

**Cause:** Contour uses the login of the agent itself.

**Fix:** run the agent one time in a terminal (`claude`, `codex login`, …)
and sign in there.

### MCP does not connect after an upgrade

**Cause:** up to 0.2.0-beta.4, Integrations ▸ Install registered
`<app> mcp --daemon-url http://127.0.0.1:<port>` in Claude Code and Codex.
That line had the port of the app on that day. The app gets a new port at
each launch. Thus, after a restart, that line pointed at a port with no
daemon.

**What changed:**

- In releases after 0.2.0-beta.5, the old line works with no change. If
  nothing answers at `--daemon-url` (or `OD_DAEMON_URL`) within 1 s,
  `mcp` uses the URL of the running app from `<data folder>/daemon.lock`.
- `mcp` then tells you on stderr
  (`mcp: no daemon at …; using the running app's … from daemon.lock`).
- From 0.2.0-beta.7, the `od mcp` of the CLI does the same.
- Without `--daemon-url` or `OD_DAEMON_URL`, `od mcp` uses the URL in
  `daemon.lock`. It uses the default port only when there is no
  `daemon.lock`.

**Fix:**

1. Keep Contour open while the agent uses it.
2. If it still fails, press **Install** again in Integrations. This
   replaces the old line with one that has no `--daemon-url`.
3. Check what the agent has with `claude mcp get contour` or in
   `~/.codex/config.toml`.

## Export

### "this export needs Chrome, Edge or Chromium"

**Cause:** PDF, image, PPTX, and MP4 export render with the browser that is
already installed.

**Fix:** install Chrome, or point at a browser with `OD_CHROME_PATH`:

```bash
export OD_CHROME_PATH="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
```

### Export fails: Chrome "did not show the page within 60 s"

**Cause:** Chrome started but could not start its own sandbox. This occurs
when Contour or `od` itself runs inside a different sandbox (macOS
`sandbox-exec`, some containers). Chrome then prints
`Failed to initialize sandbox` and never renders.

**Fix:** only in that setup, let Chrome run without its sandbox:

```bash
OD_CHROME_NO_SANDBOX=1 od daemon start
```

**Caution:** set `OD_CHROME_NO_SANDBOX` only when the outer sandbox already
contains the process. Never use it as a general fix. It turns off the
sandbox of Chrome, which isolates the HTML of an agent while Chrome renders it.

Contour never turns it on by itself. Without it, export fails with this
error and does not hang.

If Chrome cannot start at all, export fails with "cannot start":

- Immediately, when the browser exits.
- Within 30 s, when the browser hangs before it opens DevTools.

### MP4 export fails

**Cause:** MP4 export needs `ffmpeg` on `PATH`, in the Homebrew folder, or
at `OD_FFMPEG_PATH`.

**Fix:** run `brew install ffmpeg`.

### MP4 export says that a file is too large, cannot be read, or did not load

**Cause:** the page needs a project file, and Contour cannot load it. The
film would not show it, so the export stops.

**Fix:** if the message names the file, make it smaller, or make sure that you
can open it. Then export again.

If the page waited too long for a file, export again. If the export fails
again, make the pictures of the page smaller.

### An export says that the page was still adding content

**Cause:** Contour waits up to 10 seconds for a page to stop adding content.
It also stops when the page grew by five windows as it was scrolled.
This page did not stop, for example because it is a feed without an end or
types a long text. The export has what the page showed at that time.

The message also comes in two other cases:

- The page shows some content only while you scroll it, and then hides it.
- The page closed itself or stopped its scripts during the wait. Contour then
  loaded the page again and exported it at once.

**Fix:** open the export and make sure that it has what you need. If content
is missing, ask the agent to show all the content when the page loads.

### A PNG export says "image scaled to …% to fit" or "image cut at … px"

**Cause:** a PNG of a whole page is at most 20,000 px tall.

- Contour scales a taller page down to fit, to 50% at the least. Thus a
  page up to 40,000 px stays whole.
- For a page taller than that, the image stops at 40,000 px of the page.
  The toast tells you where.
- JPEG and WebP work in the same way with 8,192 px (whole up to a
  16,384 px page).

**Fix:** for the whole page at full size, export PDF.

### The agent cannot run `"$OD_HYPERFRAMES_BIN" lint`

**Cause:** some features need the HyperFrames CLI, and Contour does not
ship it. These features are the checks of the HyperFrames template
(`lint`, `validate`, `inspect`) and `transcribe`/`tts`.

Contour gives the agent the `hyperframes` that it finds in one of these
locations: the Homebrew folder, the system folders, or `PATH`.

**Fix:** to use a different one, start Contour with its path:

```sh
export OD_HYPERFRAMES_BIN="$HOME/tools/hyperframes/bin/hyperframes"
```

The path must be a file that Contour can execute, because `od` runs it as
it is.

- A bare `cli.mjs` or `cli.js` needs a `#!/usr/bin/env node` first line and
  `chmod +x`.
- If it does not have them, point at a wrapper that runs Node. An example
  is the `hyperframes` that `npm install -g` puts in the `bin` folder of npm.

The film still renders to MP4 without it (`media generate`).

### A pasted video link does not download

The agent tells you why, then asks for the file. These are the usual
causes and fixes:

- **"Contour could not reach …: no network connection"**. A link needs the
  network. The first download of yt-dlp from GitHub Releases also needs it.
  Attach the video file instead.
- **"points to this machine or its local network"**. Contour downloads
  reference videos from the internet only. Save the video and attach it.
- **Too long or too large**. A reference is at most 180 s and 200 MB. Cut
  or compress it, or tell the agent which part to follow.
- **"has SHA-256 …, not the … its release lists"**. The yt-dlp download did
  not match its checksum, so Contour removed it. Send the message again.

To use your own yt-dlp, install it on `PATH` (`brew install yt-dlp`) or set
`OD_YTDLP_PATH`. For more information, see [features.md](features.md#media).

## Building

### `error: linker` / missing `webkit2gtk` on Linux

**Cause:** the desktop crate needs WebKitGTK.

**Fix:** run `scripts/linux-deps.sh`. Or build only the daemon:
`cargo build -p od-cli`.

### `trunk: command not found` or `wasm32-unknown-unknown` missing

**Fix:** run `make setup`. It adds the target and prints the trunk install
command.

### Cargo uses a stale build from another worktree (E0432, E0609 on workspace crates)

**Fix:** use `make`, which keeps one target dir for each checkout. Or, before
you call `cargo` directly, export
`CARGO_TARGET_DIR="$HOME/.cache/odrs-target-$(basename "$PWD")"`
([development.md](development.md#build-settings)).

### The machine runs out of memory during a build

**Fix:** decrease the number of parallel jobs: `CARGO_BUILD_JOBS=2 make check`.

### The release app is much larger than 110 MB

**Cause:** the UI was built in debug mode (~76 MB of WASM instead of
~8 MB).

**Fix:** use `make app-release`, which always runs
`trunk build --release`. Do not call the Tauri CLI on an existing
`crates/od-ui/dist`.

### e2e fails with "Executable doesn't exist" (Playwright)

**Fix:** install the Playwright browser:
`cd crates/od-ui/e2e && npx playwright install chromium`.

## macOS

### "“Contour” Not Opened" / "Apple could not verify “Contour” is free of malware"

Older macOS versions show "Contour is damaged and can't be opened" or
"unidentified developer".

**Cause:** the download is signed ad-hoc, not with an Apple Developer ID.
Thus Gatekeeper stops it the first time.

**Fix:** the dialog shows **Move to Trash** and **Done**. Click **Done**.
Then do the steps for your version.

- **macOS 15 and later** (Control-click ▸ Open does not work there):
  1. Go to System Settings ▸ Privacy & Security and click **Open Anyway**.
  2. Open the app again.
- **macOS 14 and earlier:** the first time, Control-click the app ▸ Open.
- **Any version:** run this command:

  ```bash
  xattr -dr com.apple.quarantine /Applications/Contour.app
  ```

### macOS keeps asking to allow Contour under App Management

**Cause in 0.2.0-beta.41 and earlier:** an export that needs Chrome
started Chrome headless as a process of Contour. Then this occurred:

1. Chrome, its helper apps, or its updater tried to change an app bundle.
2. macOS charged that change to Contour and denied it.
3. macOS asked you to allow Contour under System Settings ▸ Privacy &
   Security ▸ App Management.
4. Your permission lasted only until the next update. The download is not
   signed, so macOS sees each version as a new app.

The data folder also has no name that looks like an app. `daemon.lock.app`
became `daemon-app.url` after 0.2.0-beta.40.

**Later versions:** Contour asks macOS to start the Chrome, Edge, or
Chromium app itself, as Finder does. Thus macOS does not charge what the
browser does to Contour.

**Fix if macOS still asks:**

1. Check whether `OD_CHROME_PATH` names a file outside an `.app` bundle
   (a script, a bare binary). Such a browser still starts as a process of
   Contour.
2. If it does, point `OD_CHROME_PATH` at the binary of the app
   (`…/Google Chrome.app/Contents/MacOS/Google Chrome`).

**Cause if you never opened Chrome:** a Chrome that you installed but never
opened (for example, `brew install --cask google-chrome`) also starts as a
process of Contour. macOS holds it until you approve its first launch, and
the export waits. The same occurs when macOS does not start Chrome within 20 s.

**Fix:** open Chrome one time from Finder and choose Open. Later exports
start it in the other way.

### `make install` refuses to replace the app

**Cause:** `/Applications/Contour.app` exists, but its bundle identifier
is not `dev.contour.desktop`. Thus it is a different app.

**Fix:** if you really want to replace it, move it to a different location
yourself.
