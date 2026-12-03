# od-ui

Leptos 0.8 CSR app compiled to WASM, served by the daemon. Map: `../../docs/architecture.md`.
Paths below are relative to this folder.

## Owns
- Every screen: Home, Studio (chat, preview, files, comments, Manual edit), Settings, Library.
- Client state: the shared config copy (`Shell.config`), unsent drafts, window turns.
- Talks to the daemon over `/api/*` and SSE only (`src/app/api.rs`), and to Tauri via `src/app/desktop.rs`.

## Entry points
- Shell and config: `src/app/mod.rs:Shell::save_config`, `Shell::reload_config`, `Shell::add_recent_dir`.
- Studio: `src/app/studio.rs:StudioCtx::send`, `StudioCtx::attach`, `StudioCtx::follow_moves`.
- Tasks: `src/app/tasks.rs:Tasks::spawn_then`, `detached`.
- Leave guard: `src/app/leave_guard.rs:use_leave`, `use_open_after_click`, `leave_then`, `guard_leaving`.
- Comment drafts: `src/app/preview_comments.rs:CommentDraft`; draft sessions: `src/app/drafts.rs`.

## Invariants
1. Work the user asked for (send, save, upload, delete) runs to its end after the screen goes.
   Only the UI part is guarded. Raw spawners are banned in `clippy.toml` (`disallowed-methods`).
   - `src/app/tasks.rs::work_runs_to_its_end_after_the_screen_went_and_ui_does_not`
   - `tests/task_kinds.rs` (source scan: a write a `spawn` task reaches only after another `await`;
     a site that may stay is listed in `KEPT` with the tasks that spawn it and why)
   - e2e `e2e/qa/leave.qa.mjs:"LV-08"`, `"LV-19"`, `"LV-20"`
2. A config save sends only the changed leaves: `next.patch_since(base)`, a dropped key as `null`, arrays whole.
   Never send `to_patch()` (`src/settings.rs:AppConfig::patch_since`).
   - `src/settings.rs::patch_since_sends_only_changed_keys`, `src/settings.rs::patch_since_clears_dropped_keys`
   - `src/settings.rs::patch_since_sends_only_the_changed_leaves_of_an_object`; e2e `e2e/qa/settings.qa.mjs:"SET-12"`
