//! Studio chat additions (track B3-chat): conversation rename and delete,
//! the chat pane's resize handle, "Files from this turn", Copy and
//! "Continue remaining tasks" under a turn, linked folders and project
//! references in the "+" menu, and the design system switch.

use super::chat_view::focus_composer;
use super::icons::{Glyph, icon};
use super::lib_ui::{Modal, menu_item};
use super::studio::{StudioCtx, file_glyph, main_conversation_title};
use super::tasks::{Tasks, live};
use super::{Shell, api, desktop};
use crate::chat::{AssistantTurn, FileOp, TurnState};
use crate::guide;
use crate::i18n::{T, t, tf};
use leptos::html::Div;
use leptos::prelude::*;
use od_contracts::{
    ConversationsResponse, DesignSystemsResponse, HandoffResponse, Project, ProjectMetadata,
    ProjectResponse, ProjectsResponse,
};
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

/// Rows of "Files from this turn" shown before "+N more".
const FILES_SHOWN: usize = 4;

/// The chat's one ⋯ (#566): rename, export and delete the open
/// conversation, the side chat, the project memory (`memory_open`), the
/// Design Jury and collapsing the chat. The menu stays on during a run:
/// what a run blocks is off item by item.
#[component]
pub fn ConversationMenu(ctx: StudioCtx, memory_open: RwSignal<bool>) -> impl IntoView {
    let tasks = Tasks::here();
    let open = RwSignal::new(false);
    let wrap = NodeRef::<Div>::new();
    // Esc is the menu's own (`MenuFocus`).
    super::composer::close_on_press_outside(open, wrap);
    let menu = NodeRef::<Div>::new();
    let renaming = RwSignal::new(None::<String>);
    let title_input = NodeRef::<leptos::html::Input>::new();
    super::focus::focus_on_mount(title_input);
    let confirming = RwSignal::new(false);
    let side_news = move || ctx.side.live_run.with(Option::is_some) || ctx.side.unseen.get();
    // No conversation yet, or a run going: rename and delete are off.
    let busy = move || ctx.conversation_id.get().is_none() || ctx.live_run.get().is_some();
    let current_title = move || {
        let cid = ctx.conversation_id.get_untracked()?;
        let side = ctx.side.conversation_id.get_untracked();
        ctx.conversations
            .with_untracked(|list| main_conversation_title(list, side.as_deref(), &cid))
    };
    // The form and the dialog go away on the next task: removing them inside
    // their own handler drops the closure that is still running.
    let rename = move |title: String| {
        next_tick(tasks, move || renaming.set(None));
        let Some(cid) = ctx.conversation_id.get_untracked() else {
            return;
        };
        let title = title.trim().to_owned();
        // Shown at once; the daemon trims and stores an empty title as none.
        ctx.conversations.update(|list| {
            if let Some(c) = list.iter_mut().find(|c| c.id == cid) {
                c.title = Some(title.clone()).filter(|t| !t.is_empty());
            }
        });
        ctx.tasks.spawn(async move {
            let path = format!("{}/conversations/{}", ctx.base(), api::seg(&cid));
            if let Err(e) = api::patch::<_, Value>(&path, &json!({ "title": title })).await {
                ctx.notice.set(Some(ctx.failed_to(T::RenameFailed, &e)));
                ctx.reload_conversations();
            }
        });
    };
    let cancel_delete = move || next_tick(tasks, move || confirming.set(false));
    let delete = move || {
        next_tick(tasks, move || confirming.set(false));
        let Some(cid) = ctx.conversation_id.get_untracked() else {
            return;
        };
        ctx.tasks.spawn(async move {
            let path = format!("{}/conversations/{}", ctx.base(), api::seg(&cid));
            match api::delete::<ConversationsResponse>(&path).await {
                Ok(r) => {
                    ctx.forget_held_queue(&cid);
                    let side = ctx.side.conversation_id.get_untracked();
                    let next = r
                        .conversations
                        .iter()
                        .find(|c| Some(&c.id) != side.as_ref())
                        .map(|c| c.id.clone());
                    ctx.conversations.set(r.conversations);
                    match next {
                        Some(id) => ctx.open_conversation(id).await,
                        // The last one went: start a fresh conversation.
                        None => {
                            ctx.conversation_id.set(None);
                            ctx.items.set(Vec::new());
                            ctx.new_conversation(None);
                        }
                    }
                }
                Err(e) => ctx.notice.set(Some(ctx.failed_to(T::DeleteFailed, &e))),
            }
        });
    };
    view! {
        <div class="menu-wrap" node_ref=wrap>
            <button
                class="icon-btn"
                aria-label=t(T::ConversationActions)
                data-tip=t(T::ConversationActions)
                data-tip-pos="left"
                aria-expanded=move || open.get().to_string()
                data-testid="conversation-menu"
                on:click=move |_| open.update(|o| *o = !*o)
            >
                {icon(Glyph::More)}
                // The side chat's news (an answer on its way or not seen),
                // which its round button shows while the chat is hidden.
                {move || side_news().then(|| view! { <span class="unread-dot" data-testid="side-news-dot" aria-hidden="true"></span> })}
            </button>
            <Show when=move || open.get()>
                <super::menu_scrim::MenuFocus menu=menu on_close=move || open.set(false)/>
                <div class="menu" role="menu" aria-label=t(T::ConversationActions) node_ref=menu
                    on:keydown=move |ev| super::focus::menu_keys(&ev, ".menu-item")>
                    <button type="button" class="menu-item" role="menuitem" data-testid="rename-conversation"
                        disabled=busy
                        on:click=move |_| {
                            open.set(false);
                            renaming.set(Some(current_title().unwrap_or_default()));
                        }>
                        {icon(Glyph::Rename)}{t(T::RenameConversation)}
                    </button>
                    <button type="button" class="menu-item" role="menuitem" data-testid="export-md"
                        disabled=move || ctx.conversation_id.get().is_none()
                        on:click=move |_| {
                            open.set(false);
                            super::agent_w3::export_transcript(ctx, "md");
                        }>
                        {icon(Glyph::Markdown)}{t(T::ExportMarkdown)}
                    </button>
                    <button type="button" class="menu-item" role="menuitem" data-testid="export-json"
                        disabled=move || ctx.conversation_id.get().is_none()
                        on:click=move |_| {
                            open.set(false);
                            super::agent_w3::export_transcript(ctx, "json");
                        }>
                        {icon(Glyph::Braces)}{t(T::ExportJson)}
                    </button>
                    <div class="menu-sep" role="separator"></div>
                    {menu_item(Glyph::SideChat, view! {
                        <span class="grow">{t(T::SideChat)}</span>
                        {move || side_news().then(|| view! { <span class="unread-dot" aria-hidden="true"></span> })}
                    }, "side-chat-open", move |_| {
                        open.set(false);
                        // After the menu gave the focus back to ⋯: the panel
                        // then takes it, so its Esc and typing work at once.
                        next_tick(tasks, move || ctx.side.show(ctx));
                    })}
                    {menu_item(Glyph::Memory, view! {
                        <span class="grow">{t(T::Memory)}</span>
                        <span class="menu-hint count">{move || ctx.memory.with(Vec::len)}</span>
                    }, "memory-toggle", move |_| {
                        open.set(false);
                        if !memory_open.get_untracked() {
                            ctx.reload_memory();
                        }
                        memory_open.set(true);
                    })}
                    <button type="button" class="menu-item" role="menuitemcheckbox" data-testid="jury-toggle"
                        title=t(T::JuryHint)
                        aria-checked=move || ctx.jury.get().to_string()
                        on:click=move |_| {
                            open.set(false);
                            super::agent_w3::toggle_jury(ctx);
                        }>
                        {icon(Glyph::Jury)}<span class="grow">{t(T::DesignJury)}</span>
                        <span class="menu-hint">{move || ctx.jury.get().then(|| icon(Glyph::Check))}</span>
                    </button>
                    {menu_item(Glyph::SidebarFold, t(T::CollapseChat), "collapse-chat", move |_| {
                        open.set(false);
                        ctx.chat.collapsed.set(true);
                        // ⋯ goes with the chat: the focus goes to the button
                        // that shows it again, not to the page.
                        next_tick(tasks, || super::agent_w3::focus_testid("show-chat"));
                    })}
                    <div class="menu-sep" role="separator"></div>
                    <button type="button" class="menu-item danger" role="menuitem" data-testid="delete-conversation"
                        disabled=busy
                        on:click=move |ev| {
                            super::focus::to_menu_button(&ev);
                            open.set(false);
                            confirming.set(true);
                        }>
                        {icon(Glyph::Delete)}{t(T::DeleteConversation)}
                    </button>
                </div>
            </Show>
            {move || renaming.get().map(|title| view! {
                <div class="popover conversation-rename" data-testid="rename-form">
                    <input
                        class="input small"
                        data-testid="conversation-title"
                        aria-label=t(T::RenameConversation)
                        prop:value=title
                        node_ref=title_input
                        on:keydown=move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
                            "Enter" => {
                                ev.prevent_default();
                                rename(event_target_value(&ev));
                            }
                            "Escape" => renaming.set(None),
                            _ => {}
                        }
                    />
                    <div class="row end">
                        <button class="btn small ghost" on:click=move |_| renaming.set(None)>{t(T::Cancel)}</button>
                        <button class="btn small primary" data-testid="rename-save" on:click=move |_| {
                            let value = web_sys::window()
                                .and_then(|w| w.document())
                                .and_then(|d| d.query_selector("[data-testid=conversation-title]").ok().flatten())
                                .and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok())
                                .map(|e| e.value())
                                .unwrap_or_default();
                            rename(value);
                        }>{t(T::Save)}</button>
                    </div>
                </div>
            })}
            <Show when=move || confirming.get()>
                <Modal title=t(T::DeleteConversation).to_owned() glyph=Glyph::Delete danger=true alert=true
                    subtitle=Signal::derive(move || Some(tf(T::DeleteConversationConfirm, &[&current_title().unwrap_or_default()])))
                    testid="delete-conversation-dialog" initial_focus="[data-testid=cancel-delete-conversation]" on_close=Callback::new(move |()| cancel_delete())>
                    <div class="dialog-foot">
                        <button class="btn" data-testid="cancel-delete-conversation" on:click=move |_| cancel_delete()>{t(T::Cancel)}</button>
                        <button class="btn danger" data-testid="confirm-delete-conversation" on:click=move |_| delete()>
                            {icon(Glyph::Delete)}{t(T::Delete)}
                        </button>
                    </div>
                </Modal>
            </Show>
        </div>
    }
}

