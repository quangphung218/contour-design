# od-render-cdp

Renders pages with the Chrome / Edge / Chromium already installed, over CDP. Implements
`od_export::Renderer`. Map: `../../docs/architecture.md`. Paths below are relative to this folder.

## Owns
- Finding Chrome (`src/lib.rs:find_chrome`, env `OD_CHROME_PATH`) and starting it.
- The throwaway profile: mark, abandon, sweep (`src/lib.rs:Profile`).
- The browser kept running between operations, browser contexts of each operation's own (`src/warm.rs`).
- Page settle, animations, captures (`src/script.rs`), ffmpeg helpers.

## Entry points
- `src/lib.rs:CdpRenderer` (`impl Renderer`), built by od-server in `routes/export`, `routes/media`, `routes/w3`.
- Every browser starts in one place: `src/lib.rs:CdpRenderer::open_for` → `src/warm.rs:Pool::lease` → `Session::launch`
  → macOS `Session::launch_detached` (via `src/launch_services.rs:launch`), else or on failure `Session::launch_child`.
  The page opens in `Session::open`, in a browser context of the operation's own.

## Invariants
1. On macOS an `.app` bundle's binary starts through `/usr/bin/open -n -g -a` (LaunchServices),
   so macOS does not charge Chrome and its updater to Contour (App Management prompt).
   - `src/lib.rs::the_installed_chrome_starts_through_launch_services` (macOS)
   - `src/launch_services.rs::only_a_bundles_main_executable_goes_through_launch_services`
2. The LaunchServices path passes the same switches as chromiumoxide (`src/launch_services.rs:switches`).
   - `src/launch_services.rs::switches_carry_ours_and_the_sandbox_opt_out`, `tests/launch_flags.rs::chrome_gets_the_switches_as_written`
3. Fall back to a child when: no bundle, a quarantined bundle not yet approved (`awaits_approval`),
   `ps` cannot run (`sandbox-exec`), the mark cannot be written, or LaunchServices failed.
   - `src/lib.rs::a_quarantined_bundle_skips_launch_services` (macOS)
   - `src/launch_services.rs::only_an_unapproved_quarantine_waits_for_gatekeeper`
4. One 20 s deadline (`LAUNCH_SERVICES_TIMEOUT`) covers `open`, DevToolsActivePort and connect;
   the whole open stays within `OPEN_TIMEOUT` (90 s) (`src/lib.rs:spent_a_launch`).
   - `src/launch_services.rs::an_open_that_hangs_times_out_and_is_killed`
   - `src/lib.rs::only_a_slow_launch_services_failure_costs_a_child_attempt` (macOS)
5. The profile is marked `od-opening` with our pid before `open` runs (`src/lib.rs:Profile::mark_opening`).
6. Every Chrome started is ended, even one LaunchServices starts late: a failed or cancelled
   marked profile is kept, ended now and watched for 120 s (`Profile::abandon`, `watch_abandoned`, `Drop`).
   - `src/lib.rs::a_browser_that_launch_services_starts_late_is_ended` (macOS)
   - `src/lib.rs::a_render_cancelled_while_launch_services_opens_ends_the_late_browser` (macOS)
7. Every new profile sweeps stale ones (`src/lib.rs:sweep_stale_profiles`).
   - `src/lib.rs::the_sweep_ends_what_runs_on_a_profile_given_up_on`, `tests/tmp_clean.rs::renders_leave_tmpdir_empty`
8. Close of a browser (idle, or `close_browsers`) is capped at 10 s (`CLOSE_TIMEOUT`), then it is killed; a detached
   one waits until nothing uses the profile (`wait_profile_unused`). An export never waits on it.
   - `tests/stuck_exit.rs::a_browser_that_never_exits_does_not_hang_the_export`
9. The failure reason survives the retry: an empty child error keeps LaunchServices' reason (`with_detached_reason`).
   - `src/lib.rs::a_child_that_says_nothing_keeps_why_launch_services_failed`
10. Still exports finish entrance animations and pause infinite ones; MP4 frames leave them playing
    (`src/script.rs:settle`, `Animations::Play`).
    - `tests/animations.rs::exports_wait_for_entrance_animations` (real Chrome)
11. Test bundles are never quarantined (else Gatekeeper shows a dialog on the developer's screen).
    - `src/launch_services.rs::unquarantine_clears_a_bundle_all_the_way_down`
12. Every CDP call after the page opens is bounded by `STEP_TIMEOUT` (60 s, `Session::step`); a lost
    connection ends the handler task, which fails every call waiting at once (`unless_gone`). Failure goes
    through `Session::close` like any other. The handler runs outside any export's span (it outlives the export
    that started the browser).
    - `tests/step_timeout.rs::a_page_that_never_settles_fails_every_export_in_time`
    - `tests/step_timeout.rs::a_browser_killed_during_an_export_fails_it_at_once` (unix)
    - `src/lib.rs::a_command_past_chromiumoxides_wait_says_so_in_words`; QA e2e `e2e/qa/export.qa.mjs:"EXP-16"`
    - `src/lib.rs::the_browser_counts_as_gone_once_its_connection_is_lost_or_ends` (`drive`)