3. Build `next` from `shell.config` right before the call and change only your own fields.
   `save_config` puts `next` in the copy before the PUT; a failed PUT reloads from the daemon.
   - e2e `e2e/qa/settings.qa.mjs:"SET-15"`, `e2e/qa/settings.qa.mjs:"SET-18"`
   A refused save is never silent: every `save_config`/`add_recent_dir` result is shown (`shell.notice`, the form's
   status line) or passed on; while a settings file cannot be read (`configUnreadable`, `mediaConfigUnreadable`),
   one notice above every page names it (`src/app/mod.rs:ConfigUnreadable`, #476).
   - `tests/config_saves.rs` (text scan of `src`: `let _ =`, a bare `….await;`, `drop`, `spawn_then(…, |_| …)`);
     e2e `e2e/c2.e2e.mjs` (palette theme, model picker, both notices)
   Any other write the user asked for is never silent either (#442): a failed `api::post|put|patch|delete…` is shown
   (`api::failure` into the page's error, the Studio's `notice`), and what was shown before the answer is put back by
   reading again (`StudioCtx::comment_write_done`); a delete answered 404 is done. A sign-out changes the row only on Ok.
   - `tests/dropped_writes.rs` (text scan of `src`: `let _ =`, a bare `….await;`, `drop`, `if ….is_ok()`/`if let Ok`
     with no `else`, `spawn_then(…, |_| …)`, a write imported by name; what may stay is in `KEPT` with why);
     e2e `e2e/preview.e2e.mjs` (refused resolve and removal), `e2e/manage.e2e.mjs` (routine delete, MCP sign-out)
4. Config requests take a turn when called and send in call order; only the last turn writes the copy
   (`src/turns.rs:Turn::is_last`, `src/app/mod.rs:Shell::keep_config`).
   - `src/turns.rs::a_reload_waits_for_the_save_before_it`, `src/turns.rs::a_turn_dropped_before_it_came_is_skipped`
5. Every way out that would drop a draft asks the leave guard: `use_leave` for routes,
   `leave_then` for full loads and menus. "Unsent" counts an image still uploading (`CommentDraft::unsent`).
   - `src/app/preview_comments.rs::an_image_on_its_way_is_work_not_sent`
   - e2e `e2e/qa/drafts.qa.mjs:"DL-14"`, `e2e/qa/drafts.qa.mjs:"DL-31"`
   The desktop menu's New Design, New Conversation, Back and Forward and their keys run in `src/app/commands.rs`
   (`AppCommands`, in the router); the same command again within 300 ms is one press seen by the menu and the page.
   - `src/app/commands.rs::one_press_seen_by_key_and_menu_runs_once`; e2e `e2e/routes.e2e.mjs` (#451), `e2e/keys.e2e.mjs`
   A handler (click, key, pick) opens a page with `use_open_after_click`, on the next task: leaving inside
   the event drops listeners it still passes through (#332).
   - `tests/click_navigate.rs` (source scan: every `navigate(` call listed in `KEPT` with why); e2e `e2e/routes.e2e.mjs`
   No element listens for an event that an element inside it listens for too: a handler that closes the outer one
   drops its listener while the event still bubbles to it. An overlay closes on a `.modal-backdrop` beside the dialog.
   - `tests/nested_listeners.rs` (source scan of every `view!`, through components; pairs that stay in `KEPT` with why)
   - e2e `e2e/routes.e2e.mjs` (dialog Cancel, ×, backdrop), Stay in `e2e/preview.e2e.mjs`, Leave in `e2e/c2.e2e.mjs`
6. A comment draft is found by `id`, never by path. Sends and upload landings look it up by id or token
   (`src/app/preview_comments.rs:draft_by_id`, `land_upload`).
   - `src/app/preview_comments.rs::a_draft_renamed_while_it_is_sent_goes_when_it_is_saved`
   - `src/app/preview_comments.rs::an_image_lands_in_its_draft_whatever_its_file_is_called_now`
7. A rename or move updates all path-keyed state in one handler (`StudioCtx::follow_moves`):
   drafts and their images, Manual edit `kept`, tabs, slide, attachments. A path being moved is not gone.
   - `src/app/preview_comments.rs::a_draft_follows_its_file_renamed_or_moved`
   - `src/app/drafts.rs::a_path_being_moved_is_not_gone`, `src/workspace.rs::a_rename_keeps_the_tab_in_place_and_active`
   - e2e `e2e/qa/filemoves.qa.mjs` (MV-01 to MV-16)
8. A draft session is released on every page exit (Studio cleanup, `pagehide`, desktop quit),
   and the release waits for sends in flight (`src/app/drafts.rs:Sends`).
   - `src/app/drafts.rs::a_release_waits_for_the_comments_being_sent`; e2e `e2e/qa/drafts.qa.mjs:"DL-38"`
9. A deck draft keeps the slide it was picked on (`src/app/preview_comments.rs:draft_slide_shown`) and the tag of
   the page shown then (`CommentDraft::page`, from `GET …/slides`: `SlideSource::page_tag`), sent as `pageTag` so the
   daemon puts it where that slide is on the page on disk (a Restore, an undo, an agent's turn since). A slide move
   (`src/app/deck.rs:move_slide`) sends its anchors and takes the daemon's answer and the page it wrote
   (`draft_anchors`, `follow_moved_draft`): places on that page, never moved twice.
   A write the watcher reports of a file with comments on its slides reads them again (`on_slides_of`): the pins
   follow a page an agent wrote itself before its turn ends.
   - `src/app/preview_comments.rs::the_draft_keeps_the_slide_it_was_picked_on`, `::a_draft_follows_its_slide_moved_to_another_place`,
     `::a_draft_keeps_the_page_it_was_picked_on_and_sends_it`
   - e2e `e2e/preview.e2e.mjs` (`deckDraftPage`, `deckPinFollowsAgent`)
10. A late Manual edit write, read or upload lands on its own file after a switch.
    - `src/app/manual_edit.rs::a_write_that_lands_after_a_switch_cleans_its_own_file_only`
11. Only the composer's Send (and a Retry of the user's own message) takes the draft's files, attached comments
    and @ chips (`StudioCtx::send`). A turn a button writes goes through `StudioCtx::send_prepared`; the store keeps
    its request (`Message.prepared_message`) so a Retry after a reload sends it again, still without the draft.
    - `tests/prepared_turns.rs` (source scan: every `.send(…)`/`send_at(…)` listed in `KEPT` with why)
    - `src/app/chat_view.rs::a_retry_sends_the_request_and_shows_the_name_again`; e2e `e2e/library.e2e.mjs` (Save as skill)

12. A window nobody sees does no work (#389). Repeated work goes through `src/app/visible.rs:every`
    (one `visibilitychange` listener): stopped or slower while hidden, run once at once when shown.
    Raw intervals and `AudioContext::new` are banned in `clippy.toml`; sounds share one context,
    closed after the note that ends last (`notify.rs:play`, `Lease`). Hidden 30 s, the Studio design loads `still=1`.
    The bridge does not measure the deck for a change inside a slide, nor while hidden.
    - `src/app/visible.rs::a_poll_stops_while_hidden_and_runs_once_when_shown_again`, `::hidden_for_turns_on_after_its_wait_and_off_when_shown`
    - `src/app/notify.rs::many_sounds_keep_at_most_one_context_alive`, `::the_sound_that_ends_last_closes_the_context`,
      `::a_hidden_window_polls_slower_unless_a_run_is_on`; e2e `e2e/idle.e2e.mjs` (hidden with a run going: every 3 s)
    - e2e `e2e/idle.e2e.mjs`; `e2e/bridge.e2e.mjs` (`deckIdle`, Chromium and WebKit)
    Home's placeholder types only while the window is focused and the palette closed, for
    `intent::CAROUSEL_ROUNDS` examples, then rests on a whole one; no ticker exists while it rests (#447).
    - `src/intent.rs::the_carousel_rests_on_a_whole_example_after_its_rounds`; e2e `e2e/ui-details.e2e.mjs` (6)
    A loop in a task waits with `visible::pause` (a job poll: `visible::job_pace`), never a raw timer.
    - `src/app/visible.rs::a_pause_ends_on_its_beat_and_waits_for_the_window_while_hidden`
    - `tests/timer_loops.rs` (source scan: a `TimeoutFuture`/`sleep` in a `loop`/`while`/`for`, or a fn that waits on
      one, is listed in `KEPT` with why; a renamed timer fails)
    `RunWatcher` is the one poll of runs: it reads the whole `/api/runs` once, then `?since=` (runs going and runs
    made lately, `notify.rs:Watch`); a run seen going and left out is read alone (`GET /api/runs/{id}`).
    There is no message center (decision #10): a run's result shows in its chat, a notification while hidden,
    its project card and the routine's last run; `/inbox` redirects to `/projects`.
    - e2e `e2e/inbox.e2e.mjs` (no bell, `/inbox` redirect, a failed routine run on its card and its routine; hidden: no reads)
    - `../od-server/tests/platform_routines.rs::a_failed_routine_run_shows_on_its_project_and_routine` (reuse, create each run)
    A run is announced once by id, also one made and ended between two polls; never a canceled one.
    - `src/app/notify.rs::the_watcher_announces_each_run_that_ends_shown_or_hidden` (shown/hidden × runs),
      `::each_ended_run_is_announced_once_and_a_canceled_one_never`;
      `../od-server/tests/run_request.rs::the_run_list_since_leaves_out_runs_ended_before`
13. A first load downloads the wasm once and no terminal code: `Trunk.toml` drops trunk's wasm preload
    (WebKit fetched the wasm twice); xterm.js loads on the first terminal opened (`terminal.rs:xterm_ready`).
    - e2e `e2e/bundle.e2e.mjs` (Chromium and WebKit; not the desktop's WKWebView)
14. A list of frames keeps only those near the view live: project covers, template thumbnails (`LazyFrame`) and
    a deck's slide thumbnails sit in `lazy_frame::Near`, which loads within 200px of the nearest scroll box and drops
    the frame more than two boxes away (its box keeps its size). A deck thumbnail keeps its script: the bridge in it
    moves the copy to its slide; a still page (`still=1`) would show slide 1.
    - `src/app/lazy_frame.rs::only_a_box_that_scrolls_is_a_root`; e2e `e2e/frames.e2e.mjs` (Chromium and WebKit)

## Traps
- Reading a disposed signal after an `await` panics; `Tasks::spawn` drops all work after its first await,
  so a save behind the config turn never went out (#247).
- A save or install that comes back late (`spawn_then` ui part) may only close a dialog or open its result if the user is still where they started it: check a token taken at the start (e.g. `visit` in `plugins_page.rs` CreateDialog), not the current mode, or a late result closes what is typed since (#320).
- A read that lands while a form is open and sets the signal the form is built from rebuilds it from disk: what is typed goes. Keep the button that opens the form off while a read or a write of that skill runs (`plugins_page.rs` SkillDetailView `reading`, `restoring`), so the form never opens on a copy about to change (#344).
- A form that edits a user's file opens on `api::get_tagged` and saves with `api::put_if_match` (the tag it opened on);
  a 412 (`HttpError::changed_since`) keeps what is typed and shows `lib_ui::ChangedElsewhere` (Reload / Save anyway).
  No tag yet (read late or failed) is not "Save anyway" (`api::ANY`): the form takes no typing, or sends nothing and asks.
  A GET-then-PUT from the page left a window between the two and wrote anyway when the read failed (#347 review, #349).
- The Studio editors (Markdown, sketch) autosave the same way (#438): opened on `files_panel::content_url`, saved by
  `replace_content` with the tag. `file_state::OnDisk` counts a save as on disk once sent (one at a time), skips a read
  landing during a save or started before one, and keeps typed text over a newer copy with its old tag. A 412 keeps what
  is typed and shows `ChangedElsewhere`; a save made as the view or page goes (`Save::leaving`), or refused after the view
  went, has the daemon keep the text as `<name> (unsaved copy)` and says so in `ctx.notice`. Before, unsaved edits won and
  the autosave wrote over the agent's or another window's file, which has no history.
- Sending the whole config copy put back another window's theme, agent and locations (#227, #241).
- Two saves in a row from one window: the second diffed against an old copy and sent `{}` (#241).
- Removing a key needs an explicit `null`; leaving it out of a merge patch keeps it (#241, #244).
- An older GET or PUT answer overwrote a newer copy; hence turns (#246).
- Keying a per-file draft by path loses it on the next rename (#189, #198).
- A new exit (menu item, toast link, restart, Open Folder) skips the guard unless it uses `leave_then` (#193).
- Release racing a send deleted the images the comment was saving (#198).
- The file watcher can list a renamed path before the rename answers; `StudioCtx.moving` covers it (#198).
- `.preview` is a size container (`container: preview / inline-size`), so it is the containing block of a
  `position: fixed` menu inside it: a style from `files_panel::anchor_style` (window coordinates) lands off by the
  pane's offset, off screen under the slide. Menus in the preview use `.menu` / `.menu.up` (deck Present menu).
- A debug `trunk build` wasm is 482 MB, 454 MB of it the `name` section. With it, Playwright's WebKit on the
  Linux runner left page fetches open in about half the runs (#407, frames.e2e). The e2e runners drop the
  section (`e2e/strip-wasm-names.mjs`); release bundles have none.
- A daemon refusal with a code of its own (`ErrorCode::ArchiveTooManyFiles`, `FileTooLarge`…) is worded by
  `api.rs:refusal_text` from its `params`; appending `self.message` put English after a Vietnamese prefix (#441).
  A new coded refusal on the daemon needs its `Msg` there and in the 18 `locales/*.txt`.
- A tooltip is `data-tip` (side: `data-tip-pos`), shown by `src/app/tooltip.rs` in one fixed box under `body`, with
  listeners once on the document. A tip drawn by CSS on its element (`::after`) is cut by any scroller or clipped bar
  around it (#426): `tests/tooltip_layer.rs`; e2e `e2e/a11y.e2e.mjs` (rail, tab bar; Chromium and WebKit). The box is
  `aria-hidden`: the element keeps its own name (`aria-label` or visible text).
- Deck live reload passes through slide 0; read the restore target, not the live slide (#189).
- A deck that speaks the deck protocol itself (the agent's deck framework) posts slide 0 as its script runs,
  before the bridge's `deck-ready`: every reload (live, manual save, upload, restore) and the presenter's start
  skip it (`studio.rs:restore_due`); e2e `e2e/preview.e2e.mjs` (`deckKeepsSlide`).

## Check
- `make check`; e2e: run only the specs you touched (`e2e/`). QA suites: `e2e/qa/run.sh settings`.