/// Runs `f` on the next task, while `tasks`' owner is there.
fn next_tick(tasks: Tasks, f: impl FnOnce() + 'static) {
    tasks.spawn(async move {
        gloo_timers::future::TimeoutFuture::new(0).await;
        f();
    });
}

/// The drag handle on the chat pane's right edge (arrow keys move it 16 px).
#[component]
pub fn ChatResizer(ctx: StudioCtx) -> impl IntoView {
    let tasks = Tasks::here();
    let dragging = RwSignal::new(false);
    let studio_box = move |el: &web_sys::Element| {
        el.closest(".studio")
            .ok()
            .flatten()
            .map(|s| s.get_bounding_client_rect())
    };
    let resize_to = move |el: &web_sys::Element, x: f64| {
        if let Some(r) = studio_box(el) {
            ctx.chat
                .set_width(crate::workspace::clamp_chat_width(x - r.left(), r.width()));
        }
    };
    let target = |ev: &web_sys::PointerEvent| {
        ev.target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    };
    // aria-valuenow/max: the pane's width and the widest drag allowed, in px,
    // re-read when the width changes and when the handle takes focus.
    let handle = NodeRef::<leptos::html::Div>::new();
    let range = RwSignal::new((crate::workspace::CHAT_MIN, crate::workspace::CHAT_MIN));
    let measure = move || {
        let Some(el) = handle.get_untracked() else {
            return;
        };
        let (Some(pane), Some(r)) = (el.parent_element(), studio_box(&el)) else {
            return;
        };
        let now = pane.get_bounding_client_rect().width();
        range.set((now, crate::workspace::clamp_chat_width(f64::MAX, r.width())));
    };
    Effect::new(move |_| {
        ctx.chat.width.track();
        handle.track();
        next_tick(tasks, measure);
    });
    view! {
        <div
            class="chat-resizer"
            node_ref=handle
            aria-valuemin=crate::workspace::CHAT_MIN
            aria-valuenow=move || range.get().0.round()
            aria-valuemax=move || range.get().1.round()
            on:focus=move |_| measure()
            class:active=move || dragging.get()
            role="separator"
            aria-orientation="vertical"
            aria-label=t(T::ResizeChat)
            tabindex="0"
            data-testid="chat-resizer"
            on:pointerdown=move |ev: web_sys::PointerEvent| {
                if let Some(el) = target(&ev) {
                    let _ = el.set_pointer_capture(ev.pointer_id());
                    dragging.set(true);
                    ev.prevent_default();
                }
            }
            on:pointermove=move |ev: web_sys::PointerEvent| {
                if dragging.get_untracked()
                    && let Some(el) = target(&ev) {
                        resize_to(&el, f64::from(ev.client_x()));
                    }
            }
            on:pointerup=move |_| dragging.set(false)
            on:pointercancel=move |_| dragging.set(false)
            on:keydown=move |ev: web_sys::KeyboardEvent| {
                let step = match ev.key().as_str() {
                    "ArrowLeft" => -16.0,
                    "ArrowRight" => 16.0,
                    _ => return,
                };
                ev.prevent_default();
                let Some(el) = ev.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else {
                    return;
                };
                let Some(r) = studio_box(&el) else {
                    return;
                };
                let now = el
                    .parent_element()
                    .map_or(crate::workspace::CHAT_MIN, |p| p.get_bounding_client_rect().width());
                ctx.chat
                    .set_width(crate::workspace::clamp_chat_width(now + step, r.width()));
            }
        ></div>
    }
}

