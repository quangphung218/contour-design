# QA: native check of 0.2.0-beta.87

Released `Contour_0.2.0-beta.87_universal.dmg` (SHA256 matches `SHA256SUMS`,
`33c4b287…f5fb84`), macOS 26, Apple silicon, 2026-12-04 20:35–20:50. Another
builder ran on the machine: the 1-minute load average is given beside every
time measured (8 cores).

**All five criteria pass.** MP4 export of an 8 s film opens its Save panel
after 10.6 s; a second PDF or PPTX export with Chrome already running is
2–2.5× faster than the first; deleting a project stops its agent; a Restore
during a turn keeps the agent's page in History. Three minor bugs are new
(QA-127 to QA-129).

| # | Criterion | Result |
|---|---|---|
| 1 | Motion template, Export MP4 through the Save panel: H.264, right length, time | **Pass**: 10.6 s to the Save panel (load 14.5), H.264, 8.000 s |
| 2 | Deck template: PDF and PPTX twice each, second faster; PPTX complete, Vietnamese right; PDF Replace gives the new file, no `.part` | **Pass** |
| 3 | Export ZIP through the Save panel; `unzip -l` matches the Files list | **Pass** (1 file and 41 files) |
| 4 | Delete a project while its turn runs: folder in the Trash, nothing written into it afterwards | **Pass** |
| 5 | Restore a History version while a turn writes the page: History still has the agent's page | **Pass** (new QA-127, QA-128) |

Severity: 🔴 data loss or main flow blocked · 🟠 wrong result or hard to
get out of · 🟡 poor or confusing message · 🔵 minor.

## New bugs

| ID | Sev | Bug |
|---|---|---|
| QA-127 | 🔵 | A page the agent wrote, kept in History before a Restore (or when History opens), is labelled **Manual** |
| QA-128 | 🔵 | During a turn, History marks the last recorded version "current" while the page on disk is newer; its Restore is disabled |
| QA-129 | 🔵 | Template "Board update deck (Helix)" numbers its 4 slides `01 / 05` … `04 / 05` |

### QA-127 🔵 The agent's page is kept as "Manual"

- Steps: start a turn whose agent rewrites `index.html` every 2 s. Open
  History during the turn; then, during a second turn, Restore v1.
- Expected: a version holding text the agent wrote is labelled AI (spec:
  "Version list by source (AI, manual, restore)").
- Actual: `manifest.json` entries `v1 manual` ("Agent v5", made when History
  opened at 20:44:03) and `v3 manual` ("Agent v9", kept by the Restore at
  20:47:25.295, 11 ms before `v4 restore`). The UI shows both as "Manual".
  The text itself is kept, so nothing is lost.
- Cause: the page kept before a write (`store.rs:keep_page_before_write`,
  and the retry of invariant 18) is recorded with `store.rs:manual()`
  whatever wrote it. A page that differs from the history's current version
  and was not written by the store was written from outside, most likely by
  the agent while a run is live; a source such as "Agent" or "Outside edit"
  would say so.

### QA-128 🔵 "current" is the last recorded version, not the page

- Steps: same turn; open History after the agent's first writes.
- Actual: one version, `v1 · Manual · current`, Restore disabled
  (`AXEnabled` false), while the preview and the disk already hold
  "Agent v20" and the agent keeps writing. The agent's own version (`v2 AI`)
  appears only when the turn ends.
- Expected: "current" names the page the preview shows, or the list says
  the agent is still writing; Restore of an older version stays available.
- Impact: low; once a second version exists Restore works (criterion 5).

### QA-129 🔵 Helix deck counts five slides

- `content/design-templates/replit-deck/examples/example-helix.html` has 4
  `.slide` sections numbered `01 / 05` to `04 / 05`; the PDF and PPTX carry
  the same labels. Same text upstream (open-design), so it is the template's
  content, not an export fault. Fix: `/ 04`.

## Criterion 1: MP4

Template **Animated quote card** (Video, 8 s square), Remix, Export ▸ MP4
video.

| Check | Result |
|---|---|
| Click → Save panel (render happens before the panel) | **10.6 s**, load 14.45 |
| File | `ffprobe`: h264, 1080×1080, 30 fps, 240 frames, duration 8.000000 |
| Frames 15 / 120 / 230 | quote mark drawing in, full quote, end state ([frames](native-beta87/01-mp4-frames.png)) |

The beta.51 run took 28 s for a 6 s film at a lower load; the release note
says 8 s for an 8 s film. 10.6 s at load 14.5 on a shared machine is in line
with it.

## Criterion 2: PDF and PPTX twice

Template **Board update deck (Helix)** (4 slides), Remix; the title of
slide 1 was replaced in the project file by
"Tăng trưởng đều: thị trường đã chuyển mình, Quý 3 đạt kỷ lục." (NFC), then
Reload preview. Times are from the menu click to the Save panel (polling
resolution about 0.4 s); the file is on disk within 0.1 s of Save.

| Export | Run 1 (Chrome started) | Run 2 (Chrome running) |
|---|---|---|
| PDF | 2.47 s, load 7.73 | **0.89 s**, load 6.92 |
| PowerPoint ▸ Editable text | 2.13 s, load 20.70 (Chrome had exited at 20:40:48) | **1.00 s**, load 20.33 |

