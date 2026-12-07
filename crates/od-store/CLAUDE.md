# od-store

SQLite (`app.sqlite`), project folders on disk, file version history, drafts ledger.
Map: `../../docs/architecture.md`. Paths below are relative to this folder.

## Owns
- `src/store.rs:Store`: the API od-server calls. File ops that can touch a history hold `Store::versions_guard`.
- `src/files.rs`: raw disk ops inside one project folder (`ProjectRoot`).
- `src/versions.rs`: per-page history, `.file-versions/<hash>/manifest.json` plus snapshots.
  `enum History` has the states `Linked`, `Absent`, `Open`, `Closed`.
- `src/paths.rs`: path validation and link checks. `src/drafts.rs`: draft image ledger. `src/comments.rs`: comments; `src/comment_pages.rs`: the page each comment on a slide stands on.
- Schema: `src/db.rs:migrate`; some modules create their own tables (`drafts.rs`, `comments.rs`).

## Entry points
- `Store::duplicate_project` (files and histories, not the chat).
- `Store::write_file`, `create_file_exact`, `upload_files`, `rename_file`, `delete_file`, `move_folder`, `delete_folder`.
- History: `Store::list_versions`, `read_version`, `restore_version_if`; `src/edit.rs:edit_html_tracked`.
- Drafts: `src/drafts.rs:record_draft_upload`, `release_draft_session`, `take_draft_uploads`, `sweep_draft_uploads`.