fn is_audio(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".mp3", ".wav", ".ogg", ".m4a", ".aac", ".flac"]
        .iter()
        .any(|e| lower.ends_with(e))
}

/// The one file a finished turn wrote or edited, when its Done line can
/// name it and carry its Open and Download (designer audit 30/11: one
/// file was told three times). `None` for a turn still running, failed or
/// stopped, one with more rows, a folder row (`frames/`), files the engine
/// did not list, or audio (it plays inline in the list).
#[must_use]
pub fn result_file(turn: &AssistantTurn) -> Option<(String, FileOp)> {
    if turn.state != TurnState::Succeeded || turn.unlisted_files() > 0 {
        return None;
    }
    let mut ops = turn.file_ops();
    if ops.len() != 1 {
        return None;
    }
    let (path, op) = ops.pop()?;
    (turn.folder_files(&path).is_none() && !is_audio(&path)).then_some((path, op))
}

/// The page a finished turn of several files wrote, opened from its Done
/// line: the list under it may put the page behind "+N more" (#400 review).
/// `None` when [`result_file`] names the one file.
#[must_use]
pub fn result_page(turn: &AssistantTurn) -> Option<String> {
    result_file(turn)
        .is_none()
        .then(|| guide::written_page(turn))
        .flatten()
}

/// Open and Download of [`result_file`], beside the Done line that names
/// it. Same test ids as a row of "Files from this turn". Nothing for a
/// file deleted since (the line still names it). A turn of several files
/// gets "View page.html" there instead ([`result_page`]). On a turn's card
/// (`card`, #620) the file's name is its Open, and Download is in `⋯`.
#[component]
pub fn ResultFile(turn: RwSignal<AssistantTurn>, #[prop(optional)] card: bool) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let file = Memo::new(move |_| turn.with(result_file));
    let page = Memo::new(move |_| turn.with(result_page));
    let exists = move |path: &str| ctx.files.with(|f| f.iter().any(|x| x.path == path));
    move || {
        if let Some(path) = page.get().filter(|p| exists(p)) {
            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            let open_path = path.clone();
            return Some(
                view! {
                    <span class="result-file" data-testid="turn-page" data-path=path>
                        <button class=if card { "turn-card-file" } else { "btn ghost small" } data-testid="turn-page-open"
                            on:click=move |_| {
                                ctx.open_file(&open_path);
                                ctx.show_code.set(false);
                            }>
                            {(!card).then(|| icon(Glyph::Eye))}{tf(T::NextOpen, &[&name])}
                        </button>
                    </span>
                }
                .into_any(),
            );
        }
        let (path, op) = file.get()?;
        if !exists(&path) {
            return None;
        }
        let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
        let raw = format!("{}/raw/{}", ctx.base(), api::file_path(&path));
        let open_path = path.clone();
        if card {
            return Some(view! {
                <span class="result-file" data-testid="turn-file" data-path=path.clone() data-op=if op == FileOp::Write { "write" } else { "edit" }>
                    // The name is the button's text (WCAG 2.5.3); the verb
                    // and the path go to the description.
                    <button class="turn-card-file" data-testid="turn-file-open" title=tf(T::OpenNamed, &[&path])
                        on:click=move |_| {
                            ctx.open_file(&open_path);
                            ctx.show_code.set(false);
                        }>
                        {name}
                    </button>
                </span>
            }
            .into_any());
        }
        Some(view! {
            <span class="result-file" data-testid="turn-file" data-path=path.clone() data-op=if op == FileOp::Write { "write" } else { "edit" }>
                // The name comes from the visible "Open" (WCAG 2.5.3); the
                // path goes to the description.
                <button class="btn ghost small" data-testid="turn-file-open" title=tf(T::OpenNamed, &[&path])
                    on:click=move |_| {
                        ctx.open_file(&open_path);
                        ctx.show_code.set(false);
                    }>
                    {t(T::OpenFile)}
                </button>
                <a class="icon-btn small" href=raw download=name.clone()
                    aria-label=tf(T::DownloadNamed, &[&name]) data-tip=tf(T::DownloadNamed, &[&name])
                    data-testid="turn-file-download">
                    {icon(Glyph::Download)}
                </a>
            </span>
        }
        .into_any())
    }
}

