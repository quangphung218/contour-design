# Changelog

All notable changes to Contour are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).
`make version V=x.y.z` turns the files in `changelog.d/` into a release
([docs/release.md](docs/release.md)).

## [Unreleased]

## [0.2.0-beta.97] - 2026-12-27

### Highlights

- **Edit in one strip under the page.** See a colour or font on the page before you choose it, and set sizes on a ruler (#696).
- **Change equal cards together.** Choose all cards beside each other, and pick a picture of the project (#696).
- **Hand edits stay.** Undo, Save and new HTML keep the text and styles that you are trying (#704, #718).
- **Exports hold more of the page.** They wait for late content, and name each file that is missing (#691, #693).

### Added

- Change one card or all equal cards together, and drag the space above and below a section on the page (#696).
- Name the boxes around an element in Edit, step to them with Alt+Up and Alt+Down, and pick a picture of the project (#696).
- Choose a text or background colour from the colours of the page, and put one changed control back to how it was (#696).
- See a colour, font or alignment on the page before you choose it, and set sizes and spaces on a ruler (#696).

### Changed

- Edit a page in one strip under it: four controls for each kind of element, "All properties", and one Save (#696).
- Say in your language why an MP4 export stopped at a file that is too large, unreadable, or slow to load (#695).
- Show plain names in your language, such as Text colour, for the 14 style properties in Edit mode (#696).

### Fixed

- Say in your language what to do when an API-key provider fails: no network, a wrong key, no credit left, too many requests (#706).
- Tell the AI which text you mean when several texts on the page read the same (#707).
- API-key models: a page saved from Ask and then renamed, moved or deleted is no longer sent again in every turn (#681).
- Mark an API-key turn as failed, with the cause and Retry, when the answer is empty or the provider refuses it (#689).
- Say that the provider refused the request when Moonshot blocks its content, not the raw error of an API-key turn (#689).
- Send the text files that you attach or name to an API-key model, and say which files it did not get (#690).
- Reach the first and last slide with the slide buttons, thumbnails and Present in decks without Home and End keys (#699).
- Decks: a comment pin no longer shows for a moment on another slide while the deck loads again.
- Go to the slide before the last one with Previous slide, in a deck that keeps its own slide number (#708).
- Keep the reason for a refused Undo or Apply in view in a low window (#714).
- Keep a style you are trying when you save new HTML, or undo or redo it, in Edit (#718).
- Keep the texts and images you change in the page when you save HTML typed before that in Edit (#718).
- Keep the Edit panel where it is scrolled after a change, so that a press on Apply is not lost.
- Keep Undo, Redo and Delete in view at the end of the Edit panel, so that nothing moves them as you press.
- Give the keyboard focus back to the upload button of the Edit panel once the image is in.
- Write a hand edit only to the element you clicked, also when a script on the page copies, moves, or adds elements (#704).
- Stop counting a saved change as unsaved when the page loads before the answer of Save (#696).
- Show the colour of the page in the swatches of the Edit panel, for hex colours, names and variables too (#709).
- Say at the first click that a script changes a text, offer to ask the AI, and keep its style editable (#705).
- Save the text typed in Edit mode when you leave it at once while the app is busy.
- Keep the keyboard focus on Undo in the edit panel when the page loads again meanwhile.
- Undo the text just typed in Edit mode, not the step before it, while the app is busy.
- Export to PNG, JPEG, WebP and PDF what a page adds after a short timer or on scroll, and say when some can be missing (#691).
- Export a page although a picture, stylesheet, font, or script is missing, and name the missing files (#693).
- Say in your language why an HTML, image, PDF, or PowerPoint export stopped (#693).
- Export a page as an image or a PDF when it leaves by itself, also on a busy computer (#719).
- Exports leave out a file whose type is wrong for its place, such as JSON in a CSS `url()`; HTML export names it (#677).
- Show CSS animations, transitions and Web Animations at the right time in every MP4 frame. Before, short ones could be missing from the film.
- Stop an MP4 export and name the file when a picture is over 50 MiB or cannot be read (#687).
- Show a file at once when an agent writes it into a new folder on Linux (#696).
- Say at the first click in Edit mode that a text cannot be edited by hand, and offer to ask the AI (#692).
- Keep a style you are trying when you press Undo or Redo twice in a row in the edit panel (#688).

## [0.2.0-beta.96] - 2026-12-24

### Highlights

- **One Edit button.** Click an element to style it, double-click text to retype it in the page (#666).
- **A simpler Home.** Eight output types, and template cards with pictures to start from (#665).
- **API-key models keep your pages safe.** A turn gets the current files and replaces only the pages it was shown (#659, #672).
- **Exports hold what you see.** Pictures that scripts add are in the file, and an HTML export names the files it cannot hold (#661).

### Removed

- Studio: the line below the preview with its render size and scale; the zoom button still shows the zoom (#667).

### Changed

- Studio: one Edit button replaces Inspect, Edit text and Edit element; click to style an element, double-click text to retype it (#666).
- Home: eight output types and template cards with pictures. Wireframe, Document, WebGL and HyperFrames are now templates, also in ⌘K (#665).

### Fixed

- Studio: a short file name such as `index.html` shows whole in its tab and on the turn card from 900 px wide (#653).
- Compare always shows the slide buttons for a deck, and quick slide changes no longer jump back to an earlier slide (#654).
- Image, PDF, PPTX and MP4 exports show project pictures that scripts add. An HTML export names the files it cannot hold (#661).
- Text of a project file that a page loads as a picture no longer gets into PPTX, HTML and other exports (#669).
- Scripts of an exported page can no longer reach the network or `localhost` through WebSocket or WebRTC (#669).
- HTML export accepts a `srcset` whose image address holds a comma, such as a Cloudinary or `data:` URL (#664).
- Send the current page on the disk to an API-key model, and never replace a page the model did not see (#659).
- Mark an API-key turn as failed, with the cause and Retry, when the provider cuts the answer (#660).
- Hide page code in the chat while an answer streams, when it is done and after a reload (#663).
- An API-key turn sends each CSS, SVG, Markdown or same-named file you name, and saves nothing when the answer does not say which (#672).
- An API-key turn keeps your page when the answer's name for it is not exact, in every script (#672).
- Ask and Plan with an API key no longer replace pages (#672).
- Duplicate and Export ZIP keep folders such as `vendor`, `dist` and `build`, and name each file or folder they leave out (#662).
- Keep the files already read when a large project's turn starts out of time, so Undo comes back in fewer turns (#670).
- Duplicate and Export ZIP name each file that is moved or deleted during the copy. `od export` has no time limit for a ZIP (#662).
- Exports on a busy computer no longer miss a picture in an MP4 frame or a slide, or cut a page short (#678).
- MP4 export fails with the reason when a file of a frame does not load in time (#678).
- API-key models: a page shown in Ask is saved as a new page, and the home page stays editable after you ask about others.
- API-key models: a page you undo can be saved again, and messages say to name a new page with its extension, such as contact.html.

## [0.2.0-beta.94] - 2026-12-18

### Highlights

- **Your data stays when a read fails.** MCP servers, asset names and old Undo records are never written over after a failed read (#644).
- **Actions answer in place.** Projects, Library and Automations keep the focus and show errors where you are (#645, #647).
- **Previews look right.** Covers keep their fonts, large pages run their scripts, and `#section` links stay in the page (#646, #648).
- **Comments keep your edits.** An agent's write no longer undoes your comment changes (#649).

### Changed

- Compare lists a project's turns about five times faster, and each turn ends sooner on large projects (#640, #641).

### Fixed

- Comments: an agent's write no longer undoes your Detach, Remove or new comment; a draft lands on its slide after Restore and a move.
- Contents links (`#section`) in a previewed page scroll within it, and button tips show over a deck presented fullscreen.
- Project covers show their own fonts, and pages over 2 MiB run their module scripts, in Chrome, Edge and the Windows app.
- Projects: a status chip's cards follow its count after a poll, and leaving select mode or renaming keeps the focus on the card.
- Projects: a select-mode delete keeps the focus on its starting card; a refused routine delete leaves the focus in your field.
- A refused delete in the media preview or of a routine says why where the user is; Skills search finds a skill by its slug.
- Add stays off while the MCP server list cannot load, so it never replaces your servers; unreadable asset names and old Undo records are kept.
- Compare and Keep ignore turn files an agent planted in the project's old `.checkpoints` folder; Undo waits for a turn that just began.
- Moving the old `.checkpoints` folder never writes over another turn's undo, and a database error keeps the folder until the next turn.
- Once the old `.checkpoints` folder moves, every project opened from it stops reading it, so files an agent puts there cannot change Undo or Redo.
- Keeping a version after its question about files left now closes Compare, or names only files changed since, with a line that it kept.
- Compare at phone width keeps the B switch inside the dialog, and switching A or B closes an open Keep question (Refs #602).

## [0.2.0-beta.93] - 2026-12-17

### Highlights

- **Compare a turn.** Under a finished turn, see each page before and after it side by side, overlaid or as a diff (#604, #613).
- **Compare any two turns.** Pick A and B from the project's last 20 turns (#621).
- **Keep any version.** Keep A or B as a new turn; the chat shows it with Undo and Redo (#622, #627, #628).
- **One card per turn.** Each finished turn shows a page preview with Compare and Undo; mark two turns to compare them (#620).

### Added

- Compare under a finished turn shows the page before and after it side by side; keep either one.
- Compare loads the stylesheets, images, fonts and scripts a page uses, as they were before and after the turn.
- Keep in Compare lists the files it could not put back, and is off when a side's saved copy cannot be read.
- Compare under a turn has Side, Overlay and Source tabs, and lays both pages out at the Studio's device width.
- Compare can show any two kept turns: pick A and B from the project's turns, newest first (Refs #602).
- Keeping an earlier version adds one row to the chat that names it, with Undo and Redo (Refs #602).
- Keep in Compare works for any two versions: it lists the files it leaves, then keeps that version as a new turn (Refs #602).

### Fixed

- In a narrow Studio window, a long design system name no longer pushes Send onto a row of its own.
- After an undo that left files you changed, Redo and Keep B in Compare list those files instead of looking complete.
- Esc closes a dialog while its button is busy: focus no longer drops out of the dialog when that button turns off.
- In a narrow window, the Overlay tab of Compare lays the two pages exactly on each other; one no longer sits lower.
- In the desktop app, a Studio file tab shows its whole name when the tab bar has room, also at 1000 px and less (#619).

### Changed

- Version compare lays both versions out at the Studio's device width, scaled to fit, as Compare under a turn does.
- The declared Rust floor is now 1.92, because a test dependency needs it; CI checks that version on every code change.
- Each finished turn is one card with a page preview, Compare, Undo and a menu; mark two turns to compare them (#620).
- Settings, onboarding and the Studio drop hints about file names, local storage and reply times; the rest are shorter (#606).

## [0.2.0-beta.91] - 2026-12-16

### Fixed

- Primary, ghost and selected buttons and cards show a focus ring again when reached with Tab.
- The Queue button, Uninstall and Delete buttons and the deck bar while presenting also show a focus ring on Tab.
- At phone width, Tab no longer stops on the hidden chat resizer; on Media, it no longer stops on a hidden file input.
- A design system's name, a long folder path and German Settings labels no longer get cut in narrow windows.
- In narrow windows, Settings rows, Design system tabs and a turn's Done line wrap instead of running out of their box.
- A cut project kind, folder path, file tab or Studio design system name now ends with "…" instead of a half letter (#595).
- At phone width, Tab no longer leaves an onboarding field hidden under the buttons at the bottom.
- `od export --look` outside an agent turn fails at once, before any render, so a failed render cannot hide why.
- An agent turn starts without waiting for the whole disk to sync; `od project duplicate` waits for a slow copy (#588).
- A refused Redo this turn now says it could not redo the turn, not that it could not undo it (#596).

### Changed

- The app's UI code is half the size (15.7 MB to 7.6 MB), so updates download less (#579, #583).
- The desktop app binary has no symbol table, about 20% smaller on disk; crash traces lose function names (#580, #583).
- Two unused Rust dependencies are gone, and CI now fails on a new unused dependency (#582, #583).
- The UI's state code is its own crate, so a release UI build takes about 12% less time and its tests build without Leptos (#581, #584).
- The UI is four crates built side by side, so a release UI build takes about 29% less time (#581, #586).

## [0.2.0-beta.90] - 2026-12-10

### Highlights

- **More room for the design.** One Studio bar holds the tabs and preview tools; Desktop lays the page out at 1280 and scales to fit (#571).
- **A new brief box on Home.** Pick the type in tabs on the box and start from one picker; recent work shows its state (#576).
- **A status on every project card.** Each card shows Done, Running, Needs you or Failed; one row of filter chips gives the counts (#575).
- **Undo stays out of your project.** Undo data lives in Contour's data folder, not in your project folder; files over 25 MB are not copied (#572, #573).

### Changed

- Home puts type tabs on the brief box, one Start from picker, whole example cards, and recent work with its state (#567).
- Studio puts tabs and preview controls in one bar, hides Files for three files or fewer, and scales Desktop from 1280 to fit (#566).
- Projects shows a status chip on every card, the brief on covers without a page, and one row of filter chips with counts (#568).
- Projects: Import ZIP and Open folder sit under Import ▾, Select is in a card's ⋯ menu, and Recently viewed is the Last opened sort (#568).

### Fixed

- A card's ⋯ menu near the bottom of the window opens above its button again, not below the window (#568).
- Esc in a dialog opened from a menu (file row, Files +, conversation, Home +, Export) puts the focus back on the menu button (#561).
- Token export no longer reads a `:root:not(.dark)` block as dark mode (#541).
- Set status no longer erases a design system's unreadable `metadata.json`; it says the file cannot be read (#541).
- The accessibility check no longer reports browser-sized fields, buttons and selects, or well-spaced small controls, as small tap targets (#542).
- The command palette, quick switcher and image preview keep keyboard focus inside; arrow keys now move through every menu (#558).
- Preview screenshots keep images, backgrounds, canvas, fixed and sticky bars and the page background, sharp on Retina screens (#557).
- Phone and Tablet previews keep 390×844 and 820×1180 at any window, zoom above 100%, show their size and clear the side-chat button (#559).
- Undo data now lives in the data folder, not your project folder; files over 25 MB are not copied (#565).
- A Redo that changes nothing because every file was edited since keeps the turn undone and says so (#569).
- Find in project lists files in natural order, as the Files tree, and each result row shows its match, also after the query changes (#569).
- The Vietnamese UI says cuộc trò chuyện, bình luận and phiên bản where it still said conversation, comment or version (#569).
- Figma Variables export keeps token references in shadows and other text values; import reads them back as references (#569).
- Show in preview no longer outlines the wrong table row when a table leaves out its tbody or tr tags (#574).
- Undo of a turn with a file over 25 MB no longer locks the turn when the other files were edited since (#565).
- An old `.checkpoints` folder with an unreadable saved file no longer turns off Undo for new turns (#565).
- Find's Show in preview outlines only the element that holds the match, or none, when the page's parser moves tags (#563).
- The accessibility check no longer freezes the app on long pages: 16,000 tap targets take under a second; a rule stopping shows 25+ (#564).

## [0.2.0-beta.89] - 2026-12-07

### Highlights

- **Undo a whole agent turn.** One click puts back every file the turn added, changed or deleted; files you edited since are kept (#537).
- **Compare versions before you restore.** Side by side, overlaid, or as a source diff (#533).
- **Find in project.** Cmd/Ctrl+Shift+F searches every file's text, ignoring case and accents (#534).
- **Faster big imports and deck exports.** A 4,900-file ZIP imports about 3× faster; a 40-slide PPTX exports about 2× faster (#531, #532).

### Added

- Undo this turn: put back every file an agent's turn added, changed or deleted, then Redo; files edited since are kept and listed (#537).
- Design system tokens export as DTCG, Tailwind v4/v3 or Figma variables, and DTCG or Figma variables import back (#536).
- Find in project: Cmd/Ctrl+Shift+F searches every file, ignoring case and accents, opens the matching line or shows the element in the preview (#534).
- Lint checks the rendered page's accessibility: contrast, missing names and alt text, heading order, small targets, per slide in decks (#535).
- Versions can be compared before a restore: side by side with linked scrolling and slides, overlaid, or as a source diff (#533).

### Changed

- Large ZIP imports and new files are written faster: a 4,900-file import takes about 1.1 s instead of 3 s on a Mac (#531).
- PPTX and image exports of a deck capture slides in up to four tabs: a 40-slide deck takes about 2 s instead of 4 s (#532).

### Fixed

- Deck exports no longer catch a slide midway through a transition its own script starts when the slide shows (#538).
- The Projects page no longer stalls chat saves every 5 s: its status check reads two indexes instead of every message and run event (#530).
- A Finder ZIP of a folder opened in Contour imports; reserved or too-long names are refused in your language (#520).
- A damaged agent-cli-env.json is no longer overwritten by the next Settings save, which deleted every stored agent API key (#521).

## [0.2.0-beta.88] - 2026-12-06

### Highlights

- **History tells the agent's pages from yours.** A page the agent wrote is labelled AI, and the page on disk is the current one (#515).

### Fixed

- The Live dashboard template no longer calls itself a Live Artifact, a feature Contour removed (#516).
- History labels the agent's page AI, not Manual, marks the page on disk as current, and Helix numbers its four slides right (#515).

## [0.2.0-beta.87] - 2026-12-04

### Highlights

- **MP4 export is three times faster.** An 8 s 1080p film takes 8 s instead of 26 s (#505).
- **Exports start at once.** One Chrome stays warm for a minute: a 10-slide PDF takes 0.27 s, not 1.1 s (#506).
- **An agent's edit is never lost.** Edits made during Restore, Manual edit or Save are kept in History (#502).
- **Deleting a project stops its agents first.** Nothing keeps writing into the folder moved to the Trash (#497).

### Changed

- Exports reuse one Chrome kept running a minute: a 10-slide PDF takes 0.27 s instead of 1.1 s, PPTX 1.2 s, not 2.3 s (#506).
- MP4 export captures frames in up to four browser tabs at once: an 8 s 1080p film now takes 8 s instead of 26 s (#505).

### Removed

- The Projects board view, the first-design hint, the brand font banner, Home's typed placeholder and the JSX exports; `.jsx` previews stay (#499).

### Fixed

- An export whose page never loads no longer makes another export running at the same time fail a minute later (#508).
- An agent's edit to a page made during a Restore, Manual edit or Save is kept in History or refused, never silently overwritten (#502).
- Deleting a project now stops its running agents first, so none keeps writing into the folder moved to the Trash (#497).
- Leaving the Studio while its tab bar was measuring no longer panics the page (#498).
- A message sent while a new project's Studio is still opening no longer stays on "Starting the agent…" after its turn ends (#496).

## [0.2.0-beta.86] - 2026-12-03

### Highlights

- **Deleted projects and files go to the system Trash.** Put them back from Trash or the Recycle Bin (#487).
- **The editor never saves over a newer file.** Markdown and sketches offer Reload or Save anyway, or keep an unsaved copy (#484).
- **Desktop File and View menus.** New Design, New Conversation, Import ZIP, Back and Forward, with their keys (#486).
- **Search ignores accents and case.** `cai dat` finds Cài đặt in the palette, Projects and Templates (#488).

### Added

- The desktop menu has File ▸ New Design (⌘N), New Conversation (⇧⌘N), Import ZIP…, and View ▸ Back and Forward (⌘[ / ⌘]) (#486).

### Changed

- Deleted files, folders and projects go to the system Trash or Recycle Bin; with none, Contour asks before deleting permanently (#487).
- Studio dialogs keep the keyboard inside until closed and, when opened from a button, return focus to it; more menus close on an outside click (#468).
- Exporting the same motion film again as MP4 downloads the earlier render at once instead of capturing it again (#459).
- The README demo, screenshots and docs show beta.86: desktop menus, delete to Trash, editor conflicts, removed features (#489).

### Removed

- GenUI surfaces, Crystallize and Live artifacts are gone; their old data stays on disk, unread, and old plugins naming them still run.
- Eleven agent CLIs tested only by recordings are gone; Settings names a retired agent and asks for another, leaving the config untouched.
- Ten media providers and Tavily research are gone; MiniMax speech stays, and their saved keys stay in the file, unused.

### Fixed

- Search ignores accents and case: `cai dat` finds Cài đặt in the palette, Projects, project search and Templates (#488).
- Tables in chat have borders, keep words whole and scroll in their own box; quotes show a bar (#488).
- At the narrowest desktop window the Studio keeps chat and preview side by side (#488).
- Long tab names show what tells them apart, files list 2 before 10, Home pickers end with an ellipsis, Settings translates reasoning levels (#488).
- An idle Home stops typing its example brief, so it no longer keeps the CPU busy (#488).
- Markdown and sketch autosave no longer overwrites a newer file; the editor offers Reload or Save anyway, or keeps an unsaved copy (#484).
- A PNG of a page taller than 20,000 px keeps the whole page, scaled to fit; the export toast names any scale or cut (#480).
- Both PowerPoint exports keep each slide's speaker notes in its notes page (#480).
- Failed deletes, comment changes, MCP sign-out and task cancels now say so, and a refused comment change shows the stored state again (#483).
- Refused ZIP imports and uploads explain the reason fully in the interface language, keeping file names and limits (#483).
- Duplicating a large project takes seconds, shows Duplicating… until done, lists the copy only when complete, and no longer delays quitting (#481).
- A chat with a very long reply downloads its text once instead of twice; chats stored before open as they did (#481).
- ZIP import skips macOS __MACOSX and .DS_Store files, project names drop control characters, and a failed Claude turn shows one error (#481).
- An unreadable media-config.json or MCP token file is never overwritten; saving answers an error and the stored keys stay (#478).
- A refused settings save from the model picker or palette shows an error, and every page names an unreadable settings file (#478).
- Skill names, triggers and example prompts with quotes or colons read back as written, without stray backslashes (#474).
- Importing memory files keeps their type when saved with a BOM or under `metadata:` (#474).
- Quitting or updating while a run is still being recorded keeps its data folder locked until Contour has exited (#470).
- A comment whose slide was replaced stays where its pin showed instead of jumping to another slide (#466).
- Settings marks the first section when it opens before its settings arrive, not the last one (#461).
- End a turn after an internal error, keep finished turns finished after a restart, and leave the first turn alone when a message is resent (#458).
- Treat names like Straße.html and STRASSE.html as one file on every OS, as macOS does (#454).
- Tooltips show in one layer above the app, so the collapsed sidebar and the tab bar no longer cut them (#436).
- Deleting, renaming or moving a project file never reaches a folder outside the project when an agent swaps a folder for a link meanwhile (#455).
- Writing over a page keeps its previous text, closed page histories are hidden instead of deleted, and an unreadable app-config.json is never overwritten (#460).
- A web page can no longer make Contour check agent CLIs or keep preview access open by loading its address (#464).

## [0.2.0-beta.83] - 2026-12-01

### Fixed

- A design's fonts and scripts load only in its own preview, and project pages opened through `/files/` run sandboxed (#429, #430).
- The collapsed sidebar no longer shows a sideways scrollbar, and the file tab bar no longer shifts when swiped (#422, #423).
- Screen readers hear the highlighted result in the command palette and Go to file, and card titles no longer skip a heading level (#427, #428).

### Changed

- The README's Privacy section says what Contour downloads: only a video link you paste, with yt-dlp.
- Updated 19 Rust dependencies, including rusqlite 0.43, nix 0.32, quick-xml 0.42 and gloo-net 0.8 (#421).
- Removed the Messages bell: run results show in the chat, on project cards and on Automations, which now says why a routine's last run failed.
- The README demo and screenshots show the app without the bell; Features and Troubleshooting explain pasting a video link as a Motion reference.

### Fixed

- A run that starts and ends between two checks now plays its sound, and a short sound no longer cuts off a longer one.
- A video link download that outlasts the agent's shell keeps running: the same `od media reference` command waits for it instead of downloading again.

## [0.2.0-beta.82] - 2026-12-01

### Changed

- Motion design delivers a film for a reference video and edits one element of a film in place; web-clone no longer prompts for the keychain.
- The README, its demo and screenshots, and Getting started are rewritten for the current app: brief, comment, edit, export.
- `od media reference` takes a pasted video link: Contour downloads it with yt-dlp, fetching a checksum-verified yt-dlp once when none is installed.

### Fixed

- A scenario `until` with a missing side, such as `iterations >= 3 ||`, is now a syntax error that `od plugin validate` reports.

## [0.2.0-beta.81] - 2026-12-01

### Changed

- Deck thumbnails and project covers load only near what is shown and unload far from it, so long decks and project lists use less memory.
- Contour asks only for running and recent runs, and every poll pauses while the window is hidden; terminals load on first use (#402).
- The app opens faster: start-up work runs in parallel, finished runs are not read again, and the agent list is kept between requests (#398).
- Every page header shares one layout, and a card's kind shows as an icon with text instead of a badge. (#401)
- Skills show the name typed when they were made, and their category chips fold into eight groups on one row. (#401)
- Below 1200 px the sidebar starts as icons unless you chose otherwise; small icon buttons are at least 24 px. (#401)
- Project cards keep their actions in one ⋯ menu and show a status only when it needs a look; Home shows the same cards. (#403)
- Library pages use the same tabs: Personal before Official, filters as chips, and Templates' device and industry in one Filters menu. (#403)
- MCP servers save as you edit them in Integrations, media providers move to Media, and Automations lists routines before its form.

### Fixed

- Studio shows one result line per finished turn, at most three next steps, and groups preview tools under Edit, zoom and More menus.

## [0.2.0-beta.79] - 2026-11-30

### Added

- Messages moved behind a bell beside search in the sidebar, with an unread count; its popup lists the latest runs and opens their project (#397).

### Fixed

- Comments on deck slides stay on their slide after Restore, undo, an agent's turn or an outside edit reorders the slides.
- A comment typed on a deck slide lands on that slide when sent after a Restore or agent reorder; pins follow while the agent writes.
- Contour's MCP server now exits after 30 idle minutes and follows the app to its new port after a restart (#390).
- A hidden or idle window no longer uses CPU: polls, animations and the design pause, and finished-run sounds no longer pile up (Fixes #389).
- Select boxes on Media and Projects cards share one round style and show only on hover, focus or while picking (#396).
- A finished Claude run ends as succeeded instead of failing after 10 silent minutes; long commands are no longer stopped as hung (Fixes #391).

## [0.2.0-beta.78] - 2026-11-29

### Added

- Deck slides move by dragging a thumbnail or from its menu, without the agent; History names each manual edit and its slide.
- While Claude writes a file, the chat and the empty preview show its name and size so far instead of "Thinking".
- Home's template gallery has a search box, purpose chips and three templates suggested from the brief; deck cards show short names.
- Claude looks at a picture of its own render before finishing a turn and fixes visible defects once; the picture never enters the project (#377).

### Fixed

- A design named after its content beside older pages no longer warns "No entry file found"; the newest page the run wrote becomes the entry. (#385)
- Model pickers list current models for every agent CLI, Fable for Claude Code, Gemini CLI aliases, and Claude Code effort levels.
- Home opens on your designs once you have some; Export on a Motion film offers MP4 and reuses the unchanged film; export names drop "…".
- Settings is two columns: each section's title and note sit above its content instead of in a third column.
- A duplicated project is named "Copy of …", numbered when taken, keeps every page's version history, and opens ready to rename (#379).
- A deck stays on the slide shown after an image upload, a text edit or a restored version; the presenter opens on that slide.
- Editable PPTX keeps the deck's real font, one-sided borders, list bullets and the page language instead of `-apple-system`, closed frames and en-US.
- First-run setup keeps Continue in view on short windows (#376).
- Comments stay on their slide after Restore, undo or an agent reordering a deck; the comment being typed follows a moved slide.
- A comment added on the preview says it goes with your next message, with a Send button; comment mode turns off once it is sent.
- Saving an export over an existing file writes a new copy first, so a failed save keeps the old file whole (#371).
- A memory config.json that cannot be read now turns memory off, and Settings ▸ Memory says so.
- Official deck templates no longer end the first turn with a P0 lint; untagged slides in a deck with its own theme are P2.
- A comment like "add a tagline above" now adds a sibling element instead of putting the tagline inside the selected one.
- The agent runs `od lint` on the HTML it wrote and fixes every P0 before ending its turn.

## [0.2.0-beta.77] - 2026-11-28

### Fixed

- Copying a design system twice at once makes two copies, and setting its status or uploading assets never leaves a file half written.

## [0.2.0-beta.76] - 2026-11-28

### Fixed

- Deleting a skill, plugin or design system that is a link removes only the link, and a delete cut short finishes on the next start.
- Save anyway on a skill override deleted outside Contour keeps the bundled skill's mode and side files.
- Installing a plugin or skill, Replace from source and Restore keep the copy when Contour quits halfway; the next start finishes or undoes it.

## [0.2.0-beta.75] - 2026-11-27

### Changed

- The sidebar groups its pages and ends in one Settings button holding theme, language, shortcuts and help; "Local mode" is gone.
- Settings ▸ Memory warns when MEMORY.md cannot be read, and no memory reaches a chat until the index is saved again.

## [0.2.0-beta.74] - 2026-11-27

### Changed

- Side chat opens from a round button at the preview's bottom right instead of a tab; closing it keeps your typing and its answer.

### Fixed

- Settings ▸ Memory never reads or writes through a link an agent planted, and never waits on a FIFO.

## [0.2.0-beta.73] - 2026-11-27

### Fixed

- Installing or replacing a skill or plugin, and copying one to Claude Code, never writes through a link an agent planted.

## [0.2.0-beta.72] - 2026-11-27

### Fixed

- Skill and DESIGN.md saves never write through a planted link, over an agent's change, a deleted skill or a look-alike one; typing stays.

## [0.2.0-beta.71] - 2026-11-27

### Fixed

- Saving a skill, DESIGN.md or the memory index never overwrites a newer change; Reload or Save anyway, and your typing stays.

## [0.2.0-beta.70] - 2026-11-26

### Fixed

- Review and replace keeps Replace in view and the focus after a failure; Save warns when the skill changed under the form.
- Installing a skill again keeps the replaced copy for Restore; a failed replace keeps it too, and deleted skills stay deleted after a crash.

## [0.2.0-beta.69] - 2026-11-26

### Added

- From agent CLI flags imported skills that differ from their source; review both SKILL.md files, replace, and restore the previous copy once.

### Fixed

- Copy to Claude Code marks every invisible Unicode character; template previews and craft sections no longer wait on a FIFO.

## [0.2.0-beta.68] - 2026-11-26

### Fixed

- Copy to Claude Code marks hidden characters in SKILL.md; Library lists no longer wait on a FIFO or read oversized files.

## [0.2.0-beta.67] - 2026-11-26

### Changed

- Copy to Claude Code first shows the skill's SKILL.md and files, and refuses a skill changed since; a missing description only warns.

## [0.2.0-beta.66] - 2026-11-25

### Added

- Copy to Claude Code on a Personal skill (desktop app) puts it in ~/.claude/skills, never over one there; the web app shows the command.

## [0.2.0-beta.65] - 2026-11-25

### Fixed

- Buttons that open another page (quick menu, Generate, Use, the Settings chip, /mcp) no longer throw an error while leaving.
- Cancel and × in the New project, project instructions and Link local code dialogs no longer throw an error while closing.

## [0.2.0-beta.64] - 2026-11-25

### Added

- Each turn lists the skills its agent got and warns when an @ skill is gone; Your usage counts turns with a skill you picked.

### Fixed

- 'Installed skill' row shows only under Save as skill turns and personal skills (#331).

## [0.2.0-beta.63] - 2026-11-25

### Fixed

- Save as skill stays hidden in every conversation of a project once saved, and its Use and Open row survives a reload.
- From agent CLI locks a built-in skill name in any letter case, and picks nothing until your skills have loaded.
- A folder typed as ~/… works for linked folders, Import folder and project locations, and ~\… in Install from folder.

## [0.2.0-beta.62] - 2026-11-25

### Added

- After Save as skill, the turn offers Use @skill and Open skill, and the new skill is in @ and suggestions right away.
- From the second finished page, the next-step card offers Save as skill until you save or dismiss it.
- Skills without triggers, such as ones from agent CLIs, are suggested when the prompt names their id's words.

### Changed

- Skills have their own item in the sidebar, above Plugins; old /plugins?skill= links still open the skill.
- Save as skill in the + menu says why it is off.
- Library > Skills opens on your own skills when you have some, and offers to import skills found in agent CLI folders.
- Install from folder accepts paths starting with ~ and shows what is wrong right under the path.

### Fixed

- Library dialogs keep keyboard focus inside while open, close with Esc, and return focus to the button that opened them.

## [0.2.0-beta.61] - 2026-11-24

### Added

- Import skills from Claude Code, Codex, Gemini and OpenCode skill folders in Library > Create > From agent CLI.

### Changed

- Install from folder puts a folder with only SKILL.md into your skills, not your plugins.
- From agent CLI does not let you pick a skill whose name is built in, and says where to add skills when none are found.

### Fixed

- The Create dialog's mode tabs no longer run off narrow windows.

## [0.2.0-beta.60] - 2026-11-24

### Fixed

- Finalize, Continue, lint, media retry, form answers and Save as skill no longer send or clear your draft's files, @ chips and attached comments.
- Retry of a Save as skill turn after reopening the project sends the full instructions again, not just its name.

## [0.2.0-beta.59] - 2026-11-24

### Added

- Save a Studio project as a personal skill from the "+" menu; `od skill install` installs a skill folder with its files.
- Skill suggestions understand common Vietnamese topic words and cover decks, dashboards, onboarding, video, posters, resumes and logos.

## [0.2.0-beta.58] - 2026-11-24

### Added

- Suggest up to two skills under the composer from words in the prompt that match their triggers; click to mention one.

### Fixed

- Keep a page's history and comments when an agent renames, moves or deletes it by a name differing in case or Unicode form (#311).
- Show, restore and edit a page's own history, and keep comments on it, when an agent names it in another case or Unicode form (#318).

### Fixed

- Treat names differing only in case or Unicode form as one file on every OS; changing a folder name's case works on macOS (#307).
- Open the right page after importing a ZIP whose folder is spelled in two cases, like `A/` and `a/` (#309).
- Refuse installing a plugin whose id differs only in case from an installed one, instead of deleting it (#308).

## [0.2.0-beta.56] - 2026-11-23

### Fixed

- Upload every file attached in the chat even if the Studio is left while the first one uploads (#300).
- Save and attach a drawing even if the draw tool closes right after Attach (#300).
- Save text typed in the preview right after it reloads even if the Studio is left before editing is ready (#302).
- Show bundled skill examples with their styles, charts and animations in the preview; they no longer load Tailwind, GSAP or Chart.js from a CDN (#301).
- Animate bars, wipes and stacked fades in the bundled video skill templates as GSAP does; some started early or stopped part way (#304).

## [0.2.0-beta.55] - 2026-11-23

### Fixed

- Keep deck controls off slide pictures in PowerPoint and image exports when the deck's wrapper sets `opacity`, `z-index` or `isolation` (#297).

## [0.2.0-beta.54] - 2026-11-23

### Highlights

- **Editable PowerPoint keeps icons.** Sprite icons keep their shape and colour, and text no longer sits on top of the icon before it.

### Fixed

- Keep sprite icons (`<use href="#id">`) and their colour in the editable PowerPoint export; they came out empty (#293).
- Update `url` to 2.5.9, which fixes a stack overflow on nested `blob:` URLs (RUSTSEC-2026-0592) (#295).
- Start a text box after the icon that opens its line in the editable PowerPoint export, instead of over it (#294).

## [0.2.0-beta.53] - 2026-11-21

### Highlights

- **Gemini CLI as an agent.** Contour finds `gemini` on your PATH and runs it in a project like the other agents.
- **Deck PDFs match the slides.** Every bundled deck prints one full-size slide per page, with its layout, text and colours.
- **Remix brings the whole template.** The styles, scripts and pages a template uses come into the new project with their names.
- **OpenCode 2 works.** It writes in the project folder and its thinking shows in the chat.

### Added

- Add Gemini CLI as an agent: Contour finds `gemini` on your PATH and runs it over ACP (#280).

### Fixed

- Print each deck slide on one PDF page and capture every slide, fixing extra pages and blank slide images (#287).
- Bring a template's `assets/` files into a project made with Remix; 10 decks and dashboards opened without styles or scripts (#286).
- Keep file names exact when using a saved template, so pages still find their styles (#288).
- Print every slide of a bundled deck template to PDF as it looks; 14 of 47 lost layout or text (#285).
- Fill each PDF page with its slide; decks were printed at two thirds of the page (#283).
- Keep a deck's background and text colours in the editable PowerPoint export (#283).
- Fail the `od doctor` agent check when the chosen agent is unknown, instead of passing on Claude Code (#280).
- Check the asked daemon's data folder and agent in `od doctor --daemon-url`, not this shell's (#280).
- Show "Stopped" on the Home card of a run stopped by quitting, like its turn (#284).
- Say Check setup looks only at Contour's project folders; your agent CLI may still ask for Documents (#284).
- Continue a chat with an ACP agent that cannot reload sessions by resending the conversation (#280).
- Daemon log lines from background tasks now carry the request id, so diagnostics find them (#274).
- OpenCode 2 works and writes in the project folder, and its thinking shows in the chat.
- Every agent run logs a start and an end line under its run id.

## [0.2.0-beta.51] - 2026-11-20

### Highlights

- **Suggestions from the agent.** Each finished turn ends with up to three next steps for what it just made.
- **Quit asks first.** Contour says how many agents are running before ⌘Q or Restart stops them.
- **Exports never hang.** A stuck page or a closed Chrome now fails within a minute; export again.
- **Check setup.** Settings ▸ About ▸ Check setup (or `od doctor`) finds what is missing and says how to fix it.

### Added

- Add `od doctor` and Settings ▸ About ▸ Check setup: checks agent CLIs, Chrome, ffmpeg, data folder and disk (#271).
- Show a Ref id in export and run errors; diagnostics put that request's log lines first (#271).
- Rewrite the README, add a Vietnamese README and docs/STATUS.md (#267).

### Changed

- Take the chips under a turn from the agent's own next steps, plus a Fix chip for lint findings (#265).
- Add chips and examples under what you typed instead of replacing it (#265).
- Ask before quitting or restarting while agents run, and show how many would stop (#263).
- Label a turn stopped by quitting "Stopped" and keep its files (#263).

### Fixed

- Fail exports within a minute when the page never finishes loading or Chrome quits, instead of waiting forever (#270).

<!-- changelog-lint: stop -->

## [0.2.0-beta.50] - 2026-11-19

### Fixed

- macOS: the app in the `.dmg` and in the update is now signed ad-hoc with its resources sealed, not only linker-signed, so macOS keeps "Allow" for Documents and other privacy prompts instead of asking on every agent run. macOS still asks once after each update, as each version is a new app to it. An agent test that times out on a Mac now says macOS may be waiting on a permission dialog, instead of advising to update the agent. Troubleshooting is titled with the current Gatekeeper wording ("“Contour” Not Opened").
- PDF, PNG, JPEG, WebP and PPTX exports show the page as it looks once its entrance animations end. A headline that faded or slid in was missing from the PDF and faded in the PNG; each slide of a deck is now taken after its own animations too, and so are animations inside web components (open shadow roots) and frames. Animations that never end are held still. MP4 films still play CSS animations frame by frame.

## [0.2.0-beta.49] - 2026-11-18

### Fixed

- A design started from a bundled template (27 skill templates such as the article, card, deck, poster and résumé examples, and the Urdu design system) no longer links Google Fonts, so the preview shows no blocked-font notice and the exported HTML uses the same system fonts as the preview, PDF and PNG. Chinese text falls back to PingFang SC, Hiragino Sans GB or Microsoft YaHei (Songti SC or SimSun for serif), Urdu to Jameel Noori Nastaleeq.

## [0.2.0-beta.48] - 2026-11-18

### Fixed

- The agent is told to use system fonts, not web fonts: the preview, PDF and PNG load nothing from the network, so a linked web font (Google Fonts, for one) showed there as a substitute while the exported HTML loaded it. A page that still links web fonts now says so above the preview. This also covers Inter from rsms.me and `@fontsource` packages on jsDelivr or unpkg.
- Home: the design system and template pickers show "No design system" and "Default template" in full in a 1440 window, instead of cutting them. In Vietnamese, where "Không dùng design system" can still be cut, hovering the picker shows it whole.
- An API key saved in a window that still shows the provider another window has since replaced no longer keeps that other provider's model; the provider's default model is used until one is picked. A host changed in the window that shows the provider still keeps the model.
- Two windows picking a working folder at the same moment both keep their folder among the recent ones.
- Design system ▸ Set default, clicked again or while another save of the window is still on its way, is kept when the panel is closed right after; it no longer showed as saved and came back after a restart. A working folder picked just before leaving Home is kept among the recent ones.
- Settings no longer flash back to an older value (the theme, for one) while a save from the same window is still on its way and another save or a project location change follows it.

## [0.2.0-beta.47] - 2026-11-18

### Fixed

- A second window, opened before a change in the first, no longer puts back the model the first one picked for another agent, the API provider's model or other fields, or a recent working folder; a save now changes only the fields it edited inside these settings too. An API key typed in a window is saved with the provider and host that window shows, even when another window changed them since.

## [0.2.0-beta.46] - 2026-11-18

### Fixed

- Design system ▸ Kit: an uploaded asset whose name cleans to one already in the kit (`🎨.png` then `🖼.png`, both `_.png`; `logo chính.png` then `logo-chính.png`) is kept as a new asset (`_-1.png`) instead of replacing the first while saying "Uploaded.". A file sent again under the name it was first sent as still replaces it, in a copy of the design system and in its archive too. Assets uploaded before this version count as sent under the name they have on disk: `logo-chính.png` sent to a kit that already holds one replaces it, even if that one was sent as `logo chính.png`.
- Settings saved in a second window or tab, opened before a change in the first, no longer put back what the first one changed (theme, permissions, language, the API provider as the agent, notifications, the default design system); each save now sends only what it changed. Clearing the default design system now also sticks after a reload.

## [0.2.0-beta.45] - 2026-11-17

### Fixed

- macOS: when Chrome cannot start, the export error again says why (the browser's own message), even when the second start loses it.

## [0.2.0-beta.44] - 2026-11-17

### Fixed

- macOS: a Chrome that macOS starts late, after Contour gave up waiting for it (20 s) and started its own, no longer keeps running unseen in the background; it is ended when it comes up, or at the next export if Contour quit meanwhile. That fallback Chrome now always has its full 30 s to start, where it could be left about 7 s and fail with "started but did not show the page within 90 s".
- macOS: cancelling an MP4 render, closing an export before it finishes, or quitting Contour while macOS is still starting the export's Chrome no longer leaves that Chrome running in the background once it comes up; it is ended at once, or at the next export after a quit. When macOS fails to start Chrome right away, the Chrome Contour then starts itself gets its two tries again.

## [0.2.0-beta.43] - 2026-11-17

### Fixed

- macOS: exporting (PNG, PDF, MP4, editable PPTX) works again with a Chrome that was installed but never opened from Finder (for example with `brew install --cask google-chrome`); it waited 90 s and failed with "started but did not show the page", because macOS held the browser until someone approved its first launch. Such a Chrome now starts as Contour's child, and so does any Chrome macOS does not start within 20 s, so how Chrome is started no longer fails an export.

## [0.2.0-beta.42] - 2026-11-16

### Fixed

- macOS: exporting (PNG, PDF, MP4, editable PPTX) no longer makes macOS ask to allow Contour under Privacy & Security ▸ App Management, again after every update. The headless Chrome an export uses is now started by macOS itself, not by Contour, so what Chrome and Google's updater do to app bundles is no longer charged to Contour. A Chrome, Edge or Chromium set with `OD_CHROME_PATH` to a file outside an `.app` bundle still starts as before.
- Settings: saving the agent, preferences, notifications or another settings section right after changing the default project location (or from a second window opened before the change) no longer puts the old default location back, or drops a location just added.
- Media ▸ MP4 offers only motion projects, those with a HyperFrames composition, and renders the film where Motion keeps it (`motion-source/<film>/index.html`); it listed every project, so a page project ended in "The request was not accepted: HyperFrames HTML has no [data-composition-id] root", and a Motion project with no top-level page was not found. With no motion project, the tab says how to make one. A page that still reaches MP4 export (rewritten after the list loaded, or from `od export mp4`) is answered "This project is not a motion video" (in Vietnamese too), under the new error code `NOT_A_COMPOSITION`.

## [0.2.0-beta.41] - 2026-11-16

### Fixed

- Uploads: a file whose name is too long for the disk (over 255 bytes, about 85 Vietnamese letters) is stored under a name shortened to fit, keeping its extension, where the upload failed with "Try again" every time (QA-106). This holds for the Files panel, a comment's images, the composer, the Media library and a design system's assets. A name too long that the user typed (a template's file, a folder) is answered "The file name is too long", and a design system write the disk refuses (no permission, disk full) says so instead of "Try again". Design systems keep the Vietnamese letters of an asset's name: `màu.png` and `mẫu.png` are two assets, where both became `m-u.png` and the second replaced the first while the page said "Uploaded." (QA-107). Two files in one batch that would be kept under one name (ignoring case, and `mẫu` composed or decomposed) are refused, naming both, and so are two attached files when creating a design system. A design system asset whose name was shortened never replaces another: it takes `name-1.png`; deleting an asset uses its name as it is on disk. Names macOS sends decomposed (NFD) keep their accents everywhere, where each accent became `_`.
- Desktop: the file beside `daemon.lock` where the app records its URL is `daemon-app.url`, no longer `daemon.lock.app`, a name macOS takes for an app; the old file is still read while an older copy quits during Update now, and removed once the app records its URL. Troubleshooting explains why macOS keeps asking to allow Contour under App Management after an export that starts Chrome.
- Files: an image attached to a comment that lands after its Studio was left, and that the disk will not let the app delete, stays out of the project's files (and the ZIP) until the day-old sweep or the next quit deletes it; before, it became one of the project's files. Giving back the images of a page write that failed no longer holds every other request while it reads them, and an image another write took meanwhile is no longer deleted.
- Manual edit: when Apply runs twice with the same image and one write fails after the other put it in the page, the image stays the page's; before, it was left out of the ZIP and deleted when the Studio was left or the app quit. The same goes for an image a comment took, or a file written at its path, while the failed write ran.

## [0.2.0-beta.40] - 2026-11-16

### Fixed

- Files: writing, creating, uploading, replacing or deleting a file, or deleting a folder, no longer reports an error after it was done when the database could not let go of what it held at that path (draft images, comments, the entry page); that is logged, and a deleted page's history still closes. Renaming or moving a file or folder already gone outside the app answers "not found" even when `.file-versions` is a link, as deleting does.
- Files: an upload is all or nothing. When one file cannot be stored, or an image attached to a comment cannot be recorded as the draft's (the database held by another program), the files it already wrote are deleted before the error, so Try again no longer adds `shot-1.png` copies or leaves the image in the project (QA-105). Applying Library assets to a project checks every asset before copying any, and a Library upload, or a project made from a template, Remix or Chat to design that fails partway, leaves nothing behind.
- Design systems: uploading several assets is all or nothing when one is refused (not an image or font, larger than 20 MB): none is written, where the ones before it were kept. Accepting a revision that cannot write every file (or record the decision) puts the package back as it was and leaves the revision pending, so a Reject after it no longer leaves half the revision in the design system. When an upload of several files fails partway, only the files it stored that are still as it wrote them are deleted again: an image of a comment released because its page was left (before or during the upload), or a file replaced since, is left alone, so another upload that took its name no longer loses its file.
- Files: an image attached to a comment and not sent, or a file of an upload that failed partway, is told from a file put at its path later by its content, not its size and modification time. A file the user or the agent wrote over it (an unzip, `rsync -t`, `cp -p`, a save of the same size), or put there on a USB drive (FAT32) or on Windows within the same seconds, is no longer deleted when the Studio is left, the app quits, the day-old sweep runs or the upload is undone. Another upload waits for an upload of several files to finish (or be undone) before it takes a name. Design systems: when a decision cannot be saved after an accept, a file the agent changed since is left as it is instead of being written over or deleted, and an asset upload with a link planted at one of its names writes none of the files.
- Desktop: the start-up splash speaks the app's language, as the dialog that can follow it does; it said "Đang mở Contour…" to everyone (QA-104).

## [0.2.0-beta.39] - 2026-11-16

### Fixed

- Files: a page renamed to a name that is not a page's (`page.html` → `page.md`) and back keeps its version history; since beta.38 the next save wiped it. Renaming a file only in case (`a.html` → `A.html`) on macOS now renames it on disk too, not only its comments. A rename or folder move that fails partway (the version history or the database could not follow) puts the files back, instead of leaving the comments, draft images and entry page under the old name. Deleting the project's entry page (or its folder) clears it, so the next file at that name does not become the cover; deleting a file already gone outside the app closes its history too. Deleting a folder whose name has diacritics (`Ảnh/`) now also lets go of the comments, comment images and draft images under it. A `page.md` replaced outside the app after a page was renamed to it, then renamed back to `page.html`, no longer takes the old page's history; edited in the app (Files panel, a write) it keeps it. Renaming a link (or a file in a linked folder) is refused instead of renaming the file it points to, and a rename whose artifact sidecar cannot follow puts the file back under its old name, without moving a leftover sidecar of the new name onto it. Deleting, moving or writing through a link (as the agent's shell makes them) is refused too: deleting a link to a folder no longer deletes everything in that folder, and writing at a link no longer overwrites the file it points to. An artifact sidecar that is a link moves as the link. The project's own files are not written through a link either: `.open-design/project.json`, the version history (`.file-versions` or a page's folder in it, refused with an error before the page is written; an uploaded page is removed again), live artifacts (`.live-artifacts`), staged skills (`.od-skills`, the link is replaced by a folder), review decisions and the marks of reference and compare folders. A `page.md` replaced outside the app and then edited in the app no longer takes the old page's history back, and a write whose history cannot follow no longer reports the write as failed.
- Studio: deleting a file already gone outside the app, or renaming a file to the name of one gone outside the app, no longer keeps showing the comments the server let go. Images attached to a comment not sent yet are no longer listed in the Files panel or the agent's `list_files`. Back from the browser's back-forward cache, a Manual edit image not applied (deleted with the old session) no longer stays in the Image URL field; the field shows the page's own image again.
- Chat: at the end of the transcript, the last lines (the next steps) stay in view when the warning that the run did not write its page comes under the chat after the run ends, or when a panel under the chat (queue, chips) comes, or an image in a turn loads; before, they stayed hidden under the edge, with no Jump to latest. The side chat too. Like any scroll of the chat, keeping the end in view hides the Quote button over selected text (a panel under the chat coming or going); selecting again shows it.
- Versions: the history of a page deleted in the app (or replaced outside it while renamed to another kind) is no longer listed for the next page at that name, and none of its versions can be restored over that page; before, a restore overwrote the new page and kept no copy of it (QA-102). A restore now first keeps what the page holds in a version, so a change made outside the app since the last version is not lost. With `.file-versions` (or a page's folder in it) a link, deleting a file or folder, or writing, creating or uploading a file that is not a page, no longer reports an error after it was done (QA-103); deleting a file already gone answers "not found". A history that cannot be updated after a write or delete is logged instead of failing it. Restoring a version over a page that is not UTF-8 (the agent's shell wrote it in another encoding) is refused instead of overwriting it with no copy kept. A restore or a Manual edit whose new version cannot be recorded (the history folder read-only, a full disk) puts the page back as it was before reporting the error, so trying again does not apply the edit twice. Deleting a file that is not a page now removes the history a page left with it even when that history's manifest is broken; before, it stayed and the next file at that name could not be renamed to a page.

## [0.2.0-beta.38] - 2026-11-15

### Fixed

- Studio: images attached to a comment not sent yet are no longer listed in the prompt of Hand off to coding agent. A file whose content is replaced from the Files panel at the path of such an image is now the project's and ships in the ZIP. A Manual edit image whose Studio was left while its write failed is deleted at once instead of after a day; one the disk refuses to delete stays out of the ZIP until a later release or sweep deletes it.
- Studio: the Lint button shows again as soon as a page opens, and for each page switched to, with that page's result; since beta.34 it showed only after Reload preview or an agent turn, and a lint that failed no longer said so (QA-101).
- Studio: the images of comments now follow a rename or move of the image or its folder (`comments/` moved into another folder included): a comment sent keeps showing its image, and a comment being written can still be sent instead of failing with "file not found" (QA-099). Deleting a file now deletes the comments on it; before, they came back, pinned and attached to the next message, on any file later renamed, moved or uploaded to that name (QA-100). Deleting an image keeps the comments sent with it, without it, and takes it out of a comment being written. Files attached to the next message follow a rename and leave with a delete. The project's entry page follows its rename, and a page renamed to a name that is not a page's no longer hands its history to the next page at its old name.

## [0.2.0-beta.37] - 2026-11-14

### Fixed

- Studio: renaming or moving a file (or the folder it is in) from the Files panel now keeps its comment being written (note, images, element) and its Manual edit change not applied, under the new name; before, they were thrown away without a word (QA-097). The tab is renamed in place and stays shown; the pins of comments already sent follow the file too, where before they disappeared. A file renamed, moved or deleted outside the app (the agent, Finder) still drops its work not saved, and the Studio now says which file lost it.
- Studio: a comment being written on a deck slide that the agent then removed now shows on the slide shown, asking to pick the element again or Cancel; before, it could not be seen, sent or discarded, yet every way out asked about it (QA-098). A deck that grows back shows it on its slide again.
- Studio: images attached to a comment that was never sent no longer stay in the project: leaving the Studio (Leave, Back, another project), reloading or closing the page, and quitting or restarting the desktop app delete them, an image still uploading included; a comment sent just before leaving keeps its images. Until a comment takes them they are left out of the ZIP export, Library assets and Duplicate; images a crashed page left behind are deleted after a day (QA-096). An image uploaded in Manual edit and not written into the page is treated the same way. A comment draft open for more than a day in another tab loses its images to that sweep.

## [0.2.0-beta.36] - 2026-11-14

### Fixed

- Desktop: opening Contour while it already runs (the Dock, Finder, or a copy on a disk image or in Downloads) now shows the running window instead of a second copy that failed with "an od daemon is already running … use it (od --daemon-url …) or set OD_DATA_DIR…". Opening it again while the last copy is still quitting, or as Update now restarts it, waits up to 12 seconds for that copy to close. When `od daemon start` holds the data folder, the dialog says so and what to do, in English or Vietnamese as the app's language; the URL and folder go to the log. A copy started with its own `OD_DATA_DIR` still runs beside the app.
- e2e: `crates/od-ui/e2e/run.sh` no longer leaves `od daemon start` processes behind when a scenario crashes or the run is stopped.

## [0.2.0-beta.35] - 2026-11-14

### Changed

- Studio: a comment being written (its note, images and element) and a Manual edit change not applied now stay with their file when another file shows (a click, Ctrl+Tab, Cmd+1…9), and come back when it shows again; Apply writes only to that file. A comment whose element is gone by then keeps its note and images and asks to pick the element again. Leaving the Studio asks while any file has such work, and names the files. Cancel on a comment deletes the images uploaded for it from `comments/`; turning comment mode off keeps the comment for later.

### Fixed

- Studio: a comment on a deck is saved on the slide its element was picked on; before, it took the slide shown when Add was pressed, so a comment picked on slide 2 and sent from slide 1 (or after another deck was shown) landed on slide 1. The comment box shows only over its own slide. A comment being sent can no longer be sent twice or cancelled (which deleted its images) after a file switch.
- Studio: Add on a comment waits for an image still uploading (the box says so); before, the comment was saved without it and the image stayed in `comments/` with nothing pointing to it. An image that still lands after a comment is saved stays in the box for the next one. On a deck, picking an element on another slide than the comment being written no longer moves its note there unseen: the box says the comment is on slide N, with Go to slide N and Discard it.
- Desktop: closing the window (Windows, Linux) or quitting the app (macOS ⌘Q, Quit in the menu or the Dock; Windows File ▸ Quit) now asks first while any file has a comment not sent or a Manual edit change not applied, naming the files, as leaving the Studio does; before, the work was lost without a word. With nothing to lose the app closes as before; a window that does not answer within 3 seconds still closes.
- Studio and desktop: every way out now asks first while work would be lost, as leaving the Studio does: Restart after an update, File ▸ Open Folder, and the "Memory updated" toast's link to Settings; before, they dropped the work without a word. An image still uploading for a comment counts as work, so leaving no longer drops it unseen. Words typed into a comment while it is being saved stay in the box once it is saved; before, they were cleared. After the app restarted a hung page, quitting asks again while the page holds work; before, a late word from the old page could make it quit without asking.

## [0.2.0-beta.34] - 2026-11-13

### Fixed

- Studio: a comment being written on the preview (its note and attached images), a drawing on the preview and a speaker note being edited now stay when the agent or the folder watcher rewrites the file shown; before, the reload threw them away and left the image unused in `comments/` (QA-095).
- Desktop (macOS): Backspace where no text field has the focus no longer goes Back and leaves the Studio, in the app or in a design's preview; with the Vietnamese Telex input method each accent typed sent one. The Mac's delete key (Backspace) now closes a focused tab or terminal tab, as Delete does (QA-093).
- A field shown after the page loaded now takes the focus each time it shows: a second sketch text label, renaming a conversation, Home's "From folder" path; before, only the first one did, and what was typed went to the page. "From folder" no longer loses the focus after the first letter typed (QA-094).
- Studio: going to another file now clears the preview tools' state of the last one (Inspect changes, tweaks, Manual edit's pick); before, it stayed over the new file. A comment draft and a speaker note being edited are cleared on another file as meant, not only kept over a reload.
- Studio: Markdown typed or a sketch stroke drawn just before a reload, a closed tab or Back to another page is now saved; before, the last 0.7 s of work was lost (QA-090). Switching or closing a tab (Ctrl+Tab, Ctrl+W, Ctrl+1…9) while typing in a Markdown document or a sketch's text label no longer throws an error in the page, and the label being typed is kept (QA-091).
- Studio: in History, a version viewed before going to another file (a click, Ctrl+Tab, Cmd+1…9, Cmd+W, a tab closed) no longer shows over that file with a Restore that fails with "version not found"; the new file's live page shows (QA-089).
- Quitting, updating or restarting Contour no longer takes 5 s whenever a tab of the app is open (QA-092).
- Studio: an Office file whose text could not be read and a History list that could not load now have Retry; a History reload that fails keeps the versions shown instead of replacing them with the error, and switching file no longer shows the previous file's versions while the new ones load. A Markdown document or sketch whose save failed is saved again when its tab is closed.
- Desktop: a `target="_blank"` link or a button that calls `window.open` inside a web component (an open shadow root, as Shoelace or Lit build) now opens the system browser, as it does in a browser; before, nothing opened. A key held while a finger taps no longer opens three tabs between them; each press opens at most one.

## [0.2.0-beta.33] - 2026-11-13

### Fixed

- Closing a panel, a dialog or a menu, switching file or conversation, or leaving a screen while a request is still out no longer crashes the app: History, the file dialogs (delete, move, rename, new), image upload in a Markdown document, Copy under a turn, the folder dialog, the export menu, the side chat, the Text tool and Manual edit, speaker notes and Settings pages finish what was asked and update only what is still on screen. A side chat question, a brief sent from Home, a file dialog's deletes and moves, and a speaker note are now sent to the end even if the Studio is left meanwhile, and a sketch saves its last strokes when its tab is closed within the autosave delay.
- Home: the files attached to a brief are uploaded to the end even if Home is left meanwhile, and a file that could not be uploaded is now said in a toast on whatever screen is open; before, it was dropped without a word. Copying a screenshot no longer crashes the app when the Studio is left before the snapshot arrives, and a folder link that fails after its dialog was closed is said in the Studio.
- Studio: a project deleted from another tab or window is now known from the first call that finds it, by every pane at once (chat, preview, files, the phone's tabs, notices), and stays so on every screen of the app.
- Picking a file in the quick switcher (Cmd/Ctrl+P) or a command in the palette with the mouse no longer throws an error in the page.
- Studio: a text edit made with the Text tool that could not be written now stays on the page with one line saying so, Try again and Discard; Enter on the same text writes it too. Before, the preview reloaded and the typed text was gone, and the note said "No permission to write" twice (QA-087).
- Projects: a duplicate or delete that fails now says "Could not duplicate the project. Try again." or "Could not delete. Try again." instead of "Contour could not finish this. Try again."; renaming, folder import, project instructions, creating a project (Home, New project, templates, plugin authoring), saving a template, skill or automation, and memory say what failed the same way (QA-088).
- More actions that fail now say what failed, e.g. "Could not start a new conversation. Try again." or "Could not attach the screenshot. Try again.": conversations (new, rename, delete, linked folders), the composer's design system, steer and stop, design systems (create, copy, edit, delete, download), plugins and skills, templates, media and MP4 export, automations and their proposals, Settings saves and connection tests, MCP servers (adding one from the catalog too), the terminal, handoff, export, Report issue, uploads (Files panel, Markdown documents, comment images, manual edit images), a new sketch, attaching a screenshot, sketch or annotation to the chat, and revoking a remembered GenUI answer. A failure inside Contour no longer reads "Upload failed: Contour could not finish this. Try again."; a list or read-only panel that could not load still shows the reason under its own heading. A Claude Design ZIP import that fails inside Contour says "Import failed. Try again." instead of "Import failed: HTTP 500" (QA-081, QA-088).
- Studio: a Markdown file or sketch that could be read on a second try no longer keeps the "Could not read" banner over it, and a failed request whose reply is a proxy's web page or a stack trace shows a short reason instead of the raw page (the page goes to the browser console).
- Studio: a file Contour has no permission to read is reported as "No permission to read" (in the Lint panel and elsewhere), not as a write problem (QA-085); the preview frame shows a short page saying the file could not be read, with Reload preview, instead of the raw `{"error":…}` reply (QA-086).
- Studio: a Markdown document whose file could not be read now says "Could not read this document. Nothing was saved over it." with Retry, instead of a loading placeholder that never ends; a lint that failed inside Contour or behind a proxy reads "Lint failed. Try again." instead of the raw reply.
- Desktop (macOS): after the window gave up on a design that kept crashing it, View ▸ Reload loads the page again instead of saying "This page isn't responding" about the dead page, and a stopped preview no longer says it hung when it crashed. A crash of the page a restart just loaded now reloads it instead of leaving the window blank.
- Desktop (macOS): after the shell restarted a page that did not answer View ▸ Reload, WebKit's late word that the old page ended no longer reloads the new page a second time.

## [0.2.0-beta.32] - 2026-11-11

### Fixed

- Studio: in a project that is gone (deleted from another tab, or a wrong link), the preview frame now says "This project was deleted or the link is wrong." with All projects instead of "Nothing to preview yet", and on a phone the Files and Preview tabs are off instead of opening an empty screen; opening a file from the chat, the quick switcher or the palette keeps the phone on Chat too (QA-080).
- Studio: a sketch whose file could not be read now says "Could not read this sketch. Nothing was saved over it." with Retry, instead of opening blank and saving the next stroke over the earlier drawing (QA-084); a lint that could not run keeps its Lint button, which shows why and runs it again with Retry (QA-083).
- Studio: a call that fails inside Contour (for example "database is locked") now says what was not done and to try again, such as "Could not save the comment. Try again.", instead of "The daemon hit an error: database is locked (HTTP 500)"; no message shows an HTTP status any more (it goes to the browser console). This covers Design Jury, comments, new sketches, GenUI answers, duplicate, transcript export, the Files panel, versions, memory, session mode and the side chat (QA-081).
- Studio: a manual edit that could not be written now says "The edit was not applied", not only the daemon's reason (QA-082).

## [0.2.0-beta.31] - 2026-11-11

### Fixed

- Studio: in a project deleted from another tab, the preview, Files panel, Versions and side chat now close with the chat's "This project was deleted or the link is wrong.", as for a wrong link, and no toast or turn says "Not found: project not found (HTTP 404)", "Restore failed" or "Upload failed" (QA-079).
- Studio: on a phone-width window, a project deleted from another tab while the Files or Preview tab is shown now switches to the Chat tab and its "This project was deleted or the link is wrong.", instead of leaving an empty screen.

## [0.2.0-beta.30] - 2026-11-11

### Fixed

- Studio: a run stopped while it was still being prepared, then Contour quit right away, now always ends as "Stopped"; if the quit came just as the run took the Stop, the turn was told as cut off by Contour closing.
- Studio: in a project deleted from another tab, every other action on it (files panel uploads, new files and folders, rename, move, delete, ZIP and copy path; comments; Design Jury, memory and the side chat; save as template; manual edits and lint; sketches; versions; exports) now also switches the Studio to "This project was deleted or the link is wrong." instead of showing "Not found"; and an export whose Save dialog is closed no longer hides another export's error (QA-076, QA-075).

## [0.2.0-beta.29] - 2026-11-11

### Fixed

- Automations: pressing Add routine twice quickly (a double-click) saves one routine, not two that each run the prompt on the schedule; the button waits while the routine is saved, and the save finishes even if the page is left (QA-074).
- Media: a failed generation says which provider failed and why in words (`OpenAI returned an error: upstream exploded`) instead of the provider's raw JSON; a refused key (401, 403) has a Set up providers button for every provider (fal.ai, Grok, MiniMax, Leonardo…), in every language (QA-077).
- Media library: an image generated on the Media page is labelled "Generated", not "Uploaded"; files the user uploads keep "Uploaded" (QA-078).
- Studio: an export still running when the Studio is left (an MP4 takes half a minute) shows again on return, and pressing the same format on the same file joins it instead of rendering and downloading it a second time; its result shows when it ends (QA-075).
- Studio: in a project deleted from another tab, sending a message, attaching a file, the handoff actions or the project's event stream ending now switch the Studio to "This project was deleted or the link is wrong." with All projects, instead of "Reconnecting automatically…", "HTTP 404" and "check the agent in Settings" (QA-076).

## [0.2.0-beta.28] - 2026-11-10

### Fixed

- Desktop app on macOS: a design that crashes its page's web process twice within 10 s no longer makes the whole app panic and quit; the app opens the project with the preview stopped and the Studio says the design crashed the page, as beta.25 meant to. View ▸ Reload and a design hung in a dialog loop no longer read the page's address in a way that panics once its web process has ended (QA-073).

## [0.2.0-beta.27] - 2026-11-10

### Fixed

- Desktop app on macOS: "This page isn't responding" closes by itself once the page answers View ▸ Reload, instead of staying up after the page has reloaded; a Reload pressed on a question the page has just answered does nothing (QA-072).
- Desktop app on macOS: a page's `alert`, `confirm`, `prompt` or file chooser (`<input type="file">`) that is open when the page's web process crashes now closes by itself, as if cancelled, instead of staying up over the reloaded page.
- Desktop app: a design that queues thousands of short timers no longer keeps a finished click, key press or touch open for a key the user presses in the meantime. A touch in a design opens at most one browser tab however many fingers it uses, and once a finger is lifted only the tap's own click can still open one: a drag, a long press or a second finger elsewhere in the app leaves nothing open for a later key. A key let go between a tap and its click, which can come a moment later, leaves that click opening nothing.

## [0.2.0-beta.26] - 2026-11-10

### Fixed

- Desktop app on macOS: stopping a design that hangs the window (a dialog loop, or Reload in "This page isn't responding") no longer leaves the window white with ⌘Q and the menu dead until Force Quit; the app opens the project again with the preview stopped, as beta.25 meant to (QA-070).
- Desktop app: the Studio's "Preview stopped" notice now says why: the design kept opening dialogs, stopped responding, or crashed the page twice in a row, in every language (QA-071).

## [0.2.0-beta.25] - 2026-11-09

### Fixed

- Desktop app on macOS: a design that keeps calling `alert()` after its dialogs were blocked no longer freezes the window. After 50 refused dialogs within a second the app ends the page's web process, opens the same project again with that design's preview stopped, and says so in the Studio with a Run again button. View ▸ Reload (⌘R) reloads the page, asking first when a manual edit is not applied; for a page that does not answer within a second, a native "This page isn't responding" alert offers Wait or Reload, which stops the design's preview. ⌘Q quits even while a page hangs the window. A web process that crashes twice within 10 s opens the page with the preview stopped instead of reloading for ever (QA-067).
- Desktop app on macOS: the preview's reload, or a file change that reloads it, lifts the dialogs blocked for the design, as opening another design does (QA-068).
- Desktop app on macOS: a long `alert`, `confirm` or `prompt` message shows in a scrolling box of fixed height, so the dialog's buttons stay on screen (QA-066).
- Media ▸ Providers and Settings ▸ Media: saving a provider with a new base URL and no key now says the saved key was dropped and must be entered again, instead of "Saved"; a key that comes from the environment is not reported as dropped (QA-069).
- Accessibility: the chat's file buttons have a name that matches their visible text in every language (WCAG 2.5.3).

### Security

- Bundled SQLite updated to 3.54.1 (RUSTSEC-2026-0459). Building from source now needs Rust 1.89.

## [0.2.0-beta.24] - 2026-11-09

### Fixed

- Leaving a screen while one of its requests is still out no longer stops the app with a panic (Studio, Media, Automations, chat). The work already sent to the server still finishes: a message sent just before leaving Studio is cleared from the composer, a media item queued for the Library is still created, every asset picked for deletion is deleted, an MP4 export is still recorded, and a message steered from the queue, or from a held queue, does not come back.
- Home: the template cards' accessible name now matches the name shown on the card (WCAG 2.5.3, axe `label-content-name-mismatch`).
- Desktop app: a `target="_blank"` web link, or a `window.open` the user's click or key runs, inside an `<iframe srcdoc>` in a design opens in the system browser instead of doing nothing, with the same rules as the design's own links: a link the page cancels opens none, nor does a `window.open` with no press of its own. One user activation opens at most one tab across the design and its frames, so a second link in a nested frame opens once the activation has run out (a few seconds) or after a press in the design itself. The design reads such a frame's `srcdoc` back as it wrote it (QA-065).
- Desktop app on macOS: a design's `alert()`, `confirm()` and `prompt()` show a dialog, titled with the page's origin, and wait for it, instead of returning at once with nothing shown (`confirm` gave `false`, `prompt` `null`). From the second dialog within 3 s, a checkbox stops the page's dialogs until it reloads, so an `alert` loop cannot hold the app. Windows and Linux already showed them (QA-064).

### Changed

- Updated 15 Rust dependencies and axe-core 4.14 for the accessibility tests.

## [0.2.0-beta.23] - 2026-11-08

### Fixed

- Desktop app: a design's `window.open` no longer opens the system browser on its own, on every load of the preview; only one the user's click or key runs does. The window opens no new window itself; the app's own links go through the shell (QA-061).
- Desktop app: an `<iframe srcdoc>` in a design shows its content instead of staying blank (QA-062).
- Desktop app: ⌘-click (Ctrl-click on Windows and Linux) on a web link in a design opens it in the system browser, as a plain click on a `_blank` link does (QA-063).
- Desktop app: one click or key press in a design opens at most one browser tab, as a browser's popup blocker allows, though the page calls `window.open` in each of its events (`pointerup`, `mouseup`, `click`; `keydown`, `keyup`) or the click is on a `target="_blank"` link. A `window.open` of a non-web address (`about:blank`, `mailto:`) does not use up the press. A key pressed outside the design and let go inside it opens none, nor does picking an element in comment mode.
- Desktop app: Enter on a `target="_blank"` link that the design cancels still lets the design open one tab on that key's `keyup`; a `window.open` after a `confirm()`, `alert()` or `prompt()` in the same click opens its tab, and a key let go after the dialog closes opens none; a drag-and-drop, or a click whose element the design removes, or a touch whose `touchstart`, `touchmove` or `touchend` the design cancels (a tap, a swipe on a carousel), no longer leaves the press open for a later key.
- Chat: when a run ends, the chat keeps following to its end and shows the Next chips, instead of sometimes stopping short with "Jump to latest" when the chips landed just as the panel under the chat went.
- Use template on a Motion film shows the film's own ratio and length (App feature tour: 9:16, 12 s) instead of Motion's defaults (16:9, 10 s); the length is offered in the length list when it is none of the usual ones. The template list carries each film's size and length (`film`) (QA-055).

## [0.2.0-beta.22] - 2026-11-07

### Fixed

- Comments: clicking the comment that is already picked scrolls the preview back to its element.
- Desktop app: a `target="_blank"` web link in a design opens in the system browser instead of doing nothing (QA-054).
- Use template on a Motion film sets Motion's ratio and length (16:9, 10 s), as the Motion chip does, instead of showing 1:1 and 3 s that were never sent (QA-055).
- Remix names the project as its template's card reads ("Before and after"), not by the template id (QA-056).
- Comments on an element taller than the preview: the note box stays inside the preview (QA-057), picking the comment shows the element's top (QA-058), and its pin hides once the element is scrolled away instead of sitting on the top edge (QA-059).
- The comment note box names its element with spaces between blocks, cut at a word (QA-060).

## [0.2.0-beta.21] - 2026-11-06

### Added

- 13 more Motion templates in Templates, under the Industry "Motion":
  product launch, event ticket promo, a three-step explainer, a 9:16
  kinetic type manifesto, a flip-clock countdown, before and after,
  a 9:16 app feature tour, a square customer testimonial, an animated
  line chart, a logo stinger, a 9:16 year in review, a hiring post and
  a café menu board. Each is a 5–14 s HyperFrames film with English and
  Chinese names that previews on its card, opens with Remix or "Use
  template", and renders to MP4 with `media generate`. Brands in them
  are made up; they use system fonts and inline SVG, download nothing
  and are silent.

- A chat turn shows its total run time on the line over its work:
  "Step 2 of 3 · Writing the page · 0:12" counts up while the agent
  runs, and "Worked for 1:23 · 4 steps" stays put once it is done, also
  after a reload.
- Comments: when reloading the comment list fails (Contour away, a
  request error), the Comments tab keeps the comments it shows and adds
  a line saying the list may be out of date, with a Retry button.
- Comments: a dot on the Comments button marks comments that came in
  since the conversation was opened and were not shown yet. Only the
  comments the tab actually lists are marked read, not those on another
  file or those that arrive later.

### Changed

- A chat turn's plan, thinking and tool calls now read as one task you
  can fold, in the order the agent did them: the plan sits where the
  agent wrote it instead of at the top of the reply. The task is open
  while the agent works and folds once it succeeds with its plan done;
  the reply, errors and the files from the turn stay outside it, in
  view. While the agent works, that line is the one place that shows
  its progress and clock; the "Step N/M" pill over the composer shows
  only while that line is scrolled out of view.
- Comments: a late answer for another project, another conversation or
  an older reload no longer replaces the comments of the one open.
- Comments: the outline in the preview follows the comment picked in
  the tab, again after the page reloads, and goes away when that comment
  is no longer listed. When its element was removed from the page, the
  comment says so instead of outlining nothing.

### Fixed

- ⌘W in the Studio quit the app on macOS and stopped the running
  agent. It now closes the tab, as the shortcuts dialog says; File ▸
  Close Window no longer takes ⌘W (QA-042).
- On macOS the window's close button quit the app and stopped its runs.
  It now hides the window, leaving full screen first; the app and its
  runs keep going, and the Dock icon brings the window back. ⌘Q still quits. Windows and Linux still
  quit when the window closes (QA-043).
- Links that open in a new tab, such as "Install guide ↗" during setup,
  "Get Chrome" and an update's "View", did nothing in the app. They now
  open in the system browser (QA-044).
- Integrations ▸ Use everywhere told app users to run `od`, which on a
  Mac without the CLI is the system's octal dump. In the app it now
  shows the app's own command (QA-046).
- Export in the app said "Exported index.pdf" even when the file was
  saved as `index (1).pdf`, and never said where. It now asks where to
  save and names the file it wrote (QA-048).
- The menu bar stayed in English after switching the language in
  Settings. It now follows the app's language (QA-049).
- The shortcuts dialog listed only `?` for itself; it now lists ⌘/ too,
  which also works in the browser (QA-050).
- Opening Settings with ⌘, before finishing setup ran the agent's
  connection test again, a second paid prompt. The earlier answer is
  kept while the agent stays the same (QA-051).
- Settings ▸ Notifications: the "Failure" label no longer wraps away
  from its sound picker (QA-052).
- On a Mac with Amp installed, every launch asked "Contour would like to
  access files on a network volume", and Allow did not stick across
  updates. Checking which agents are installed ran `amp --version`, and
  Amp looks for two optional add-ons under `/home`, a network mount on
  macOS. Amp now runs, for the check and for chats, with those add-ons
  turned off, so it no longer touches `/home`.

## [0.2.0-beta.20] - 2026-11-06

### Fixed

- Check for Updates never offered Update now in the installed app, and
  Settings ▸ Project storage ▸ Add folder opened no folder picker: the
  app refused every call from its own window, which it loads from the
  daemon's address. Those calls now work for that address only. Update
  now works from this release on; 0.2.0-beta.18 and 0.2.0-beta.19 are
  updated by hand.

## [0.2.0-beta.19] - 2026-11-06

### Fixed

- A file saved from the preview while one run ended and another
  began showed up as "Edit" in the second run's turn, though its agent
  never touched it.
- Stop sent the queued message right away and started a new run. Now
  the queue waits after a Stop, showing "1 message waiting" with Send
  and Discard (UI-003).
- When Contour quit or crashed mid-run, the turn said "Stopped" though
  nobody pressed Stop, and after a restart it read failed or canceled
  depending on the screen. A run cut off by the app going away now ends
  failed as "Lost the connection to Contour" everywhere, with Retry
  only. A message sent while Contour is unreachable gets that one line,
  without the browser's "TypeError: Failed to fetch", the word
  "daemon" or an Open Settings button, and Retry turns on once the
  connection is back (UI-008).
- The "Connection to Contour interrupted" card covered the composer's
  buttons; it is now one banner across the top of the Studio, covering
  nothing and seen with the chat folded or on a phone's Preview tab
  (UI-009).
- A file uploaded while a run was going showed in that turn's files as
  written by the agent ("Wrote sample.txt"). Uploads, and files made in
  the app (New file, a sketch, a preview capture), stay out of the turn
  unless the agent changes them (UI-012).
- Dragging the chat's scrollbar up, or pressing Home or Page Up, while a
  run streamed could snap back to the end when output landed in the same
  moment. The move up now counts, and the list keeps its place.
- The chat (and the side chat) no longer pulls you back to the bottom on
  every new token while a run streams: scrolled up to read earlier turns,
  even by a trackpad's few pixels at a time, the list keeps its place and
  offers "Jump to latest"; back at the end (within 48 px) it follows the
  output again, and sending a message always goes to the end. A message
  the queue sends on its own after a run leaves you where you are reading.
  At the end, the list keeps following when a panel under it goes (a
  queued message removed) or the window grows, and a trackpad pinch does
  not stop it.
  "Jump to latest" is a full touch target on touch screens, and pressed
  from the keyboard it puts focus back in the composer.
- While a run goes on, the Queue button sits on one row with its icon
  beside the label; it took the queue panel's column layout and dropped
  onto a line of its own in narrow windows. On a phone, Stop and Queue
  show as icons so the composer's buttons keep to one row.
- The run status line says what the agent does in words ("Writing
  index.html", "Waiting for the agent") with the last file it wrote and a
  run clock, instead of the agent's raw label ("requesting") that stayed
  put for minutes. The clock counts from the run's start, also after a
  reload.
- Empty "Thinking" blocks no longer show in the chat.
- Conversations keep their number ("Conversation 1" is the oldest) when
  another one moves up the list, and the side chat no longer shows in the
  main conversation list.
- The preview's file name ends in an ellipsis in narrow windows instead of
  being cut to a letter.
- Audio a turn produced shows its length before it plays (it read 0:00).
- A page with a carousel built from `.slide` elements (a testimonial
  slider on a landing page) was taken for a slide deck: the preview
  shrank to a 16:9 frame with Present, Notes and a thumbnail rail. A bare
  `.slide` now makes a deck only when the slides fill the page, never
  inside an ARIA carousel (`aria-roledescription="carousel"`/`"slide"`)
  or a carousel library's box (`.swiper`, `.carousel`, `.splide`…); every
  bundled deck is still a deck.
- While the agent works on a project's first page, the empty preview
  marks "Describe what you want" done and the agent's step current,
  instead of asking for a description the user already gave.
- A Motion composition started with `od media scaffold` fills the preview:
  its stage scales down to the window, where before only its dark
  top-left corner showed for the whole run. The render is unchanged.
- Projects lists a Motion film as "Motion" (with its own filter), not
  "Media", with a frame from the middle of the film as its cover.
- In a narrow window the file tabs shrink and scroll by themselves (a
  mouse wheel scrolls them too), so the "+" launcher and the focus toggle
  after them stay in reach; the active tab scrolls into view and Side chat
  stays pinned at the end of the row.
- Settings ▸ Models: no tall gap between the Local CLI / API switch and
  the card under it, and "Advanced: proxy & custom paths" opens with the
  same chevron as "Other agents" instead of the browser's triangle.
- Onboarding numbers its first step ("1 Agent") like the brand step under
  it.
- Settings in a window under 1180 px wide puts each section in one
  column; the Models card no longer shrinks to a 200 px column
  ("Installe…").
- A deck's thumbnail rail opens at slide 1: a thumbnail moving its copy of
  a deck with no keyboard handling to its slide no longer scrolls the rail
  (or any page around the preview).
- Project covers and template thumbnails no longer log a "Blocked script
  execution" console error for each script of the page: the daemon leaves
  the scripts out (`raw/<path>?still=1`, `design-templates/<id>/example?still=1`)
  and keeps the page's no-network CSP.
- Moving up a fast-streaming chat with Page Up, Arrow Up, Home, a finger
  or the scrollbar could be pulled back to the end before the move
  landed. Those now stop the follow at once, and nothing scrolls under a
  finger on the list or a grabbed scrollbar. A wheel in a box inside the
  chat (a failed turn's agent output) scrolls that box and keeps the
  follow.
- A page there before a run, which the agent left alone, showed in that
  turn as "Wrote page.html" once the user saved it from the preview. Only
  a file the agent changed stays the turn's.
- Deleting a conversation with a message waiting after a Stop left that
  message in the browser's storage for good; it now goes with the
  conversation. A message sent past such a queue while Contour was
  unreachable changed its hint from "the turn before was stopped" to
  "the connection to Contour was lost"; it keeps the first reason.
- A project cover of a very large page (images inlined, tens of MB) held
  about three copies of it in memory per cover shown. A page over 5 MiB
  now gets a blank cover, and stripping a smaller one's scripts no
  longer copies it once more.
- A deck whose slides render after the page loaded (fetched content, a
  framework's first render) never got Present, Notes or the thumbnail
  rail; the preview now looks for slides again for 10 seconds after
  load.
- A Motion project's cover stayed blank for a recorded WebM film, whose
  header gives no length; it now shows the film's middle frame too.

## [0.2.0-beta.18] - 2026-11-05

### Added

- Update now in the desktop app. When Check for Updates finds a newer
  release, Update now downloads its build for this system, installs it
  only if its signature matches Contour's updater key, and offers Restart;
  the dialog shows the download's percent, Cancel, and a clear message
  when the download fails or its signature does not match (nothing is
  installed then). Nothing downloads until the click. The `.deb`, dev
  builds and the browser keep View release, with a short hint. Releases
  carry `latest.json` and a `.sig` for each build
  ([docs/release.md](docs/release.md#updater-signing)).

### Fixed

- The installed app's binary can run its daemon alone:
  `od-desktop daemon start --port 0` (and `daemon status`), with `od`'s
  flags and `OD_DATA_DIR`, starts the daemon without a window or a Dock
  icon instead of opening a second app, and serves the app's bundled
  content (macOS `Contents/Resources`, `/usr/lib/Contour` on Linux), so
  QA and agents can test the real app beside the one that is open. See
  [getting started](docs/getting-started.md#run-the-installed-apps-daemon-without-its-window).
- `od-desktop --json daemon status` and `od-desktop --daemon-url <url>
  media …` (`od`'s global flags before the command) opened a second app;
  they now run the command like `od` does.
- `od-desktop --json mcp` (`od`'s global flags before `mcp`) opened a
  second app instead of the MCP stdio server.
- `od-desktop --daemon-url URL mcp` ignored the URL and served the daemon
  in `daemon.lock`; it now uses that URL, as `od` does (a `--daemon-url`
  after `mcp` still wins).
- `od-desktop daemon start` finds the agents the open app finds: it asks
  the login shell for its `PATH` (the registry on Windows) like the app,
  instead of using the terminal's, which an agent running QA often has
  cut down.
- On Windows, a second daemon on a data folder already in use (the open
  app's, or another `od daemon start`) is refused with the first one's
  URL, as on macOS and Linux; before, both ran on one store and the
  second overwrote `daemon.lock`. The lock is held on
  `daemon.lock.held`, so `daemon.lock` stays readable for `od mcp` and
  the client commands.

- A reference link typed with the colon or a slash of its scheme missing
  (`https//vimeo.com/1`, `http:/youtu.be/x`) is refused as a link, with
  how to attach the file instead; before, the user saw "No such file or
  directory (os error 2)".
- Two `od media reference` runs of the same film into one folder at once
  no longer wreck each other: the second cleared the frames the first was
  writing, which then finished with a `facts.json` that listed missing
  frames. A run now holds the folder with an OS file lock on
  `.od-running` while it writes, and a second one, from the same daemon
  too, stops with "another run is writing `<dir>`; wait for it to
  finish". The same for `od media compare --out`. The OS frees the lock
  however the run ends, so a run that was killed does not keep the folder
  held; a finished run never removes another run's lock, and files an
  older lock left behind (`.od-running-stale-*`) do not make the folder
  count as someone's.
- `od media compare --out` that fails in a folder it made no longer leaves
  that folder behind with only its `.od-compare` mark, like
  `od media reference`.
- Two reference films with one file name in different folders
  (`a/clip.mp4`, `b/clip.mp4`) no longer share `reference/clip/`: the
  folder's `.od-reference` mark names the film by its path from that
  folder (`../../a/clip.mp4`), so the second goes to `reference/clip-mp4/`.
  One film keeps its folder however it is given (relative to any working
  folder, absolute, `a/../a/clip.mp4`, other letter case on macOS and
  Windows), from the CLI or through `--project`, and after the project is
  moved. A folder from beta.17 or older (its mark names only the file) is
  taken by the first film of that name, in any letter case, to run after
  the update, whichever folder that film is in; from then on it is that
  film's.
- A bare host given as the film (`vimeo.com`, `youtube.com`) is refused as
  a link, like `vimeo.com/123` and `www.…`; a missing `clip.mov`,
  `logo.ai` or `config.in` is still told as a missing file.
- `od media reference --project` prints the daemon's refusal as a plain
  sentence, without the `400 BAD_REQUEST:` before it; it still exits 1.

## [0.2.0-beta.17] - 2026-11-04

### Fixed

- A song with cover art is refused as having no video stream, like any
  sound file; before, it failed half way with "ffmpeg wrote no frame" and
  left an empty `reference/<name>/` folder. A reference run that fails no
  longer leaves a folder it created.
- A link pasted without `https://` (`youtube.com/watch?v=…`,
  `youtu.be/…`, `www.…`) is refused as a link, with how to attach the file
  instead; before, the user was told a project file was missing.
- A reference that is not a video (a text file named `.mp4`, a PDF, an
  image) is refused with "`<file>` is not a video Contour can read" or "is
  a still image, not a video", and what to attach instead; before, the
  user saw ffprobe's own errors, or for an image an ffmpeg command that
  cannot work.
- Two reference films with the same name (`clip.mp4` and `clip.mkv`) no
  longer share `reference/clip/`, where the second silently replaced the
  first: the second gets `reference/clip-mkv/`, also when both run at
  once. `--out` into another film's reference folder is refused.
- Running `od media reference` again no longer deletes a frame the user
  saved in its `scenes/` or `grid/` under a numbered name such as
  `010.png`: only the frames the last run listed in `facts.json` are
  replaced. `od media compare --out` likewise replaces only the pairs it
  wrote before. A rerun that would write a frame over such a file stops
  and says so.

## [0.2.0-beta.16] - 2026-11-03

### Added

- `od media reference <video>` breaks a reference film the user attached
  into a folder to build from, by default `reference/<video name>/` in the
  project: `facts.json` (length, size, fps, sound, the seconds of each
  scene cut), a frame per scene in `scenes/`, about a frame a second in
  `grid/`, `contact-sheet.png` and `audio.m4a`. Local files only, at most
  200 MB and 180 s; a link is refused with how to attach the file instead,
  and nothing is downloaded. It uses the installed ffmpeg and ffprobe, as
  the MP4 render does. A portrait phone clip is described as it plays, and
  sound that runs past the picture does not lengthen the film, in MKV and
  WebM as in MP4. `--out`
  takes only a new or empty folder, or one it wrote before: other files are
  never removed or replaced.
- `od media compare <a> <b>` scores two films 0–1 at the same points of
  their length (default 8, `--points`), as a table or `--json`, and with
  `--out` writes each pair of frames side by side.
- The motion-design skill reads an attached reference video with these
  commands before planning, and after rendering compares the film with it
  and repairs the lowest-scoring scenes once.

## [0.2.0-beta.15] - 2026-11-02

### Fixed

- In the @ list, Enter picks the top row for what was typed even when the
  pointer rests over the list; before, the row under the pointer kept
  taking the highlight and the list redrew in a loop.
- The @ list stays open when you type @ right after clicking elsewhere;
  the click used to close the list 150 ms later.
- pulldown-cmark 0.13.6 (RUSTSEC-2026-0433).
- The last30days template's report page names system fonts only, so its
  preview no longer asks Google Fonts for Inter and JetBrains Mono.
- A run that writes its page only with a shell command (no Write tool) no
  longer ends with "The run ended without writing any file." beside the
  turn that lists the page: the run's written files now include the files
  found outside the file tools.
- Past 50 rows, the header of "Files from this turn" counts the files not
  listed too, so it agrees with "Done · N files written" (it said "50 new"
  beside 60 written).
- Remixing a Motion film makes a film project (Media, intent
  `motion-design`, the HyperFrames video model), as Use template does; it
  used to be filed as a Prototype.

## [0.2.0-beta.14] - 2026-11-02

### Added

- `OD_HYPERFRAMES_BIN` points Contour at a HyperFrames CLI in place of the
  `hyperframes` found in Homebrew's folder, the system folders or on
  `PATH`. Agent runs get the CLI found as `OD_HYPERFRAMES_BIN`, so the
  HyperFrames template's `"$OD_NODE_BIN" "$OD_HYPERFRAMES_BIN" lint` runs
  it (`od` hands that command line to the CLI). Without one the variable
  is not set; MP4 rendering never needed it.

### Fixed

- "Files from this turn" no longer lists files another run of the same
  project wrote while this one ran. When two runs of a project overlap, a
  file written outside the file tools joins a turn only when it changed
  while that run ran and no other run of the project did; a file changed
  while both ran is listed by neither (a Write or Edit tool row still shows
  it in the run that used the tool).
- The counts of "Files from this turn" ("N new · M edited", "+N more")
  and the "Done · N files written" line now count files, not rows: a
  folder row such as `frames/ (1000 files)` counts as 1000 files.
- Design templates load nothing from outside loopback, so the preview no
  longer blocks a request and shows a broken page. This covers each
  example page and the pages and assets a template's output copies
  (`examples/`, `assets/`, `templates/`). Google Fonts are gone and every
  font stack ends in system fonts (condensed display faces fall back to
  Avenir Next Condensed, Arial Narrow or Impact). Chart.js charts are drawn
  as SVG in the page: three example decks, the html-ppt demo deck and the
  html-ppt bar, line, pie and radar chart pages. The html-ppt code page
  colours its snippet in the page instead of loading highlight.js. The
  guizang-ppt deck carries its 34 Lucide icons (ISC) instead of loading
  Lucide from unpkg, and warns in the console for an icon it lacks.
  Contributor avatars show initials, and demo links to outside sites
  (tickers, Gmail, Linear, Notion, GitHub) point at `#`. A test checks
  every template, counting only `localhost`, `127.0.0.1` and `[::1]` as
  loopback.

## [0.2.0-beta.13] - 2026-11-02

### Added

- 18 Motion templates in Templates, filed under the Industry "Motion": 13
  templates to adapt (logo reveal, kinetic typography, animated bar chart,
  KPI counters, lower third, quote card, countdown, vertical social story,
  channel intro, transition pack, end screen, chapter title cards, product
  feature callouts) and 5 finished examples (a product teaser, a bike
  share year in numbers, a 9:16 app story, an event opener, a weather
  card). Each is a 5–15 s HyperFrames film that previews on its card,
  opens with Remix or "Use template", and renders to MP4 with
  `media generate`. They are written for Contour under Apache-2.0, use
  system fonts and inline SVG, download nothing and are silent.
- 30 new gallery templates written for Contour: 10 WebGL pages (noise
  gradient, particle flock, rotating 3D product, data globe, topographic
  contours, liquid chrome, star warp, cell field, ocean point grid,
  dithered pixel scene), 14 decks (field notebook, transit map, star
  chart, menu cards, lab notebook, gallery wall, ledger, departure board,
  warming stripes, taped moodboard, redline postmortem, floodlit season
  review, clinic flow, type specimen) and 6 landing pages (risograph bike
  co-op, tea subscription, board-game café, CLI tool, architecture studio,
  farm box). Filter by Prototype or Deck to find them. Each loads nothing
  from the network: system fonts and drawings in the page. A WebGL page
  shows a still poster in the gallery and in browsers without WebGL, and
  stacks its text above the visual on a phone; a deck scales to any frame
  without script and moves with keys, wheel, swipe or its dots. Remixed,
  none of them shows a P0 lint finding.

## [0.2.0-beta.12] - 2026-11-02

### Fixed

- Files the agent writes with a shell command (`ffmpeg`, `python`, `cp`)
  now show in "Files from this turn", so a rendered MP4 or image opens
  from the turn like a file written with the Write tool. New files are
  listed as written, changed files as edited; folders the file list skips
  (`.git`, `node_modules`, build output, hidden folders) are skipped here
  too, and a project with more than 20,000 files is not compared. A
  folder with more than 20 such files of one kind (frames from `ffmpeg`)
  shows them as one row, `frames/ (1000 files)`; a film, page, PDF or file
  of another kind in that folder keeps its own row and opens. A turn lists
  at most 50 rows, and one "+N more" counts the rest.
- A live artifact refresh that fails while reading or writing its files
  is logged as `refresh_failed` with its source type, not as `error` with
  `unknown`. Other daemon errors during a refresh stay `error`.
- Renaming a project returns the time it was last updated as stored, even
  when a message was sent in the meantime.

## [0.2.0-beta.11] - 2026-11-01

### Added

- `od tools live-artifacts create|list|update|refresh`: the command the
  Live data page skill calls to register its page. It reads
  `artifact.json` with the `data.json`, `template.html` and
  `provenance.json` next to it and uses the agent run's token, so the
  page shows in the project's Live tab without the agent calling the API
  or writing `index.html`. `od tools connectors list` prints an empty list
  and `execute` says Contour has no connectors yet.
  The desktop app answers these commands too.

### Changed

- The six Live data page examples no longer promise data synced from your
  apps or email: they say the page refreshes from a file in your project.

### Fixed

- Motion films have their sound: `od media generate --model
  hyperframes-html` mixes the `<audio>` tracks of the composition and of
  the sub-compositions it loads into the MP4 (one AAC track, cut to the
  film's length, with each track's start, length and volume). A track
  whose file is missing fails with the file's name and writes no MP4,
  unless the film is declared silent; a remote URL fails as "local only".
  A film without `<audio>` renders as before. Export ▸ MP4 and
  `od export --format mp4` mix the same tracks. Mixing 2 or more tracks needs ffmpeg 4.4 or newer.
- A Motion render that requires a timeline waits up to 15 s for it to
  register, even when the composition declares `data-duration`; a
  timeline added by a slow script no longer fails the render.
- Client commands run by hand (`od-desktop media models`, …) reach the
  running app through `daemon.lock` when nothing answers at the default
  `127.0.0.1:7456`, as `od-desktop mcp` does. A URL given with
  `--daemon-url` or `OD_DAEMON_URL` is used as is.
- Recent projects follow your last message: renaming or opening a
  project and the agent's reply no longer move it to the top; sending a
  message or Retry does. A queued message counts from when you queued it,
  and a scheduled run moves nothing.
- The template gallery no longer asks Google Fonts for every preview
  (the page's policy blocked it anyway): the example pages are served
  without those links and use their fallback fonts.

## [0.2.0-beta.10] - 2026-11-01

### Added

- Motion makes an MP4 with Contour's own tools. `od media scaffold`
  creates an editable composition (`index.html`, `hyperframes.json`,
  `meta.json`) and leaves a folder that already has a source alone.
  `od media generate --model hyperframes-html --composition-dir <dir>`
  renders it with the Chrome and ffmpeg already installed, as a task that
  `od media wait` follows, and prints the film's length, fps and size plus
  three review frames. `od media models` lists the model. It prints
  `queued <task-id>` on stderr first; for a film over 20 s the skill
  queues with `--no-wait` and waits in 90 s calls, so a render longer than
  the agent's shell limit is not lost. A failed render is logged.
- The rendered MP4 shows in "Files from this turn" (an edit when a
  re-render replaced it), counts as the turn's deliverable, and opens in
  the preview when the composition declares
  `<meta name="od-motion-output" content="video">`.
- A test checks that every `$OD_*` variable and `"$OD_BIN" <group>
  <command> --flag` in the bundled content exists in Contour; the few
  that do not yet are listed with a reason.

### Fixed

- The Motion chip no longer leaves the agent to build its own headless
  Chrome and ffmpeg pipeline: `"$OD_NODE_BIN" "$OD_BIN" …` in skills now
  runs `od` (both variables name it), and the desktop app answers those
  commands without opening a window. Without ffmpeg or Chrome, the render
  fails with "ffmpeg required" or "Chrome required" and how to install
  it, and the skill tells the agent to stop and report it.
- `od media wait` accepts `--since` and exits 2 while the task still runs,
  as the copied HyperFrames and e-commerce skills expect. The desktop app
  keeps these exit codes (2, 66) instead of turning them into 1.
- A composition whose timeline never runs (a missing local script, or a
  script that throws before registering `window.__timelines.main`) now
  fails with the reason instead of rendering a still MP4.

## [0.2.0-beta.9] - 2026-11-01

### Fixed

- Opening a folder Contour cannot write to is refused and no longer adds a
  project, one more per try. Read-only folders are not supported.
- A folder Contour may not write to, or a full disk, is named in plain
  words ("No permission to write: …", "Disk full: …") instead of "The
  daemon hit an error: io error: … (os error 13) (HTTP 500)". The API
  answers `NO_WRITE_PERMISSION` (403) and `STORAGE_FULL` (507).
- MCP: a file `write_file` saves under another name ("trang chủ.html" as
  "trang-chủ.html") says so in `savedAs`, and `get_file` and
  `delete_file` find it under the agent's own name.
- Quitting Contour (or stopping `od`) while the agent works stops the
  agent, as Stop does, and records the turn as stopped. Before, an agent
  that ignores a closed pipe (Claude Code) kept editing the project after
  the app was gone (QA-026). `od` stops the agent as soon as it gets Ctrl-C
  or SIGTERM, even with the run open in the browser, and no longer waits
  for the browser to close an open project. Quitting can take a few
  seconds when the agent ignores SIGTERM: Contour waits for it to end.
- A turn cut short because Contour closed or crashed says so ("Contour
  closed while this turn was running") and offers Retry, instead of
  "daemon restarted" and a pointer to the agent in Settings (QA-030).
- Your usage: an agent found from its setup dialog (DeepSeek Harness,
  detected again after installing `dsh`) is setup step 2 at once. Before,
  the step waited for the next agent list, so quitting before the test
  read "stopped at: agent" and the step got a later time.
- Your usage: previewing a project an automation made, or the media
  library, is no longer the first preview of setup, as neither is the
  first project. Before, setup could read "Reached step 5 of 5" with no
  project made.
- Live reload: when macOS drops file events under load (FSEvents
  `MustScanSubDirs`) or Linux's inotify queue overflows, the preview and
  file list reload, instead of missing the change until the next write.
- Manual edit: clicking text inside a marked section picks that text, so
  a paragraph of a page the agent wrote can be edited. Before, the click
  picked the whole section (QA-027).
- Export: PowerPoint and MP4 are offered only when the page has slides or
  a composition root. Before, a plain page offered both and the export
  failed with HTTP 422 (QA-031).
- Studio: with an edit not applied, the browser's Back asks every time,
  even after the preview reloaded. Before, a reload could make Back do
  nothing or Leave stay on the page (QA-033).
- Home: Prototype, Slide deck and Video with no template send no skill,
  as the original does; the daemon decides. Before, a featured skill the
  user never picked was used.
- Onboarding: Continue while the connection test runs no longer panics.

## [0.2.0-beta.8] - 2026-10-30

### Added

- Settings ▸ About ▸ Your usage shows how far first-run setup got, out of
  5 steps: the app opened, an agent found, an agent (or API key) passed
  its test, the first project, the first preview. Each step is recorded
  once, the first time it happens, on this machine only and never sent
  anywhere; an automation's project is not a first project. It reads
  "Reached step 5 of 5" with the time from the first open to the first
  preview, or the step still to come ("Next step: agent" for someone who
  quit at onboarding without an agent). Copy summary adds a `Setup:` line
  that names where setup stopped (`stopped at: agent`). A data folder
  made before this version says "not recorded" instead of a guess. In
  every UI language.

### Changed

- Your usage: a number without enough data reads "Needs 3 projects to
  measure (you have 1)", not "Not enough projects yet (1 of 3)", which
  read like 1 of 3 projects exported. "Since 0.2.0-beta.7" is said once,
  under the title, instead of under every number (in the summary, once on
  its first line). Copy summary points to the "Share your usage" thread in
  [GitHub Discussions](https://github.com/quangphung218/contour-design/discussions),
  and to an issue with steps to reproduce for a bug. In every UI language.

### Fixed

- A link to a Settings section (the quick menu, the Memory toast,
  `/settings#settings-about`) opens Settings at that section and keeps it
  there while the sections above finish loading. Before, the page always
  opened at its top. The chat's and Home's links to MCP servers now point
  at that section too.
- The Settings nav marks the section in view, and follows as the page
  scrolls (`aria-current` for screen readers).
- When a run ends the chat scrolls down to the Next chips under the reply.
  Before, they showed only after the run and stayed half hidden behind the
  composer.
- "Your first design is ready" shows at the bottom of the preview, no
  longer over the page's header and its first button.
- On a phone (390 px) the preview head is one row: Preview/Code, device and
  More, which opens reload and the edit and zoom tools on a second row.
  The Next chips under a finished reply include Export, which opens the
  Export menu on the Preview pane; before, the Chat pane had no way to it.
- A reply with a Plan no longer repeats "Updated plan" as rows under it
  each time the agent updates the plan: the Plan list shows the changes.
- Integrations ▸ MCP opens with one line, "Forwarded to: …"; the notes on
  stdio-only adapters and on agents not forwarded to are under Details.
  With no MCP server yet, Add server is in the empty list, and Save stays
  a plain, disabled button until there is a change to save.
- On a phone (480 px or narrower) the rail, the menus, the Settings nav,
  the Chat/Preview/Files switch, the Next chips, the preview head and the
  Settings buttons are 44 px touch targets. The rail drops Collapse, which
  does nothing there, and Keyboard shortcuts.
- Home's template gallery links to every template, "All templates (124)",
  next to "Show all 60" (the chosen type only), so the two counts no longer
  look like a mismatch. Its industry tags read like the Templates page's:
  "HR" and "AI", not "Hr" and "Ai".

## [0.2.0-beta.7] - 2026-10-29

### Added

- Settings ▸ About ▸ Your usage: three numbers worked out on this machine
  and never sent anywhere. Time from creating a project to its first
  preview (median), the share of projects exported or with 3+ chat turns,
  and the share of runs that failed, by cause (agent missing or didn't
  start, agent error, timed out…); runs you stopped are listed apart and
  not counted. Copy summary puts a short English summary on the clipboard
  (app version, OS, agent and the three numbers; no project name, path,
  prompt or file content) to paste into a GitHub discussion or issue; the
  text shows below the button, so it can be read first or copied by hand.
  With fewer than 3 projects or runs it says how many there are, "Not
  enough projects yet (1 of 3)", instead of a number. Previews (HTML and
  React components) and exports (Export menu, MP4, screenshot PNG, ZIP)
  are recorded from this version on, so the first two numbers count
  projects created since 0.2.0-beta.7 that someone started empty: not
  imported, remixed, duplicated or made from a saved template, nor the
  media library or an automation's project for one run. The bug report
  and feature request templates point to it. In every UI language.

### Fixed

- A deck lays out at its 1920×1080 design size and is scaled to fit the
  preview, so a narrow window or a phone shows the same slide, smaller.
  Before, a deck that does not scale itself (the html-ppt templates) was
  laid out again at the pane's width and its text ran off the slide. The
  slide thumbnails use the same size. On a phone the slide sits at the
  top of the preview, by the deck bar. A deck rewritten as a page is laid
  out as a page again.
- `od mcp` (the CLI) finds the app like `<app> mcp` does: a
  `--daemon-url` or `OD_DAEMON_URL` with nothing answering within 1 s
  gives way to the running app's URL in `daemon.lock`, said on stderr,
  and with neither given it uses `daemon.lock` (the default port only
  when there is none).
- Settings ▸ About's subtitle mentions updates in every UI language, as
  it does in English and Vietnamese.
- The three Export plugins no longer share the tile "ET": a plugin whose
  initials match another's shows other letters of its name (Export to
  Vue is EV, to React ER, to Next.js EN), in every UI language.
- Templates: the type chips no longer include "Template" between
  Prototype and Video. The two dashboards it held are under Prototype,
  where they open; the chips read Prototype, Slide deck, Image, Video,
  Audio.
- Templates ▸ All industries lists "Operations" once: the GitHub and live
  dashboards said "operation", so the list showed "Operation" next to it.
- When the agent crashes mid-turn, the chat shows its error ("Error:
  ENOSPC: no space left on device, write") instead of the last line of
  its stack trace ("at writeFileSync (node:fs:…)") or Node's version
  line. A failed turn has an Agent output disclosure (with a chevron)
  with everything the agent wrote to stderr, next to Retry, and "Failed"
  no longer breaks over two lines.
- A failed turn keeps its error message when the chat is reopened. Before,
  only "See the message above" was left, over nothing.
- PDF, PNG and PowerPoint exports try Chrome or Edge once more when it
  does not start within 30 s, so the first export on a slow or freshly
  set up PC does not fail with "Timeout while resolving websocket URL".
- Picking a `/` command or an `@` mention puts the caret after it at once:
  text typed straight after the pick no longer lands in the wrong place
  (`/search endstea tr` instead of `/search tea trends`).
- Text edited in the preview right after it reloads is saved; it was
  dropped without a word when typed before the reload had finished
  setting up.
- E (or Edit) on a design system that is still loading opens the DESIGN.md
  editor once it has loaded, instead of showing the DESIGN.md tab with no
  editor.

## [0.2.0-beta.6] - 2026-10-29

### Added

- Help ▸ Check for Updates… and Settings ▸ About ▸ Check for updates. On
  that click only, Contour asks GitHub Releases for the newest release,
  pre-releases included and drafts skipped, and shows its version with
  View release (the release page: notes and downloads), "You're up to
  date", or a short error with Try again (its own message when GitHub
  rate limits the network). Nothing is checked or downloaded on its own.
  Keyboard and screen reader friendly; in every UI language.

### Changed

- The Windows upgrade smoke test runs for releases and manual runs, not
  on pull requests. Fetching the previous `.msi` counted as a download, so
  pull requests made up most of the `.msi` download count.
- The chat's Chat mode is called Ask in English, so a phone-width Studio
  no longer shows two "Chat" controls (the Chat/Preview/Files switch and
  the mode tabs).
- Home's example briefs read "e.g. …", so they do not look like an
  instruction.

### Fixed

- OpenCode 2 works. Onboarding's agent test and every run failed with
  "Unrecognized flag: --dir": OpenCode 2 dropped `--dir` and takes the
  project from its working folder. Contour tells the two apart by
  `opencode run --help`: 2.x runs with `--standalone` (a private server,
  so the run's MCP settings apply and no background service is left
  behind) and `--auto` instead of `--dangerously-skip-permissions`; 1.x
  keeps `--dir`; when the help does not answer in time, `opencode
  --version` decides. Upgrading OpenCode while Contour runs takes effect
  on the next run (and on Check again) without restarting the app.
  OpenCode 2's tool calls (no `callID`, `path` for the file) show in the
  chat and count as written files.
- Studio on a phone: a deck hides the thumbnail column, so the slide gets
  the width, and Present wraps under the slide arrows instead of past the
  edge. The slide buttons are 44 px touch targets.
- Onboarding on a phone: the brand URL field takes the whole row; the
  Extract button goes under it.
- Integrations on a phone shows all three tabs ("Connect an agent" is the
  shorter label), and the agent launch command wraps inside its card.
- Integrations ▸ Install says what happened with the client's name and
  what to do next ("Contour is now available in Cursor. Restart it to
  load the server.") instead of "installed contour into cursor", and shows
  that it is working while the agent's settings are updated.
- "Saved to … as vN" shows only on the tab of the file that was saved.
- The two PowerPoint exports download under different names:
  `<file>-images.pptx` and `<file>-editable.pptx`.
- A PDF export of a page without a `<title>` is titled after its file,
  not "index.html".
- Template industries read "HR" and "AI", not "Hr" and "Ai", in the
  filter and on the template's detail badge.
- MCP works again after upgrading from 0.2.0-beta.4 or earlier without
  pressing Install again. Those versions registered
  `<app> mcp --daemon-url http://127.0.0.1:<port>` with a port that is
  dead after the app restarts. When nothing answers at `--daemon-url` or
  `OD_DAEMON_URL` within 1 s, `mcp` now uses the running app's URL from
  `daemon.lock` and says so on stderr. See "MCP does not connect after an
  upgrade" in docs/troubleshooting.md.

## [0.2.0-beta.5] - 2026-10-28

### Added

- Pull requests run the workspace tests on Windows (`test (windows-2025)`
  in `ci.yml`), not only a compile check.
- The Windows smoke test installs the MCP server into Claude Code and
  Codex the way Integrations does, through npm-style `.cmd` shims, and
  checks the command each one gets. It then installs the latest published
  release, makes a project, installs the new `.msi` over it and checks
  there is one uninstall entry with the new version, the app starts and
  the data folder is untouched (`scripts/windows-upgrade-smoke.ps1`).

### Fixed

- Integrations ▸ Install (MCP into Claude Code, Codex) works from the
  desktop app. It registered `<app> mcp`, which opened a second window
  instead of serving MCP; the app now runs the MCP stdio server for `mcp`
  (as `od mcp`). The app's port changes per launch, so it registers no
  `--daemon-url`: `mcp` takes `--daemon-url`, then `OD_DAEMON_URL`, then
  the running app's URL from `daemon.lock`. An AppImage registers its
  `.AppImage` file rather than the mount that goes when it quits. The
  Linux and Windows smoke tests run the registered command.
- Folder import, project locations and linked folders refuse the home
  folder on Windows too (they read `HOME`, which Windows does not set).
- Design system cards show the right colors when a `DESIGN.md` has
  Windows (CRLF) line ends, as every bundled one has in the Windows
  installer. Color tables were skipped, so 11 bundled systems showed other
  swatches than on macOS and Linux.
- On Windows, installing the MCP server into an agent gives it the app's
  plain path (`C:\Program Files\…`), not the `\\?\C:\…` form.

## [0.2.0-beta.4] - 2026-10-28

### Added

- Windows 10 and 11 (x64) are supported platforms. Every release's `.msi`
  is installed silently, opened from its Start menu shortcut, runs an agent
  turn and a PDF export, and is uninstalled on clean Windows Server 2025
  and 2022 before the release is drafted (`windows-smoke.yml`). An
  installer that builds but fails this stops the draft; the Windows build
  itself stays best effort.
- Getting started explains installing Contour on Windows (SmartScreen:
  More info ▸ Run anyway), silent installs, uninstalling and where the logs
  are; troubleshooting covers SmartScreen, a failed install and a blank
  window.

### Fixed

- Windows finds agent CLIs installed with npm (`claude.cmd`) or a native
  installer (`claude.exe`). Detection looked for the bare name, which on
  Windows is npm's `sh` script or nothing. It also looks in
  `%USERPROFILE%\.local\bin` and `%APPDATA%\npm`, and reads `Path` from
  the registry, so an agent installed after signing in to Windows is found
  without signing out; onboarding has Check again on Windows too.
- Integrations ▸ install the Contour MCP server into Claude Code or Codex
  works on Windows: it ran npm's `sh` script (`claude`, "not a valid Win32
  application") or found nothing, instead of `claude.cmd` or `claude.exe`.
- PDF, PNG and PPTX export work on Windows: Edge was handed a page address
  it could not open (`file:////%3F/C:/…`) and the export failed after two
  minutes with "loading the page: Request timed out".

## [0.2.0-beta.3] - 2026-10-27

### Added

- Ubuntu 22.04 LTS and 24.04 LTS (x64) are supported platforms. Every
  release's `.deb` and AppImage are installed and opened on clean Ubuntu
  22.04 and 24.04 before the release is drafted (`linux-smoke.yml`):
  the app starts, an agent runs a turn and PDF export works.
- Getting started explains installing, updating and removing Contour on
  Ubuntu, FUSE for the AppImage, and where the logs are; troubleshooting
  covers a blank window under Wayland.

### Fixed

- The Linux `.deb` and AppImage open the app instead of "UI bundle not
  found".
- Contour is listed under Graphics and Development in the Linux app menu,
  with a proper description, and the `.deb` recommends `xdg-utils`.
- The menu bar has one Help menu, and Project comes before Window.
- The Windows installer (`.msi`) builds for pre-release versions: WiX gets a
  numeric version (`0.2.0-beta.2` → `0.2.0.102`) from `scripts/msi-version.sh`.

## [0.2.0-beta.2] - 2026-10-26

### Changed

- The macOS app needs macOS 13.3 or later: the preview's reload guard relies
  on the browser telling the app's own loads from the page's, which older
  versions of the system web view do not do.

### Fixed

- A plugin run whose agent finished at once (a quick failure, a fast model) no
  longer loses its GenUI questions: they are asked before the agent starts.
- The preview no longer stops with "the page kept reloading itself" when files
  are saved in quick succession (an agent writing many files, fast manual
  edits); a page that really reloads itself is still stopped.
- A page that loads itself again under a new preview address each time is
  stopped like any other reload loop: only loads the app starts get an edit
  key, so the page cannot pass for the app saving fast.
- A plugin run canceled while its GenUI questions were being asked no longer
  leaves them waiting in the chat for a run that never started.
- The Windows build compiles without warnings.

## [0.2.0-beta.1] - 2026-10-26

### Added

- The desktop app writes its log to `<data folder>/logs/daemon.log` (rolled over
  at 5 MB, 5 files kept), so a launch from Finder keeps it; `od daemon start
  --log-file` or `OD_LOG_FILE=1` does the same for the CLI daemon. A panic
  writes its message and stack there before the app quits.
- Help ▸ Report Issue and Export diagnostics include the last 200 lines of that
  log, with secret-looking values redacted wherever they sit (`api_key=…`, a
  `?token=…` in a URL, `Bearer …`). Nothing is sent anywhere. Report Issue now
  opens that log folder instead of the run folder.

### Changed

- Templates show a name and a description written for people ("CRM table (live
  data)" instead of "Crm Table Live"); the agent-facing "Use when the brief asks
  for…" text no longer appears in the UI, and each example has its own
  description. Languages without a translation show the English text.
- The Swiss-print web page and four other templates are filed under the right
  type (a web page was listed as Video, decks as Image).
- Templates are sorted by the name on the card; no two share a name, and the
  sample decks are about made-up companies, not about Contour.
- Plugins say what they do for you; kind, atoms, pipeline stages and
  capabilities moved under Developer details, and the filter chips read
  "Workflows" and "Building blocks".
- Design systems are described by their look (the first paragraph of their
  DESIGN.md) on their page and in Home's picker, instead of the maintainer note
  "Bundled … package for X, derived from curated DESIGN.md…"; in the picker, a
  brand-named system also carries the trademark note.
- Home's template picker is sorted by the name shown.
- The example briefs of the Code migration and Media generation plugins read as
  a user would write them.
- Brand-named design systems show "Inspired by <Brand>'s public design language.
  Not affiliated with or endorsed by <Brand>. Trademarks belong to their owners."
  on their page, in every UI language.
- The README opens with what Contour is (no telemetry, runs on your machine, uses
  the agent CLI you have), a recorded demo, and how it differs from OpenDesign.
- Home keeps one composer with one row of controls: the "Recommended for you"
  strip is gone, and New design system, Create plugin and From folder moved into
  the "+" menu. New design system opens the same dialog as the Design systems
  page, with every source.
- The Studio names the project at the top of the chat, with the conversation
  under it; the files panel is headed "Files".
- The Export menu folds the image formats under Image and the two PowerPoint
  kinds under PowerPoint, lists only the formats the open file exports to, and
  says "MP4 video".
- Settings saves Permissions, Appearance and Language as soon as they change;
  the agent card ("Save agent") and the API provider form ("Save and use") each
  have their own Save, never both at once.
- Messages are named by what was asked, with the state as a badge, and the page
  is called Messages everywhere. Each run keeps the message it answered
  (`prompt` in `GET /api/runs` and `GET /api/runs/:id`).
- The chat says what the agent did ("Updated plan", "Wrote", "1 new") instead of
  tool names such as `TodoWrite`.
- New routines start on "New project each run", and the form goes back to it
  after an edit is saved or cancelled.
- "+" on Home names its two folder items by what they do: "Open a folder as a
  project" and "Let the agent read a folder".
- The run status says "1 file written" / "N files written".
- Media and Templates say "Audio"; Media ▸ Generate has one way in, real selects
  and a Set up providers button.
- Segmented controls, tab lists and radio chips move with the arrow keys and are
  one Tab stop each.
- Onboarding: when an installed agent fails its test, the reason and "<Agent> did
  not pass its test. Update it, or install one of these instead." sit right under
  it, on the first screen; "Still no agent found" names both `claude --version`
  and `codex --version`.

### Fixed

- `/api/runs` keeps only the first line of each run's prompt (up to 200
  characters) instead of the whole message, which the run list polled every
  few seconds; runs saved before this are cut the same way when loaded.
- The "deliverable checked" log line compares whole paths: a run that writes
  `old/index.html` next to the entry `index.html` counts as another page.
- Renaming a project to a blank name keeps the old name and says a name is
  required; failed renames, duplicates and deletes now show their error (QA-001).
- The API provider form no longer saves a provider that needs a key without one;
  it says "API key required" and Continue stays off (QA-005).
- Esc closes the drop-down menus: Export, Screenshot, Present, the project menu and
  the files panel menus (QA-004).
- Leaving a Markdown file right after typing no longer panics (QA-009).
- Cancel in the delete-conversation dialog no longer throws a JS error (QA-010).
- Tablet and Phone previews lay the page out at 820 and 390 px and scale it down when
  the pane is narrower, so device media queries apply (QA-003).
- Edit panel: an Apply in one tab, or typing while it saves, no longer wipes what
  was typed and not applied in another field (QA-006).
- With an edit panel change not applied, closing or reloading the page asks first,
  and so does a link that leaves the page (QA-007).
- A message sent right after opening a project no longer vanishes from the chat
  when the stored transcript arrives (QA-002).
- Drafts are kept: the Studio composer per project and conversation, and Home's brief
  and design system, across reloads and visits until sent (QA-008).
- A run that writes another page (a deck next to `index.html`) opens it in a tab
  instead of warning that the entry file was not updated.
- The "Media library" project that holds uploads no longer shows in Projects,
  Recent or the Automations project list.
- Onboarding's brand extraction runs the agent the user picked and tested, not
  the first one found; "Not logged in" and "not signed in" count as a missing
  sign-in.
- A link to a project that does not exist says "This project was deleted or the
  link is wrong." and offers only All projects: no Retry, tabs, Export, files or
  pickers, and the composer is off. Unknown addresses get a "Page not found"
  page with Go to Home.
- An empty template search offers Clear filters; Design systems search matches
  the description people read, not the package note; the Skills tab drops the
  "Use when…" text meant for the agent.
- The "first design is ready" hint closes when the next message is sent.
- At 390 px, Preview closes the side chat and New project leads the Projects
  header; comment chips read "h1: …"; the command palette no longer matches
  scattered letters ("set" found "Quarterly marketing site").

## [0.1.0] - 2026-10-24

First release: a Rust rewrite of [OpenDesign](https://github.com/nexu-io/open-design)
that runs entirely on your machine, at feature parity with the original app
(207 of 207 scored rows, [docs/parity.md](docs/parity.md)).

### Added

- **Daemon and CLI** (`od`): HTTP + SSE + WebSocket API on `127.0.0.1:7456`,
  one daemon per data folder, thin CLI clients for projects, files, runs,
  lint, export, media, plugins and MCP.
- **Desktop app** (Tauri 2): the daemon runs inside the app on a random
  loopback port; native folder picker, menus, login-shell `PATH` for agents.
- **Agents**: 6 coding-agent CLIs (Claude Code, Codex, Cursor Agent, Copilot,
  OpenCode, Qwen Code) and 10 ACP agents, detected on `PATH`; auto or ask
  permission mode; BYOK with 26 provider presets (Anthropic, OpenAI-compatible,
  Azure OpenAI and more).
- **Studio**: chat with the agent, live preview with comments, inspect and
  direct edits written back to the source, file versions, tweaks, decks,
  code view with highlighting, terminal tabs (xterm.js, bundled).
- **Content**: 169 skills, 115 design templates, 152 design systems, craft
  guides and plugins copied from OpenDesign with their licences (`NOTICE`).
- **Export**: self-contained HTML, ZIP, PDF (raster and vector), PNG/JPEG,
  PPTX (image and editable), MP4, React component as HTML; uses the Chrome,
  Edge or Chromium already installed.
- **Automations**: routines on a local cron schedule, never overlapping.
- **MCP**: Contour as an MCP server for other agents (`od mcp install`) and
  as an MCP client for stdio/HTTP servers (OAuth 2.1 PKCE).
- **Media**: image, video and audio generation with your own keys.
- **UI** in 20 languages, light and dark themes, keyboard shortcuts and a
  command palette.
- **Data folder migration**: the first run moves an existing
  `open-design-rs` data folder to `contour`, leaving a link at the old path
  on macOS and Linux.
- **Project tooling**: `make help` targets for setup, dev, test, e2e, lint,
  bundles, install and versioning; GitHub Actions for CI and releases;
  cargo-deny policy; docs for users and contributors.

### Fixed

- The hidden ZIP input on the Projects page has an accessible name (axe `label`).

[Unreleased]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.97...HEAD
[0.2.0-beta.97]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.96...v0.2.0-beta.97
[0.2.0-beta.96]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.94...v0.2.0-beta.96
[0.2.0-beta.94]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.93...v0.2.0-beta.94
[0.2.0-beta.93]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.91...v0.2.0-beta.93
[0.2.0-beta.91]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.90...v0.2.0-beta.91
[0.2.0-beta.90]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.89...v0.2.0-beta.90
[0.2.0-beta.89]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.88...v0.2.0-beta.89
[0.2.0-beta.88]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.87...v0.2.0-beta.88
[0.2.0-beta.87]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.86...v0.2.0-beta.87
[0.2.0-beta.86]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.83...v0.2.0-beta.86
[0.2.0-beta.83]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.82...v0.2.0-beta.83
[0.2.0-beta.82]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.81...v0.2.0-beta.82
[0.2.0-beta.81]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.80...v0.2.0-beta.81
[0.2.0-beta.79]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.78...v0.2.0-beta.79
[0.2.0-beta.78]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.77...v0.2.0-beta.78
[0.2.0-beta.77]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.76...v0.2.0-beta.77
[0.2.0-beta.76]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.75...v0.2.0-beta.76
[0.2.0-beta.75]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.74...v0.2.0-beta.75
[0.2.0-beta.74]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.73...v0.2.0-beta.74
[0.2.0-beta.73]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.72...v0.2.0-beta.73
[0.2.0-beta.72]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.71...v0.2.0-beta.72
[0.2.0-beta.71]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.70...v0.2.0-beta.71
[0.2.0-beta.70]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.69...v0.2.0-beta.70
[0.2.0-beta.69]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.68...v0.2.0-beta.69
[0.2.0-beta.68]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.67...v0.2.0-beta.68
[0.2.0-beta.67]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.66...v0.2.0-beta.67
[0.2.0-beta.66]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.65...v0.2.0-beta.66
[0.2.0-beta.65]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.64...v0.2.0-beta.65
[0.2.0-beta.64]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.63...v0.2.0-beta.64
[0.2.0-beta.63]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.62...v0.2.0-beta.63
[0.2.0-beta.62]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.61...v0.2.0-beta.62
[0.2.0-beta.61]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.60...v0.2.0-beta.61
[0.2.0-beta.60]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.59...v0.2.0-beta.60
[0.2.0-beta.59]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.58...v0.2.0-beta.59
[0.2.0-beta.58]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.56...v0.2.0-beta.58
[0.2.0-beta.56]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.55...v0.2.0-beta.56
[0.2.0-beta.55]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.54...v0.2.0-beta.55
[0.2.0-beta.54]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.53...v0.2.0-beta.54
[0.2.0-beta.53]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.51...v0.2.0-beta.53
[0.2.0-beta.51]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.50...v0.2.0-beta.51
[0.2.0-beta.50]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.49...v0.2.0-beta.50
[0.2.0-beta.49]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.48...v0.2.0-beta.49
[0.2.0-beta.48]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.47...v0.2.0-beta.48
[0.2.0-beta.47]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.46...v0.2.0-beta.47
[0.2.0-beta.46]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.45...v0.2.0-beta.46
[0.2.0-beta.45]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.44...v0.2.0-beta.45
[0.2.0-beta.44]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.43...v0.2.0-beta.44
[0.2.0-beta.43]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.42...v0.2.0-beta.43
[0.2.0-beta.42]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.41...v0.2.0-beta.42
[0.2.0-beta.41]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.40...v0.2.0-beta.41
[0.2.0-beta.40]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.39...v0.2.0-beta.40
[0.2.0-beta.39]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.38...v0.2.0-beta.39
[0.2.0-beta.38]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.37...v0.2.0-beta.38
[0.2.0-beta.37]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.36...v0.2.0-beta.37
[0.2.0-beta.36]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.35...v0.2.0-beta.36
[0.2.0-beta.35]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.34...v0.2.0-beta.35
[0.2.0-beta.34]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.33...v0.2.0-beta.34
[0.2.0-beta.33]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.32...v0.2.0-beta.33
[0.2.0-beta.32]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.31...v0.2.0-beta.32
[0.2.0-beta.31]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.30...v0.2.0-beta.31
[0.2.0-beta.30]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.29...v0.2.0-beta.30
[0.2.0-beta.29]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.28...v0.2.0-beta.29
[0.2.0-beta.28]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.27...v0.2.0-beta.28
[0.2.0-beta.27]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.26...v0.2.0-beta.27
[0.2.0-beta.26]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.25...v0.2.0-beta.26
[0.2.0-beta.25]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.24...v0.2.0-beta.25
[0.2.0-beta.24]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.23...v0.2.0-beta.24
[0.2.0-beta.23]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.22...v0.2.0-beta.23
[0.2.0-beta.22]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.21...v0.2.0-beta.22
[0.2.0-beta.21]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.20...v0.2.0-beta.21
[0.2.0-beta.20]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.19...v0.2.0-beta.20
[0.2.0-beta.19]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.18...v0.2.0-beta.19
[0.2.0-beta.18]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.17...v0.2.0-beta.18
[0.2.0-beta.17]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.16...v0.2.0-beta.17
[0.2.0-beta.16]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.15...v0.2.0-beta.16
[0.2.0-beta.15]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.14...v0.2.0-beta.15
[0.2.0-beta.14]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.13...v0.2.0-beta.14
[0.2.0-beta.13]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.12...v0.2.0-beta.13
[0.2.0-beta.12]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.11...v0.2.0-beta.12
[0.2.0-beta.11]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.10...v0.2.0-beta.11
[0.2.0-beta.10]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.9...v0.2.0-beta.10
[0.2.0-beta.9]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.8...v0.2.0-beta.9
[0.2.0-beta.8]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.7...v0.2.0-beta.8
[0.2.0-beta.7]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.6...v0.2.0-beta.7
[0.2.0-beta.6]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.5...v0.2.0-beta.6
[0.2.0-beta.5]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.4...v0.2.0-beta.5
[0.2.0-beta.4]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.3...v0.2.0-beta.4
[0.2.0-beta.3]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.2...v0.2.0-beta.3
[0.2.0-beta.2]: https://github.com/quangphung218/contour-design/compare/v0.2.0-beta.1...v0.2.0-beta.2
[0.2.0-beta.1]: https://github.com/quangphung218/contour-design/compare/v0.1.0...v0.2.0-beta.1
[0.1.0]: https://github.com/quangphung218/contour-design/releases/tag/v0.1.0