13. A deck exports as its slides look: the vector PDF page is the paper (13.333 in), the page's own
    `@page` size is overridden, every slide prints with the display the deck's active classes give (pinned, a deck script may take the classes off), unbroken, holding its
    own `position: fixed` boxes (`contain: size layout`), exactly `w`×`h` with its padding and border inside (`border-box`),
    under ancestors without an inline width, margin, padding, border or `min-height` (screenshots: without
    `transition` or any property that holds a `fixed` box: transforms, `perspective`, `transform-style`, `filter`,
    `backdrop-filter`, `contain`, `content-visibility`, `will-change`),
    held again after a deck script answers the classes (`script::print_slides`, `show_slide`); the deck's own `@media print`
    rules still apply (`<deck-stage>` needs them); the editable PPTX background is the first box
    from the slide up with an opaque paint (its colour, else a gradient's first opaque stop), and every
    colour goes out as `rgb()` (`../od-export/src/pptx_layout.js:paint`, `rgb`).
    - `tests/deck_framework.rs::a_framework_deck_exports_as_the_user_sees_it` (real Chrome, the shipped deck skeleton, oklch)
    - `tests/deck_templates.rs` `prints_*` (real Chrome, PDF pages rasterised against the slide screenshots; one test per
      deck of the sample and of the decks written there, kept complete by `a_test_prints_each_sampled_and_written_deck`);
      `bundled_deck_templates_print_as_their_slides_look` with `OD_DECK_TEMPLATES=all` for every bundled deck in
      `content/design-templates` and `content/skills`
14. The motion runtime inlined in the bundled video skills (`/* Motion runtime written for Contour`, five copies kept
    equal by od-content) moves a film as GSAP 3 does when the frame bridge seeks it: values read from GSAP 3.12.5.
    - `tests/motion_runtime.rs::the_inlined_motion_runtime_moves_films_as_gsap_does` (real Chrome)
15. MP4 frames, and a deck's slides and layouts (PPTX, PNG/JPEG/WebP deck, editable PPTX), are captured in up to
    four tabs of one browser at once (`frame_tabs`: one per 30 frames and two cores; `slide_tabs`: one per 4 slides and
    two cores, so a deck of up to 7 slides stays in one tab; `with_frame_tabs` sets both, held to 1..=count), each a
    consecutive run (`segments`), each in a window and a browser context of its own (`Session::open_tab`,
    `Lease::another_context`: a deck that syncs its windows by `BroadcastChannel` or `storage` moved the other tabs) with
    the same viewport, request gate and settle; results keep their place. An extra deck tab loads at the target's size
    and is then fitted to the slides, as the first (a deck that reads `innerWidth` on load lays out alike, #532); one
    that still shows another slide count than the first fails the export. Endless animations pause at time 0 in
    every tab. Each frame or slide
    matches the one-tab capture within 45 dB, each layout equals it; one tab failing fails the export, and every tab
    and context goes with the lease.
    - `src/lib.rs::frames_get_a_tab_per_30_frames_and_two_cores_up_to_four`, `slides_get_a_tab_per_4_slides_and_two_cores_up_to_four`,
      `asked_for_tabs_are_at_least_one_and_at_most_one_per_slide`, `segments_cover_every_frame_once_in_order`
    - `tests/motion_templates.rs::frames_captured_in_tabs_match_frames_captured_in_one`, `a_tab_failing_midway_fails_the_film` (real Chrome)
    - `tests/deck_templates.rs` `tabs_*` (`tabs_match_one`: slides and layouts in 4 tabs against one, `synced-windows`;
      `UNSTEADY_CAPTURE` lists bundled decks compared by count only, with why)
    - `tests/warm.rs::a_slide_failing_in_another_tab_fails_the_export_and_leaves_no_tab`,
      `a_deck_unlike_itself_in_another_tab_fails_the_export`, `an_export_leaves_no_tab` (two tabs)
    - `tests/tmp_clean.rs::renders_leave_tmpdir_empty` (frames and a deck in four tabs, one failing)
    - `tests/no_escape.rs::mp4_tabs_cannot_frame_local_files_or_reach_ip_literals`,
      `deck_tabs_cannot_frame_local_files_or_reach_ip_literals` (request gate in every tab; real Chrome)
16. One browser per renderer and launch (`warm::Key`: executable, sandbox, MP4 frames) is kept running between
    operations (`src/warm.rs:Pool`); clones share it, od-server has one (`Platform::renderer`). Each operation opens
    its tabs in browser contexts of its own (`Lease::context`, one more per extra tab `Lease::another_context`,
    `blank_tab`: storage, cookies, cache and service workers apart) and disposes of them when done or dropped; a context that cannot be disposed takes the browser with
    it. The browser quits after `IDLE_TIMEOUT` (60 s) without an operation, on `close_browsers` (`AppState::shutdown`:
    SIGTERM, Ctrl-C, app quit) and when the renderer drops. A browser whose connection is lost, or whose handler
    stopped with its runtime, is let go of: the next operation starts another. A kept browser that fails while
    opening the page is let go of as well, and the open is tried once more on a new one, all within `OPEN_TIMEOUT`,
    only when the failure is the browser's: it quit, gave no context within `CONTEXT_TIMEOUT` (10 s), failed to make
    the context or the tab, or no longer answers a call of its own (`ANSWER_TIMEOUT`, 5 s) after a page step failed
    or the open ran past `REUSED_OPEN_TIMEOUT` (30 s, `open_limit`). A page that fails (a script that never ends)
    fails its own export only, and the browser stays. A browser let go of while other operations hold it is not
    asked to quit: the last holder closes it (`Drop for Warm`); `close_browsers` asks at once. Waiting for another
    operation's start is outside `OPEN_TIMEOUT` the first time; on the retry it counts against what is left.
    A daemon killed outright leaves its browser to the next start's sweep (`od-warm` mark with its pid).
    - `tests/warm.rs`: `two_exports_start_one_browser`, `an_idle_browser_quits`, `an_export_leaves_no_tab`,
      `an_export_sees_nothing_of_the_one_before`, `a_browser_killed_between_exports_is_started_again`,
      `closing_the_renderers_browsers_leaves_none`, `exports_racing_the_idle_timer_all_succeed`,
      `waiting_for_a_start_that_fails_says_nothing_of_the_sandbox`,
      `a_hung_browser_is_let_go_of_and_the_export_opens_on_a_new_one`,
      `a_context_that_cannot_be_disposed_takes_the_browser_with_it`, `a_failing_page_leaves_the_other_export_running`,
      `a_browser_that_hangs_while_the_page_loads_is_let_go_of`,
      `a_browser_let_go_of_under_another_export_quits_when_it_is_done`
    - `src/lib.rs::a_kept_browser_gets_at_most_30_s_to_open_the_page`
    - `src/lib.rs::the_sweep_ends_a_kept_browser_whose_process_is_gone`
    - `../od-server/tests/shutdown_chrome.rs::sigterm_ends_the_browser_kept_between_exports`

## Traps
- Headless Chrome as our child woke GoogleUpdater, and macOS asked for App Management on every update.
  Do not go back to `Browser::launch` for `.app` bundles (#231).
- Inside `sandbox-exec`, `ps` fails and `open` writes no stderr file: fall back to a child, do not start a second browser (#231).
- The GitHub macOS runner's Chrome is quarantined (flags `0181`), so `open` waits for Gatekeeper forever (#233).
- Killing `open` does not cancel the queued LaunchServices request; Chrome can start later with nobody to end it (#235).
- A `ps -A` right beside the child launch loses a fast-exiting child's stderr (chromiumoxide 0.9.1 race, still open) (#236).
- Because of that race the child error can be empty; keep LaunchServices' reason (#238).
- A finished animation with fill `none` leaves `getAnimations()`; never `Finish` before MP4 frames (#259).
- chromiumoxide 0.9.1 waits forever for a page promise that never settles and for every call after the
  connection is lost; a single command stops at its own fixed 30 s whatever `request_timeout` says (#269).
- Its handler stays pending on a WebSocket Close frame (no error, no end); Chrome quitting, killed or
  closed by `Browser.close` drops the socket without one (probed), so that case only ends at `STEP_TIMEOUT` (#270).
- Chrome lays a CSS `@page` size out and then shrinks it onto the paper; with our print `scale` on top,
  a deck's `@page { size: 1920px 1080px }` came out at 2/3 of the page (QA-120).
- `getComputedStyle` keeps `oklch()`, `lab()`, `color(srgb …)` as written; only the browser can turn them into
  sRGB, so convert in the page script, not in Rust (QA-121).
- A print probe that renders a template's `example.html` straight from its folder sees no `assets/`: the renderer
  lets only the page itself load. Bundle it first (`standalone::bundle`), as the export route does.
- Counting filled rectangles in the PDF misses white and gradient backgrounds; compare rasterised pages with the
  slide screenshots instead (`tests/deck_templates.rs`).
- Decks run scripts that answer the classes we move (`kami-deck` watches `.slide.active` and sets its strip's
  inline `transform`), and that write replaces our inline `!important`. A stylesheet `!important` rule did not
  help: Chrome kept the stale value after the inline write. Set the ancestors' overrides again after
  `odFinishAnimations` (`script::print_slides`, `show_slide`; review of #285).
- Holding an ancestor's `transform: none` while it has `transition: transform` starts a transition, and a running
  transition outranks inline `!important`: the strip stayed at the slide's offset (`kami-deck`). Hold `transition: none`
  with it. `will-change: transform` captures `position: fixed` and stacking like a transform (`ib-pitch-book`);
  so do `translate`/`rotate`/`scale`, `perspective`, `preserve-3d`, `backdrop-filter`, `content-visibility`
  (`tests/deck_templates.rs` `containing-chain`). `container-type` does not in Chrome (probed, review of #287).
- A light slide captured blank (page background only) differs from its page by under 5 %: the cell compare misses it.
  Decks written in `tests/deck_templates.rs` check each slide's background colour on both sides.
- Emulating screen media for the PDF broke `<deck-stage>` decks (1 page for 11 slides); a deck that prints unlike
  its screen on purpose (`ib-pitch-book`'s `@media print`) keeps doing so, listed with why in
  `tests/deck_templates.rs` `OWN_PRINT_LAYOUT` (decided on review of #287).
- On a coloured slide a gradient is mostly texture (ruled lines, soft spots): taking its first stop as the
  background broke 6 bundled decks. Only a box painted by a gradient alone covers its ancestors (#283 review).
- GSAP details the inline motion runtime has to copy (each moved a bundled film, found against GSAP 3.12.5): a
  staggered target reads its start values when its own part starts; times are rounded (5.44 + 4 × 0.04 is 5.6, not
  later); a px start going to `%` is converted first (`4px` → 0.34 %, not 4 %); a tween done on a target is not
  drawn again, so another tween still running on it ends it. Check a runtime change against GSAP frame by frame.
- A second tab in the first window is a background tab: Chrome runs no animation frames there, so `settle` waits
  until `STEP_TIMEOUT`. Open each extra tab in its own window (`newWindow`; probed).
- Tabs of one page in one browser context hear each other: `html-ppt`'s runtime posts each slide change on a
  `BroadcastChannel` and the other windows follow, and `storage` events do the same; a deck written that way
  (`tests/deck_templates.rs` `synced-windows`) came out 2–17 dB off in four tabs of one context (#524). Each extra tab
  has a context of its own.
- Frames of one film are not the same bytes in a tab that starts mid-film: Chrome redraws only what changed since the
  last frame, so a line's edge comes out a pixel apart (`motion-kpi-counters` sparklines, 9 pixels, 71 dB). Compare
  frames by PSNR, not bytes. Films with tweens outside the root timeline (`8-bit-orbit-video-template` plays some
  in real time) differ even between two one-tab captures.
- On a loaded machine Chrome drew MP4 frames before every tile was rastered: some kept tiles of an earlier frame
  (CI of #505, 40–43 dB). `RENDER_SWITCHES` and, for MP4 frames only, `DRAW_SWITCHES` hold the fix
  (`render_switches`). `run-all-compositor-stages-before-draw` made every screenshot on the Windows runner go
  unanswered for 30 s (Windows goes without it), and at load 98 on 8 cores held a still export's settle past 60 s.
- The browser kept running is the renderer's, not the process's: its handler task runs on the runtime that started
  it, and a browser shared across runtimes (one per `#[tokio::test]`) waited forever once that runtime ended. Shutdown
  is the renderer's too: a process-wide "kill every kept browser" would end another test's browser mid-export
  (review of the plan for the warm browser).
- Letting go of a browser another export still uses must not send `Browser.close`: that export then waits
  `STEP_TIMEOUT` (60 s, #270) and fails. A page whose script never ends leaves the browser answering
  `Browser.getVersion`; only a browser that does not is hung (review of #506).
- `host-resolver-rules` (`MAP * ~NOTFOUND`) stops IP literals too in Chrome 158 (probed), so a request to
  `127.0.0.1` alone cannot show that the request gate works; `localhost` is excluded from the rule, and only
  the gate stops it (`tests/no_escape.rs`).
- A `file:` page gets no cookie and cannot register a service worker in Chrome; local storage and IndexedDB it keeps,
  and they are what a browser context of its own holds apart (`tests/warm.rs`).

## Check
- Most launch tests run only on macOS. CI runs them in the `chrome-macos` job of `../../.github/workflows/ci.yml`,
  only when a PR changes a file matching `CHROME` in `../../scripts/ci-changes.sh` (od-render-cdp, od-cli, `Cargo.lock`, CI).
- Two launch tests in `tests/launch_services.rs` are `#[ignore]`; when you change launch, run them by hand:
  `cargo test -p od-render-cdp --test launch_services -- --ignored` (see `../../docs/development.md`, "Browser launch").