/// "Files from this turn": what the turn wrote or edited, each with Open
/// and Download; audio plays inline. A finished turn with one file shows
/// none: its Done line names it ([`ResultFile`]). Once the turn is done
/// the list has no head, as the Done line above counts the files.
#[component]
pub fn TurnFiles(turn: RwSignal<AssistantTurn>) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let expanded = RwSignal::new(false);
    move || {
        let ops = turn.with(AssistantTurn::file_ops);
        if ops.is_empty() || turn.with(result_file).is_some() {
            return None;
        }
        let (writes, edits, hidden) = turn.with(|t| file_counts(t, &ops));
        let live = turn.with(|t| t.state.is_live());
        let done = turn.with(|t| t.state == TurnState::Succeeded);
        let unlisted = turn.with(AssistantTurn::unlisted_files);
        let total = ops.len();
        let shown = if expanded.get() { total } else { FILES_SHOWN };
        let mut counts = Vec::new();
        if writes > 0 {
            counts.push(tf(T::WriteCount, &[&writes.to_string()]));
        }
        if edits > 0 {
            counts.push(tf(T::EditCount, &[&edits.to_string()]));
        }
        Some(view! {
            <div class="turn-files" data-testid="turn-files">
                {(!done).then(|| view! {
                    <div class="turn-files-head" data-testid="turn-files-head">
                        <strong>{t(T::FilesFromTurn)}</strong>
                        <span class="subtle">{counts.join(" · ")}</span>
                    </div>
                })}
                <ul>
                    {ops
                        .into_iter()
                        .take(shown)
                        .map(|(path, op)| {
                            // A folder row (`frames/`) stands for many files.
                            let name = match turn.with_untracked(|t| t.folder_files(&path)) {
                                Some(n) => tf(T::FolderFiles, &[&path, &n.to_string()]),
                                None => path.rsplit('/').next().unwrap_or(&path).to_owned(),
                            };
                            let exists = ctx.files.with(|f| f.iter().any(|x| x.path == path));
                            let raw = format!("{}/raw/{}", ctx.base(), api::file_path(&path));
                            let open_path = path.clone();
                            let audio = is_audio(&path).then(|| raw.clone());
                            let op_label = if op == FileOp::Write { t(T::OpWrite) } else { t(T::OpEdit) };
                            view! {
                                <li class="turn-file" data-testid="turn-file" data-path=path.clone() data-op=if op == FileOp::Write { "write" } else { "edit" }>
                                    <button
                                        class="turn-file-open"
                                        // No aria-label: the name is the shown "file badge"
                                        // text, so it matches in every word order (WCAG
                                        // 2.5.3; `{0} öffnen` split it in de, ja, ko, tr,
                                        // hu). The verb and full path go to the description.
                                        title=tf(T::OpenNamed, &[&path])
                                        data-testid="turn-file-open"
                                        disabled=!exists || live
                                        on:click=move |_| {
                                            ctx.open_file(&open_path);
                                            ctx.show_code.set(false);
                                        }
                                    >
                                        <span class="file-ico">{icon(file_glyph(&path))}</span>
                                        <span class="file-name">{name.clone()}</span>
                                        // Keeps "name badge" two words in the read text.
                                        {" "}
                                        <span class="badge outline">{op_label}</span>
                                    </button>
                                    {exists.then(|| view! {
                                        <a class="icon-btn small" href=raw.clone() download=name.clone()
                                            aria-label=tf(T::DownloadNamed, &[&name]) data-tip=tf(T::DownloadNamed, &[&name]) data-tip-pos="left"
                                            data-testid="turn-file-download">
                                            {icon(Glyph::Download)}
                                        </a>
                                    })}
                                    {audio.filter(|_| exists).map(|src| view! {
                                        <audio class="turn-audio" controls=true preload="metadata" src=src data-testid="turn-audio"></audio>
                                    })}
                                </li>
                            }
                        })
                        .collect_view()}
                </ul>
                {move || more_line(hidden, unlisted, expanded.get()).note.map(|note| view! {
                    <p class="subtle" data-testid="turn-files-unlisted">{note}</p>
                })}
                {move || more_line(hidden, unlisted, expanded.get()).button.map(|label| view! {
                    <button class="btn ghost small" data-testid="turn-files-more" on:click=move |_| expanded.update(|e| *e = !*e)>
                        {label}
                    </button>
                })}
            </div>
        })
    }
}

/// Files written, files edited, and files in the rows past
/// [`FILES_SHOWN`] of `ops`: files, not rows (`frames/ (1000 files)` is
/// 1000). Written and edited count the files the engine did not list too
/// (its `+N more` row), so they add up to the Done line (QA-036).
fn file_counts(turn: &AssistantTurn, ops: &[(String, FileOp)]) -> (u64, u64, u64) {
    let unlisted_edits = turn.unlisted_edited();
    let mut edits = unlisted_edits;
    let mut writes = turn.unlisted_files().saturating_sub(unlisted_edits);
    let mut hidden = 0;
    for (i, (path, op)) in ops.iter().enumerate() {
        let n = turn.row_files(path);
        match op {
            FileOp::Write => writes += n,
            FileOp::Edit => edits += n,
        }
        if i >= FILES_SHOWN {
            hidden += n;
        }
    }
    (writes, edits, hidden)
}