- The export Chrome started at 20:39:36 and exited by itself at 20:40:48,
  53 s after the last export, as the release note says (one minute).
- PDF: 4 pages, 960×540 pt, Skia/PDF m158; `pdftotext` and the page image
  show the Vietnamese title right ([page 1](native-beta87/02-pdf-page1.png)).
- PDF Replace: the second PDF was saved under the same name; the Save panel
  asked Replace; after it the file had a new inode, new mtime and new MD5,
  and `~/Downloads` held no `.part` file.
- PPTX (python-pptx 1.0.2), both files: 4 slides, 16:9 (12192000×6858000
  EMU); slide 1's text box reads exactly the Vietnamese title, NFC.

## Criterion 3: ZIP

| Project | Files list | `unzip -Z1` | Match |
|---|---|---|---|
| Helix deck | `index.html` | `index.html` | yes |
| Restore test (criterion 5) | `index.html`, `step-1.txt` … `step-40.txt` (41) | the same 41 names | yes |

The app's own folders (`.file-versions`, `.open-design`) are not in the ZIP.
Save panel after 0.25 s and 0.18 s.

## Criterion 4: delete while a turn runs

A mock `claude` (stream-json, first on the app's `PATH`) rewrote
`index.html` and added `step-N.txt` every 2 s for 80 s.

| Time | Step |
|---|---|
| 20:42:16 | Create, turn starts |
| 20:42:49 | Projects ▸ Project actions ▸ Delete: "Move this project to the Trash? Its files go too." Card shows Running |
| 20:42:57 | Agent's last write (`step-21.txt`) |
| 20:42:58 | Move to Trash; the project folder is gone from `projects/` at once; the agent process is gone |
| 20:42:58 → +30 s | `ls -laT` of the folder in `~/.Trash`: identical before and after (26 lines, newest mtime 20:42:57) |

Home's design cards expose no Delete to accessibility (a right-click opens
WebKit's own menu), so the delete went through the Projects page, the same
action.

## Criterion 5: Restore during a turn

| Time | Step | History (`manifest.json`) |
|---|---|---|
| 20:43:53 | Turn 1 starts | — |
| 20:44:03 | Open History | v1 manual "Agent v5", current (QA-127, QA-128) |
| 20:45:15 | Turn 1 ends | v2 ai "Agent v40" |
| 20:47:0x | Turn 2 starts | |
| 20:47:25 | Restore v1 while the agent is at "Agent v9" | v3 manual "Agent v9" (kept first), v4 restore "restored from v1" |
| 20:48:29 | Turn 2 ends | v5 ai "Agent v40", current; page on disk "Agent v40" |

The agent's page at the moment of the Restore and its last page are both in
History. The race #502 closes (an agent write between the store's read and
its rename) cannot be timed by hand; it is covered by
`crates/od-store/src/agent_write_tests.rs`.

## Timeline

| Time | Step |
|---|---|
| 20:35 | Start; screen unlocked (no `CGSSessionScreenIsLocked`), owner idle 96 min, owner's Contour not running |
| 20:36 | DMG downloaded, SHA256 OK; copy made, signed, opened |
| 20:37 | Onboarding: Skip for now |
| 20:38 | Criterion 1 |
| 20:39–20:41 | Criterion 2, ZIP of the deck |
| 20:42–20:43 | Criterion 4 |
| 20:43–20:48 | Criterion 5, ZIP of 41 files |
| 20:49 | Quit (AppleScript by bundle id); no process of the copy or the mock left |
| 20:50 | Cleanup done |

## How it was run

- **Owner's app untouched.** `dev.contour.desktop` was not running and was
  not opened. After cleanup,
  `find ~/Library/{Caches,WebKit,Preferences,Application\ Support} -maxdepth 1 -name 'dev.contour.desktop*' -newermt '2026-12-04 20:35'`
  printed nothing, nor did the same `find` in `~/Library/Application Support/contour`.
- **QA copy.** `ditto` to `~/Applications/ContourQA87.app`, id
  `dev.contour.desktop.qa87`, `codesign --force --deep --sign -` (valid),
  `open -n --env OD_DATA_DIR=<scratch>/data --env PATH=<mock>:/usr/bin:/bin:/usr/sbin:/sbin`.
- **Driving.** agent-desktop accessibility presses; Save panel names by
  `set-value`; prompts by clipboard paste (the owner's clipboard saved and
  restored). `HIDIdleTime` logged before each input; the owner did not come
  back (every low value follows one of the tester's own key presses).
- **Checks.** `ffprobe`/`ffmpeg`, `pdfinfo`/`pdftotext`/`pdftoppm`,
  python-pptx in a throwaway venv, `unzip`, `ls -laT`, the history's
  `manifest.json`.
- **Cleanup**, in this order: `tccutil reset All dev.contour.desktop.qa87`,
  `lsregister -u`, copy removed, caches, WebKit storage and preferences of the
  QA id, the deleted project in the Trash, data folder, exports and DMG.

## Not checked

- Keynote or PowerPoint rendering of the PPTX (python-pptx only); PPTX
  Slides as images.
- The confirm on delete does not say that a running agent will be stopped;
  not filed, the card next to it reads Running.
- MP4 of a longer film, and two exports at once (#508).
