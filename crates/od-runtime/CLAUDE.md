# od-runtime

Runs an agent CLI (or a BYOK provider) for one turn and turns its output into `AgentEvent`s.
Map: `../../docs/architecture.md`. Paths below are relative to this folder.

## Owns
- Agent definitions as data (`src/def.rs:RuntimeDef`) and detection on `PATH` (`src/detect.rs:detect_all`;
  the daemon's in-memory results per agent, keyed by `PATH` and binary stamp: `src/agent_cache.rs:AgentCache`),
  plus the login-shell `PATH` (`src/login_path.rs:login_shell_path`).
- The run engine (`src/engine.rs:RunEngine`): spawn, parse, steer, cancel, idle timeout, retry, resume fallback.
- Process groups and tree kill (`src/process.rs`), the agent env (`src/env.rs`), skill staging (`src/stage.rs`),
  the tool-loop guard (`src/guard.rs:ToolLoopGuard`), BYOK (`src/byok.rs`).
- Stream parsers, one file per format under `src/parse/`.

## Entry points
- `src/engine.rs:RunEngine::launch` → `drive` → `attempt` (one process lifetime) → `src/process.rs:spawn`;
  `attempt_byok` for API-key runs. Cancel: `RunEngine::cancel`, `cancel_all`. Steer: `RunEngine::steer`.
- Config: `EngineConfig::from_env` + `with_login_path`. Caller: `../od-server/src/routes/runs.rs`.
- Parsers: `src/parse/mod.rs:parser_for` returns a `StreamParser`. A new format needs a parser file, a `parser_for` arm and a golden recording.

## Invariants
1. The agent runs in its own process group (Windows: new process group + a Job Object per child);
   cancel and shutdown end the whole group (`src/process.rs:terminate_group`, grace `KILL_GRACE`).
   - `tests/engine.rs::processes_left_in_the_group_die_with_the_run`
   A test harness that goes with runs going (a failed assertion skips its Stop) calls `RunEngine::kill_all_now` in its
   `Drop` (marks each run stopped, then SIGKILLs its group; nothing in the daemon calls it): `../od-server/tests/common`
   `Daemon`, `tests/common/engine.rs` `Harness`. A mock's loop that waits on a file checks its parent
   (`PARENT_ALIVE`), so a test killed outright leaves none polling (04/12: 41 for 9 hours).
   - `../od-server/tests/history_live.rs::a_daemon_dropped_mid_run_leaves_no_agent_running`,
     `../od-server/tests/mock_loops.rs` (source scan of every mock loop; one ends once its parent is killed)
2. A group left by a crashed daemon is killed only if its leader still runs the recorded binary
   (`src/process.rs:reap_orphan`).
   - `tests/engine.rs::daemon_restart_mid_run_ends_it_failed_and_reaps_the_orphan`
   - `tests/engine.rs::reap_orphan_spares_a_group_running_something_else`
3. The agent env is the daemon's env minus `PATH` and every `OD_*`; then `PATH` and the run's own
   values are set (`src/env.rs:agent_env`). `OD_API_TOKEN` never reaches the agent.
   `src/process.rs:spawn` sets `PWD` to the run's cwd: OpenCode 2 works in `$PWD`, not the process cwd (QA-116).
   - `src/env.rs::api_token_never_reaches_the_agent`
   - `tests/engine.rs::the_agent_sees_its_cwd_in_pwd`
4. Protocol agents get their cancel message before any signal.
   - `tests/engine_m6.rs::acp_cancel_sends_session_cancel_before_any_signal`
5. A staging folder (`.od-skills`) that is a link is replaced by a real folder, never written through
   (`src/stage.rs:stage_skill`).
   - `src/stage.rs::a_staging_folder_that_is_a_link_is_replaced_not_written_through`
6. Each parser matches its recorded golden event stream.
   - `tests/golden.rs::claude_recordings_match_golden_event_streams`, `tests/golden.rs::codex_exec_json_matches_golden_event_stream`
   - more in `tests/golden_m6.rs`, `tests/golden_c3.rs`; fixtures in `tests/fixtures/`
7. A run's task runs in a `run{run_id, agent, project}` span under the span of whoever launched it
   (`src/engine.rs:RunEngine::launch`), so its lines carry the request id too. Every run logs
   `run started` and either `run failed` or `run ended` there, whatever the agent (QA-117).
   - `../od-server/tests/request_id.rs::a_runs_lines_carry_its_run_id_and_the_request_that_started_it`
   - `../od-server/tests/request_id.rs::every_run_logs_its_start_and_end_in_its_span`
8. A file-writing tool call is named while its arguments stream: `src/parse/tool_path.rs:ToolPathScanner`
   reads the path from the first bytes (only a complete one, top-level key, write tools only), the Claude
   parser sends `tool_in_flight` then once per KiB, and the engine lets at most four a second through per
   call (`src/in_flight.rs:InFlightGate`). Live only: the server does not store it (`persisted`).
   - `tests/in_flight.rs::a_10_kb_write_names_its_file_within_the_first_kilobyte`, `src/parse/tool_path.rs::tests`
   - `tests/engine.rs::tool_in_flight_goes_out_at_most_four_times_a_second`
   - `../od-server/tests/runs.rs::recorded_claude_stream_reaches_sse_as_the_golden_events`

9. A run ends on its answer, not on silence after it (#391): a parser's `completed()` (ACP, Pi; Claude
   on a `result` that closes the turn) stops the agent after `exit_after_completion` (protocols) or
   `exit_after_result` (stream-json CLIs that exit by themselves), and the run keeps its verdict. A Claude
   run completes only once every steer it was sent has its own `result`. A tool call with no result yet
   adds `open_tool_grace` to the idle timeout (a foreground command); a `usage` closes the turn's calls.
   Claude runs get `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1`: no turn follows a Contour run to report one.
   - `tests/engine.rs::how_a_claude_run_ends_for_each_last_frame`, `::a_claude_that_stays_after_its_answer_ends_succeeded`
   - `tests/engine.rs::a_long_foreground_command_is_not_taken_for_a_hang`, `::a_steer_before_the_answer_gets_its_turn`
   - `src/parse/claude.rs::only_a_result_that_closes_the_turn_completes_it`, `src/env.rs::api_token_never_reaches_the_agent`

10. A run whose task panics still ends: `src/engine.rs:RunTask` (dropped with the task) stops the agent's live group,
   then emits `error` + `end{failed}` and drops the run from the engine, in that order. A task dropped without a
   panic (runtime shutdown) ends nothing; the next start-up ends the run as a daemon restart. Test-only panic
   points: `src/engine.rs:test_hooks` (`cfg(test)`, keyed by run id).
   - `src/engine.rs::a_run_whose_task_panics_still_ends_failed`, `::a_panic_after_the_end_adds_nothing`,
     `::a_panic_with_the_agent_running_stops_its_group`

11. An API-key run replaces only a page its request held, and only while the page holds those bytes (`src/pages.rs`, #659).
   `LaunchSpec::pages` says what was sent, or that the run must end before the provider is asked. Every block is checked
   before the first is written, and again right before its rename. One function, `Pages::target`, says what a block is.
   It replaces a page only when its identifier, as the answer wrote it, is the one the request gave or the page's path
   (`SentPage::is_answered_by`), and its type is that of the page's file. A block with no name is always a new file.
   One that may mean a file that is there in another way (`may_mean`: a title, another spelling, a page of the project not sent,
   a page answered twice) is refused and names the file. So is just the name
   of a page in a folder that the user gave (`SharedName`), unless that page has a block of its own. Any other is a new
   file under a free name. Never compare `Artifact::file_name`: `联系` and `关于` are both `artifact.html`. A block called as a file sent only to read (`Pages::to_read`, #690: `app.js`) is refused: it would make `app-js.html`.
   A page called as one with no extension (`README`) is a new page.
   What the request does not hold is said once per run, before the first attempt (`Pages::notice`). A `read_only` turn (Ask, Plan) writes none. Not through `od_store::files`: "Undo this turn" leaves what the app writes.
   - `src/pages.rs::a_page_is_replaced_only_while_it_holds_what_was_sent`, `::a_page_not_sent_is_kept_and_nothing_else_is_written`,
     `::a_page_saved_during_the_write_is_kept`, `::a_block_replaces_only_what_it_is_called_as`, `::an_answer_for_a_page_not_sent_makes_no_new_file`,
     `::a_read_only_turn_writes_no_file`, `::the_name_of_a_page_in_a_folder_is_a_new_page_only_beside_its_own_block`,
     `::neither_reads_nor_writes_through_a_link`, `../od-server/tests/byok_pages.rs`
12. An API-key answer that did not come whole fails the run and writes no file (`src/byok.rs:SseDecoder::verdict`, #660):
   the output limit, a body with no end, a block left open. So does a refusal, and an answer with nothing to read
   (`src/byok.rs:check_answer`, #689); neither is asked again on its own. The error has a `code` the UI words. A new stop
   reason goes in `verdict` only when a provider documents it as its own stop: an unknown one with text succeeds.
   - `tests/engine_m6.rs::a_byok_answer_cut_short_fails_and_writes_no_file`, `::a_byok_answer_that_never_started_is_asked_again`,
     `::a_byok_answer_with_nothing_to_read_fails`, `::a_byok_stop_that_is_not_the_models_own_fails_with_its_cause`,
     `::a_byok_refusal_is_known_however_it_comes`, `::a_byok_stop_by_a_provider_failure_is_asked_again`,
     `../od-server/tests/byok_pages.rs::an_empty_or_refused_answer_is_a_failed_turn_in_every_mode`
13. Every way an API-key provider fails has its own `code` (`od_contracts::PROVIDER_*_CODE`, #706) that the UI words,
   with at most one detail in `params`. The key is in no message and no detail: `src/byok.rs:stream` takes it out of
   every failure, before a text is cut short, and an address is told without its path and query. A failure with a code
   is sent once: `finish` adds an `error` event only for one with none. What a provider's error means is read in one
   place, for the chat and for Test in Settings (`src/byok_error.rs`): the names in the body, then its sentence, then
   the HTTP status, as Gemini answers 400 to a wrong key and Qianfan 401 to a wrong model. A new preset needs a row in
   its table, from the provider's documentation.
   - `src/byok_error_tests.rs::every_provider_error_is_read_as_its_cause`, `::every_preset_has_a_row`,
     `::errors_that_look_like_others_are_told_apart`
   - `tests/engine_m6.rs::a_byok_provider_failure_says_its_cause_and_never_the_key`,
     `::a_byok_provider_that_stays_silent_says_for_how_long`, `src/byok.rs::a_failure_never_holds_the_key`,
     `../od-ui-model/src/events.rs::a_provider_failure_is_told_in_the_language_of_the_ui`; e2e `../od-ui/e2e/byok.e2e.mjs`

## Traps
- An agent's shell can turn any project path into a link; writing through it changes files outside the project (#206).
- An ACP agent that says `loadSession: false` (Gemini CLI 0.24) answers `session/load` with "Method not found";
  `AcpSession` opens `session/new` with the full transcript instead (#280,
  `tests/engine_m6.rs::acp_agent_without_load_session_resumes_with_the_transcript`).

## Check
- `cargo test -p od-runtime`. After an intended parser change: `OD_UPDATE_GOLDEN=1 cargo test -p od-runtime --test it golden::` rewrites the `.events.jsonl` files.
