# od-store

SQLite (`app.sqlite`), project folders on disk, file version history, drafts ledger.
Map: `../../docs/architecture.md`. Paths below are relative to this folder.
Each invariant names its guard tests; the details live in those tests' doc comments.

## Owns
- `src/store.rs:Store`: the API od-server calls. File ops that can touch a history hold `Store::versions_guard`.
- `src/files.rs`: raw disk ops inside one project folder (`ProjectRoot`).
- `src/versions.rs`: per-page history, `.file-versions/<hash>/manifest.json` plus snapshots.
  `enum History` has the states `Linked`, `Absent`, `Open`, `Closed`.
- `src/paths.rs`: path validation and link checks. `src/drafts.rs`: draft image ledger. `src/comments.rs`: comments;
  `src/comment_pages.rs`: the page each comment on a slide stands on.
- Schema: `src/db.rs:migrate`; some modules create their own tables (`drafts.rs`, `comments.rs`).

## Entry points
- `Store::duplicate_project` (files and histories, not the chat).
- `Store::write_file`, `create_file_exact`, `upload_files`, `rename_file`, `delete_file`, `move_folder`, `delete_folder`.
- History: `Store::list_versions`, `read_version`, `restore_version_if`; `src/edit.rs:edit_html_tracked`.
- Drafts: `src/drafts.rs:record_draft_upload`, `release_draft_session`, `take_draft_uploads`, `sweep_draft_uploads`.

