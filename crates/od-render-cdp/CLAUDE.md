# od-render-cdp

Renders pages with the Chrome / Edge / Chromium already installed, over CDP. Implements
`od_export::Renderer`. Map: `../../docs/architecture.md`. Paths below are relative to this folder.
Each invariant names its guard tests; the details live in those tests' doc comments.

## Owns
- Finding Chrome (`src/lib.rs:find_chrome`, env `OD_CHROME_PATH`) and starting it.
- The throwaway profile: mark, abandon, sweep (`src/lib.rs:Profile`).
- The browser kept running between operations, browser contexts of each operation's own (`src/warm.rs`).
- Page settle, animations, captures (`src/script.rs`), ffmpeg helpers.
- What a page adds late: `src/watch.js` runs before the page and notes it, `src/late.js` waits for it.
- The clock of a film's animations (`src/film.rs`).
- The dialogs a page opens (`src/dialogs.rs`): closed, as nobody is there to answer.
- The request gate: what a page may load (`src/gate.rs`).

## Entry points
- `src/lib.rs:CdpRenderer` (`impl Renderer`), built by od-server in `routes/export`, `routes/media`, `routes/w3`.
- Every browser starts in one place: `src/lib.rs:CdpRenderer::open_for` → `src/warm.rs:Pool::lease` → `Session::launch`
  → macOS `Session::launch_detached` (via `src/launch_services.rs:launch`), else or on failure `Session::launch_child`.
  The page opens in `Session::open`, in a browser context of the operation's own.

## Invariants
1. On macOS an `.app` bundle's binary starts through `/usr/bin/open -n -g -a` (LaunchServices), so macOS does not
   charge Chrome and its updater to Contour (App Management prompt). Never go back to `Browser::launch` for bundles.
   - `src/lib.rs::the_installed_chrome_starts_through_launch_services` (macOS), `src/launch_services.rs::only_a_bundles_main_executable_goes_through_launch_services`
2. The LaunchServices path passes the same switches as chromiumoxide.
   - `src/launch_services.rs::switches_carry_ours_and_the_sandbox_opt_out`, `tests/launch_flags.rs::chrome_gets_the_switches_as_written`
3. It falls back to a child when there is no bundle, a quarantined bundle not yet approved, no `ps` (`sandbox-exec`),
   no mark written, or LaunchServices failed; never a second browser.
   - `src/lib.rs::a_quarantined_bundle_skips_launch_services` (macOS), `src/launch_services.rs::only_an_unapproved_quarantine_waits_for_gatekeeper`
4. One 20 s deadline covers `open`, DevToolsActivePort and connect; the whole open stays within `OPEN_TIMEOUT`.
   - `src/launch_services.rs::an_open_that_hangs_times_out_and_is_killed`, `src/lib.rs::only_a_slow_launch_services_failure_costs_a_child_attempt` (macOS)
5. The profile is marked `od-opening` with our pid before `open` runs (`src/lib.rs:Profile::mark_opening`).
6. Every Chrome started is ended, even one LaunchServices starts late (killing `open` does not cancel its request).
   - `src/lib.rs::a_browser_that_launch_services_starts_late_is_ended`, `::a_render_cancelled_while_launch_services_opens_ends_the_late_browser` (macOS)
7. Every new profile sweeps stale ones.
   - `src/lib.rs::the_sweep_ends_what_runs_on_a_profile_given_up_on`, `tests/tmp_clean.rs::renders_leave_tmpdir_empty`
8. Closing a browser is capped at `CLOSE_TIMEOUT`, then it is killed; an export never waits on it.
   - `tests/stuck_exit.rs::a_browser_that_never_exits_does_not_hang_the_export`
9. The failure reason survives the retry: an empty child error keeps LaunchServices' reason.
   - `src/lib.rs::a_child_that_says_nothing_keeps_why_launch_services_failed`
10. Still exports finish entrance animations and pause infinite ones. MP4 frames never do: see 21.
    - `tests/animations.rs::exports_wait_for_entrance_animations` (real Chrome)