/// What follows the rows of "Files from this turn": never two "+N more".
#[derive(Debug, PartialEq, Eq)]
struct MoreLine {
    /// The expand / collapse button.
    button: Option<String>,
    /// Files the engine did not list, said once the list is open.
    note: Option<String>,
}

/// Collapsed, one button counts the files of the hidden rows (`hidden`, a
/// folder row counting its files) and the unlisted files together; open,
/// the unlisted files are a note above "Show fewer".
fn more_line(hidden: u64, unlisted: u64, expanded: bool) -> MoreLine {
    let note = (unlisted > 0).then(|| tf(T::UnlistedFiles, &[&unlisted.to_string()]));
    if hidden == 0 {
        return MoreLine { button: None, note };
    }
    if expanded {
        MoreLine {
            button: Some(t(T::TemplatesShowFewer).to_owned()),
            note,
        }
    } else {
        MoreLine {
            button: Some(tf(T::MoreN, &[&(hidden + unlisted).to_string()])),
            note: None,
        }
    }
}

/// Copy under a finished turn: its prose, "Copied" for two seconds.
#[component]
pub fn CopyTurn(turn: RwSignal<AssistantTurn>) -> impl IntoView {
    let tasks = Tasks::here();
    let copied = RwSignal::new(false);
    view! {
        <button
            class="btn ghost small"
            data-testid="copy-message"
            on:click=move |_| {
                let text = turn.with_untracked(guide::copy_text);
                tasks.spawn(async move {
                    if super::lib_ui::copy_text(&text).await.is_ok() {
                        copied.set(true);
                        gloo_timers::future::TimeoutFuture::new(2000).await;
                        copied.set(false);
                    }
                });
            }
        >
            {move || if copied.get() {
                view! { {icon(Glyph::Check)}{t(T::CopiedMessage)} }.into_any()
            } else {
                view! { {icon(Glyph::Duplicate)}{t(T::CopyMessage)} }.into_any()
            }}
        </button>
    }
}

/// "Continue remaining tasks" on the latest turn when its plan is unfinished.
#[component]
pub fn ContinueTasks(turn: RwSignal<AssistantTurn>) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let shell = Shell::get();
    move || {
        let prompt = turn.with(guide::continue_prompt)?;
        let left = turn.with(guide::open_todos);
        // After "Done" the line would contradict it; the button alone stays.
        let done = turn.with(|t| t.state == TurnState::Succeeded);
        Some(view! {
            <div class="continue-tasks" data-testid="continue-tasks" data-left=left.to_string()>
                {(!done).then(|| view! { <span class="muted">{tf(T::TaskNotFinished, &[&left.to_string()])}</span> })}
                <button class="btn small" data-testid="continue-remaining" on:click=move |_| ctx.send_prepared(prompt.clone(), None, shell)>
                    {icon(Glyph::Play)}{t(T::ContinueRemaining)}
                </button>
            </div>
        })
    }
}

/// Reconnect a turn whose stream dropped: reopening the conversation picks
/// up the run if it is still going, or shows how it ended.
#[component]
pub fn ReconnectTurn(turn: RwSignal<AssistantTurn>) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let lost = move || {
        turn.with(|tn| {
            tn.blocks.iter().any(|b| {
                matches!(b, crate::chat::Block::Error(m)
                    if m == t(T::LostRunStream) || m == t(T::CannotOpenRunStream))
            })
        })
    };
    move || {
        (lost() && ctx.live_run.get().is_none()).then(|| {
            view! {
                <button class="btn small" data-testid="reconnect" on:click=move |_| {
                    if let Some(cid) = ctx.conversation_id.get_untracked() {
                        ctx.tasks.spawn(ctx.open_conversation(cid));
                    }
                }>
                    {icon(Glyph::Refresh)}{t(T::Reconnect)}
                </button>
            }
        })
    }
}

/// Adds `dir` to the project's linked folders once the daemon accepts it.
async fn link_dir(
    base: String,
    mut meta: ProjectMetadata,
    dir: String,
) -> Result<(String, Project), String> {
    let checked: Value = api::post("/api/linked-dirs/check", &json!({ "paths": [dir] }))
        .await
        .map_err(|e| api::failure(T::LinkFolderFailed, &e))?;
    let entry = &checked["dirs"][0];
    let Some(path) = entry["path"].as_str().map(str::to_owned) else {
        return Err(entry["error"].as_str().unwrap_or("refused").to_owned());
    };
    if !meta.linked_dirs.contains(&path) {
        meta.linked_dirs.push(path.clone());
    }
    let project = save_metadata(&base, meta, T::LinkFolderFailed).await?;
    Ok((path, project))
}

/// What a folder link needs from the studio, taken before any request so
/// that [`link_dir`] reads no studio state and finishes even if the studio
/// is left meanwhile: the project's API base and its metadata.
fn link_input(ctx: StudioCtx) -> (String, ProjectMetadata) {
    let meta = ctx
        .project
        .with_untracked(|p| p.as_ref().and_then(|p| p.metadata.clone()))
        .unwrap_or_default();
    (ctx.base(), meta)
}

async fn save_metadata(base: &str, meta: ProjectMetadata, failed: T) -> Result<Project, String> {
    let res: ProjectResponse = api::patch(base, &json!({ "metadata": meta }))
        .await
        .map_err(|e| api::failure(failed, &e))?;
    Ok(res.project)
}

