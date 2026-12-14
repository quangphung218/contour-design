# od-ui

Leptos 0.8 CSR app compiled to WASM, served by the daemon. Map: `../../docs/architecture.md`.
Paths below are relative to this folder. Each invariant names its guard tests; the details live in
those tests' doc comments.

## Owns
- Every screen: Home, Studio (chat, preview, files, comments, Manual edit), Settings, Library.
- Client state: the shared config copy (`Shell.config`), unsent drafts, window turns.
- Talks to the daemon over `/api/*` and SSE only (`src/app/api.rs`), and to Tauri via `src/app/desktop.rs`.
- The state with no browser (chat turns, settings, i18n, mention, …) lives in `../od-ui-model/src`, a crate with no
  Leptos; `src/lib.rs` re-exports its modules, so `crate::chat` in `src/app` still works. Its tests run natively:
  `cargo test -p od-ui-model`. The UI strings (`locales/`) and the guide (`docs/`) stay here.

## Entry points
- Shell and config: `src/app/mod.rs:Shell::save_config`, `Shell::reload_config`, `Shell::add_recent_dir`.
- Studio: `src/app/studio.rs:StudioCtx::send`, `StudioCtx::attach`, `StudioCtx::follow_moves`.
- Tasks: `src/app/tasks.rs:Tasks::spawn_then`, `detached`.
- Leave guard: `src/app/leave_guard.rs:use_leave`, `use_open_after_click`, `leave_then`, `guard_leaving`.
- Comment drafts: `src/app/preview_comments.rs:CommentDraft`; draft sessions: `src/app/drafts.rs`.

## Invariants
1. Work the user asked for (send, save, upload, delete) runs to its end after the screen goes; only the UI part is
   guarded. Raw spawners are banned in `clippy.toml`.
   - `src/app/tasks.rs::work_runs_to_its_end_after_the_screen_went_and_ui_does_not`, `tests/task_kinds.rs` (scan)
2. A config save sends only the changed leaves (`../od-ui-model/src/settings.rs:AppConfig::patch_since`), a dropped
   key as `null`; never the whole copy.
   - `../od-ui-model/src/settings.rs::patch_since_sends_only_changed_keys`, `::patch_since_clears_dropped_keys`
3. `next` is built from `shell.config` right before the call; a failed PUT reloads from the daemon. A write the user
   asked for is never silent: its failure is shown, and an unreadable settings file shows one notice on every page.
   - `tests/config_saves.rs` (scan), `tests/dropped_writes.rs` (scan), e2e `e2e/qa/settings.qa.mjs:"SET-15"`, `e2e/c2.e2e.mjs`
4. Config requests take a turn when called and send in call order; only the last turn writes the copy.
   - `../od-ui-model/src/turns.rs::a_reload_waits_for_the_save_before_it`, `::a_turn_dropped_before_it_came_is_skipped`
5. Every way out that would drop a draft asks the leave guard (`use_leave`, `leave_then` for a new exit: menu, toast,
   restart). A handler opens a page with `use_open_after_click`; no element listens for an event an element inside it
   listens for too; the menu and its key run once per press.
   - `src/app/preview_comments.rs::an_image_on_its_way_is_work_not_sent`, `src/app/commands.rs::one_press_seen_by_key_and_menu_runs_once`,
     `tests/click_navigate.rs` (scan), `tests/nested_listeners.rs` (scan); e2e `e2e/routes.e2e.mjs`, `e2e/qa/drafts.qa.mjs:"DL-14"`
6. A comment draft is found by `id`, never by path.
   - `src/app/preview_comments.rs::a_draft_renamed_while_it_is_sent_goes_when_it_is_saved`,
     `::an_image_lands_in_its_draft_whatever_its_file_is_called_now`
7. A rename or move updates all path-keyed state in one handler (`StudioCtx::follow_moves`); a path being moved is not gone.
   - `src/app/preview_comments.rs::a_draft_follows_its_file_renamed_or_moved`, `src/app/drafts.rs::a_path_being_moved_is_not_gone`,
     e2e `e2e/qa/filemoves.qa.mjs`
8. A draft session is released on every page exit, and the release waits for sends in flight.
   - `src/app/drafts.rs::a_release_waits_for_the_comments_being_sent`
9. A deck draft keeps the slide and the page tag it was picked on, sent as `pageTag`; a slide move takes the daemon's
   answer for its anchors.
   - `src/app/preview_comments.rs::a_draft_keeps_the_page_it_was_picked_on_and_sends_it`, `::a_draft_follows_its_slide_moved_to_another_place`;
     e2e `e2e/preview.e2e.mjs`
10. A late Manual edit write, read or upload lands on its own file after a switch.
    - `src/app/manual_edit.rs::a_write_that_lands_after_a_switch_cleans_its_own_file_only`
11. Only the composer's Send takes the draft's files, comments and chips; a turn a button writes goes through `send_prepared`.
    - `tests/prepared_turns.rs` (scan), `src/app/chat_view.rs::a_retry_sends_the_request_and_shows_the_name_again`
12. A window nobody sees does no work: repeated work goes through `src/app/visible.rs:every`, a loop waits with
    `visible::pause`; raw intervals and `AudioContext::new` are banned in `clippy.toml`. `RunWatcher` is the one poll
    of runs, and announces each run once. There is no message center (decision #10).
    - `src/app/visible.rs::a_poll_stops_while_hidden_and_runs_once_when_shown_again`, `tests/timer_loops.rs` (scan),
      `src/app/notify.rs::each_ended_run_is_announced_once_and_a_canceled_one_never`; e2e `e2e/idle.e2e.mjs`, `e2e/inbox.e2e.mjs`
13. A first load downloads the wasm once and no terminal code (xterm.js loads on the first terminal).
    - e2e `e2e/bundle.e2e.mjs`
14. A list of frames keeps only those near the view live (`lazy_frame::Near`).
    - `src/app/lazy_frame.rs::only_a_box_that_scrolls_is_a_root`; e2e `e2e/frames.e2e.mjs`

## Traps
- A late result (`spawn_then` UI part) closes or opens something only if a token taken at the start still matches,
  never the current mode.
- A read that lands while a form is open rebuilds it from disk: keep the button that opens the form off while a read
  or write of that file runs.
- A form that edits a user's file opens on `api::get_tagged` and saves with `api::put_if_match`; with no tag yet it
  sends nothing, and a 412 keeps what is typed (`lib_ui::ChangedElsewhere`). The Studio editors autosave the same way.
- `.preview` is a size container, so it is the containing block of a `position: fixed` menu inside it: use `.menu`.
- A debug wasm carries a 454 MB `name` section that stalls WebKit on Linux; e2e runners strip it (`e2e/strip-wasm-names.mjs`).
- A new coded daemon refusal needs its `Msg` in `src/app/api.rs:refusal_text` and in the 18 `locales/*.txt`.

## Check
- `make check`; e2e: run only the specs you touched (`e2e/`). QA suites: `e2e/qa/run.sh settings`.
