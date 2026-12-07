# od-server

The daemon: axum HTTP API, SSE, static UI. Every client (UI, desktop, CLI, MCP) goes through it.
Map: `../../docs/architecture.md`. Paths below are relative to this folder.

## Owns
- Routes under `src/routes/` (one module per area), the origin and token guards (`src/guard.rs`),
  the daemon lock (`src/lock.rs:DaemonLock`), start and shutdown (`src/lib.rs:serve`, `router`).
- `app-config.json` and the 0600 secret config files. Everything in SQLite goes through `od-store`.

## Entry points
- Start: `src/lib.rs:serve` (CLI daemon), `src/lib.rs:router` (desktop, in-process).
- App config: `src/routes/ui.rs:get_config`, `put_config`, `add_recent_dir_route`; in-process writes `patch_config`.
- Project locations: `src/routes/manage/locations.rs:put`.
- Runs: `src/routes/runs.rs:create` → `prepare_and_launch`; SSE `src/routes/runs.rs:events`.
- Files: `src/routes/files.rs:upload`, `release_drafts`; file ops in `src/routes/file_ops.rs`.
- Export: `src/routes/export/mod.rs:routes` (renderer is the daemon's one `od_render_cdp::CdpRenderer`,
  `src/routes/platform/mod.rs:Platform::renderer`, shared with media and PPTX; `AppState::shutdown` ends its browser).

