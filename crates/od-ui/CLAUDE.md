# od-ui

Leptos 0.8 CSR app compiled to WASM, served by the daemon. Map: `../../docs/architecture.md`.
Paths below are relative to this folder. Each invariant names its guard tests; the details live in
those tests' doc comments.

## Owns
- Every screen: Home, Studio (chat, preview, files, comments, edit mode), Settings, Library.
- Client state: the shared config copy (`Shell.config`), unsent drafts, window turns.
- Talks to the daemon over `/api/*` and SSE only (`../od-ui-core/src/api.rs`), and to Tauri via `../od-ui-core/src/desktop.rs`.
- The state with no browser (chat turns, settings, i18n, mention, …) lives in `../od-ui-model/src`, a crate with no
  Leptos. `src/lib.rs` re-exports its modules, so `crate::chat` in `src/app` still works. Its tests run natively:
  `cargo test -p od-ui-model`. The UI strings (`locales/`) and the guide (`docs/`) stay here.
- The app is four crates, so cargo builds them side by side (#581). `../od-ui-core/src`: what every screen uses
  (`Shell`, `api`, `sse`, `tasks`, `visible`, `icons`, `lib_ui`, `focus`, `menu_scrim`, `leave_guard`, `drafts`,
  `downloads`, `native_shell`). `../od-ui-studio/src`: the Studio (chat, composer, preview and its tools, files,
  comments, edit mode). `../od-ui-library/src`: the Library screens (`plugins_page`, `ds_page`, `ds_create`,
  `media_page`, `manage`). Studio and Library use only od-ui-core, never each other. Here: router, mount, Home,
  Settings, onboarding, palette. `src/app/mod.rs` imports their modules, so `super::api` in `src/app` still works.
  The Studio's app-wide state (`studio`, `exports`) is `od_ui_studio::AppSlots`, beside `Shell`.
- The scans in `tests/` read all four crates (`tests/ui_src.rs`); a file of the three others keeps its `app/` name
  in their lists. The bans of `clippy.toml` are copied in the three others: change all four together.

## Entry points
- Shell and config: `../od-ui-core/src/shell.rs:Shell::save_config`, `Shell::reload_config`, `Shell::add_recent_dir`.
- Studio: `../od-ui-studio/src/studio.rs:StudioCtx::send`, `StudioCtx::attach`, `StudioCtx::follow_moves`.
- Tasks: `../od-ui-core/src/tasks.rs:Tasks::spawn_then`, `detached`.
- Edit mode: `../od-ui-studio/src/edit_strip.rs:EditStrip` (the strip under the page, #696), its state and its one Save in
  `../od-ui-studio/src/manual_edit.rs:StudioCtx::manual_save`; the kinds and their controls in `../od-ui-model/src/strip.rs`;
  the colour controls in `../od-ui-studio/src/edit_colors.rs`, which colours they show in `../od-ui-model/src/page_colors.rs`.
  Preview: `../od-ui-studio/src/edit_preview.rs:look`; the ruler: `edit_ruler.rs`, its marks and stops in
  `../od-ui-model/src/ruler.rs`; the font menu: `edit_font.rs`. The name and the boxes around
  the element: `edit_names.rs`, the rules in `../od-ui-model/src/names.rs`; the pictures of the project: `edit_picture.rs`;
  the page that goes up beside an open menu: `../od-ui-studio/src/edit_menu.rs:keep_clear`.
  "This card / All 3": `edit_cards.rs`; the handles of the space above and below: `edit_handles.rs`.
- Leave guard: `../od-ui-core/src/leave_guard.rs:use_leave`, `use_open_after_click`, `leave_then`, `guard_leaving`.
- Comment drafts: `../od-ui-studio/src/preview_comments.rs:CommentDraft`; draft sessions: `../od-ui-core/src/drafts.rs`.

## Invariants
1. Work the user asked for (send, save, upload, delete) runs to its end after the screen goes; only the UI part is
   guarded. Raw spawners are banned in `clippy.toml`.
   - `../od-ui-core/src/tasks.rs::work_runs_to_its_end_after_the_screen_went_and_ui_does_not`, `tests/task_kinds.rs` (scan)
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
   - `../od-ui-studio/src/preview_comments.rs::an_image_on_its_way_is_work_not_sent`, `src/app/commands.rs::one_press_seen_by_key_and_menu_runs_once`,
     `tests/click_navigate.rs` (scan), `tests/nested_listeners.rs` (scan); e2e `e2e/routes.e2e.mjs`, `e2e/qa/drafts.qa.mjs:"DL-14"`
6. A comment draft is found by `id`, never by path.
   - `../od-ui-studio/src/preview_comments.rs::a_draft_renamed_while_it_is_sent_goes_when_it_is_saved`,
     `::an_image_lands_in_its_draft_whatever_its_file_is_called_now`
7. A rename or move updates all path-keyed state in one handler (`StudioCtx::follow_moves`); a path being moved is not gone.
   - `../od-ui-studio/src/preview_comments.rs::a_draft_follows_its_file_renamed_or_moved`, `../od-ui-core/src/drafts.rs::a_path_being_moved_is_not_gone`,
     e2e `e2e/qa/filemoves.qa.mjs`
8. A draft session is released on every page exit, and the release waits for sends in flight.
   - `../od-ui-core/src/drafts.rs::a_release_waits_for_the_comments_being_sent`
9. A deck draft keeps the slide and the page tag it was picked on, sent as `pageTag`; a slide move sends only the
   anchors picked on the page it reads, and takes the daemon's answer for them.
   - `../od-ui-studio/src/preview_comments.rs::a_draft_keeps_the_page_it_was_picked_on_and_sends_it`, `::a_draft_follows_its_slide_moved_to_another_place`,
     `::a_draft_of_another_page_is_not_moved_with_the_slides`; e2e `e2e/preview.e2e.mjs` ("deckDraftPage")
   `StudioCtx::deck` is `None` from the start of each load until the frame reports. So what is on a slide (a pin, a
   draft) asks `deck_shown` or `shown_slide`, and waits while `slide_unknown`.
   A still page (`still=1`) has no scripts and never reports: its silence does not make the file a page.
   Post `od:locate` only for a change of the pins, a new document or a deck report: any other message ends a preview (21).
   - `../od-ui-studio/src/studio.rs::a_deck_that_loads_again_is_on_the_slide_it_comes_back_on`; e2e `e2e/preview.e2e.mjs` ("deckPins"),
     `e2e/edit.e2e.mjs` ("slow")
10. A change in the edit panel belongs to its element of its file (#666): another pick, Esc, a file switch or the mode
    off keeps it (`Manual::put_aside`), a late write, read or upload lands on that element, and it is not applied to an
    element that took the path: `DraftBook::is_for` reads its name, or its text, attributes and place
    (`ElementPlace`). While the panel asks (`Manual::doubt`), only `settle` answers.
    Every write of the source sends `expect_place`, the place its element had when the user started the change
    (`source_patch::check_place`). An element that another one reads like is still it only when its own source is the
    same, and so is all of the file before it or all after it. Else the daemon refuses (409), and a style tried is
    dropped with a notice. Nothing less proves it, so add no case to that rule: it is for a file that another one writes.
    The app's own new HTML and removals give elements other names. The daemon has both pages and the edits, so it alone
    pairs their elements (`../od-preview/src/source_follow.rs`), and answers the name, the tag and the text of each one
    held (`FollowedPlace::named`): for a write, its undo and its redo. A style takes all three (`follow_styles`). A
    draft takes the name and the place only, so it is refused where its element reads otherwise. What was written is
    dropped by the old names first, then `follow_places` gives the new ones.
    A style is lost, with the notice, only when its element went, or when nothing tells where it is in the new HTML:
    several elements of one tag in one parent that all got another text; one in it with both its text and its start tag
    changed; one of several alike when their number changed; an element changed and put in a new box at once.
    An element that takes the place of another one of the same start tag (`<li>A</li>` typed over as `<li>C</li>`)
    is that one with another text: the two cannot be told apart.
    An element with a `data-od-id` starts a key of its own, so `ElementName::holds` does not say what is around it: Save
    also looks for that id in the old HTML (`has_in`) before it writes a change under new HTML.
    A text written while a Save waited for its turn is what its styles and attributes expect from then on
    (`StudioCtx::catch_up`). HTML holds all that was in its element, so it expects the source it was made from
    (`DraftBook::html_over`): the daemon refuses it (409) over any other (`source_patch::check_place`). That is also so
    for an element with a `data-od-id`, for a change by the app itself, and however often the element is read again or
    Save is pressed. Never take that hash from the place that goes along with the element, and never go by the text
    alone: it does not tell an image or a class, and only the start of a long text is compared. The hash is known at any
    time: the HTML field stays open during a Save, and HTML typed on then is made from what that Save left. Only the
    `DraftBook::follow` of that same write says so, no later one and no read.
    A place is read only for the source the frame shows (`Tools::page_tag`). After the app's own write, a place comes
    from its answer (`followed`), never from a read by the old path. A new write path sends `expect_place` and `held`
    too. An undo or a redo sends `held` and the edits of its step, for the changes begun after that step
    (`source_patch::follow_restore`). A page that loads meanwhile waits for that answer (`Tools::restored`) before it
    drops a style. Styles tried stay with their file and go with the text the source has.
    One Save writes the changes of all elements of the file, or none. The one refused is named and can go alone. These are
    left out and stay counted: a change that the panel asks about, and a change on or in an element whose HTML is typed.
    A style that the page does not follow (`Override::unfollowed`: the page has `!important`) is not counted and not
    written. Save waits until the page has said so (`StudioCtx::styles_answered`).
    What a Save, an Undo or a Redo works on (file, elements, values) is taken at the press (`Batch`,
    `StudioCtx::history_of`). After a wait, never ask again which file shows or which element is picked: another one may
    by then. A press that comes to nothing says so. While the strip writes a file (`Manual::writes`), a load of its
    page waits for that answer (`Tools::restored`). So does the read of an element with a change not answered yet
    (`manual_inspected`): the app's own change looks like that of another, and the answer after such a read would count the
    change again. Nothing else waits.
    - `../od-ui-studio/src/manual_edit.rs::a_write_that_lands_after_a_switch_cleans_its_own_file_only`,
      `::another_element_keeps_the_change_typed_for_this_one`, `::an_image_lands_on_the_element_it_was_picked_for`,
      `../od-ui-model/src/manual_model.rs::drafts_know_the_element_they_were_typed_for`,
      `../od-ui-studio/src/preview_tools.rs::a_text_edit_keeps_the_styles_tried_around_it`,
      `::a_style_tried_never_goes_to_a_twin`, `../od-preview/src/source_patch.rs::a_write_lands_on_its_own_element_or_nowhere`
      (made-up pages), `::the_apps_own_writes_take_the_held_places_along`, `::undos_and_redos_take_the_held_places_along`,
      `::a_restore_that_moved_elements_follows_each_or_none`,
      `../od-preview/src/source_follow.rs::a_style_goes_with_its_element_or_nowhere` (each kind of new HTML),
      `::one_change_never_takes_a_style_to_another_element` (made-up pages), `::one_of_several_alike_is_not_guessed`,
      `../od-ui-studio/src/preview_tools.rs::a_step_is_told_by_each_kind_of_edit`,
      `::a_style_goes_by_the_new_name_of_its_element`,
      `../od-ui-model/src/manual_model.rs::a_draft_goes_with_its_element_renamed`,
      `::typed_html_expects_the_text_it_was_made_from`, `::typed_html_expects_the_source_it_was_made_from`,
      `::html_typed_on_during_a_save_expects_what_that_save_left`,
      `../od-preview/src/source_patch.rs::new_html_is_written_only_over_the_source_it_was_made_from`,
      `../od-preview/src/source_follow.rs::a_name_of_a_script_goes_on_as_it_is_or_nowhere`,
      `../od-server/tests/preview_tools.rs::a_restore_says_where_the_held_elements_are_now`;
      `../od-ui-studio/src/manual_edit.rs::a_save_takes_every_change_but_one_in_doubt`,
      `../od-server/tests/preview_tools.rs::a_refused_write_says_which_of_its_edits`,
      `../od-ui-studio/src/preview_tools.rs::a_save_takes_the_last_answer_for_its_own_styles`;
      e2e `e2e/edit.e2e.mjs` ("twins", "agent", "moved", "ownwrites", "batch", "strong", "saveleft", "savepress",
      "undoleft", "readfirst", "savedread", "htmlstyle", "htmlkeeps", "htmlnames", "typedload", "htmltext", "htmlover", "htmlflight", "sides")
11. Only the composer's Send takes the draft's files, comments and chips; a turn a button writes goes through `send_prepared`.
    - `tests/prepared_turns.rs` (scan), `../od-ui-studio/src/chat_view.rs::a_retry_sends_the_request_and_shows_the_name_again`
12. A window nobody sees does no work: repeated work goes through `../od-ui-core/src/visible.rs:every`, a loop waits with
    `visible::pause`; raw intervals and `AudioContext::new` are banned in `clippy.toml`. `RunWatcher` is the one poll
    of runs, and announces each run once. There is no message center (decision #10).
    - `../od-ui-core/src/visible.rs::a_poll_stops_while_hidden_and_runs_once_when_shown_again`, `tests/timer_loops.rs` (scan),
      `src/app/notify.rs::each_ended_run_is_announced_once_and_a_canceled_one_never`; e2e `e2e/idle.e2e.mjs`, `e2e/inbox.e2e.mjs`
13. A first load downloads the wasm once and no terminal code (xterm.js loads on the first terminal).
    - e2e `e2e/bundle.e2e.mjs`
14. A list of frames keeps only those near the view live (`lazy_frame::Near`).
    - `../od-ui-core/src/lazy_frame.rs::only_a_box_that_scrolls_is_a_root`; e2e `e2e/frames.e2e.mjs`
15. A comment load replaces the list only if no local comment change (made, Detach, Remove, sent) came while it read;
    every local change to a comment in `StudioCtx::comments` goes through `begin_comment_write` or `comments_changed`.
    - `../od-ui-model/src/comment_board.rs::a_load_across_a_local_change_is_dropped_and_read_again`, `tests/comment_writes.rs` (scan);
      e2e `e2e/preview.e2e.mjs` ("commentReadAcrossChange")

16. An `<artifact>` block never shows as chat text (#663): `chat::readable_prose` reads blocks with the reader the engine
    writes files with (`od_contracts::artifact`). A block that became no file is offered in a closed row
    (`AssistantTurn::unsaved_files`), but not one that repeats a file the agent wrote with its own tool. The stored message keeps the blocks.
    - `../od-ui-model/src/chat.rs::an_artifact_block_never_shows_as_prose`, `::a_block_that_became_no_file_is_offered`,
      `::a_file_the_agent_wrote_itself_is_not_unsaved`;
      e2e `e2e/byok.e2e.mjs`
17. On Home the sample brief goes with its template (#665): code that takes the template away calls `drop_template`
    (`src/app/home.rs`), and both are kept together when Home is left. A brief is a sample only while a template is
    picked and the text is the `example_prompt` of that very template. With none picked, no code empties the brief,
    as the user can paste the text of a sample ("Copy prompt" on the Templates page).
    - `../od-ui-model/src/intent.rs::a_brief_is_a_sample_only_of_the_template_picked`; e2e `e2e/home-types.e2e.mjs`
18. A text typed in the page reaches its file once: no reload of the frame while it is typed, on its way, or between two
    clicks (`StudioCtx::holds_reload`); a frame that goes first hands it over (`page_left`), also before its edit
    key came (`tools_ready` writes it then). Chromium runs a press before the messages the bridge sent earlier, so
    never take the current mode or an empty `Tools::typing` as proof that no text is typed: a load edit mode was on
    in stays one (`Tools::edits_here`), and `page_left` reads the last messages of a frame that went by its edit key.
    Undo reads them first too (`manual_history`).
    Source writes and undos go one at a time (`Tools::write_turn`). In edit mode nothing may come above the preview: it would move the second click.
    A failed write shows as a line on top of the strip (`StripLines`). Its buttons are below the lines and at the
    bottom of the window, so no line moves them. "Show chat" is right above the strip (`.strip-dock`). Save and Discard keep their room while there is nothing to save. Else a
    press on Save or Undo misses it when a field loses the focus.
    An element read again does not draw the controls anew (`../od-ui-studio/src/edit_strip.rs:what_now`), and the focus
    given back scrolls only for the keyboard. The strip has one height, with and without an element.
    An element the source does not have (`ErrorCode::ElementNotInSource`, #692), or whose text a script changes
    (`text_by_script`, #705), is not typed in: the panel tells the bridge (`od:not-in-source`) once the first click was
    answered. Text typed before that is kept, with no Try again. A text the user typed that is not in the source yet, or
    whose write failed, is not one a script changed: ask by
    `Tools::source_print`, again after the writes. Where a script does change the text, the style and attributes are
    still edited, but not the HTML, and the element is not deleted (`Manual::whole`). Its own source, not its text,
    says which one it is (`Override::scripted`).
    - e2e `e2e/edit.e2e.mjs` ("texts", "agent", "leaving", "unheard", "unheardtwo", "unheardearly", "unheardundo", "unheardrefused", "early", "tried", "steady", "refocused", "nostep", "uploadfocus",
      "leftplace", "small", "strip", "ai", "made", "counted", "retyped", "showchat"), `tests/typing_reads.rs` (scan),
      `../od-ui-studio/src/preview_tools.rs::the_last_texts_of_a_page_that_went_are_written_once`,
      `::a_load_stays_edited_once_the_mode_is_off`
19. Edit mode writes to the element pressed, or to none (#704). The bridge names an element of the source by its place in
    the source. The daemon marks that place on it (`../od-preview/src/source_marks.rs`). A place counted in the page is
    another one where a script moved elements, or where the browser ends a tag the source leaves open;
    `:not([data-od-made])` and `:not([data-od-remade])` end the name of one that a script made. A remade one is the
    source's only with the same start tag, in it too, and the same text, and with no other like it (`remadeOf` in the
    bridge, `source_patch::has_double`): an image has no text to tell it by, so add no case that asks for less. A
    bridge change of an attribute goes through `touch`, or the element is taken for another one. Pass a name on as it
    is. A redraw changes the selector of an element, not its key: state kept for an element holds an `ElementName`
    (`../od-ui-model/src/element_name.rs`), equal by the key alone, and its selector only goes out (`to_send`). No two elements of the source share a key.
    The key of an element starts with the key of the element that holds it, also where two share a `data-od-id`. One with
    a `data-od-id` of its own alone starts anew (`ElementName::anchor`):
    `ElementName::holds` finds the styles around a text by it. A new form of key keeps this rule (`editKey` in the bridge).
    A press on a part of an `svg` picks the whole icon.
    A read or write of a remade one sends its tag and text. Post `edit_mode` before a message that holds such a
    name: the bridge reads names by its mode.
    - `../od-preview/src/source_patch.rs::an_element_a_script_made_is_never_written`,
      `::an_element_whose_text_a_script_changes_takes_a_style`,
      `../od-ui-studio/src/preview_tools.rs::a_style_on_a_text_a_script_changes_goes_by_the_source`,
      `../od-preview/src/source_marks.rs::any_page_gives_each_element_its_own_path`,
      `::every_tag_keeps_the_name_it_has_in_the_page`,
      `../od-ui-model/src/element_name.rs::two_names_are_of_one_element_by_the_key_alone`,
      `../od-ui-studio/src/preview_tools.rs::a_style_tried_after_a_script_drew_the_element_again_wins`,
      `../od-ui-studio/src/manual_edit.rs::an_element_drawn_again_keeps_the_change_typed_for_it`;
      e2e `e2e/edit.e2e.mjs` ("scripts", "replaced", "redrawn", "tags", "unclosed", "unmarked", "counted", "rebuiltlate",
      "doubled", "reentered", "which", "quickdup", "kinds", "madeicon")
20. The swatches of the strip (#696) are the colours of the page, read once for each pick and each load
    (`od:page-colors`), never for a style tried. The answer names its element: a variable has another value elsewhere.
    The order stays while the element is picked (`page_colors::kept_order`), and the colour it had is always shown.
    The bridge answers once the page has its style sheets (`sheetsComing`): the page is ready before they are in, and
    shows other colours and sizes then. After a second it tells what there is, and once more when the last one came.
    The first answer then says `early`: the later one replaces its swatches and marks. The colour in use is read again
    from an answer that is `calm`, as a pointer on the element may give it another one.
    Draw nothing to press at a place that it leaves: the swatches wait for the width of the row, "+" for the colours.
    `CSS.supports('color', 'var(--x)')` is always true: a variable is a colour only if its value there is one.
    `background-color` and `background-image` are one change (`strip::BACKGROUND`): a colour sets the image to `none`,
    and both go back, are left out or are forced together. The bridge keeps an inline `background` whole, as a
    shorthand with a `var()` in it reads as empty in each of its parts.
    "before" shows what the page of now has (`Inspected::before`), not what it had when the style was tried. An
    attribute has it from `DraftBook::clean`. The app draws a gradient of the page, but loads no picture of it.
    - `../od-ui-model/src/page_colors.rs` (its tests), `../od-ui-model/src/strip.rs::a_style_the_page_does_not_follow_is_no_change`;
      e2e `e2e/edit.e2e.mjs` ("colours", "morecolours", "gradient", "colourfile", "colourread", "swatchplace", "designcolours",
      "before", "madebefore")
21. A preview (#696) is no change: it goes by `od:preview-set`, never by `set_override`, so Save, Undo and the source
    do not see it. It shows the styles that a press would try (`edit_strip::styles_for`). One at a time.
    What ends it is `Preview::end`: a new way out of the element, the file or the mode calls it. The bridge also puts the
    page back before it handles any other message (`KEEPS_PREVIEW`), with no transition, or `before` would be a colour on
    its way. What the bridge reads by itself waits (`whenPlain`). It asks the daemon nothing and reads no colours.
    `EditStrip` calls `guard_preview` before a menu mounts: Esc ends the preview first. A pick leaves the focus in the
    page, so `edit_back` asks for it too. A choice shows from the first move of the pointer over it, not as it is drawn
    under one that stays. The arrow keys show, only Enter or Space chooses. `StudioCtx::on_key` leaves the keys of the
    strip alone.
    A button that goes as it is pressed gives the focus to its control in the next frame (`focus_field_of`), but not from
    a field the user went to meanwhile: the keys typed there would go to another one.
    The marks of a ruler stay while the element is picked (`Manual::sizes`): a press lands on the one seen.
    - `../od-ui-model/src/ruler.rs` (its tests); e2e `e2e/edit.e2e.mjs` ("rest", "during", "fights", "slow", "rulers",
      "clicks", "spaces", "previewflight", "calm", "still", "fontkeys", "clear", "handle", "latecss"), `e2e/bridge.e2e.mjs` (`runPreview`)
22. The strip names an element and the boxes around it as the page does (#696): by the first heading in it, its label, or its
    number. These are texts of the page: they go in as text, never as HTML. `title` holds all of a name that is cut.
    No button of the header may lie under another one: a press on "All 3" ran Undo. So the names give way to nothing
    (`flex-shrink` in `.strip-parent`, `.strip-in`, `.strip-own-name`, then the word of the kind). A `@container` width there
    is for the looks alone. Measure a change of that row at each width, not at two.
    A box outlines from the first move of the pointer over its name, not as it is drawn under one that stays. `Manual::below` is the way back for Alt+Down: another pick empties it.
    - `../od-ui-model/src/names.rs` (its tests); e2e `e2e/edit.e2e.mjs` ("names", "parents", "parentmenu", "heads", "headpress")
23. A picture chosen is a draft of `src` (#696), and the page shows it by `od:pictures` until Save. That message holds all
    of them: call `StudioCtx::show_pictures` where a draft of `src` changes. After a load, one shows only once the source
    says that its element is still there (`find_pictures`): the path may name another card then. The new picture must be the
    only one of its `<img>`: the bridge and the daemon (`SourceEdit::whole_picture`) take away the `srcset` of it and of
    each `<source>` in its `<picture>`, by attribute. Never remove a `<source>`: the bridge counts the elements of the page.
    The edit names the attributes that go (`DraftBook::edit`), or the element is taken for another one at the next read.
    The picture that the source has goes back to the `src` as the source writes it (`manual_model::picture_url`), or it
    counts as a change and takes the `srcset` away.
    The pictures stay in their places while the element is picked (`manual_model::picture_order`), and load only near the view.
    - `../od-ui-model/src/manual_model.rs::a_picture_chosen_is_the_only_one_of_its_element`, `::an_element_is_known_again_without_its_srcset`,
      `::the_url_of_a_picture_leads_back_to_its_file`, `::the_picture_that_the_source_has_keeps_its_url`, `../od-preview/src/source_patch.rs::a_picture_set_takes_the_place_of_all_the_others`;
      e2e `e2e/edit.e2e.mjs` ("pictures", "pictureagain", "pictureleft", "picturemoved", "picturelist")
24. A change of the picked card goes to all of `StudioCtx::targets` (#696): the picked one, and with "All" chosen the
    equal cards next to it. A control reads and writes through `targets`, and reads each of them by `Inspected::seen`.
    The page says which cards are equal (`cardsOf` in the bridge). Only a card whose place the source told
    (`Cards::known`) is counted and changed, so each edit of a Save has its own `expect_place`. The places go along
    with the app's own writes (`Manual::held`, `Manual::follow`), and are read again for each source that the page shows.
    One press on several cards is one step of the page (`set_overrides`), one change in the number of Save
    (`Override::together`), one write and one Undo. The answer of the page is always for the element picked: an answer
    for another one would take the controls away (`post_resets`). The switch itself changes nothing.
    The handles are drawn by the bridge and hold no value: the page tells where the pointer is (`od:space-drag`), the
    app stops at the marks of the ruler and shows a preview. What the bridge draws carries `data-od-bridge-ui`, so it is
    in no snapshot, no layer list and no source. Both are sent again for each load (`manual_ready`).
    - `../od-ui-studio/src/edit_cards.rs` (its tests), `../od-ui-model/src/strip.rs::a_press_on_several_cards_is_one_change`,
      `../od-ui-model/src/ruler.rs::several_elements_have_one_size_or_each_of_theirs`,
      `::a_drag_on_the_page_stops_at_the_marks_near_to_it`,
      `../od-ui-model/src/page_colors.rs::each_colour_that_the_cards_had_has_its_swatch`;
      e2e `e2e/edit.e2e.mjs` ("cards", "cardswitch", "cardstwins", "cardsagent", "cardsgone", "cardcolours", "cardlooks", "handles")

## Traps
- "memory access out of bounds" with no panic is a stack overflow: a big view drawn in one call. Draw a part of it in
  a turn of its own (`EditStrip`, e2e `e2e/edit.e2e.mjs` "present") or behind `StackFrame` (`../od-ui-studio/src/studio.rs`).
- `prop:value` on a `<select>` runs before options rendered by the same change exist: set `prop:selected` on each option.
- A late result (`spawn_then` UI part) closes or opens something only if a token taken at the start still matches,
  never the current mode.
- A read that lands while a form is open rebuilds it from disk: keep the button that opens the form off while a read
  or write of that file runs.
- A form that edits a user's file opens on `api::get_tagged` and saves with `api::put_if_match`; with no tag yet it
  sends nothing, and a 412 keeps what is typed (`lib_ui::ChangedElsewhere`). The Studio editors autosave the same way.
- `.preview` is a size container, so it is the containing block of a `position: fixed` menu inside it: use `.menu`.
- A debug wasm carries a 454 MB `name` section that stalls WebKit on Linux; e2e runners strip it (`e2e/strip-wasm-names.mjs`).
- A new coded daemon refusal needs its `Msg` in `../od-ui-core/src/api.rs:refusal_text` and in the 18 `locales/*.txt`.

## Check
- `make check`; e2e: run only the specs you touched (`e2e/`). QA suites: `e2e/qa/run.sh settings`.
