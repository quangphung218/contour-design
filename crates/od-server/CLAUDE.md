# od-server

The daemon: axum HTTP API, SSE, static UI. Every client (UI, desktop, CLI, MCP) goes through it.
Map: `../../docs/architecture.md`. Paths below are relative to this folder. Each invariant names its
guard tests; the details (error codes, fields, issue numbers) live in those tests' doc comments.
`tests/docs_point_to_real_tests.rs` fails when a test or file named in a `CLAUDE.md` is gone.

## Owns
- Routes under `src/routes/` (one module per area), the origin and token guards (`src/guard.rs`),
  the daemon lock (`src/lock.rs:DaemonLock`), start and shutdown (`src/lib.rs:serve`, `router`).
- `app-config.json` and the 0600 secret config files. Everything in SQLite goes through `od-store`.

## Entry points
- Start: `src/lib.rs:serve` (CLI daemon), `src/lib.rs:router` (desktop, in-process).
- App config: `src/routes/ui.rs:get_config`, `put_config`, `add_recent_dir_route`; in-process writes `patch_config`.
- Runs: `src/routes/runs.rs:create` → `prepare_and_launch`; SSE `src/routes/runs.rs:events`.
- Files: `src/routes/files.rs:upload`; file ops in `src/routes/file_ops.rs`.
- Export: `src/routes/export/mod.rs:routes`; the renderer is the daemon's one `CdpRenderer`
  (`src/routes/platform/mod.rs:Platform::renderer`), shared with media and PPTX.