11. Test bundles are never quarantined (else Gatekeeper shows a dialog on the developer's screen).
    - `src/launch_services.rs::unquarantine_clears_a_bundle_all_the_way_down`
12. Every CDP call after the page opens is bounded by `STEP_TIMEOUT` (`Session::step`); a lost connection fails every
    waiting call at once. chromiumoxide itself waits forever on an unsettled promise and after the socket goes.
    - `tests/step_timeout.rs::a_page_that_never_settles_fails_every_export_in_time`, `::a_browser_killed_during_an_export_fails_it_at_once` (unix),
      `src/lib.rs::the_browser_counts_as_gone_once_its_connection_is_lost_or_ends`
13. A deck exports as its slides look: PDF pages and PPTX backgrounds match the slide screenshots, whatever the deck's
    `@page`, scripts, transforms and colour functions (`script::print_slides`, `show_slide`, `../od-export/src/pptx_layout.js:paint`).
    - `tests/deck_framework.rs::a_framework_deck_exports_as_the_user_sees_it`, `tests/deck_templates.rs` `prints_*`
      (kept complete by `a_test_prints_each_sampled_and_written_deck`; `OWN_PRINT_LAYOUT`, `containing-chain` list the cases)
14. The motion runtime inlined in the bundled video skills moves a film as GSAP 3.12.5 does when the frame bridge seeks it.
    - `tests/motion_runtime.rs::the_inlined_motion_runtime_moves_films_as_gsap_does` (real Chrome)
15. MP4 frames and deck slides are captured in up to four tabs, each in its own window and browser context; results
    match the one-tab capture (45 dB) and keep their place; one tab failing fails the export.
    - `src/lib.rs::frames_get_a_tab_per_30_frames_and_two_cores_up_to_four`, `tests/motion_templates.rs::frames_captured_in_tabs_match_frames_captured_in_one`,
      `tests/deck_templates.rs` `tabs_*` (`synced-windows`, `UNSTEADY_CAPTURE`), `tests/warm.rs::a_deck_unlike_itself_in_another_tab_fails_the_export`,
      `tests/no_escape.rs::deck_tabs_cannot_frame_local_files_or_reach_ip_literals`
16. One browser per renderer and launch key is kept running between operations (`src/warm.rs:Pool`); each operation
    has its own browser contexts. It quits when idle, on `close_browsers` and when the renderer drops; a hung or lost
    browser is let go of and the open tried once more; the last holder closes it, never `Browser.close` under another export.
    - `tests/warm.rs` (`two_exports_start_one_browser`, `a_hung_browser_is_let_go_of_and_the_export_opens_on_a_new_one`,
      `a_browser_let_go_of_under_another_export_quits_when_it_is_done`, `an_export_sees_nothing_of_the_one_before`),
      `src/lib.rs::a_kept_browser_gets_at_most_30_s_to_open_the_page`, `../od-server/tests/shutdown_chrome.rs::sigterm_ends_the_browser_kept_between_exports`
17. Chrome opens no file but the page. `src/gate.rs` pauses every request: a project file the page asks for is read
    here through `RenderTarget::files` and answered with its bytes; a document (frame, navigation), another `file://`
    URL and the network fail. So do `fetch` and `XMLHttpRequest`, for project files too: a page shows its files, and
    its scripts read the text of none but stylesheets (`cssRules`, CSS modules). They also read a picture's pixels
    through a canvas. Where the page shows a picture, no text is put into it: `Allowed::data_url` asks
    `od_export::image::is_picture`. A script reads back what the bundler embeds too, so each place of the page gets
    only a file it can use (`../od-export/src/standalone.rs:AssetKind::takes`), never any other text; a new place to
    embed needs a kind. Still in the output: the text of a page, stylesheet, script, SVG, caption file or web manifest
    that the page itself loads as one. What a project may give is its source's to say
    (`../od-server` `LiveSource`), never a path check here. A capture waits for what the gate gave
    (`Session::arrive`), so call it after each script that may show something new. A request can reach the
    gate after the script's answer reached us. So `arrive` first loads a marker image in the page and in each frame it
    can read (`src/gate.rs:Gate::marker`). These scripts run in every page: use no name a page may replace (`Image`, `setTimeout`),
    and bound the wait in Rust (`Session::eval_within`). A film fails (`FilmMiss::Late`) once no file came for
    `Session::film_files_timeout`; a still export goes on without them after `FILES_TIMEOUT`. Waits for files the export
    already waited for share `FILES_BUDGET`; past it the export fails (`Session::charge`). A project file that is there and
    cannot be had (over 50 MiB, or unreadable) ends a film at once, and the error names it (`Allowed::film_loss`,
    `RenderError::film_misses`). A still export goes on without it, with a log line. A file that is not there, or that
    the source or the gate refuses, stays out of both (`od_export::standalone::Unusable::of` tells them apart).
    - `tests/page_files.rs` (`a_film_fails_and_names_a_file_it_cannot_have`, `a_film_goes_on_without_a_file_that_is_not_there`),
      `tests/no_escape.rs`, `../od-server/tests/export_chrome.rs`,
      `../od-export/tests/standalone.rs::only_a_picture_is_embedded_as_one`, `::each_place_takes_only_the_files_it_can_use`,
      `../od-server/src/routes/export/mod.rs::a_script_is_given_only_what_the_file_list_shows`
18. No script of a rendered page has a way out, past the gate too. The gate does not see WebSocket, WebRTC, or the
    requests of a sandboxed frame or a popup. The page's policy `connect-src 'none'` (`src/gate.rs:PAGE_CSP`) stops
    WebSocket. `RENDER_SWITCHES` stop the rest: a proxy with no address, `localhost` included, and
    `webrtc-ip-handling-policy`. Every path of the renderer gets both.
    - `tests/no_escape.rs::a_page_has_no_way_out_past_the_gate`, `src/gate.rs::a_script_gets_no_bytes_to_read`
19. A still export shows what its page adds after a timer of up to 2 s, or on scroll (#691). There is one rule for all
    of them, `Session::settle_page` (`docs/spec.md`, "Stable page"): never a wait for one pattern. It ends within
    `LATE_BUDGET`, and a page that never stands still is exported all the same; `late` says that content may be missing.
    Two rules, with no case for one kind of page. (1) Growing is having more than ever before, counted on what stays:
    a new element counts in the one it was put in, the attributes on the whole page (`watch.js`). (2) After the scroll
    the first screen and what is fixed to the window are as before it; the rest of the page stays as the scroll left
    it, with no guess at an earlier state (a class put back brought placeholders back); what the page's own timers
    changed is left alone (`late.js`). A page that is whole without the scroll must not export worse for it
    (known limit: content it hides for good once past). A deck takes no part, unless a script builds it after the page is
    parsed (`PageInfo::builds`); then each tab waits as the first one did. `Renderer::render_image` loads a page once,
    whichever it is: do not call `render_slides` to find out, and `capture_page` after it.
    What a page hides again after the scroll is not guessed at; it is told as missing if it shows on a second visit.
    `watch.js` wraps the page's timers. Our own scripts use its `native` ones, else the page counts as not stable.
    - `tests/late_content.rs` (real Chrome), `../od-server/tests/export.rs::an_export_of_a_page_still_adding_content_says_so`
20. A page that exports without the wait of 19 exports with it, whatever it does meanwhile. Once loaded it stays: the
    gate answers a navigation of the tab with `Aborted` (`BlockedByClient` puts an error page in its place), but not
    while the page loads, as one may load itself once more. Dialogs are closed (`src/dialogs.rs`). The gate does not see
    `about:blank`, `blob:`, `history.back()` or `javascript:`. So any other failure after the wait began loads the page
    again and exports it at once, `late` (`CdpRenderer::still`, `Purpose::Plain`), within `RESCUE_LIMIT`. So does a page
    lost before the wait: Chrome refused a step (`Session::step`), or another document loaded (`has_loaded_its_page`). That
    marks the page as it has loaded, and `is_on_its_page` looks for the mark at the end: between two steps it may go
    without an error.
    The second time the page's timers run for 250 ms of their own delays (`script::plain_timers`), or they take the page
    away again on a busy computer. Those that had run by the end of the first load (`ran` in `watch.js`) run too, or what
    they show is missing; if the page is lost again, a last go holds them. Each slide shown has as long again (`script::RENEW_TIMERS`). Our own scripts take
    their timer from `script::TIMERS`. A page that leaves the second time too, as it loads, fails with that reason. A browser that quit still
    fails. Open a new still export through `CdpRenderer::still`, and handle no lost page in a step of its own.
    Known limit: a page that hangs before it has settled fails after `STEP_TIMEOUT`, as without the wait.
    - `tests/interrupted.rs` (real Chrome)
21. Frame N of a film shows the page's animations as they are at N / fps, however slow the computer is, in every tab.
    Their clock stands still from before the page loads (`src/film.rs:FilmClock`), so an animation that nothing puts at
    the film's time stays at its start: none may be missed. `script::frame_ready` finds what `getAnimations()` lists,
    also in open shadow roots and frames; `FilmClock::hand_over` brings the rest (closed shadow roots, SVG `<use>`).
    SVG `<animate>` (SMIL) stops with the same clock and is in neither: each `<svg>` gets the time.
    On the way to a frame `Session::show_frame` stops where an animation begins or ends, as the page may start the next
    one there; each stop is a step of its own. When a timeline may start CSS animations, no frame is skipped on the way.
    **The page's own time wins.** The film puts at its time only what runs by the browser's clock, and does so before the
    timelines are sought. What a timeline gives a time of its own keeps it (`yieldToPage`), a paused `<svg>` is left
    alone, and `requestAnimationFrame` gives the computer's time (`FRAME_TIME`). Add no case for one kind of page.
    A page that registers its timeline once an animation is over is taken ahead to that end, then back to 0 s. Only the
    time of the animations goes back: what the page did on the way (a next scene, a class) stays. So the film goes ahead
    only when it fails without the timeline, and after 100 turns of a 50 ms timer. Count turns, never the clock: a timer
    that the page set for earlier runs first, also on a busy computer.
    Known limits: a timeline that the film can do without is there from the frame at which that animation ends, and a
    required one that comes by a timer after more than 5 s finds the scenes before it over.
    A new kind of animation needs a row in `ROWS` of the test.
    - `tests/films.rs` (real Chrome)

## Traps
- A CSS background is in no list a page can wait on: the gate says which pictures it gave, and the page decodes them.
- A script's answer and the requests the script made come from Chrome in no fixed order. On an idle machine two
  animation frames between them hide it. On a busy one 12 of 4800 frames were captured blank (#674), and a page was not
  measured again (#677). Never ask the gate what came without the marker.
- A paused request the page dropped meanwhile answers with an error: go on with the next one, never stop the gate.
- The GitHub macOS runner's Chrome is quarantined, so `open` waits for Gatekeeper forever (#233).
- A `ps -A` right beside the child launch loses a fast-exiting child's stderr (chromiumoxide 0.9.1 race, still open).
- A finished animation with fill `none` leaves `getAnimations()`; never `Finish` before MP4 frames, and never let one
  run by the computer's clock: any page with a script waits 1 s for its timeline, longer than most entrances.
- A WebSocket Close frame leaves chromiumoxide's handler pending; that case only ends at `STEP_TIMEOUT`.
- `getComputedStyle` keeps `oklch()` and `lab()` as written: convert colours in the page script, not in Rust.
- A print probe of a template's `example.html` sees no `assets/`: bundle it first (`standalone::bundle`).
- A second tab in the first window gets no animation frames: open each extra tab in its own window.
- MP4 frames of a tab that starts mid-film differ by a pixel: compare frames by PSNR, not bytes.
- The kept browser's handler runs on the runtime that started it: never share it across runtimes or kill every kept browser process-wide.
- `host-resolver-rules` and the proxy stop IP literals and `localhost` too: a listener that hears nothing does not show
  that the request gate works. The local files in `tests/no_escape.rs` and `tests/page_files.rs` do.
- Chrome 159 knows neither the policy `webrtc 'block'` nor the switch `force-webrtc-ip-handling-policy`. Deleting
  `RTCPeerConnection` in a script of ours misses popups and sandboxed frames.
- A CSS animation on a view timeline has a percentage as `endTime`, so `odFinishAnimations` pauses it at its start.
  `late.js` then puts it where it is in the middle of the window.
- `Animation.setPlaybackRate` 0 stops more than animations: the time `requestAnimationFrame` gives, `finished`, SVG
  `<animate>` and `document.timeline.currentTime`. `performance.now()` goes on.
- `Animation.resolveAnimation` lets go of the object it gave before: use each one before you ask for the next.

## Check
- Most launch tests run only on macOS. CI runs them in the `chrome-macos` job of `../../.github/workflows/ci.yml`,
  every night, on a manual run and for a tag, never on a PR. When you change launch, run
  `cargo test -p od-render-cdp -p od-cli` on a Mac before you push.
- Two launch tests in `tests/launch_services.rs` are `#[ignore]`; when you change launch, run them by hand:
  `cargo test -p od-render-cdp --test launch_services -- --ignored` (see `../../docs/development.md`, "Browser launch").
- Every bundled deck: `OD_DECK_TEMPLATES=all cargo test -p od-render-cdp --test deck_templates` (about 15 min).