/// "+" menu items of the Studio: link a local folder, reference another
/// project, and the folders linked so far.
#[component]
pub fn ContextFolders(ctx: StudioCtx) -> impl IntoView {
    let dialog = RwSignal::new(None::<FolderDialog>);
    let linked = move || {
        ctx.project.with(|p| {
            p.as_ref()
                .and_then(|p| p.metadata.as_ref())
                .map(|m| m.linked_dirs.clone())
                .unwrap_or_default()
        })
    };
    let open_link = move |_| {
        if desktop::is_desktop() {
            ctx.tasks.spawn(async move {
                if let Some(dir) = desktop::pick_folder().await {
                    finish_link(ctx, dir);
                }
            });
        } else {
            dialog.set(Some(FolderDialog::Link));
        }
    };
    view! {
        {menu_item(Glyph::Link, t(T::LinkLocalCode), "link-local-code", open_link)}
        {menu_item(Glyph::Projects, t(T::ReferenceProject), "reference-project", move |_| dialog.set(Some(FolderDialog::Reference)))}
        {move || {
            let dirs = linked();
            (!dirs.is_empty()).then(|| view! {
                <div class="menu-sep" role="presentation">{t(T::LinkedFolders)}</div>
                {dirs.into_iter().map(|d| {
                    let name = d.rsplit('/').next().unwrap_or(&d).to_owned();
                    let gone = d.clone();
                    view! {
                        <div class="menu-item linked-dir" data-testid="linked-dir" title=d.clone()>
                            {icon(Glyph::Folder)}<span class="mention-label">{name.clone()}</span>
                            <button type="button" class="icon-btn small" aria-label=tf(T::Unlink, &[&name]) data-testid="unlink-dir"
                                on:click=move |_| {
                                    let mut meta = ctx.project.with_untracked(|p| p.as_ref().and_then(|p| p.metadata.clone())).unwrap_or_default();
                                    meta.linked_dirs.retain(|x| x != &gone);
                                    let base = ctx.base();
                                    ctx.tasks.spawn_then(async move { save_metadata(&base, meta, T::UnlinkFolderFailed).await }, move |res| match res {
                                        Ok(p) => ctx.project.set(Some(p)),
                                        Err(e) => ctx.notice.set(Some(e)),
                                    });
                                }>
                                {icon(Glyph::Close)}
                            </button>
                        </div>
                    }
                }).collect_view()}
            })
        }}
        {move || dialog.get().map(|d| view! { <FolderDialogView ctx=ctx kind=d close=Callback::new(move |()| dialog.set(None))/> })}
    }
}

/// Sends the "Save as skill" turn: the agent turns this project into a
/// skill and installs it (`toolbox::skill_authoring_prompt`). A prepared
/// turn: the composer's draft stays. The "+" menu item and the next-step
/// chip both send it here.
pub fn save_as_skill(ctx: StudioCtx, shell: Shell) {
    let name = ctx
        .project
        .with_untracked(|p| p.as_ref().map(|p| p.name.clone()))
        .unwrap_or_default();
    let locale = shell.locale.get_untracked();
    let prompt = crate::toolbox::skill_authoring_prompt(&name, locale);
    ctx.send_prepared(prompt, Some(t(T::SaveAsSkill).to_owned()), shell);
}

/// Why "Save as skill" is off: no agent turn of the open conversation has
/// succeeded yet (a keep turn's row is none), or one runs.
fn save_as_skill_off(ctx: StudioCtx) -> Option<T> {
    let finished = ctx.items.with(|items| {
        items.iter().any(|i| match &i.kind {
            super::chat_view::ItemKind::Assistant(turn) => {
                turn.with(|t| t.state == TurnState::Succeeded && t.keep.is_none())
            }
            super::chat_view::ItemKind::User(_) => false,
        })
    });
    if !finished {
        Some(T::SaveAsSkillNeedsTurn)
    } else if ctx.live_run.with(Option::is_some) {
        Some(T::SaveAsSkillWaitRun)
    } else {
        None
    }
}

/// "+" menu item of the Studio: sends the "Save as skill" turn
/// ([`save_as_skill`]). Off until a turn of the open conversation has
/// succeeded, and while one runs; off, it says why under its name.
#[component]
pub fn SaveAsSkill(ctx: StudioCtx) -> impl IntoView {
    let shell = Shell::get();
    let menu = expect_context::<super::composer::PlusMenuOpen>().0;
    let off = Memo::new(move |_| save_as_skill_off(ctx));
    view! {
        <button type="button" class="menu-item" role="menuitem" data-testid="save-as-skill"
            disabled=move || off.with(Option::is_some)
            on:click=move |_| {
                menu.set(false);
                save_as_skill(ctx, shell);
            }>
            {icon(Glyph::Sparkle)}{t(T::SaveAsSkill)}
            {move || off.get().map(|why| view! {
                <span class="menu-hint" data-testid="save-as-skill-why">{t(why)}</span>
            })}
        </button>
    }
}