## Invariants
1. Every read-modify-write of `app-config.json` holds `CONFIG_LOCK` (`src/routes/ui.rs`); other code writes it only
   through `patch_config`. A config file that cannot be read (app, media, agent env, MCP tokens) is never written over:
   writes answer 409 and `GET` says `configUnreadable` (decision #14).
   - `tests/manage.rs::two_recent_folders_added_at_once_both_stay`, `tests/ui.rs::an_unreadable_app_config_is_never_written_over`,
     `tests/ui.rs::an_unreadable_media_config_is_never_written_over_and_said_everywhere`,
     `tests/manage.rs::an_unreadable_agent_env_is_never_written_over`, `tests/platform_mcp.rs::an_unreadable_token_file_is_never_written_over`
2. `PUT /api/app-config` is an RFC 7396 merge patch (`src/routes/ui.rs:merge_patch`).
   - `src/routes/ui.rs::merge_null_removes`, `src/routes/ui/merge_props.rs::the_diff_of_two_configs_merges_one_into_the_other`
3. The generic PUT never changes the project locations; only `src/routes/manage/locations.rs:put` writes them.
   - `tests/manage.rs::a_settings_save_with_an_old_copy_keeps_the_locations`
4. BYOK checks run on the merged config, not the patch; the stored key and model stay only while the route stays.
   - `tests/runtimes_m6.rs::a_byok_patch_is_checked_after_the_merge`,
     `src/routes/ui/merge_props.rs::the_byok_key_and_model_stay_only_on_their_route`, `tests/agent_env_prop.rs`
5. Recent folders are added on the server under the lock, never sent as a whole array.
   - `src/routes/ui.rs::a_recent_dir_goes_first_once`
6. Draft images never ship until a comment claims them: every route that ships or searches project files filters
   `unclaimed_draft_uploads`.
   - `tests/drafts.rs::a_draft_image_ships_only_once_a_comment_takes_it`, `::the_handoff_prompt_leaves_draft_images_out`,
     `tests/search.rs::a_draft_image_is_not_searched`
   - A keep (#602) neither writes, trashes nor lists one (`../od-store/src/checkpoints.rs:Store::without_drafts`):
     `tests/checkpoints.rs::a_keep_never_touches_or_lists_an_image_of_a_comment_not_sent`
7. A Manual write claims its draft image in the same step, marked `written` before the page is written; no page is
   written when the mark fails (od-store invariant 11).
   - `tests/drafts.rs::a_manual_write_takes_its_draft_image_in_the_same_step`, `::a_manual_write_whose_images_cannot_be_marked_writes_no_page`
8. Opening a project sweeps draft images older than a day.
   - `tests/drafts.rs::opening_a_project_sweeps_draft_images_a_day_old`
9. A comment follows its file renamed or moved (bookkeeping is in `od-store`).
   - `tests/drafts.rs::a_comment_sent_follows_its_file_renamed_or_moved`
10. Every request runs in a `req{request_id}` span and answers `x-od-request-id`; spawned work keeps the span
    (`src/spawn.rs`, never `tokio::spawn` directly). Logs hold ids and paths, never bodies, prompts or tokens.
    - `tests/spawn_in_span.rs::every_task_spawned_in_src_keeps_the_callers_span`, `tests/request_id.rs::a_spawned_tasks_lines_carry_the_request_id`
11. The log file has its own field formatter (`src/logs.rs:PlainFields`), never the console's.
    - `tests/request_id.rs::every_line_of_a_failed_export_carries_its_request_id`
12. `od doctor` and `POST /api/doctor` share `src/doctor.rs`; only `Status::Fail` fails the report; the route is a POST.
    - `src/doctor.rs::tests`, `../od-cli/tests/cli.rs::doctor_reports_each_check_and_fails_on_any_failure`,
      `tests/c2.rs::the_doctor_runs_only_on_a_post_from_the_app`
13. A run that fails logs one `run failed` line in its span and becomes the last failure diagnostics lead with.
    - `tests/request_id.rs::a_runs_lines_carry_its_run_id_and_the_request_that_started_it`
14. Remix copies every file its page loads (`src/routes/export/mod.rs:page_files`), with no export limits; a file it
    cannot follow is skipped, never a failed Remix.
    - `tests/library.rs::remix_brings_every_file_its_example_uses`, `::remix_skips_what_it_cannot_follow`
15. Only the desktop app's Tauri command copies a skill into an agent CLI's folder (decision #9): exactly the content
    previewed (by `hash`), into a new folder, never over anything. The Library and content routes, the content index
    and the memory files read a file only through `od_content::nofollow` (no link, no FIFO wait, bounded).
    - `tests/library.rs::no_request_copies_a_skill_to_claude_code`, `::a_skill_changed_after_its_preview_is_not_copied`,
      `../od-cli/tests/cli.rs::od_cannot_copy_a_skill_to_claude_code`, `../../apps/desktop/src/main.rs::the_daemon_ui_may_call_the_app_commands`
    - `tests/no_path_reads.rs` (scan), `../od-content/tests/index_reads.rs`, `../od-content/src/user_content.rs::an_export_copies_only_the_content_reviewed`
    - Install, Replace from source and Restore go through `Guard::put_tree`/`Guard::restore`: an app stopped at any
      step leaves the entry before or after, never missing.
      `../od-fs/src/user_store_tests.rs::a_put_cut_short_at_any_step_leaves_the_entry_before_or_after`, `../od-fs/tests/user_store_prop.rs`,
      `tests/library.rs::an_imported_skill_is_replaced_from_its_source_and_restored`
16. A form that saves a user's file saves only over the copy it opened on (`src/cas.rs`): `GET` answers the `ETag` of
    the bytes shown, `PUT` needs `If-Match` (412 when changed, 428 when missing), compared again under the root's lock
    right before the rename. Every write or delete under a user root goes through `od_fs::user_store` (`Guard::*`),
    follows no link below the entry, and makes new folders new. An unreadable `MEMORY.md` or `config.json` is not a
    missing one: memory stays off for it. An unreadable `.sent-names.json` of a design system refuses an upload and
    a copy (409 `FileUnreadable`), and a delete leaves it.
    - `tests/put_reads_if_match.rs` (scan), `tests/form_cas.rs`, `tests/linked_entries.rs`, `src/cas.rs::tests`
    - `src/routes/library/design_systems.rs::unreadable_sent_names_are_never_written_over`,
      `tests/library.rs::design_system_sent_names_that_cannot_be_read_are_never_written_over`
    - `tests/user_file_writes.rs` (scan: rules `fs`, `swap`, `pid`; `ZONE`, `KEPT`), `../od-content/tests/planted_links.rs`,
      `../od-content/tests/hostile_save.rs`, `../od-store/tests/memory_files.rs`
    - `../od-fs/src/user_store_tests.rs::a_new_file_never_replaces_one_made_after_the_read`, `::recover_removes_only_what_it_made`,
      `../od-fs/tests/boundary_prop.rs`, `../od-content/tests/boundary_prop.rs`
    - Studio editors save project files the same way (`Store::replace_file_if`); a refused save can keep its text beside the file:
      `tests/file_ops.rs::a_content_save_over_a_file_changed_since_is_refused`, `::a_save_refused_as_the_editor_goes_keeps_its_text_beside_the_file`
    - e2e `../od-ui/e2e/library.e2e.mjs`, `../od-ui/e2e/c2.e2e.mjs`, `../od-ui/e2e/files.e2e.mjs`
17. The pictures an agent takes of its render never reach the project: they go to a temp `OD_LOOK_DIR` removed when
    the run ends, and swept at start-up.
    - `tests/runs.rs::a_claude_turn_looks_into_a_folder_removed_when_it_ends`, `src/routes/runs.rs::a_look_folder_left_by_a_crash_goes_at_start`
18. A slide move writes only over the source it was read from (`IfMatch`, under the history lock); speaker notes,
    comments and draft anchors move with the slide.
    - `tests/preview_tools.rs::a_slide_moves_as_one_manual_version_over_the_source_it_was_read_from`,
      `::a_move_out_of_range_or_over_a_changed_file_writes_nothing`; e2e `../od-ui/e2e/preview.e2e.mjs`
19. A comment on a slide is a place and a selector on the page it was made on (`../od-store/src/comment_pages.rs`);
    every write and read rebases it through `src/slide_follow.rs:rebase`, passed as `follow_slides`.
    - `tests/slide_follow_prop.rs`, `tests/slide_follow_sites.rs` (scan), `src/slide_follow.rs::tests`,
      `tests/preview_tools.rs::a_comment_on_a_moved_slide_follows_it`
20. `GET /api/runs/{id}/deliverable` only reads; the entry is pinned when the run ends, and an entry set otherwise stays.
    - `tests/preview_tools.rs::the_entry_follows_the_page_each_run_wrote`, `src/routes/preview_tools.rs::keeping_the_entry_changes_nothing_set_meanwhile`
21. A sandboxed page (`Origin: null`) reads a project file cross-origin only as the app's preview frame of that
    project (decision #11, `src/routes/raw.rs:frame_may_read`); no other code grants CORS. A turn's Compare frame
    (#602) reads through its scope the same way (`src/routes/checkpoints.rs:compare_file`), and no path of it leaves
    the project. A point's frame (`point_frame_file`) too; it sends only the point's own bytes, hashed again.
    - `tests/cors_sites.rs` (scan), `tests/preview.rs::only_the_frames_scope_lets_a_null_origin_read`, `tests/origin_prop.rs`;
      e2e `../od-ui/e2e/frames.e2e.mjs`
    - Every page a frame shows from `raw` holds the scope in a `<base href>`. A cover (`still=1`) gets it alone
      (`od_preview::inject_base`). A page over 2 MiB and a page the bridge cannot go in also get the script that
      keeps `#…` links in the page (`inject_live_base`, `bridges/od-anchor.js`). An author's `<base href>` stays.
      The scope is taken only once the page is found and opened.
      `tests/preview.rs::a_still_page_resolves_its_assets_through_the_projects_scope`, `::a_page_that_cannot_be_opened_keeps_no_scope`,
      `::raw_bridge_skips_html_over_2_mib_but_gives_it_its_scope`, `::a_page_the_bridge_cannot_go_in_still_gets_its_scope`
    - `tests/checkpoints.rs::compare_frames_load_their_files_as_each_side_has_them`,
      `::a_compare_frame_reads_nothing_outside_the_project`; e2e `../od-ui/e2e/undo-turn.e2e.mjs`
    - `tests/checkpoints.rs::points_are_listed_compared_and_read_over_http`,
      `::a_point_reads_nothing_of_another_project_or_outside_it`, `::a_point_whose_bytes_changed_sends_none_of_them`,
      `::a_points_frame_finds_names_as_the_disk_does_and_lists_no_draft`, `::a_running_turns_points_read_nothing_until_it_ends`,
      `::two_points_diff_by_their_saved_pages`
22. A `GET` only reads (an `<img>` on any site sends one): it starts no process, probes no agent, writes nothing.
    Exceptions are in `KEPT` with why. `GET /api/agents` is one: an answer from memory starts a probe of every
    agent CLI in the background (`src/routes/runs.rs`, `AgentCache::refresh_if_idle`).
    - `tests/get_is_safe.rs` (scan), `tests/c2.rs::diagnostics_run_only_on_a_post_from_the_app`
23. A run that ended never changes again and its stream holds one `end`, last. A Stop before launch means the agent
    never starts; a run has at most one agent process. Deleting a project ends its runs first.
    - `tests/run_create_drop.rs::cancel_before_launch_is_not_lost`, `tests/project_delete_runs.rs`, `tests/run_lifecycle_prop.rs`
24. A keep that writes adds one row to its chat (`src/routes/checkpoints.rs:keep`, od-store invariant 21) and
    answers it; a refused keep adds none. A chat named that is not the project's, or none named for a run a fork
    holds too, is refused before any write. A keep cut short that a keep finishes gets its row first. The row is
    never sent to an agent: the transcript leaves it out and the next turn still resumes the session.
    - `tests/checkpoints.rs::a_keep_is_one_row_in_its_chat_that_undoes_it`,
      `::a_keep_cut_short_gets_its_row_when_another_keep_finishes_it`,
      `tests/runs.rs::a_keep_row_tells_the_agent_nothing_and_keeps_its_session`,
      `tests/old_data_dir.rs::a_chat_from_before_keep_rows_opens_and_takes_one`; e2e `../od-ui/e2e/undo-turn.e2e.mjs`
25. A render gives a page's scripts only project files the file list shows (`src/routes/export/mod.rs:LiveSource`):
    no hidden file (in a project made in the app too), no link out, no draft image. One that is listed and cannot be
    read is an error, not a missing file: a film stops at it and names it, in the page's HTML too (`ExportErr::of_film`),
    with a code and `params` that the UI words (`od_export::renderer::FilmMiss`).
    A film whose page asked for a file, there or not, gets no reuse key (`Scratch::is_whole`). An HTML export names
    the files its scripts load and those left out where the page loads them, as their type is of no use there
    (`x-od-missing-files`).
    - `src/routes/export/mod.rs::a_script_is_given_only_what_the_file_list_shows`,
      `::a_file_that_cannot_be_read_is_not_a_missing_one`, `tests/export_chrome.rs` (real Chrome),
      `tests/media.rs::a_film_whose_script_loads_a_file_is_never_reused`,
      `tests/export.rs::an_html_export_names_the_files_its_scripts_load`,
      `::an_html_export_holds_no_text_file_the_page_loads_and_names_it`
    - A file the page uses and the project does not have stops no still export (#693): `x-od-absent-files` names it,
      with what a script asked for in vain while the page rendered (`Scratch::naming_absent`). A film stops at a path
      in its HTML or CSS that the project refuses (`Scratch::for_film`).
      `tests/export.rs::every_still_export_names_the_files_the_project_does_not_have`,
      `tests/export_chrome.rs::a_still_export_names_what_the_project_does_not_have`,
      `tests/export.rs::a_refused_export_has_a_code_and_values_of_its_own`
26. An API-key turn's request holds the pages it may replace as they are on the disk now, each once
    (`src/routes/byok_pages.rs`, #659): earlier versions leave the transcript, never the stored message. The files
    earlier answers wrote come from their `artifact-<n>` calls, never from the block's name (`about-us` wrote
    `About Us.html`); a file named in the message is compared by `name_key`, in any folder, and a name several folders
    have means all of them: each goes by its path. A page in a folder that the user gives this turn never goes by just
    its name: that could be a new page, so an answer with it alone writes nothing, and the prompt says it is taken
    (`names`, `TurnPages::taken`). What the user gave since an answer last wrote a file is given still (`given_before`),
    after the page that answer wrote and the project's page: many of them must not take the place of these two. Only one
    the last Ask turn showed a version of goes before them ("save it", `last_said`).
    Every file a block can make is sent alike (HTML, CSS, SVG, Markdown). A Design turn ends
    before the provider is asked only when the page it would replace cannot be sent, or none can; any other goes
    unsent, with a cause whose advice works when followed. Ask and Plan are asked for no page and write none; a block
    they held goes whole beside the files, not in the transcript (it cuts a long message), until it is saved (`said`), within
    the same limits. A page taken back by Undo is not saved, but one whose file the user deleted, moved or renamed is.
    A file that holds an `<artifact` tag goes unsent to a Design turn: given back, it would be cut.
    Any other text file the user attaches or names (#690: `.txt`, `.js`…, told by its bytes) goes in `TurnPages::texts`,
    never in `Pages::sent`: no answer replaces it. It shares the limits, after the pages the turn may replace; in Ask
    and Plan, which replace none, every file attached to the message goes before them. It owns no page's name (`names`:
    `about.json`). A hidden one goes only when attached, and never from an opened folder. What this turn gives and does not go is told to the
    user before the answer (`Pages::left_out`, event `files_not_sent`); what an earlier turn gave, once (`told_before`).
    - `tests/byok_pages.rs::the_text_of_an_attached_or_named_file_is_sent`, `::a_file_sent_to_read_is_never_written_over`,
      `::a_file_that_cannot_be_sent_is_told_with_its_reason`, `::a_hidden_file_is_sent_only_when_it_is_attached`,
      `::a_text_given_in_ask_is_still_there_in_design`, `::a_page_made_from_a_file_with_no_extension_is_written`,
      `::a_file_attached_to_a_question_goes_whatever_the_last_answer_wrote`, `::a_file_to_read_never_takes_the_name_of_a_page`,
      `src/routes/byok_pages.rs::a_text_never_takes_the_place_of_a_page_to_replace`,
      `::a_hidden_file_of_an_opened_folder_is_never_sent`
    - `tests/byok_pages.rs::a_page_changed_by_hand_since_the_last_turn_is_sent_as_it_is_now`,
      `::a_page_that_cannot_be_sent_is_never_replaced`, `::a_page_and_its_stylesheet_are_replaced_together`,
      `::the_next_turn_finds_the_page_the_last_one_wrote`, `::a_large_page_to_look_at_does_not_stop_the_turn`,
      `::a_stylesheet_named_or_attached_is_sent_and_replaced`, `::a_page_left_out_for_room_is_sent_when_asked_for_alone`,
      `::a_name_in_two_folders_never_makes_a_third_page`, `::a_new_page_never_replaces_one_in_a_folder`,
      `::a_name_that_may_mean_a_page_in_a_folder_is_refused`, `::ask_and_plan_write_no_file`,
      `::a_long_page_shown_in_ask_is_whole_in_the_next_request`,
      `::a_page_given_before_an_answer_that_saved_nothing_is_still_sent`, `::a_page_answered_twice_is_kept`,
      `::a_block_called_as_a_page_not_sent_makes_no_second_page`, `::a_file_that_holds_an_artifact_tag_is_never_cut`,
      `::the_name_alone_of_a_page_of_another_script_in_a_folder`,
      `::a_new_page_shown_as_a_file_is_called_is_saved_under_another_name`,
      `::pages_named_in_ask_leave_the_projects_page_its_place`, `::a_new_page_named_as_the_advice_shows_is_made`,
      `::a_page_taken_back_by_undo_is_whole_in_the_next_request`, `::a_page_an_undo_left_is_still_saved`

## Traps
- A refusal the user reads gets its own `ErrorCode` and `params` (`ApiErr::with`); the UI words it. A plain
  `bad_request(format!(…))` shows English in the translated UI. Never put a library's error text in `params`.
- A key owned by a dedicated route must be stripped from the generic PUT; a list setting replaces whole under
  RFC 7396, so give it its own locked route.
- `PUT /api/media/config` replaces its whole map and starts from `read_for_write`, never `read`.
- A new listing or export that ships files must filter draft images.
- A route that ships a project's files as a ZIP goes through `src/routes/export/mod.rs:ZipPack` and `zip_response`: all files,
  no draft image, and `x-od-left-out` names what stays out (`tests/export.rs::a_zip_holds_what_the_files_panel_does_not_list`).
  What cannot be read is known before the first byte; each file is opened late, with no link followed, and one gone by
  then is named in the ZIP's last entry (`od_export::archive::NOT_IN_ZIP`)
  (`tests/file_ops.rs::a_zip_names_what_it_cannot_read_and_is_whole`, `::a_link_put_in_while_the_zip_is_read_sends_nothing_from_outside`).
- A new route that copies a bundled page uses `page_files`, not the page alone.

## Check
- `make check`; one test file: `cargo test -p od-server --test it drafts::`.