## Invariants
1. Never write, delete or move through a link (an agent's shell can make any path a link), in any order of events;
   reads may follow. The act goes through descriptors opened from the project folder (`od_fs::at`), so a folder
   swapped for a link after the check is refused; a new file is renamed in, never over anything. Windows goes by path
   after a check.
   - `src/files.rs::deleting_through_a_link_spares_what_it_points_to`, `::a_link_planted_at_a_new_files_name_is_refused_not_replaced`,
     `src/race_tests.rs`, `tests/name_key.rs` (scan: `Rule::PathWrite`, `KEPT`), `tests/boundary_prop.rs`
2. App files are written as temp file + rename (`src/files.rs:replace_atomic`), found old or new, whole. The memory
   files go through `od_fs::user_store`; one that cannot be read is `Unreadable`, never `Missing` (memory stays off).
   - `src/files.rs::write_atomic_is_found_old_or_new_whole`, `src/versions.rs::a_manifest_that_is_a_link_is_replaced_not_written_through`,
     `tests/memory_files.rs`
3. A linked history is refused before the page is written; an upload, which learns its name after writing, is deleted again.
   - `src/comments.rs::a_history_folder_that_is_a_link_is_not_written_through`
4. Every history function goes through one `resolve()` and handles every `History` state; only `save()` writes closing
   marks. A closed history is hidden, never deleted (decisions #8, #13). Add a matrix cell for every new op or state.
   - `src/history_tests.rs::every_operation_in_every_history_state`, `::a_hidden_entry_is_read_only_by_its_digest`
5. Order: refuse first, change disk, then update history and DB; a failure after the disk changed is logged, not
   returned. A write over a page keeps what it holds first (decision #12), as AI or manual by who wrote it (`Store::kept`).
   - `src/history_tests.rs::a_write_keeps_what_the_page_held`, `::a_record_that_cannot_update_does_not_fail_what_is_done`,
     `src/kept_tests.rs`, `../od-server/tests/history_live.rs`
6. Exception: restore and edit need the new version; if it cannot be recorded, the file is put back, then the error returned.
   - `src/history_tests.rs::a_restore_or_edit_whose_version_cannot_be_recorded_leaves_the_page`
7. Rename and move are all or nothing: DB in a transaction, then histories, then commit; any error puts all back.
   - `src/comments.rs::a_rename_or_move_whose_records_cannot_follow_puts_the_files_back`,
     `src/store.rs::histories_moved_before_one_that_cannot_follow_go_back`
8. Comments, comment images, the entry file and draft rows follow a rename and go with a delete.
   - `src/comments.rs::a_rename_takes_the_comments_pins_and_images_along`, `src/drafts.rs::the_record_follows_a_rename_and_a_delete`,
     `tests/rename_follow_prop.rs`
9. Draft claim and release run under one DB lock: an upload landing after its release is deleted at once, a comment on
   a released image is refused.
   - `src/drafts.rs::an_upload_landing_after_its_session_was_released_goes_at_once`, `::a_comment_on_an_image_released_meanwhile_is_refused`
10. A draft row stays while the disk refuses the delete (else the file ships in a ZIP).
    - `src/drafts.rs::a_draft_image_that_cannot_be_deleted_stays_a_drafts`
11. Opening the store sweeps day-old draft images; before it, images a page write took and never marked `written`
    become drafts again (`draft_held` is on disk).
    - `src/drafts.rs::opening_the_store_sweeps_day_old_draft_images`, `::a_hold_left_by_a_crash_goes_back_to_the_record`
12. A user's file names compare by `paths::name_key` (NFC, full case folding) on every disk, as on macOS: every name is
    spelled as on disk first (`paths::as_on_disk`), and one step decides and acts on that one name. Never compare by `==`.
    - `src/name_key_tests.rs` (run with `TMPDIR` on a case-sensitive volume to see Linux), `tests/name_key_prop.rs`,
      `tests/name_key.rs` (scan), `../od-contracts/tests/name_key_prop.rs`
13. A duplicate copies every page history as it is, never the chat, and follows no link; a duplicate or ZIP import is
    built off the list in `projects/.copying-<id>` and listed only once complete; start-up sweeps what a crash left.
    It takes `files::files_to_copy`, never `list_files`: a page loads files from folders the panel hides (`vendor`, #662).
    What it leaves out goes to the user as `leftOut` (never the app's own folders), and each file keeps its exact name.
    The disk's room is checked before the first byte; a file not there once listed
    (deleted, or its folder renamed) is named, never a failed copy. A sidecar (`<file>.artifact.json`) is read with no link
    followed, no FIFO waited on and 1 MiB at most; one not in the copy (no JSON
    object, no file beside it) is named.
    A file is opened with no link followed at any level (`files::open_to_copy`). A file or folder that cannot be read, or
    whose name is no UTF-8, is named and the rest copied. Each place that takes `list_files` says why in a list.
    - `tests/duplicate.rs::a_copy_holds_what_the_files_panel_does_not_list_and_names_what_it_leaves_out`,
      `::a_link_is_left_out_of_the_copy_and_named`, `::a_second_file_of_one_name_is_never_written_over_the_first`,
      `::a_copy_larger_than_the_disk_is_refused_before_it_starts`, `src/staged_tests.rs::a_file_deleted_once_listed_fails_no_copy`,
      `::the_files_of_a_folder_renamed_once_listed_are_named`, `tests/duplicate.rs::a_sidecar_that_is_no_file_of_the_project_is_never_read`,
      `src/staged_tests.rs::a_file_made_a_link_once_listed_is_named_not_copied`, `tests/duplicate.rs::a_copy_names_what_it_cannot_read_and_holds_the_rest`,
      `::a_file_whose_name_the_copy_cannot_take_is_named`, `tests/list_files_sites.rs` (scan: `KEPT`)
    - `tests/duplicate.rs` (`a_project_made_staged_is_listed_only_once_complete`, `copies_cut_short_by_a_crash_are_swept`),
      `src/staged_tests.rs`, `../od-server/tests/shutdown_copy.rs`
14. A comment on a slide stands on the page it was made on (`page_digest`); that page is always in the file's history
    (a history keeps every version). Writes given a `SlideFollow` rebase comments in one transaction; reads rebase
    without writing and never wait on the history folder. The rule is od-server's (`slide_follow::rebase`).
    - `src/comment_pages.rs::tests`, `tests/comment_pages_prop.rs`, `tests/store.rs::a_database_from_before_page_digest_keeps_its_comments`
15. A project name has no control character and at most 160 characters (`src/store.rs:clean_name`).
    - `tests/duplicate.rs::a_project_name_has_no_control_characters_and_160_at_most`
16. A finished message stores its text once (`chat::compact_events`); the run's own events keep every delta.
    - `src/chat.rs::compacted_events_show_the_same_turn`, `../od-ui-model/src/chat.rs::a_turn_with_text_spans_shows_as_with_its_deltas`
17. A delete the user asks for goes to the system's trash (`od_fs::trash`); no trash is a 409 with nothing changed, and
    the app then asks before `?permanent=true`. What the app removes itself (unclaimed draft, half-made project) goes for good.
    - `tests/trash.rs`, `../od-fs/src/trash_tests.rs`, `src/race_tests.rs::a_folder_swapped_for_a_link_mid_trash_sends_nothing_outside_to_it`,
      `../od-server/tests/file_ops.rs::deletes_go_to_the_trash_or_ask_before_going_for_good`; e2e `../od-ui/e2e/files.e2e.mjs`
18. An agent's shell writes a page with no lock of the store. A write made from what was read renames over the page only
    while it still holds those bytes (`files::write_file_if`); else it keeps what is there and decides again, up to
    `store::MOVED_TRIES`, then `Conflict`.
    - `src/agent_write_tests.rs` (feature `test-hooks`), `../od-server/tests/file_ops.rs::a_save_raced_by_an_agents_write_keeps_its_text_beside_the_file`
19. The Projects poll scans no messages and reads no events: it reads indexes alone, and `messages.run_incomplete`.
    - `src/manage.rs::the_status_queries_read_an_index_alone`, `tests/run_status.rs`
20. Each agent turn that changes a project file keeps a checkpoint in `<data>/checkpoints/<project id>/`, never in the
    project folder, bounded (never a failed run); a file over 25 MB is stamped, not kept. A start's read and the
    sync of each blob it saves stop at `checkpoints::BUDGET`; never a sync of the whole disk. A start cut short keeps
    in the baseline every unchanged file earlier starts read, so a large project gets its checkpoint in a few turns.
    Each blob is synced before
    it takes its name, `objects` once after (with each folder a new folder was made in), before a record names them; a
    failed sync is logged and the checkpoint kept. That `objects` sync and the record writes come on top. Undo/redo
    put back only a file that holds what the other side left, are refused while a run goes, follow no link, and record
    a Restore version or trash (invariants 6, 17). One that puts nothing back keeps the turn's state (409): every file
    that may change changed since (`changed_since`), or only files never put back (over 25 MB, written by the app:
    `skipped`).
    A kept turn names the manifest of its start and of its end (`manifests/<sha256>.json`, #602). Its end writes both
    from what was taken, with no file read again. Each is synced before its name, and `manifests` once before the
    record. Sweep keeps them and every blob they name; their bytes and the blobs only they name count in the 512 MB.
    A turn whose manifests do not fit loses them and keeps its undo. A record from before #602 names none and acts
    as before. The points (`turn_points`, `points_diff`, `point_side_file`) only read. Each manifest and blob is
    hashed again: one that does not match is "not available", never other bytes. `turn_points` hashes each
    manifest once per call and does not parse it (#640). Sweep takes a manifest's blob digests from a cache
    (`BlobCache`, #641) while its file keeps its length and time: a changed one is read again, one removed,
    not there or of a deleted project is dropped; at most 80 manifests and 2^21 digests. A point with no manifest
    is listed with why (running, not saved, from before #602, gone), never an error. A `turns` that is a link is refused.
    A point's frame (`point_frame_file`) finds a name as the disk does (`name_key`); the compare list's read keeps
    the exact name.
    A keep (`keep_point`) puts the project at a point as a new turn, `keep-<uuid>`. Its record names the point
    (`keptFrom`) and its project: Undo and Redo need no message (`project_of_run` reads the record). It writes a
    file only where the project holds what the baseline holds; else the file changed by hand. It leaves and lists
    that file, a file over 25 MB, a point's blob gone or not what was saved, and a name two files share. It
    never writes, trashes or lists an image of a comment not sent yet (a draft upload). Before its first write it
    saves every file (`take`), its start manifest and its record (`redoing`). A project not read whole is refused.
    It writes as a redo does (no link, Restore version, trash). The next keep finishes one cut short, or ends it as
    it stands when no file it has left is as it found it; meanwhile sweep keeps it and its points are `Running`.
    Undo puts back the project byte for byte, Redo the point. An undo, redo or keep puts in the baseline only the
    files it wrote. A removal refused while the file's folder is away is not done.
    - `src/keep_point_tests.rs` (`::a_keep_leaves_files_changed_by_hand`, `::a_keep_cut_short_finishes_on_keep_again`,
      `::a_keep_cut_short_then_changed_by_hand_lets_the_next_keep_run`, `::the_plan_acts_by_each_cell_of_now_last_and_point`,
      `::keep_then_undo_puts_back_the_project_byte_for_byte` (property)),
      `src/race_tests.rs::a_folder_swapped_for_a_link_mid_keep_writes_nothing_in_it`,
      `src/checkpoint_tests.rs::a_removal_refused_while_its_folder_is_away_is_not_done`,
      `src/keep_point_tests.rs::a_turn_begun_while_a_keep_waits_for_the_lock_refuses_it`,
      `::a_keep_of_an_unknown_point_finishes_no_keep_cut_short`,
      `../od-server/tests/checkpoints.rs::keep_while_a_run_goes_is_refused`, `::a_keep_cut_short_finishes_on_keep_again`,
      `::a_point_is_kept_over_http_and_undone`, `::a_keep_never_touches_or_lists_an_image_of_a_comment_not_sent`
    - `src/checkpoint_tests.rs::a_sweep_keeps_every_blob_a_kept_manifest_names`, `::manifest_bytes_count_toward_the_limit`,
      `::a_record_from_before_602_has_no_points` (fixture `tests/fixtures/checkpoints-before-602`),
      `::each_point_is_the_project_as_it_was` (property), `::a_turn_whose_manifests_do_not_fit_still_undoes`,
      `::a_sweep_reads_a_manifest_again_once_it_changed`, `::the_cache_holds_no_manifest_gone`,
      `::the_cache_is_bounded_by_manifests_and_digests`,
      `::a_point_whose_blob_changed_shows_not_available`, `::a_turn_without_checkpoint_offers_the_next_turns_start`,
      `::an_old_store_not_moved_lists_its_turns_with_no_manifest`, `::a_points_frame_finds_a_name_as_the_disk_does`
    - `src/checkpoint_tests.rs` (syncs: `::a_start_syncs_each_new_blob_once_and_its_folders`,
      `::a_blobs_sync_is_spent_from_the_budget`, `::a_sync_that_fails_keeps_the_checkpoint`),
      (budget, on a held clock: `::a_project_too_large_for_one_start_gets_its_checkpoint_in_a_few_turns`,
      `::a_start_cut_short_keeps_what_earlier_starts_read`, `::a_start_out_of_time_at_once_loses_no_unchanged_file`),
      `src/race_tests.rs::a_folder_swapped_for_a_link_mid_undo_writes_nothing_in_it`,
      `../od-server/tests/checkpoints.rs`; e2e `../od-ui/e2e/undo-turn.e2e.mjs`
    - An old `<project>/.checkpoints/` is moved only through `checkpoints::Store::checkpoint_store` (start, undo, redo):
      each blob copied and checked, then the record, then the old entries Contour made. A move that stops (out of time,
      a copy that does not match) writes nothing for its turn and leaves the old store whole. A `GET` and start-up move
      nothing. An old blob is read under the old limit (512 MB, not 25 MB). One not there, a link, a folder or no file
      is left (no undo ever read it). One that cannot be read whole now (no permission, past the limit) makes its
      record wait: the old store stays, new turns keep their checkpoint, and that record is not hashed again. A record
      that cannot be read whole now waits the same way; one that is a link, a FIFO or no record is left. A `turns`
      that is a link is never read. The old store is in the project's folder, where an agent writes: a record of a run
      its project never asked, and a keep turn, are never listed, read as a point or moved; a manifest a record names
      there is never read (`NoManifest`) and is dropped from the record on the move. A record is read only from the
      file of the run it names (`read_record`, any store), so a move never writes over another run's record. A move
      that cannot ask the database (the run's project, or the project a record names) makes that record wait, never
      skips it. A move that ends with every record in marks `moved` (`checkpoints::MOVED`) the store of the project
      moving it, of each project a record went to, and of every other project opened from the same folder path
      (`Store::mark_folder_moved`; a store not there is made for its mark). So does a first look that finds no old
      store: none, a link, a file, or a `turns` that is a link. A start makes its own store before the move, so the
      mark of every project of the folder is there before its agent runs. Once marked, no path reads, lists or
      moves `<project>/.checkpoints` again (`Store::legacy_of`, the one way to it: `tests/legacy_store.rs` scans for
      another, #655). No move of another project of the same folder
      writes a record into a marked store. A mark that cannot be read counts as one. Not marked: any project of the
      folder while a record waits, a project folder not there, a `turns` that cannot be opened now, a project of the
      folder that took no record while the database cannot list the projects. Still open until the mark:
      Undo, Redo and side files trust the `changes` of an old record of a run the project asked. An agent that writes
      the old store before the first move, or while a record waits, picks the bytes Undo writes. Turns that an old
      app (a downgrade) keeps there after the mark never move.
      Undo, redo and keep check for a turn going again once they hold the project's lock.
      `tests/legacy_store.rs` (scan: `ALLOWED`), `src/checkpoint_tests.rs::a_project_with_no_plain_id_reads_no_old_store`,
      `::an_old_store_planted_after_the_move_is_never_read`,
      `::an_old_store_moves_once_then_is_never_read`, `::an_old_turns_that_cannot_be_opened_is_not_marked_moved`,
      `::a_record_planted_for_a_marked_project_is_never_moved_by_another`, `::a_mark_that_cannot_be_read_reads_no_old_store`,
      `::a_move_by_another_project_marks_the_store_that_took_a_record`, `::a_move_marks_every_project_of_the_folder`,
      `::a_first_look_with_no_old_store_marks_every_project_of_the_folder`, `::a_move_marks_no_project_of_another_folder`,
      `::a_record_that_waits_marks_no_project_of_the_folder`,
      `::an_old_folder_that_cannot_be_removed_is_still_marked_moved`, `::a_project_folder_away_is_not_marked_moved`,
      `::a_move_cut_short_loses_no_undo`, `::a_copy_that_does_not_match_stops_the_move`,
      `::an_old_blob_over_25_mb_moves_whole_and_still_undoes`, `::an_old_blob_that_cannot_be_read_waits_and_new_turns_go_on`,
      `::an_old_record_that_cannot_be_read_waits_and_the_old_store_stays`,
      `::an_old_blob_that_is_a_link_or_a_fifo_is_left_and_the_move_finishes`, `::an_old_objects_or_turns_that_is_a_link_stops_no_turn`,
      `::a_record_planted_in_an_old_store_is_no_point`, `::a_keep_planted_in_an_old_store_is_never_finished`,
      `::probe_old_record_body_names_unasked_run`, `::probe_old_record_named_for_one_run_holding_another`,
      `::an_old_record_whose_run_cannot_be_read_waits`, `::an_old_record_whose_project_cannot_be_read_waits`,
      `::an_old_record_naming_a_project_of_no_folder_here_moves`,
      `::a_turn_begun_while_an_undo_waits_for_the_lock_refuses_it`
21. A keep turn's row (#602) is a message of role `keep` (`keep_json`: the point, files written and left), made
    only by `Store::add_keep_message`, one per keep in a conversation. It has no run status and is not `assistant`:
    never the resume key (`latest_completed_assistant_id`) nor read by the Projects poll. A fork copies it.
    - `src/chat.rs::a_keep_row_is_one_per_keep_and_never_an_agents_turn`,
      `tests/store.rs::a_database_from_before_keep_rows_lists_its_turns_and_takes_one`

## Traps
- A `0444` manifest does not fail a temp + rename write; make the folder `0555` in tests.
- Assert an error unconditionally, not inside `if res.is_err()`.
- Still open: `Store::update_project` and `Store::delete_project_permanently` report an error after the DB changed;
  `Store::delete_project` (to the trash) moves the folder first, then the row.

## Check
- `cargo test -p od-store`; the matrix is Unix-only (`src/history_tests.rs`). QA: `../od-ui/e2e/qa/fileops.qa.mjs`.