/// Links a picked folder; it then shows under "Linked folders" in "+".
fn finish_link(ctx: StudioCtx, dir: String) {
    let (base, meta) = link_input(ctx);
    ctx.tasks
        .spawn_then(link_dir(base, meta, dir), move |res| match res {
            Ok((_, p)) => ctx.project.set(Some(p)),
            Err(e) => ctx.notice.set(Some(e)),
        });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderDialog {
    Link,
    Reference,
}

#[component]
fn FolderDialogView(ctx: StudioCtx, kind: FolderDialog, close: Callback<()>) -> impl IntoView {
    // The link lands in the Studio's project; the dialog (its error, its
    // `close`) only while it is open.
    let tasks = Tasks::here();
    let path = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let projects = LocalResource::new(|| async {
        api::get::<ProjectsResponse>("/api/projects")
            .await
            .map(|r| r.projects)
            .unwrap_or_default()
    });
    let submit_path = move || {
        let dir = path.get_untracked().trim().to_owned();
        if dir.is_empty() {
            return;
        }
        let (base, meta) = link_input(ctx);
        ctx.tasks
            .spawn_then(link_dir(base, meta, dir), move |res| match res {
                Ok((_, p)) => {
                    ctx.project.set(Some(p));
                    if tasks.alive() {
                        close.run(());
                    }
                }
                // The dialog closed meanwhile: the Studio says it.
                Err(e) if tasks.alive() => error.set(Some(e)),
                Err(e) => ctx.notice.set(Some(e)),
            });
    };
    let reference = move |id: String, name: String| {
        // The handoff and the link go through even if the studio is left
        // meanwhile; the draft and the dialog wait for it.
        let (base, meta) = link_input(ctx);
        let work = async move {
            let path = format!("/api/projects/{}/handoff", api::seg(&id));
            match api::get::<HandoffResponse>(&path).await {
                Ok(h) => link_dir(base, meta, h.dir).await,
                Err(e) => Err(api::failure(T::LinkFolderFailed, &e)),
            }
        };
        ctx.tasks.spawn_then(work, move |res| match res {
            Ok((dir, p)) => {
                ctx.project.set(Some(p));
                if !tasks.alive() {
                    return;
                }
                ctx.draft.update(|d| {
                    if !d.trim().is_empty() {
                        d.push_str("\n\n");
                    }
                    d.push_str(&tf(T::ReferenceProjectText, &[&name, &dir]));
                });
                close.run(());
                focus_composer();
            }
            Err(e) if tasks.alive() => error.set(Some(e)),
            Err(e) => ctx.notice.set(Some(e)),
        });
    };
    let title = match kind {
        FolderDialog::Link => t(T::LinkLocalCode),
        FolderDialog::Reference => t(T::ReferenceProject),
    };
    let glyph = if kind == FolderDialog::Link {
        Glyph::Link
    } else {
        Glyph::Projects
    };
    view! {
        <Modal title=title.to_owned() subtitle=t(T::WorkingDirHint).to_owned() glyph=glyph testid="folder-dialog" on_close=close>
            <div class="dialog-body">
                {match kind {
                    FolderDialog::Link => view! {
                        <label class="field">
                            <span>{t(T::FolderPathLabel)}</span>
                            <input class="input mono" data-testid="link-path" placeholder=t(T::FolderPathPlaceholder)
                                prop:value=move || path.get()
                                on:input=live(move |ev| path.set(event_target_value(&ev)))
                                on:keydown=move |ev: web_sys::KeyboardEvent| if ev.key() == "Enter" { submit_path() }/>
                        </label>
                    }.into_any(),
                    FolderDialog::Reference => view! {
                        <div class="reference-list">
                            {move || {
                                let me = ctx.project_id.get_value();
                                projects.get().unwrap_or_default().into_iter().filter(|p| p.id != me).map(|p| {
                                    let (id, name) = (p.id.clone(), p.name.clone());
                                    view! {
                                        <button type="button" class="menu-item" data-testid="reference-item"
                                            on:click=move |_| reference(id.clone(), name.clone())>
                                            {icon(Glyph::Projects)}<span class="mention-label">{p.name.clone()}</span>
                                        </button>
                                    }
                                }).collect_view()
                            }}
                        </div>
                    }.into_any(),
                }}
                {move || error.get().map(|e| view! { <p class="error-text" role="alert">{e}</p> })}
            </div>
            {(kind == FolderDialog::Link).then(|| view! {
                <div class="dialog-foot">
                    <button class="btn" on:click=move |_| close.run(())>{t(T::Cancel)}</button>
                    <button class="btn primary" data-testid="link-submit" on:click=move |_| submit_path()>{icon(Glyph::Link)}{t(T::WorkingDirUse)}</button>
                </div>
            })}
        </Modal>
    }
}

/// Switches the project's design system from the composer; the next run
/// uses it.
#[component]
pub fn DesignSystemSwitch(ctx: StudioCtx) -> impl IntoView {
    let systems = LocalResource::new(|| async {
        api::get::<DesignSystemsResponse>("/api/design-systems")
            .await
            .map(|r| r.design_systems)
            .unwrap_or_default()
    });
    let current = move || {
        ctx.project
            .with(|p| p.as_ref().and_then(|p| p.design_system_id.clone()))
            .unwrap_or_default()
    };
    // The pick's name as shown: WKWebView cuts a select's own text
    // mid-letter (#452, #595), so the name is cut with an ellipsis in
    // `.picker-shown` and the select lies over it, unseen (as on Home).
    let shown = move || {
        let id = current();
        if id.is_empty() {
            return t(T::NoneOption).to_owned();
        }
        systems.with(|l| match l {
            None => t(T::Loading).to_owned(),
            Some(l) => l.iter().find(|s| s.id == id).map_or_else(
                || t(T::NoneOption).to_owned(),
                |s| crate::i18n::rebrand(&s.title).into_owned(),
            ),
        })
    };
    view! {
        <label class="picker ds-switch" data-tip=t(T::DesignSystem) data-tip-pos="top">
            {icon(Glyph::DesignSystem)}
            <span class="picker-shown" aria-hidden="true" data-testid="composer-design-system-shown">{shown}</span>
            <select
                data-testid="composer-design-system"
                aria-label=t(T::DesignSystem)
                title=shown
                prop:value=move || {
                    systems.track();
                    current()
                }
                on:change=live(move |ev| {
                    let v = event_target_value(&ev);
                    let id = Some(v).filter(|v| !v.is_empty());
                    ctx.tasks.spawn(async move {
                        match api::patch::<_, ProjectResponse>(&ctx.base(), &json!({ "designSystemId": id })).await {
                            Ok(r) => ctx.project.set(Some(r.project)),
                            Err(e) => ctx.notice.set(Some(ctx.failed_to(T::DsSwitchFailed, &e))),
                        }
                    });
                })
            >
                <option value="">{t(T::NoneOption)}</option>
                {move || systems.get().unwrap_or_default().into_iter().map(|s| view! {
                    <option value=s.id.clone()>{crate::i18n::rebrand(&s.title).into_owned()}</option>
                }).collect_view()}
            </select>
        </label>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_file_of_a_finished_turn_goes_on_its_done_line_and_nothing_else_does() {
        use crate::chat::{Block, ToolCall};
        let call = |path: &str, name: &str, files: Option<u64>| {
            Block::Tool(ToolCall {
                id: path.to_owned(),
                name: name.to_owned(),
                summary: path.to_owned(),
                path: Some(path.to_owned()),
                result: Some(false),
                files,
                edited: None,
            })
        };
        let turn = |state: TurnState, blocks: Vec<Block>| AssistantTurn {
            state,
            blocks,
            ..AssistantTurn::new()
        };
        let done = TurnState::Succeeded;
        assert_eq!(
            result_file(&turn(done, vec![call("deck.html", "Write", None)])),
            Some(("deck.html".to_owned(), FileOp::Write))
        );
        // Written then edited is one file, written.
        assert_eq!(
            result_file(&turn(
                done,
                vec![call("a.html", "Write", None), call("a.html", "Edit", None)]
            )),
            Some(("a.html".to_owned(), FileOp::Write))
        );
        for (why, t) in [
            (
                "two files",
                turn(
                    done,
                    vec![call("a.html", "Write", None), call("b.css", "Edit", None)],
                ),
            ),
            (
                "a folder row",
                turn(done, vec![call("frames/", "Write", Some(1000))]),
            ),
            (
                "audio plays in the list",
                turn(done, vec![call("voice.mp3", "Write", None)]),
            ),
            (
                "files the engine did not list",
                turn(
                    done,
                    vec![
                        call("a.html", "Write", None),
                        call("", crate::chat::MORE_FILES_TOOL, Some(3)),
                    ],
                ),
            ),
            (
                "still running",
                turn(TurnState::Running, vec![call("a.html", "Write", None)]),
            ),
            (
                "failed",
                turn(TurnState::Failed, vec![call("a.html", "Write", None)]),
            ),
            (
                "stopped",
                turn(TurnState::Canceled, vec![call("a.html", "Write", None)]),
            ),
            ("no file", turn(done, vec![])),
        ] {
            assert_eq!(result_file(&t), None, "{why}");
        }
        // Several files: the page, even listed last, has its View on the
        // Done line; one file has its Open there instead.
        let many = turn(
            done,
            vec![
                call("styles.css", "Write", None),
                call("app.js", "Write", None),
                call("a.png", "Write", None),
                call("b.png", "Write", None),
                call("c.png", "Write", None),
                call("index.html", "Write", None),
            ],
        );
        assert_eq!(result_page(&many), Some("index.html".to_owned()));
        assert_eq!(
            result_page(&turn(done, vec![call("deck.html", "Write", None)])),
            None
        );
        assert_eq!(
            result_page(&turn(
                TurnState::Running,
                vec![call("a.css", "Write", None), call("a.html", "Write", None)]
            )),
            None
        );
    }

    #[test]
    fn counts_are_files_not_rows() {
        use crate::chat::{Block, ToolCall};
        let row = |path: &str, name: &str, files: Option<u64>| {
            Block::Tool(ToolCall {
                id: path.to_owned(),
                name: name.to_owned(),
                summary: path.to_owned(),
                path: Some(path.to_owned()),
                result: Some(false),
                files,
                edited: None,
            })
        };
        let mut blocks = vec![
            row("clip.mp4", "Write", None),
            row("notes.md", "Edit", None),
        ];
        blocks.extend((0..3).map(|i| row(&format!("f{i}.txt"), "Edit", None)));
        // Past the rows shown: a folder of 1000 frames.
        blocks.push(row("frames/", "Write", Some(1000)));
        let turn = AssistantTurn {
            blocks,
            ..AssistantTurn::new()
        };
        assert_eq!(file_counts(&turn, &turn.file_ops()), (1001, 4, 1001));
    }

    #[test]
    fn counts_take_in_the_files_not_listed() {
        use crate::chat::{Block, ToolCall};
        // 50 new rows, then the engine's `+10 more` of which 6 are edited.
        let mut blocks: Vec<Block> = (0..50)
            .map(|i| {
                let path = format!("d{i}/a.txt");
                Block::Tool(ToolCall {
                    id: path.clone(),
                    name: "Write".to_owned(),
                    summary: path.clone(),
                    path: Some(path),
                    result: Some(false),
                    files: None,
                    edited: None,
                })
            })
            .collect();
        blocks.push(Block::Tool(ToolCall {
            id: "turn-file-more".to_owned(),
            name: crate::chat::MORE_FILES_TOOL.to_owned(),
            summary: "+10 more".to_owned(),
            path: None,
            result: Some(false),
            files: Some(10),
            edited: Some(6),
        }));
        let turn = AssistantTurn {
            blocks,
            ..AssistantTurn::new()
        };
        let (writes, edits, _) = file_counts(&turn, &turn.file_ops());
        assert_eq!((writes, edits), (54, 6));
        assert_eq!(writes + edits, turn.files_count(), "as the Done line");
    }

    #[test]
    fn one_more_line_at_a_time() {
        // 46 files in hidden rows and 70 files never listed.
        assert_eq!(
            more_line(46, 70, false),
            MoreLine {
                button: Some("+116 more".into()),
                note: None
            }
        );
        assert_eq!(
            more_line(46, 70, true),
            MoreLine {
                button: Some(t(T::TemplatesShowFewer).to_owned()),
                note: Some("+70 more files not listed".into())
            }
        );
        assert_eq!(
            more_line(6, 0, false),
            MoreLine {
                button: Some("+6 more".into()),
                note: None
            }
        );
        assert_eq!(
            more_line(0, 0, false),
            MoreLine {
                button: None,
                note: None
            }
        );
    }
}