## Invariants
1. Never write, delete or move through a link (an agent's shell can make any path a link), in any order of events.
   Reads may follow. A source through a link is `FileNotFound`; a target is `BadRequest`
   (`src/paths.rs:through_link`, `src/files.rs:refuse_link`: checks by path, for the error).
   The act itself goes through descriptors opened from the project folder, no link on the way followed
   (`od_fs::at`: `openat`/`unlinkat`/`renameat`/`linkat`/`mkdirat`), so a folder swapped for a link after
   the check is refused, never acted in. A new file (`files::place_new`) is renamed in, never over anything
   (macOS `renameatx_np(RENAME_EXCL)`, Linux `renameat2(RENAME_NOREPLACE)`: `Dir::rename_no_replace`), `linkat`
   where the disk or Windows has none; into a staged project (invariant 13) it is made `O_EXCL` at its name (#523).
   - `src/files.rs::a_link_planted_at_a_new_files_name_is_refused_not_replaced`, `::place_new_over_every_outcome_of_its_steps`,
     `../od-fs/src/at.rs::a_rename_no_replace_never_takes_what_is_at_the_name`
   `src/files.rs` and `src/versions.rs` hold no `std::fs` write,
   delete or rename by path. Windows has no `openat`: each folder is checked for a symlink/junction, then
   the act goes by path (a swap between the two is still possible there). A move to the trash (invariant 17) on
   Linux goes by descriptor too; macOS and Windows only take a path: the folder's real path is read from its
   descriptor and the entry checked (device, inode) right before the call, so a swap in that window moves the
   swapped-in entry to the Trash (Put Back takes it back), never deletes it.
   - `src/files.rs::deleting_through_a_link_spares_what_it_points_to`, `src/files.rs::writing_through_a_link_is_refused`
   - `src/files.rs::moving_a_folder_through_a_link_is_refused`
   - `src/race_tests.rs` (a thread swaps a folder for a link and back during delete, file delete, rename, move,
     write, upload, history close and save); `tests/name_key.rs` (`Rule::PathWrite`, exceptions in `KEPT`)
   - `tests/boundary_prop.rs` (property over a project holding a tree drawn by `od_testkit::tree`: links out, loops,
     FIFOs at any depth; random file calls never change `outside`, never wait on a FIFO, never answer a byte from
     outside; one that fails leaves the project as it was; a page is refused while `.file-versions` is a link)
2. App files are written as temp file + rename (`src/files.rs:replace_atomic`), which replaces a link.
   - `src/versions.rs::a_manifest_that_is_a_link_is_replaced_not_written_through`
   - `src/files.rs::write_atomic_is_found_old_or_new_whole` (`od_testkit::atomic`: read while written over, writer killed; the same check holds `od_fs::nofollow::replace_file` and `replace_private_file`, which every other app file outside a project goes through)
   The memory files (`src/memory_index.rs`: `<data>/memory/MEMORY.md`, `config.json`) go through `od_fs::user_store`
   under the folder's lock: written with `Guard::write` (random temp name, `O_EXCL|O_NOFOLLOW`, fsync, rename, over
   what was read), read with `Guard::read` (no link followed, no FIFO waited on, bounded). An index that is there but
   cannot be read is `Stored::Unreadable`, never `Missing`: it links no entry (fail closed). So for `config.json`
   (`StoredConfig::Unreadable`: a link, a FIFO, too large, not a config): memory is off for the turn, and
   `GET /api/memory/config` says `unreadable` (Settings ▸ Memory shows it) until a switch writes the file again.
   - `tests/memory_files.rs` (one test per question of the six; `a_config_that_cannot_be_read_turns_memory_off`);
     `../od-server/tests/c2.rs::an_unreadable_memory_config_turns_memory_off`; `../od-server/tests/user_file_writes.rs`, `no_path_reads.rs` scan it
3. A linked history is refused before the page is written (`src/versions.rs:refuse_linked_history`).
   An upload learns its name only after writing, so it is deleted again.
   - `src/comments.rs::a_history_folder_that_is_a_link_is_not_written_through`, `tests/boundary_prop.rs`
4. Every history function goes through one `resolve()` and handles every `History` state;
   only `save()` writes closing marks. A closed history is hidden, never deleted (decisions #8, #13):
   the page's first version moves its entries to the manifest's `hidden` (snapshots kept; listed, read
   and restored by id never, `read_by_digest` only). Still deleted: a history at the target of a rename
   (`src/versions.rs:rename_store`) and the history a page renamed away took along when that file is deleted.
   - `src/history_tests.rs::every_operation_in_every_history_state` (ops × states matrix; no op removes a snapshot)
   - `src/history_tests.rs::a_closed_history_lists_only_the_page_now`, `::listing_a_closed_history_keeps_its_snapshots`,
     `::a_hidden_entry_is_read_only_by_its_digest`, `::a_history_closed_twice_keeps_both_hidden`
5. Order: refuse first, change disk, then update history and DB. A failure after the disk changed
   is logged, not returned (`src/store.rs:log_unforgotten`). A write over a page keeps what it holds
   first (`src/store.rs:keep_page_before_write`, decision #12): a page that is not UTF-8, or that its
   history cannot record, is refused before the disk changes.
   - `src/history_tests.rs::a_write_keeps_what_the_page_held`, `::a_write_over_a_page_that_is_not_utf8_leaves_it`,
     `::a_write_whose_page_cannot_be_kept_leaves_it`
   A page kept that the store did not write (before a write, a restore, an edit, a comment, the retry of invariant 18,
   or as History opens) is kept as its writer was (`Store::kept`, QA-127): changed (its `mtime`; during the store's
   operation: now) since a run of the project still going started, an AI version; else manual. The store learns the
   runs from `Store::set_live_runs`, which `od_server::router` sets from its registry. Its own writes stay manual.
   History marks current the version holding the page on disk (`versions::mark_page_current`, QA-128): the history's
   current when it holds it, else the newest that does, else none (an agent writing during its turn); a current from
   before digests is compared by its snapshot.
   - `src/kept_tests.rs` (every keeping site × {no runs told, none, elsewhere, started before, after}; current × runs);
     `../od-server/tests/history_live.rs` (a mock agent writing during its turn)
   - `src/history_tests.rs::a_record_that_cannot_update_does_not_fail_what_is_done`
   - `src/history_tests.rs::a_history_that_cannot_update_does_not_fail_what_is_done`
6. Exception: restore and edit need the new version. If it cannot be recorded, put the file back,
   then return the error (`src/store.rs:record_or_put_back`).
   - `src/history_tests.rs::a_restore_or_edit_whose_version_cannot_be_recorded_leaves_the_page`
7. Rename and move are all or nothing: DB in a transaction, then histories, then commit;
   any error undoes the histories and puts the files back (`src/files.rs:put_back`).
   - `src/comments.rs::a_rename_or_move_whose_records_cannot_follow_puts_the_files_back`
   - `src/store.rs::histories_moved_before_one_that_cannot_follow_go_back`
8. Comments, comment images, the entry file and draft rows follow a rename and go with a delete
   (`src/store.rs:follow_renames`, `src/store.rs:forget_entry`).
   - `src/comments.rs::a_rename_takes_the_comments_pins_and_images_along`
   - `src/comments.rs::a_deleted_files_comments_do_not_come_back_on_the_next_file_at_its_name`
   - `src/drafts.rs::the_record_follows_a_rename_and_a_delete`
   - `tests/rename_follow_prop.rs` (model-based: random renames and folder moves, some refused by a name taken or a
     table; done, every record names the file where it is; refused, all stays under the old name)
9. Draft claim and release run under one DB lock. An upload landing after its release is deleted at once;
   a comment on a released image is refused.
   - `src/drafts.rs::an_upload_landing_after_its_session_was_released_goes_at_once`
   - `src/drafts.rs::a_comment_on_an_image_released_meanwhile_is_refused`
10. A draft row stays while the disk refuses the delete (else the file ships in a ZIP).
    - `src/drafts.rs::a_draft_image_that_cannot_be_deleted_stays_a_drafts`
11. Opening the store sweeps day-old draft images. Before it, the images a page write took and never
    marked `written` (`Store::draft_uploads_written`, all or none, called before the page is written; the page
    is written only once it succeeded) are drafts again: `draft_held` is a table on disk, not TEMP
    (`src/drafts.rs:give_back_unwritten`), and an unmarked hold is given back at any start, not only after a crash.
    - `src/drafts.rs::opening_the_store_sweeps_day_old_draft_images`, `::a_hold_left_by_a_crash_goes_back_to_the_record`,
      `::a_hold_marked_written_stays_the_pages_after_a_crash`, `::two_holds_of_one_image_after_a_crash`,
      `::a_database_from_before_opens_and_keeps_its_drafts`, `::a_mark_that_fails_marks_none`
12. A user's file names compare by `paths::name_key` (NFC, full case folding: `ß`/`SS`, `ſ`/`s` are one) on every
    disk, as on macOS: every target of a write, upload, rename, move or new folder, and every source of a rename, move
    or delete, is spelled as on disk first (`paths::as_on_disk`): `B.html` sent for `b.html` takes the history of `b.html` along.
    So is every name the store is sent for a page's history (list, read, restore, version), an edit or replace,
    a comment and its images, and a draft image claimed, once at the door: no second history under the name sent.
    A step that decides on a file (what it holds, its history) and the write or delete after it use that one name.
    An upload takes `-1`, a new file or rename onto a name alike is `FileExists`, an overwrite writes the file there,
    a rename to its own name in another case is allowed.
    - `src/name_key_tests.rs` (all ops; run with `TMPDIR` on a case-sensitive volume to see Linux)
    - `tests/name_key_prop.rs` (properties over `od_testkit::alike_pair`: write, history read, rename, move, own name
      alike, two names alike on a disk that tells case apart, app folders spelled by folding);
      `../od-contracts/tests/name_key_prop.rs` (every pair of U+0000–U+FFFF against APFS on macOS)
    - `tests/name_key.rs` (source scan by statement: no name check by hand in `crates/*/src`; in `src/files.rs` no write
      before `as_on_disk`/`renamed_as`; in `files.rs`, `store.rs`, `edit.rs`, `comments.rs`, `drafts.rs` no name from
      `validate_project_path`/`sanitize_path` used before it is spelled (`UnspelledName`), and decide and act on one
      spelled name, `fate` only through `fate_spelled` (`DecidedApart`); exceptions in `KEPT`)

13. A duplicate copies every page history as it is (open, closed, renamed away), never the chat
    (`src/versions.rs:copy_histories`): each history folder read with `od_fs::nofollow::read_tree` (no link at any depth,
    no FIFO, bounded by `MAX_HISTORY_COPY_BYTES`; a history folder or `.file-versions` that is a link is left out) and
    written with `Guard::make_tree` into a `.file-versions` made by `create_dir`, `manifest.json` last. The `.copying`
    mark of a copy cut short is never copied, and the next save of that page removes it. Its name is
    `Copy of <name>` (the app sends it translated), ` (2)`, ` (3)`… when a project has it (case ignored).
    - `tests/duplicate.rs` (six versions kept and restored, original unchanged; names; chat; closed history; links;
      too large; a copy cut short reads as no history,
      then saved or left marked, duplicates again)
    A duplicate (and a ZIP import, `Store::create_project_staged`) is made off the list (#439): files go into
    `projects/.copying-<id>` (`mkdir`, marked `.contour-copying`) with no sync per file (`files::Durability::Later`;
    an import's new files are made `O_EXCL` at their names with no temp file, `files::Place::CreateStaged`, and one whose
    write fails is removed: `src/files.rs::a_staged_write_that_fails_leaves_nothing_at_its_name`,
    names spelled by `files::StagedNames`, as `as_on_disk` would), the folder is flushed once (`files::flush_staged`),
    then renamed to `<id>` in the transaction that adds the row (the copy's name, ` (2)`…, chosen there too); the mark
    goes after the commit. A failure or `Store::stop_long_work` (the daemon closing) removes the folder; at start-up
    `Store::sweep_unfinished_copies` removes `.copying-*` and a marked `<id>` with no row.
    - `tests/duplicate.rs::a_project_made_staged_is_listed_only_once_complete`, `::a_copy_stopped_or_failed_leaves_nothing`,
      `::a_copy_stopped_meanwhile_ends_at_its_next_file`, `::two_copies_at_once_get_two_names`, `::copies_cut_short_by_a_crash_are_swept`
    - `src/staged_tests.rs` (one flush, not a sync a file; a failure between rename and commit; a file or history unreadable),
      `src/files.rs::staged_names_spell_as_the_disk_would`; `../od-server/tests/shutdown_copy.rs` (SIGTERM mid-copy)
14. A comment on a slide stands on the page it was made on: `page_digest` (sha256 hex of its text,
    `versions::content_digest`; NULL for one made before the column: the history's current page). That page
    is always in the file's history: a new comment keeps the page on disk there first, and a history keeps
    every version (`versions::read_by_digest`). Before the history takes a
    current page for a new comment, NULL comments of the file get the current page's digest
    (`src/comment_pages.rs:pin_to_current`). A write given a `SlideFollow` (`write_file_seen`,
    `create_version_seen`, `restore_version_seen`, `edit_html_tracked`) reads the page before and the
    history's current page before it writes, and after it rebases each open or attached comment of the file
    from its own page, in one transaction under `versions_guard` (`Store::follow_comments`): found or kept,
    the page written is its page; lost, it is rebased again from the page its pin showed on (the page before
    the write, else the history's current page): kept there (its slide changed, as many slides), it stays where it
    showed; lost there too it stays on its own page. A comment from
    before `page_digest` takes the history's current page read before the write, on every such write. Reads rebase without writing
    (`Store::comments_on_disk`). The rule comes from od-server (`slide_follow::rebase`); od-store parses no HTML.
    Those reads never wait on the history folder an agent's shell can change: a snapshot is read with
    `od_fs::nofollow` (`versions::read_snapshot`: no link, no FIFO, at most `MAX_SNAPSHOT_BYTES`), the manifest
    opened `O_NONBLOCK` and read only when it is a regular file; what cannot be read is no page, and the comment
    stays as stored.
    - `src/comment_pages.rs::tests` (one per case; `a_comment_on_a_page_changed_twice_outside_is_listed_on_its_slide`
      holds the snapshot of the page commented; `a_fifo_snapshot_never_holds_a_read`, `a_fifo_manifest_never_holds_a_read`;
      `a_comment_from_before_page_digest_follows_od_files_write`, `…_follows_an_edit`, `…_follows_a_restore`,
      `a_comment_kept_on_the_page_it_shows_on_stays_where_it_showed`),
      `tests/comment_pages_prop.rs` (model-based: random seen writes, moves, restores, versions, outside writes and
      comments, held against `od_testkit::slides`),
      `src/versions.rs::a_manifest_that_is_no_file_is_not_read`, `tests/store.rs::a_database_from_before_page_digest_keeps_its_comments`
15. A project name has no control character (a line break or tab becomes a space) and at most 160 characters,
    made, renamed or copied; nothing left is `name required` (`src/store.rs:clean_name`, #443).
    - `tests/duplicate.rs::a_project_name_has_no_control_characters_and_160_at_most`
16. A finished message stores its text once (#444): `chat::compact_events` folds `text_delta` runs and makes each run
    that `content` holds next a `text_span` (bytes of `content`); text it does not hold stays a `text_delta`. Applied when
    the turn ends and when a message is read (data from before is sent compact too); `chat::expand_text_spans` undoes it
    for the transcript export. The run's own events (`/api/runs/<id>/events`) keep every delta.
    - `src/chat.rs::compacted_events_show_the_same_turn`, `::a_long_turn_is_stored_and_listed_once`,
      `::only_plain_deltas_are_folded`; `../od-ui/src/chat.rs::a_turn_with_text_spans_shows_as_with_its_deltas`

17. A delete the user asks for (file, folder, managed project) goes to the system's trash (#449):
    `od_fs::trash` (Linux freedesktop by `renameat2(RENAME_NOREPLACE)` with its `.trashinfo` made `O_EXCL` first,
    never copied across disks; macOS `NSFileManager`, which keeps Finder's Put Back; Windows Recycle Bin), through
    `files::Removal::Trash`. A trash that cannot take it is `StoreError::TrashUnavailable` (409 `TRASH_UNAVAILABLE`)
    with nothing changed: no history closed, no record forgotten, a project still listed (its folder goes first,
    then its row; a folder gone already lets the row go). The app asks, then sends `?permanent=true`
    (`Store::delete_*_permanently`). What the app removes itself goes for good, never to the trash: a draft's image
    no comment took, an upload undone, a project half made (`create_project_with`, a duplicate, a ZIP import).
    An imported project's folder stays; only its row goes. A test build (`test-trash`, a dev-dependency feature of
    every crate that builds od-store) sends deletes to `<data>/test-trash`; `OD_TRASH_DIR` (a folder, or `none`)
    overrides it for a daemon (e2e).
    - `tests/trash.rs` (file, user folder, folder, managed and imported project, no trash changes nothing, for good,
      a folder gone, a folder made a link, a project half made with no trash),
      `src/drafts.rs::an_unclaimed_draft_image_is_deleted_for_good`,
      `src/race_tests.rs::a_folder_swapped_for_a_link_mid_trash_sends_nothing_outside_to_it`, `::a_folder_swapped_for_a_link_mid_file_trash_sends_nothing_outside_to_it`,
      `src/files.rs::deleting_through_a_link_spares_what_it_points_to` (both ways)
    - `../od-fs/src/trash_tests.rs` (links on the way and at the name, freedesktop records and names, an entry left in
      `files/` never replaced, a trash that is a link, `os_trash_keeps_put_back` ignored: the real Trash);
      `../od-server/tests/file_ops.rs::deletes_go_to_the_trash_or_ask_before_going_for_good`;
      e2e `../od-ui/e2e/files.e2e.mjs` (`noTrash`), `../od-ui/e2e/manage.e2e.mjs` (`noTrash`)

18. An agent's shell writes a page with no lock of the store: `versions_guard` holds only the store's own writes.
    A write over a page made from what was read (edit, restore, a page write, an editor's checked save) goes through
    `files::write_file_if` / `write_file_exact_if`: once the temp file is ready, the target is read again
    (`files::holds_now`: no link, no FIFO, bounded) and renamed over only while it holds the bytes read. Else nothing
    is written: what it holds now is kept in the history (as before the first try), and the decision is made again
    from it (an edit runs again, a restore's `expect` or a save's tag compares again), up to `store::MOVED_TRIES`
    times, then `Conflict`. A link or a FIFO there is `BadRequest`. Left open: the agent's write between that read
    and the `rename` (no I/O between them).
    - `src/agent_write_tests.rs` (`files::agent_hook`, feature `test-hooks` for the daemon's tests: an agent's write
      at the moment before the rename); `../od-server/tests/file_ops.rs::a_save_raced_by_an_agents_write_keeps_its_text_beside_the_file`,
      `../od-server/tests/drafts.rs::a_manual_write_raced_by_an_agent_gives_its_image_back`

19. The Projects poll (`GET /api/project-status` every 5 s, `Store::stored_run_statuses`) scans no messages and reads no
    events (#522): each conversation's latest run and newest message come from `idx_messages_runs` and
    `idx_messages_newest` alone (a row is read only for the `content` of a project's newest message after a succeeded run; `LATEST_RUN`, `NEWEST_MESSAGE` in `src/manage.rs`), and whether a succeeded run left work
    is `messages.run_incomplete`, set by `finish_assistant_message` (every way a turn ends) and copied by a fork. A turn
    ended before the column (NULL) is read from its events once (`src/leftover.rs`: only `type`, `name`, `stopReason`,
    `input.todos|plan[].status`, as a `Value` would read them), kept in memory, never written back (a `GET`).
    - `src/manage.rs::the_status_queries_read_an_index_alone`, `::a_turn_from_before_the_column_is_read_once_and_nothing_written`
    - `tests/run_status.rs` (every state and a property against the query before; a database from before the column;
      `#[ignore]` `status_poll_over_a_heavy_data_folder`: ≤ 30 ms a poll, a save ≤ 20 ms p90 while polls run)
    - `src/leftover.rs::tests` (property: the fields read say what the `Value` says, any shape)

20. Each agent turn that changes a project file keeps a checkpoint (#525): `Store::begin_checkpoint` (before the launch)
    and `end_checkpoint` (when the run ends, before its message settles) take a snapshot of the project's files into
    `.checkpoints/` (blobs by sha256, a stat taken as unchanged only if older than the baseline by 2 s; 5 s, 20,000
    files and 512 MiB at most, else the turn has none: never a failed run; a start out of time keeps what it read as the
    baseline, so a large project gets one in a few turns; blobs are not synced one by one, flushed once per take, and a
    cached blob is trusted only at the file's size). Its reads open each folder from the project (`Dir::parent_of`,
    `Dir::open_read`: no link on the way or at the name, no FIFO waited on). A project delete (`delete_project_as`, any
    kind) holds `checkpoints::project_lock`, so it waits for a start or end taken now. A write the agent of a run asks
    through the daemon with its own tool token (`checkpoints::as_agent`, set by od-server's `guard::agent_writes`) is
    that turn's, not the app's. `.checkpoints/.gitignore` holds `*`; a record left `running` by a daemon that died is
    `none` (`interrupted`) at the next start-up (`settle_interrupted_checkpoint`). `undo_turn`/`redo_turn` put back only a file
    that holds what the other side left (byte compare); a file changed since, written by the app during the turn
    (`note_app_write` in every `files.rs` write), or named alike in another case is skipped and listed. They are
    refused while a run of the project goes (`running`) and for turns that overlapped. A page put back records a
    Restore version (invariant 6); a file removed goes to the trash (invariant 17); every write follows no link
    (`write_file_exact_if`, `create_file_exact`, `delete_file_held`), and a `.checkpoints` that is a link refuses all.
    A blob is hashed again when read. The folder is never listed, copied, exported or written through the file API.
    - `src/checkpoint_tests.rs` (one test per rule), `src/race_tests.rs::a_folder_swapped_for_a_link_mid_undo_writes_nothing_in_it`,
      `::the_checkpoint_folder_swapped_for_a_link_mid_undo_writes_nothing_in_it`,
      `tests/boundary_prop.rs::a_turns_checkpoint_never_reaches_out_of_the_project_or_waits_on_a_fifo`,
      `tests/duplicate.rs::a_duplicate_copies_no_checkpoint`; `../od-server/tests/checkpoints.rs` (with the token cells of
      `the_file_routes_take_a_write_as_the_turns_only_with_its_token`), `../od-server/tests/runs.rs::a_checkpoint_left_running_by_a_crash_is_settled_at_start_up`,
      `../od-cli/tests/w3_cli.rs::od_in_an_agents_shell_writes_for_its_turn`; e2e `../od-ui/e2e/undo-turn.e2e.mjs`

## Traps
- Each per-op fix patched one op × state cell and broke a neighbour; add a matrix cell
  for every new op or state (#211).
- A history renamed away and back took another page's versions; compare the content digest (#205).
- `delete_folder` on a link ran `remove_dir_all` on the target (#206).
- A `0444` manifest does not fail a temp + rename write; make the folder `0555` in tests (#206).
- Writing first and refusing after left the page changed while the agent saw an error (#208).
- Uploads learn their final name (`a-1.html`) after writing; delete it when its history is refused (#209).
- Restoring a closed history's entry overwrote a new page with no snapshot (#211, #212).
- Returning an error after the disk changed made a retry upload twice, conflict or 404 (#215).
- Assert an error unconditionally, not inside `if res.is_err()` (#208).
- Linux kept `Logo.png` and `logo.png` as two files; a Mac then shows one (#225, #242). Fold to the disk name, never compare by `==`.
- Still open: `Store::update_project` and `Store::delete_project_permanently` report an error after the DB changed
  (#215); `Store::delete_project` (to the trash) moves the folder first, then the row.

## Check
- `cargo test -p od-store`; the matrix is Unix-only (`src/history_tests.rs`). QA: `../od-ui/e2e/qa/fileops.qa.mjs`.