## Invariants
1. Every read-modify-write of `app-config.json` holds `CONFIG_LOCK` (`src/routes/ui.rs`).
   Code outside `src/routes/ui.rs` writes app config only through `patch_config`, never the file directly.
   A file there that cannot be read (not a JSON object, a link, a FIFO, past 4 MB: `read_stored`, through
   `od_fs::nofollow`) is never written over: every write answers 409, `GET` answers `{"configUnreadable": true}`
   (never stored), and the UI skips onboarding and says so on every page (decision #14).
   - `tests/manage.rs::two_recent_folders_added_at_once_both_stay`
   - `tests/ui.rs::an_unreadable_app_config_is_never_written_over`, `::the_unreadable_flag_is_never_stored`
   The same holds for `media-config.json` (`od_media::config::ConfigFile::read_stored`, `read_for_write`: `PUT /api/media/config`
   answers 409, `GET` says `configUnreadable`) and the MCP token file (`od_mcp_client::TokenStore`: every write is a 409; a server
   moved or removed is refused before `mcp-config.json` is saved, since its token would go to the new URL; a sign-in is refused
   before any request; a token is sent only to the URL it was given for), and `agent-cli-env.json` (`src/routes/manage/settings.rs:read_stored`,
   `save_env`: `PUT /api/agent-cli-env` answers 409 naming the file, `GET` says `configUnreadable` and Settings says it above the
   folded Advanced panel; a run reads it as empty, #513). Every answer of the app config says
   `mediaConfigUnreadable` (never stored) so the UI shows one notice on every page (#437, #476).
   - `tests/ui.rs::an_unreadable_media_config_is_never_written_over_and_said_everywhere`,
     `../od-media/src/config.rs::an_unreadable_config_is_never_written_over`, `../od-media/tests/key_prop.rs::a_config_that_does_not_parse_is_never_written_over`
   - `src/routes/manage/settings.rs::an_unreadable_agent_env_is_never_written_over`, `::a_link_or_fifo_at_the_agent_env_is_never_followed_or_waited_on`,
     `tests/manage.rs::an_unreadable_agent_env_is_never_written_over`; e2e `../od-ui/e2e/manage.e2e.mjs` (#513)
   - `tests/platform_mcp.rs::an_unreadable_token_file_is_never_written_over`,
     `../od-mcp-client/src/tokens.rs::an_unreadable_token_file_is_never_written_over`, `../od-mcp-client/src/oauth.rs::a_token_goes_only_to_the_url_it_was_given_for`
2. `PUT /api/app-config` is an RFC 7396 merge patch: objects merge, `null` removes at any depth,
   arrays replace (`src/routes/ui.rs:merge_patch`, `merge_object`).
   - `src/routes/ui.rs::merge_null_removes`, `src/routes/ui.rs::merge_is_recursive_for_objects`
   - `src/routes/ui.rs::merge_replaces_arrays_and_non_objects`, `tests/ui.rs::app_config_round_trip`
   - properties `src/routes/ui/merge_props.rs`: `::the_diff_of_two_configs_merges_one_into_the_other`, `::a_patch_of_some_changed_leaves_keeps_every_other_leaf`
3. The generic PUT never changes `projectLocations` or `defaultProjectLocationId`;
   it drops `locations::CONFIG_KEYS`. Only `src/routes/manage/locations.rs:put` writes them.
   - `tests/manage.rs::a_settings_save_with_an_old_copy_keeps_the_locations`
4. BYOK checks (key required, Azure endpoint) run on the merged config, not the patch.
   The stored key and model stay only while the route stays (`same_route`, `byok_moved`);
   `savedRoute` in a patch is compared, never stored.
   - `src/routes/ui.rs::an_azure_byok_needs_its_endpoint_after_the_merge`, `src/routes/ui.rs::byok_on_a_cloud_preset_needs_a_key`
   - `src/routes/ui.rs::merge_keeps_the_byok_key_only_on_its_route`, `src/routes/ui.rs::the_byok_model_follows_its_route`
   - `tests/runtimes_m6.rs::a_byok_patch_is_checked_after_the_merge`
   - properties: `src/routes/ui/merge_props.rs::the_byok_key_and_model_stay_only_on_their_route` (BYOK);
     `tests/agent_env_prop.rs` (an agent's own key, `PUT /api/agent-cli-env`); `../od-media/tests/key_prop.rs` (media keys)
5. Recent folders are added on the server under the lock (`POST /api/app-config/recent-dirs`,
   `src/routes/ui.rs:push_recent_dir`), never sent as a whole array.
   - `src/routes/ui.rs::a_recent_dir_goes_first_once`
6. Draft images never ship until a comment claims them. Every route that ships project files
   filters `unclaimed_draft_uploads`: ZIP (`src/routes/export/mod.rs`), selection ZIP (`src/routes/file_ops.rs`),
   Library assets (`src/routes/library/assets.rs`), handoff (`src/routes/handoff.rs`), the file list (`src/routes/files.rs:list`).
   - `tests/drafts.rs::a_draft_image_ships_only_once_a_comment_takes_it`, `tests/drafts.rs::the_handoff_prompt_leaves_draft_images_out`
7. A Manual write claims its draft image in the same step and gives it back if the page was not written
   (`src/routes/preview_tools.rs:source_edits`); it marks the images `written` before the page is written
   and writes no page when the mark fails, so an image in a page is never given back at the next start
   (od-store invariant 11).
   - `tests/drafts.rs::a_manual_write_takes_its_draft_image_in_the_same_step`
   - `tests/drafts.rs::a_write_that_fails_after_the_page_is_written_keeps_its_image`
   - `tests/drafts.rs::a_manual_writes_image_stays_the_pages_after_a_restart`, `::a_manual_write_whose_images_cannot_be_marked_writes_no_page`
8. Opening a project sweeps draft images older than a day (`src/routes/projects.rs`).
   - `tests/drafts.rs::opening_a_project_sweeps_draft_images_a_day_old`
9. A comment follows its file renamed or moved (bookkeeping is in `od-store`).
   - `tests/drafts.rs::a_comment_sent_follows_its_file_renamed_or_moved`
10. Every request runs in a `req{request_id}` span (`src/request_id.rs:tag`, outermost layer of `router`)
    and answers with `x-od-request-id`. Work it moves to its own task keeps the span: spawn through
    `src/spawn.rs` (`spawn_in_span`, `spawn_blocking_in_span`), never `tokio::spawn`/`spawn_blocking` directly
    outside the start-up list in `tests/spawn_in_span.rs`; logs hold ids, paths and messages, never bodies, prompts or tokens.
    - `tests/spawn_in_span.rs::every_task_spawned_in_src_keeps_the_callers_span`
    - `tests/request_id.rs::a_spawned_tasks_lines_carry_the_request_id`, `tests/request_id.rs::the_spawn_helpers_keep_the_callers_span`
    - `tests/request_id.rs::every_line_of_a_failed_export_carries_its_request_id`
    - `tests/request_id.rs::a_runs_lines_carry_its_run_id_and_the_request_that_started_it`
11. The log file gets its own field formatter (`src/logs.rs:PlainFields`), never the console's.
    - same two tests (ANSI codes break `request_id=…`)
12. `od doctor` and `POST /api/doctor` share `src/doctor.rs`; a check takes its inputs as arguments
    and has a pass and a fail test; only `Status::Fail` fails the report. The route is a POST (it starts
    Chrome and the agents; a GET from an `<img>` carries no `Origin`) and runs one at a time.
    When a daemon answers, `od doctor` takes the checks from it, not from its own `OD_DATA_DIR` (QA-119).
    - `src/doctor.rs::tests`, `../od-cli/tests/cli.rs::doctor_reports_each_check_and_fails_on_any_failure`
    - `../od-cli/tests/cli.rs::doctor_reports_the_data_folder_of_the_daemon_it_asks`
    - `tests/c2.rs::the_doctor_runs_only_on_a_post_from_the_app`
13. A run that fails logs one `run failed` line in its span and becomes the last failure diagnostics lead with
    (`src/routes/runs.rs:persist_run`, `src/request_id.rs:remember_failed`).
    - `tests/request_id.rs::a_runs_lines_carry_its_run_id_and_the_request_that_started_it`
14. A project made from bundled content (Remix) gets the files its page loads, as the one-file export
    walks them (`src/routes/export/mod.rs:page_files`), not the page alone. Copying is not exporting:
    no export limits, a file it cannot follow (hidden, missing) is skipped, never a failed Remix.
    - `tests/library.rs::remix_brings_every_file_its_example_uses`, `tests/library.rs::remix_copies_only_what_the_example_loads`
    - `tests/library.rs::remix_copies_past_the_export_limits`, `tests/library.rs::remix_skips_what_it_cannot_follow`
    - `tests/library.rs::remix_keeps_an_example_that_is_not_utf8`
15. "Copy to Claude Code" writes only through the desktop app's Tauri command (`copy_skill_to_claude` →
    `src/skill_export.rs:copy_to_claude`, decision #9): no route and no `od` command writes into an agent CLI's folders,
    since an agent reaches this daemon on loopback from outside its sandbox. `GET /api/skills/{id}/export?target=claude`
    only reads; it shows the content (`SKILL.md`, every file copied) and its `hash` (`user_content::ExportFiles`).
    The copy takes that `hash` and copies only that content: a skill changed since (an agent can `PUT` it over loopback)
    is refused as `changed` with nothing written, and the bytes and permission bits compared are the ones written. Every
    file and folder is read through `od_content::nofollow` (opened from its parent's descriptor, no link, no FIFO). It takes only a Personal
    skill (no `description` is a warning), into the agents' `HOME/.claude/skills/<id>`,
    never over anything there: an entry of that name in any case or Unicode form is refused by its name on disk, the
    folder is claimed with `create_dir`, nothing hidden is written beside it, `SKILL.md` comes last, and a copy of ours cut
    short (`.contour-copy` mark, no `SKILL.md`) is replaced, whole. That folder is a `UserRoot` of its own (its lock holds
    two copies apart): `Guard::make_tree` (made at its name, mark first, filled through its descriptor) and
    `Guard::remove_unfinished`. The warnings are `ExportFiles::check` (whole SKILL.md
    and `scripts/`, of the same bytes).
    - `tests/library.rs::no_request_copies_a_skill_to_claude_code`, `::a_personal_skill_is_copied_to_claude_code_once`,
      `::copy_to_claude_code_follows_no_link`, `::copy_to_claude_code_checks_the_whole_skill_first`,
      `::a_skill_changed_after_its_preview_is_not_copied`; e2e `../od-ui/e2e/library.e2e.mjs` (`copyToClaudeDesktop`)
    - `../od-fs/src/nofollow.rs::a_link_swapped_in_for_a_file_is_never_followed`, `::a_link_swapped_in_for_a_folder_is_never_followed`,
      `::a_fifo_swapped_in_for_a_file_never_blocks`, `::the_budget_counts_what_is_read`; `../od-content/src/user_content.rs::a_copy_keeps_the_permission_bits_it_reviewed`
    - `../od-content/src/user_content.rs::an_export_copies_only_the_content_reviewed`, `::a_skill_with_no_description_is_copied`,
      `::an_export_names_what_is_there_and_replaces_only_its_own_unfinished_copy`,
      `::export_copies_a_user_skill_and_never_writes_over`, `::an_export_never_shows_a_hidden_folder_in_the_agents_skills`,
      `::a_folder_made_right_before_the_copy_is_kept`, `::two_copies_at_once_wait_for_each_other`, `::the_skill_md_lands_after_everything_else`
    - The review marks hidden characters in `SKILL.md` (Unicode `Default_Ignorable_Code_Point` and `Bidi_Control`: tags, zero-width,
      bidi controls and marks, variation selectors, soft hyphen, Hangul fillers…) as `⟨U+…⟩` with a warning
      (`../od-ui/src/app/plugins_page.rs::the_review_marks_every_hidden_character`; the table checked against ICU's data:
      `::hidden_ranges_are_unicodes`).
    - The Library routes (`src/routes/library`), the content routes (`src/routes/content.rs`: a design template's example, a craft section) the content index (`../od-content/src`) and the memory files (`../od-store/src/memory_index.rs`: `MEMORY.md`, `config.json`) read a file only through
      `od_content::nofollow` (`O_NONBLOCK`, regular file checked on the descriptor, bounded); the index still takes an
      entry that is itself a link, but no link below it (`nofollow::read_file_under`: `.claude-plugin`). No `fs::copy` and no `od_store::files::read_file` there either (a Remix copies the bytes
      its walk read: `src/routes/export/mod.rs:read_page_file`). `tests/no_path_reads.rs` (parses the sources with `syn`: paths through `use … as`/`type`, `<File>::open`, `fcntl`/`libc` opens; what stays is in `ALLOWED` with why),
      `../od-content/tests/index_reads.rs`, `src/routes/library/design_systems.rs::package_reads_never_wait_on_a_fifo`,
      `src/routes/library/templates.rs::a_remix_reads_no_fifo_and_no_link`, `::a_remix_never_waits_on_a_side_file_swapped_for_a_fifo`,
      `tests/library.rs::design_system_routes_never_wait_on_a_fifo`, `::content_routes_never_wait_on_a_fifo`, `../od-content/src/plugin_validate.rs::a_manifest_the_index_skips_is_named`
    - `../od-cli/tests/cli.rs::od_cannot_copy_a_skill_to_claude_code`,
      `../../apps/desktop/src/main.rs::the_daemon_ui_may_call_the_app_commands`
    - The other way, "Review and replace" (From agent CLI) writes only `<data>/skills`: `GET /api/skills/{id}/source-preview`
      reads an agent folder `local-sources` lists under that id (any other path is a 400), and
      `POST /api/skills/{id}/replace-from-source` takes the `hash` shown (`ExportFiles::read_copy`: what an install copies) and is
      refused as `changed` (409) with nothing written once the folder changed. The copy in Contour moves to
      `<data>/skills/.previous/<id>` (`restore-previous` swaps it back, one level; a `.previous` that is a link is refused; `DELETE` drops it and every `.swap-<id>-*`/`.old-<id>-*` an older version left; an install over a user skill keeps it there too). Install (plugin, skill), replace and restore go through `Guard::put_tree`/`Guard::restore` (`../od-fs/src/user_store.rs`): the tree built in `.putting-<tag>`, a journal, the entry set aside (`.aside-<tag>`), the tree renamed in, the copy kept before set aside (`.dropping-<tag>`), the entry moved to `.previous`; then what is left set aside is renamed `.removing-<tag>` before the journal goes, so no later start-up puts back an entry deleted since; a step that fails before that puts everything back; an app stopped on the way leaves the entry before or after for `UserRoot::recover` at start-up, never missing. What an older version's replace or restore left in `.previous` is put back once at start-up (`user_content::recover_previous`), never removed, and one entry that cannot move is logged, never stops another skill; the index lists no hidden folder.
      `tests/library.rs::an_imported_skill_is_replaced_from_its_source_and_restored`;
      `../od-content/src/user_content.rs::a_replace_keeps_the_copy_in_contour_for_one_restore`,
      `::a_replace_writes_nothing_for_a_source_changed_or_renamed`, `::a_replace_follows_no_link_and_waits_on_no_fifo`,
      `::only_a_listed_agent_folder_is_taken`; `::a_replace_cut_short_at_any_step_loses_nothing`, `::a_first_replace_or_install_cut_short_at_any_step_loses_nothing`, `::a_restore_cut_short_at_any_step_loses_nothing`, `::a_replace_that_fails_keeps_the_copy_kept_before`, `::a_plugin_install_cut_short_at_any_step_keeps_a_plugin`, `::a_deleted_skill_never_comes_back_from_what_a_restore_left`, `::one_leftover_that_cannot_move_stops_nothing_else`; `../od-content/src/skills.rs::hidden_folders_are_no_skills`; `../od-content/src/index.rs::loading_puts_back_a_skill_a_replace_or_restore_cut_short_left`; `../od-fs/src/user_store_tests.rs::a_put_cut_short_at_any_step_leaves_the_entry_before_or_after`, `::a_put_step_that_fails_puts_everything_back`, `::a_restore_cut_short_at_any_step_keeps_both_copies`, `::recover_never_removes_an_entry_set_aside_alone`, `::recover_moves_nothing_over_what_took_the_entrys_place`, `::a_journal_naming_other_paths_moves_nothing`, `::a_put_done_then_deleted_never_comes_back`, `::a_restore_that_cannot_journal_keeps_both_copies`; `../od-fs/tests/user_store_prop.rs` (property: random runs of put, remove, restore, each cut at a random step, then `recover`); `../od-fs/tests/expect_prop.rs` (property: a `Guard::write` lands only over what its `Expect` names, an agent writing or removing the file between); `tests/user_file_writes.rs` rule `swap` (no function both `remove_dir_all`s and `rename`s; `KEPT` with why)
16. A form that saves a user's file saves only over the copy it opened on (`src/cas.rs`): the `GET` it opens on
    answers an `ETag` (sha256 of the content shown: `GET /api/skills/{id}`, `GET /api/design-systems/{id}/kit`,
    `GET /api/memory/index`), its `PUT` sends it as `If-Match`, and a file changed since is a 412 with nothing written.
    The compare runs under the lock of the folder's `od_fs::user_store::UserRoot` (one per root path: `<data>/skills`
    for a save, replace, restore, install; the folder holding the design system (`<data>/design-systems`) for a Save of `DESIGN.md` and an accepted revision;
    `<data>/memory` for the index editor, `link`/`unlink`), and `Guard::write` compares again with what that one read
    found (`Expect`) right before its rename. A `MEMORY.md` there but unreadable (a link, a FIFO, too large) is not a
    missing one: no entry reaches a prompt and `GET /api/memory/index` says `unreadable` (Settings shows it); a
    `config.json` that cannot be read turns memory off and `GET /api/memory/config` says `unreadable`. No `If-Match` is a 428 with nothing written
    (the extractor refuses it); a write over whatever is there sends `If-Match: *`. The `ETag` is of the bytes the body
    shown came from, never of a second read.
    GET and PUT tag the same file: for a skill, the one a save writes over (`user_content::skill_write_dir`:
    an override on disk, named `id` byte for byte, before the bundled folder; a user skill named like it in
    another case or Unicode form is a 409, never written over); a skill changed on disk since the index read it is read
    again by its `GET` for its own answer (`src/routes/content.rs:skill_for_form`), never stored in the shared index (a read
    may find it half written in place; a run's prompt reads the index): held still over `SETTLE`, that file (empty, or
    under another `name:`, too); written all along, the index's copy with its own tag (the Save is a 412); not a skill
    (too large, unparsable, a link: tag `unreadable`), the index's copy tagged with that file, so a Save puts a skill there
    again; gone (no `SKILL.md`), the index is read again: the bundled copy of a deleted override, a 404 for a deleted
    skill. No form is ever given the tag of nothing (`GONE_TAG`), and a Save that sends it is a 412; a `PUT` of a skill gone
    from the index is a 412 with a tag, and `*` ("Save anyway") puts it back as a user skill.
    A form's Save of `SKILL.md`, `DESIGN.md` or `MEMORY.md` goes through `Guard::write` (`../od-fs/src/user_store.rs`:
    the root and the entry under it (a skill's or design system's folder, which may be the user's own link: the index
    lists it) are followed, every folder below the entry and the file itself `O_NOFOLLOW`, temp file `O_EXCL` of a random
    name, fsync, `renameat`; a new file (`Expect::Absent`: a first Save, a new asset) is `linkat`ed in instead, never over
    one an agent made after the read, `../od-fs/src/user_store_tests.rs::a_new_file_never_replaces_one_made_after_the_read`; one test per question of
    the six in `user_store_tests.rs`). The skill form's `GET` tags
    `SKILL.md` through the same `Guard::read` (`user_content::skill_tag`), so GET and PUT see one file
    (`tests/linked_entries.rs`). Every other write of one (an accepted revision, its undo) goes through `Guard::write` too,
    every temp file renamed into place is made `create_new`, and a folder under the user root is named by an id only after the
    names on disk are checked (`tests/user_file_writes.rs`, `syn` scan of `od-content`, `od-server` and `../od-store/src/memory_index.rs`, `KEPT` with why). The memory index and config are written with `Guard::write` too (`../od-store/tests/memory_files.rs`).
    A module that reads and writes a user root (`ZONE` in `tests/user_file_writes.rs`: `user_content.rs`, `skills.rs`,
    `plugins.rs`, `index.rs`, `design_system_gen.rs`, `memory_index.rs`, `routes/library/**`, the memory routes,
    `src/routes/content.rs`, `skill_export.rs`, `src/routes/file_ops.rs`: Save as template, `src/routes/w3/design_systems.rs`) changes the disk only through `od_fs::user_store` (`Guard::write`, `remove`,
    `put_tree`, `put_copy`, `put_new`, `make_tree`, `remove_unfinished`, `restore`, `make_dir`, `remove_file`,
    `remove_hidden`, `UserRoot::make_root`): rule `fs` refuses there any
    `std::fs`/`tokio::fs` write, remove, rename, copy, link, bits or owner, `File::create`, `DirBuilder`, open options that
    write (any argument but `false` or a reference), `set_permissions`/`set_len`/`persist` on a file, a `nix` `…at` call,
    `unlink`/`mkdir`/`rmdir`, an `open` with a flag that writes, `libc`, `tempfile`'s `…_in`, `Command::new("rm"|"mv"|"cp"…)`,
    a `use …::fs::*`, each named as a value too (`.map(std::fs::remove_file)`, `let w = std::fs::write`), and a function elsewhere in `od-content`, `od-server`, `od-store` or
    `od_fs::nofollow` that does (found by name, to a fixed point); `KEPT` with why (a temp folder or a generation's staging
    outside every user root, an older version's leftovers moved back at start-up). `../od-fs/src/hostile.rs` runs every `Guard` call against a linked entry, a link below it, a link or
    FIFO at the file, a file too large, a `0555` folder and a name alike in another case; another crate's tests take it
    with the feature `test-support` (dev-dependency only): `../od-content/tests/hostile_save.rs` (a skill's Save).
    Properties over roots drawn by `od_testkit::tree` (links out of the root, loops, FIFOs at any depth; the entry the
    user's own link): `../od-fs/tests/boundary_prop.rs` (random `Guard` calls: a read finds what the entry rule says,
    a write lands only where every folder on the way is one), `../od-content/tests/boundary_prop.rs` (index, package,
    export and install reads, the tag, plugin validation, delete: no byte from outside, no FIFO wait); both keep `outside`.
    On Windows an entry that is a directory symlink or a junction goes as a link (`remove_staged`: `remove_dir`),
    `../od-fs/src/user_store_windows_tests.rs`.
    Every `PUT` route takes `IfMatch` itself (not `Option<IfMatch>`) or is listed in `KEPT` with why.
    A folder filled from a tree (install, install over a user skill, Replace from source, an override's first copy,
    Copy design system, a generated design system, Copy to Claude Code) is made new (`nofollow::NewDir`: `create_dir`, never
    one already there) and filled through its descriptor (`mkdirat`, `openat` `O_CREAT|O_EXCL|O_NOFOLLOW`, bits set on the
    descriptor; Windows `create_new` and no reparse point on the way): a link an agent plants in it is never written
    through. Staging names (`.putting-`, `.aside-`, `.dropping-`) take `nofollow::random_tag()`, never a pid
    (`user_file_writes.rs` rule `pid`); what a run cut short left is still read back by id with a pid or a tag.
    A Library delete (skill, plugin, design system: `user_content::delete_user_dir`) goes through `Guard::remove` under the
    root's lock: an entry that is the user's own link goes as a link, never the folder it points at; a folder is journaled
    (`.journal-<tag>`), renamed to a hidden `.removing-<tag>`, then removed (no link in it followed). `UserRoot::recover`
    runs once at start-up for each root (`od_content::ContentStore::load`: skills, design systems, plugins;
    `od_store::Store::open`: memory): it finishes a journaled remove, leaves an entry never renamed whole, settles a
    journaled put (back before the tree is placed, on after), removes a `.putting-<tag>` with no journal, keeps a journal of another kind
    and an `.aside-`/`.dropping-` with no journal, and removes a `Guard::write` temp file left (`.<file>.<tag>.tmp`), nothing else.
    - `../od-fs/src/user_store_tests.rs::a_remove_cut_short_at_any_step_loses_nothing_of_another_entry`,
      `::removing_a_linked_entry_removes_the_link_alone`, `::removing_a_folder_follows_no_link_in_it`,
      `::recover_removes_only_what_it_made`; `../od-content/src/user_content.rs::deleting_a_linked_skill_removes_the_link_alone`,
      `../od-content/src/index.rs::loading_finishes_what_a_delete_or_save_cut_short_left`,
      `../od-store/tests/memory_files.rs::opening_the_store_removes_a_temp_file_a_cut_short_save_left`
    "Save anyway" (`*`) on an override deleted on disk while the index still lists it as the user's makes it again from
    the bundled skill (`src/routes/library/skills.rs:save`), `od:` block and side files kept, never a `SKILL.md` alone.
    - `tests/form_cas.rs::save_anyway_over_a_deleted_override_makes_it_again_from_the_bundled_skill`
    No half-copied folder is ever left where an index lists it, and none is put over one there: an override's first copy
    (something already at its name is a 409 named by its folder name), Copy design system and a generated or imported
    design system go through `Guard::put_new`: the name picked and taken under the root's lock (the first free `<slug>`, `<slug>-2`…: nothing at it,
    a link too, and no entry alike in another case; two Copies at once land in two folders), the tree built in a hidden
    `.putting-<tag>` through its descriptor, renamed in; a write that fails removes it, an app stopped leaves only that
    hidden folder (no journal: `recover` removes it). A design system's `metadata.json` (Set status), revisions, an accept
    and its undo, assets and `.sent-names.json` are written through `Guard::write`, `make_dir` and `remove_file` under the
    lock of `<data>/design-systems` (no file written in place, none read cut). A `metadata.json` there that cannot be read (not a JSON object, too large, a FIFO) is a 409
    `FileUnreadable` with nothing written; a link there is replaced, never followed.
    - `../od-content/tests/planted_links.rs`, `../od-fs/src/nofollow.rs::a_new_dir_writes_through_no_link_planted_in_it`,
      `::a_new_dir_is_new`, `../od-content/src/user_content.rs::leftovers_are_read_by_id_with_a_random_tag_or_a_pid`,
      `../od-fs/src/user_store_tests.rs::put_new_takes_the_first_free_name_and_never_one_there`,
      `::two_puts_of_one_name_at_once_take_two_names`, `::a_put_new_cut_short_is_nothing_at_the_name`,
      `::a_name_taken_after_the_pick_is_kept`, `::remove_file_takes_a_file_below_an_entry_and_follows_no_link`,
      `::make_tree_writes_at_its_name_and_only_its_unfinished_copy_goes`,
      `tests/library.rs::copies_under_one_name_at_once_land_in_folders_of_their_own`,
      `src/routes/library/design_systems.rs::metadata_is_never_found_cut`, `::a_status_over_metadata_changed_since_is_refused`,
      `::a_status_never_writes_over_metadata_it_cannot_read`,
      `../od-content/src/user_content.rs::an_install_cut_short_with_a_random_tag_is_put_back`,
      `../od-content/src/design_system_gen.rs::a_link_at_the_free_name_is_never_written_through`,
      `::installs_of_one_name_at_once_take_a_folder_each`,
      `src/doctor.rs::the_data_folder_check_never_writes_through_a_planted_link`, `::the_probe_file_is_made_new`,
      `../od-fs/src/nofollow.rs::a_new_dir_swapped_for_a_link_before_it_is_opened_is_refused`,
      `../od-content/src/user_content.rs::an_overrides_first_copy_is_whole_or_not_there`
    - `tests/put_reads_if_match.rs` (source scan with `syn`), `tests/form_cas.rs` (412 → GET again → 200, and
      24 saves at once from one copy land once, per lock; `a_skill_read_while_written_in_place_leaves_the_index_whole`,
      `a_bundled_skill_saved_beside_one_named_alike_writes_nothing`), `src/cas.rs::tests`
    - `src/routes/library/design_systems.rs::an_accept_waits_for_a_save_of_design_md` (the lock in `decide`),
      `src/routes/content.rs::tests` (`skill_for_form`, `steady_read`), `tests/form_cas.rs::a_skill_md_left_empty_opens_the_form_on_it`,
      `::an_override_named_otherwise_is_shown_and_kept`, `tests/user_file_writes.rs`,
      `../od-content/src/user_content.rs::a_save_never_lands_in_a_skill_named_alike`, `::a_save_replaces_a_link_and_writes_nothing_through_it`
    - e2e `../od-ui/e2e/library.e2e.mjs` (skill form, DESIGN.md editor), `../od-ui/e2e/c2.e2e.mjs` (memory index)
    The Studio editors (Markdown, sketch, speaker notes) open a project file on `GET /api/projects/{id}/content/<path>`
    (text, `nosniff`, `RAW_CSP`, the `ETag` of the bytes `Store::read_content` read) and save with `PUT` of that path
    and `If-Match`: `Store::replace_file_if` compares under `versions_guard` with the same read (`files::read_regular`:
    regular file, no FIFO waited on, at most `MAX_EDIT_BYTES`; a page inside `edit_html`, so its page before may be
    recorded first). A refused save sent as the editor goes (`?onConflict=copy`) keeps its body beside the file as
    `<name> (unsaved copy).<ext>` (`Store::keep_unsaved_copy`, never over a file), named in `x-od-kept-as` (#438).
    - `tests/file_ops.rs::a_content_save_over_a_file_changed_since_is_refused`, `::a_content_save_needs_a_tag_and_an_existing_file`,
      `::a_save_refused_as_the_editor_goes_keeps_its_text_beside_the_file`, `::content_opens_as_text_and_never_writes_through_a_link_or_waits_on_a_fifo`;
      e2e `../od-ui/e2e/files.e2e.mjs` (8b, two writers)
17. The pictures an agent takes of its render never reach the project: a Claude turn outside Ask mode gets
    `OD_LOOK_DIR` (`src/routes/runs.rs:look_dir`, a system temp folder, also `--add-dir`), `od export --look` writes
    there under a new name, and the folder goes when the run ends (`Finalize::look_dir`) or never launches.
    - `tests/runs.rs::a_claude_turn_looks_into_a_folder_removed_when_it_ends`
    The folder is named `contour-look-<run id>.<random>`: at start-up (`src/lib.rs:open_runs`, holding the lock) a look
    folder of a run of this data folder, or any older than 7 days, goes; never through a link (#443).
    - `src/routes/runs.rs::a_look_folder_left_by_a_crash_goes_at_start`, `::a_look_sweep_never_follows_a_link`
    - `../od-cli/tests/m5.rs::a_look_lands_in_the_turns_folder_never_in_the_project`, `../od-content/src/prompt.rs::an_agent_that_reads_images_looks_at_its_render_after_the_lint`
18. A slide move writes only over the source it was read from: `GET /api/projects/{id}/slides/<path>` tags the
    bytes `Store::read_page` reads (the read `edit_html_tracked` makes), and `POST …/slides/move` takes `IfMatch`
    and compares it inside `edit_html_tracked`'s closure, under the history lock (412, nothing written). A source
    whose slide count is not the preview's (slides a script makes) is a 409; a place out of range a 400.
    What goes by slide place moves with the slide: the `<script id="speaker-notes">` JSON entry in the same write
    (`od_contracts::speaker_notes::move_json_note`, shared with the UI), and after it the open or attached comments
    of the file, and the drafts' anchors the request sends (`anchors`, answered in the same order).
    - `tests/preview_tools.rs::a_slide_moves_as_one_manual_version_over_the_source_it_was_read_from`
    - `tests/preview_tools.rs::a_move_out_of_range_or_over_a_changed_file_writes_nothing`
    - `../od-preview/src/slide_order.rs::tests`; e2e `../od-ui/e2e/preview.e2e.mjs` (`deckReorder`)
19. A comment on a slide is a place (`slide_index`) and a selector on one page: the page it was made on,
    `page_digest` (`../od-store/src/comment_pages.rs`; NULL: made before, on the history's current page). Every
    comment is rebased from its own page by `src/slide_follow.rs:rebase`: its slide is the one slide of the
    other page that reads as it did byte for byte (`known`, a move's places, instead when the comment's page
    is the page moved: slides alike); found, its selector is `followed_selector`'s (the `:nth-of-type` step
    renumbered when sure, kept when it still names one element of that slide, else empty). Not found: kept
    where it was when the slide count is the same, else `Lost`: its pin shows at its place on the page the user
    sees, so it is rebased again from that page (the page before a write, else the history's current one; a move's
    `known` applies when it is the page moved). Found or kept from there, the page now is its page; lost there too, it
    stays a place on its own page and is found again when its slide reads as one (a Restore of that page). The rule is passed as `follow_slides(known)` to:
    - every write of a page the daemon sees (slide move, source edits: `edit_html_tracked`; Restore and
      Manual edit undo: `restore_version_seen`; the version after an agent's turn: `create_version_seen`;
      `POST …/files`: `write_file_seen`), which rebase the open or attached comments of the file to the page
      written under the history's lock, and record it as their page;
    - a new comment (`create_comment_seen`): the page on disk goes in the history first, moving no other
      comment; `pageTag` (the tag of the page the preview showed when the element was picked) of another
      page the history holds rebases its anchor to the page on disk;
    - every read: `GET …/comments` (`listed_comments`, open or attached) and a turn's prompt (`sent_on_disk`,
      the comments it sends) show each comment where its slide is on the page on disk, writing nothing:
      a page an agent's shell or an editor wrote is seen too.
    A move also answers where the drafts' anchors it was sent go (`follow_anchors`).
    - `tests/preview_tools.rs::a_comment_on_a_moved_slide_follows_it`, `::restoring_the_version_before_a_move_puts_the_comments_back`,
      `::an_agent_turn_that_only_reorders_the_slides_takes_the_comments_along`, `::a_move_answers_where_the_drafts_anchors_go`,
      `::a_selector_that_cannot_follow_its_slide_names_no_other_slide`, `::a_move_follows_slides_alike_by_the_places_it_knows`,
      `::a_comment_holds_on_to_the_page_it_was_made_on`, `::probe_restore_after_an_unrecorded_reorder`,
      `::probe_older_comment_after_a_new_one_on_an_unrecorded_reorder`, `::probe_move_with_two_alike_slides_after_an_unrecorded_reorder`,
      `::od_files_write_after_an_agents_own_write_follows_from_the_page_commented`, `::the_comments_listed_show_where_their_slide_is_on_disk`,
      `::a_comment_made_on_an_older_page_lands_where_its_slide_is_now`, `::a_source_edit_that_reorders_the_slides_takes_the_comments_along`,
      `::probe_added_slide_renumbers_then_move`, `::probe_lost_comment_then_move`, `::probe_lost_comment_then_agent_reorder`,
      `::the_list_follows_a_lost_comment_reordered_outside`, `::a_lost_comment_is_found_again_when_its_page_is_restored`,
      `::a_lost_comment_on_one_of_two_slides_alike_follows_the_move`;
      `tests/w2_ui.rs::the_prompt_names_the_slide_where_it_is_on_disk`
    - `tests/slide_follow_prop.rs` (properties held against `od_testkit::slides`: `rebase` and `follow_anchors` over
      random decks, there and back; model-based over HTTP: moves, `POST …/files`, restores, outside writes, comments)
    - `src/slide_follow.rs::tests`; `tests/slide_follow_sites.rs` (source scan: every such call passes `follow_slides`;
      no `restore_version`, `create_version`, `create_comment`, `list_comments` in `src/`)
20. `GET /api/runs/{id}/deliverable` only reads. The entry is the declared `entryFile` while that file is there, else
    inferred, else the file of the right kind this run wrote (an `index.html`, else the newest). When the run ends
    (`src/routes/runs.rs:persist_run` → `src/routes/preview_tools.rs:pin_entry`, `next_entry`): a valid run whose entry is
    not `entryFile` (none, or a file gone) keeps it, marked `entryPinned` (a root `index.html` with nothing declared stays
    undeclared); a run that left an entry still equal to `entryPinned` and wrote one other page moves it there; an entry
    set otherwise (user, import, Motion) stays, and so does one set while the check ran. No other verdict writes.
    - `src/routes/preview_tools.rs::of_several_root_pages_the_one_the_run_wrote_is_the_entry`, `::a_declared_entry_gone_is_found_again`,
      `::a_page_the_run_wrote_in_a_folder_is_the_entry`, `::keeping_the_entry_changes_nothing_set_meanwhile`,
      `::a_valid_run_keeps_its_entry`, `::a_run_that_did_not_deliver_keeps_no_entry`, `::an_entry_the_daemon_set_follows_the_newest_page`
    - `tests/preview_tools.rs::the_entry_follows_the_page_each_run_wrote`, `::a_run_that_left_its_entry_keeps_none`
21. A sandboxed page (`Origin: null`) reads a project file cross-origin only as the app's preview frame of that project
    (#430, decision #11): `src/routes/raw.rs:frame_may_read` answers `Access-Control-Allow-Origin: *` through the
    project's preview scope (`Via::Scope`, checked by `serve_scoped`), or for its `raw`/`preview` page as `Referer` on
    the app's origin (`guard::is_project_page_referer`). `Vary: Origin, Referer` on every answer, 304 and 206 too. No other
    code grants CORS. `GET …/files/<path>` sends a page with `raw`'s CSP and `nosniff` (#429).
    - `tests/http.rs::raw_lets_only_the_projects_own_frame_read_it_cross_origin`, `::files_serves_a_page_under_the_raw_csp`
    - `tests/preview.rs::only_the_frames_scope_lets_a_null_origin_read`, `src/guard.rs::a_project_page_referer_is_the_apps_frame_of_that_project`
    - `tests/cors_sites.rs` (text scan of every `src/`: a grant outside `KEPT` fails); e2e `../od-ui/e2e/frames.e2e.mjs` (`assets`, Chromium and WebKit)
    - The origin check itself (`src/guard.rs:origin_guard`, spec 2.2): `tests/origin_prop.rs` (Origin and Host drawn from
      their parts through the router: let in exactly by the rule; an origin out of this machine and its LAN, not listed,
      never), `src/guard.rs::tests`, `tests/http.rs::origin_guard`

22. A `GET` only reads: an `<img>` on any site sends one with no `Origin`. A `GET` handler (and every
    `fn` of `src/` it calls by path) starts no process, probes no agent CLI (`detect_all*`, `detect_one`), records no
    setup step, patches no app config and writes no file; such work is a `POST` (the doctor, both diagnostics:
    `POST /api/diagnostics/summary`, `POST /api/diagnostics/export`). What stays a `GET` is in `KEPT` with why
    (`GET /api/agents`, the `react` frame page). A bridged `raw` load takes the project's live preview scope only for
    a page the bridge goes into (200 HTML, id passing `is_safe_id`): a load of an unknown id keeps nothing.
    - `tests/get_is_safe.rs` (`syn` scan of the route table; calls into other crates and method calls are not followed)
    - `tests/preview.rs::a_bridged_load_that_serves_no_page_keeps_no_scope`
    - `tests/c2.rs::diagnostics_run_only_on_a_post_from_the_app`, `::the_doctor_runs_only_on_a_post_from_the_app`
23. A run that ended never changes again and its stream holds one `end`, last. A Stop between a run's registration
    and its launch ends it canceled and its agent never starts (`RunContext::pending_cancels`, held across the
    check and `RunEngine::launch`). A run has one agent process at most, none once it has ended; the daemon holds no
    lock per project (two runs of one project go side by side; the composer's queue is the UI's). Deleting a project
    ends its runs before the folder goes (`RunContext::stop_project`, #497).
    - `tests/run_create_drop.rs::cancel_before_launch_is_not_lost`, `tests/project_delete_runs.rs`
    - property: `tests/run_lifecycle_prop.rs` (random starts, Stops before and after launch, agent output, ends, deletes)

## Traps
- A refusal the user reads (ZIP import, a file name, a size limit, an Office file) gets its own `ErrorCode` and its values
  in `params` (`ApiErr::with`); the UI words it from those, `message` stays English for logs and the CLI. A plain
  `bad_request(format!(…))` showed English inside the Vietnamese UI (#441). Never put a library's error text in `params`.
- A key owned by a dedicated route must be stripped from the generic PUT (#227).
- A shallow replace of `agentModels`, `byok` or `notifications` lost another window's entries (#244).
- A patch holding only `byok.model` is not a route change; validate the merged result (#244).
- Without `savedRoute` the server cannot tell "this window moved the host" from "this window is stale" (#246).
- A list setting under RFC 7396 replaces whole; give it its own locked route (#246).
- `PUT /api/media/config` still replaces its whole map of this build's providers (separate store, left as is in #246);
  an entry of a retired provider (`od_media::provider::RETIRED_PROVIDERS`) is kept as stored.
  It starts from `read_for_write`, never `read` (empty on an unreadable file): the stored keys would go (#437).
- A new listing or export that ships files must filter draft images; handoff was missed once (#200).
- A `tokio::spawn` or `spawn_blocking` drops the request's span: use `crate::spawn`, or its lines lose the id (the static test refuses it).
- Two fmt layers with the same field formatter share a span's formatted fields; the file got the console's colors.
- Remix copied only `example.html`; 10 templates load `assets/…` (#286). A new route that copies a bundled page uses `page_files`.
- A GET that does more than read (starts a process, writes a file) can be set off by an `<img>` with no `Origin`; make it a POST (#271).

## Check
- `make check`; one test file: `cargo test -p od-server --test it drafts::`.
