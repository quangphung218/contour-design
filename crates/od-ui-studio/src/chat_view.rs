//! Chat pane: conversations, message list, assistant blocks, question
//! forms, and the composer with its queue, plan pill and comment chips.

use super::Shell;
use super::composer::{
    ContextChips, FilePicker, MentionArea, ModelPicker, PlusMenu, Sources, UploadState, UploadTray,
    admit, upload_all,
};
use super::follow::{JumpToLatest, StickToBottom};
use super::icons::{Glyph, icon};
use super::lib_ui::{MoreMenu, menu_item};
use super::preview_comments::comment_label;
use super::preview_tools::DeliverableWarning;
use super::studio::{StudioCtx, StudioPhase, conversation_title, main_conversations};
use super::tasks::{Tasks, live};
use crate::chat::{
    AssistantTurn, Block, Step, TodoStatus, ToolCall, TurnLayout, plan_progress, run_time_ms,
};
use crate::guide::{
    Activity, FailCause, FixStep, Followup, NextStep, PageLint, PageLintSlot, RunPhase, activity,
    elapsed, fail_cause, last_file, next_steps, run_phase, stopped_by_quit, written_page,
};
use crate::i18n::{T, t, tf};
use crate::markdown;
use crate::mention::{self, Outgoing};
use crate::question_form::{
    self, Answers, Question, QuestionForm, QuestionKind, Segment, format_answers, missing_required,
};
use crate::workspace::{QueueHold, move_item};
use leptos::prelude::*;
use od_contracts::{CommentStatus, LintResponse};
use send_wrapper::SendWrapper;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;

/// One row of the transcript.
#[derive(Clone)]
pub struct ChatItem {
    pub id: String,
    pub kind: ItemKind,
    /// Files sent with a user message (`attachments`), for a retry.
    pub attachments: Vec<String>,
    /// The request of a prepared turn (one a button wrote, see
    /// `StudioCtx::send_prepared`), for a retry; `None` for a message the
    /// user wrote. The chat may show a name instead (Save as skill).
    pub sent: Option<String>,
}

/// What a retry of a user message sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Retry {
    /// The user's own message, again with its files (the Send path).
    Own { text: String, files: Vec<String> },
    /// A prepared turn: the same request, with none of the user's draft,
    /// and the name it showed when that is not the request.
    Prepared { text: String, shown: Option<String> },
}

#[derive(Clone)]
pub enum ItemKind {
    User(String),
    Assistant(RwSignal<AssistantTurn>),
}

impl ChatItem {
    pub fn user(id: String, text: String) -> Self {
        Self {
            id,
            kind: ItemKind::User(text),
            attachments: Vec::new(),
            sent: None,
        }
    }

    #[must_use]
    pub fn with_attachments(mut self, attachments: Vec<String>) -> Self {
        self.attachments = attachments;
        self
    }

    #[must_use]
    pub fn with_sent(mut self, sent: Option<String>) -> Self {
        self.sent = sent;
        self
    }

    /// What a retry of this user message sends.
    #[must_use]
    pub fn retry(&self) -> Option<Retry> {
        let ItemKind::User(text) = &self.kind else {
            return None;
        };
        Some(match &self.sent {
            Some(sent) => Retry::Prepared {
                text: sent.clone(),
                shown: (text != sent).then(|| text.clone()),
            },
            None => Retry::Own {
                text: text.clone(),
                files: self.attachments.clone(),
            },
        })
    }

    pub fn assistant(id: String, turn: RwSignal<AssistantTurn>) -> Self {
        Self {
            id,
            kind: ItemKind::Assistant(turn),
            attachments: Vec::new(),
            sent: None,
        }
    }
}

/// Uploads the composer's staged files; a project deleted meanwhile is
/// marked gone by the upload's answer (QA-076).
fn upload_staged(ctx: StudioCtx) {
    upload_all(
        ctx.tasks,
        ctx.base(),
        ctx.chat.uploads,
        ctx.tools.attachments,
    );
}

/// One row of the chat as the skill loop reads it ([`SkillLoop`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum LoopRow {
    /// A user message; `sent`: a prepared turn's request.
    Asked { sent: Option<String> },
    /// An assistant turn; `only_skill`: it wrote files only in
    /// `generated-skill/` (`toolbox::wrote_only_a_skill`).
    Turn {
        run_id: Option<String>,
        succeeded: bool,
        only_skill: bool,
    },
}

/// The chat's rows, read (and tracked) from `items`. A keep turn's row
/// (#602) is no agent's turn: left out.
fn loop_rows(items: &[ChatItem]) -> Vec<LoopRow> {
    items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::User(_) => Some(LoopRow::Asked {
                sent: i.sent.clone(),
            }),
            ItemKind::Assistant(turn) => turn.with(|t| {
                t.keep.is_none().then(|| LoopRow::Turn {
                    run_id: t.run_id.clone(),
                    succeeded: t.state == crate::chat::TurnState::Succeeded,
                    only_skill: crate::toolbox::wrote_only_a_skill(&t.touched_files()),
                })
            }),
        })
        .collect()
}

/// What the chat says of "Save as skill".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SkillLoop {
    /// Succeeded turns other than Save as skill ones.
    succeeded: usize,
    /// The runs of the Save as skill turns that succeeded.
    saved_runs: Vec<String>,
}

impl SkillLoop {
    /// A turn is a Save as skill one when the message before it sent that
    /// request (`toolbox::is_skill_request`), or it wrote only the skill.
    fn of(rows: &[LoopRow]) -> Self {
        let mut out = Self::default();
        let mut asked_skill = false;
        for row in rows {
            match row {
                LoopRow::Asked { sent } => {
                    asked_skill = sent
                        .as_deref()
                        .is_some_and(crate::toolbox::is_skill_request);
                }
                LoopRow::Turn {
                    run_id,
                    succeeded,
                    only_skill,
                } => {
                    if !succeeded {
                        continue;
                    }
                    if asked_skill || *only_skill {
                        out.saved_runs.extend(run_id.clone());
                    } else {
                        out.succeeded += 1;
                    }
                }
            }
        }
        out
    }
}

/// The Save as skill runs of this Studio's chat and, for each run that
/// ran here, the skills that came into the list after it
/// ([`reload_skills_after`]); for [`SavedSkillActions`] and the project's
/// "saved" mark.
#[derive(Clone, Copy)]
struct SavedSkills {
    runs: Memo<Vec<String>>,
    /// Per run seen live here: `None` until the list loaded again after
    /// it, then the ids that came in. A run not here (the chat loaded) is
    /// told by the files it wrote.
    added: RwSignal<Vec<(String, Option<Vec<String>>)>>,
}

impl SavedSkills {
    /// The skill turn `t` installed, if it is a Save as skill turn and
    /// the skill is Personal and still listed; tracked. None while the
    /// list loads again after a run of this Studio, so a skill of the same
    /// name listed before does not show meanwhile.
    fn of(self, sources: Sources, t: &AssistantTurn) -> Option<String> {
        let run = t.run_id.as_ref()?;
        if t.state != crate::chat::TurnState::Succeeded || !self.runs.with(|r| r.contains(run)) {
            return None;
        }
        let written = crate::toolbox::written_skill_ids(&t.touched_files());
        self.added.with(|a| {
            let added = match a.iter().find(|(r, _)| r == run) {
                Some((_, None)) => return None,
                Some((_, Some(ids))) => Some(ids.as_slice()),
                None => None,
            };
            saved_skill_id(added, &written, |id| sources.listed_personal_skill(id))
        })
    }

    /// Run `run` is live in this Studio: its skill waits for the list.
    fn live(self, run: &str) {
        if !self
            .added
            .with_untracked(|a| a.iter().any(|(r, _)| r == run))
        {
            self.added.update(|a| a.push((run.to_owned(), None)));
        }
    }

    /// The ids that came in after `run`; `None` when they cannot be told
    /// (the list did not load), so the files it wrote tell its skill.
    fn landed(self, run: &str, ids: Option<Vec<String>>) {
        self.added.update(|a| match ids {
            Some(ids) => match a.iter_mut().find(|(r, _)| r == run) {
                Some(e) => e.1 = Some(ids),
                None => a.push((run.to_owned(), Some(ids))),
            },
            None => a.retain(|(r, _)| r != run),
        });
    }
}

/// Whether a Save as skill turn of this chat installed its skill
/// ([`SavedSkills::of`]): the chip stays away then, not after a turn that
/// ended without one.
#[derive(Clone, Copy)]
struct SkillInstalled(Memo<bool>);

/// Which skill a Save as skill turn installed. In the Studio it ran in,
/// one that came into the list after it (`added`), so a skill renamed
/// without a Write (`mv`, `sed`) is still the right one and a turn that
/// installed nothing shows none; of those, one it wrote comes first. When the
/// list did not load again after it (`added` is `None`: a reload), the
/// last one it wrote. Only Personal skills count (`personal` gives the
/// listed id), never a bundled one of the same name.
fn saved_skill_id(
    added: Option<&[String]>,
    written: &[String],
    personal: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let Some(added) = added else {
        return written.iter().rev().find_map(|id| personal(id));
    };
    let wrote = |id: &str| {
        let key = od_contracts::name_key(id);
        written.iter().any(|w| od_contracts::name_key(w) == key)
    };
    added
        .iter()
        .rev()
        .filter(|id| wrote(id))
        .chain(added.iter().rev())
        .find_map(|id| personal(id))
}

/// `localStorage` key: the user dismissed the "Save as skill" chip of
/// this project's next-step card, when it was a chip with a ×; it now
/// waits behind `⋯`, and stays away for those who dismissed it.
fn skill_chip_key(project: &str) -> String {
    format!("od.skillChipDismissed.{project}")
}

fn skill_chip_dismissed(project: &str) -> bool {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(&skill_chip_key(project)).ok().flatten())
        .is_some()
}

/// `localStorage` key: a Save as skill turn of this project installed its
/// skill (in any of its conversations). The chip then stays away in all
/// of them, as a dismissed one does.
fn skill_saved_key(project: &str) -> String {
    format!("od.skillSaved.{project}")
}

fn skill_saved(project: &str) -> bool {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(&skill_saved_key(project)).ok().flatten())
        .is_some()
}

fn mark_skill_saved(project: &str) {
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.set_item(&skill_saved_key(project), "1");
    }
}

/// After a Save as skill turn `run` succeeds: the skill list again, so
/// `@`, the suggestions and the turn's actions ([`SavedSkillActions`]) of
/// this Studio offer the new skill, and the ids that came in go to
/// [`SavedSkills`]. Leaving the Studio first drops it (UI only).
fn reload_skills_after(run: String, sources: Sources, saved: SavedSkills, tasks: Tasks) {
    let before = sources.skill_ids_untracked();
    tasks.spawn_then(super::composer::fetch_skills(), move |rows| {
        let Some(rows) = rows else {
            saved.landed(&run, None);
            return;
        };
        // Before the first load came there is nothing to tell new from.
        let added = before.map(|before| {
            rows.iter()
                .filter(|r| !before.contains(&r.candidate.id))
                .map(|r| r.candidate.id.clone())
                .collect()
        });
        saved.landed(&run, added);
        sources.set_skills(rows);
    });
}

#[component]
pub fn ChatPane(ctx: StudioCtx) -> impl IntoView {
    let shell = Shell::get();
    provide_context(LiveLineInView(RwSignal::new(false)));
    // The turns marked for Compare (#620), per chat shown.
    provide_context(super::turn_card::TurnMarks::new(ctx));
    let draft = ctx.draft;
    let list_ref = NodeRef::<leptos::html::Div>::new();
    let follow = StickToBottom::new(list_ref);

    // Keep the newest output in view while streaming, and once the run
    // ends (the next steps under the last turn show only then), unless the
    // reader scrolled up the transcript. A new last item (a message sent,
    // a conversation opened) goes to the end, except one the queue sent on
    // its own while the reader was up the transcript.
    Effect::new(move |prev: Option<Option<String>>| {
        let last = ctx.items.with(|items| {
            if let Some(ItemKind::Assistant(turn)) = items.last().map(|i| &i.kind) {
                turn.track();
            }
            items.last().map(|i| i.id.clone())
        });
        ctx.live_run.track();
        list_ref.track();
        let dequeued = last.is_some() && ctx.dequeued.with_value(|d| *d == last);
        follow.changed(!dequeued && prev.is_none_or(|p| p != last));
        last
    });

    let open_page = super::leave_guard::use_open_after_click();
    let to_mcp = Callback::new(move |()| open_page("/integrations"));
    let send = move || {
        if ctx
            .chat
            .uploads
            .with_untracked(|u| u.iter().any(|x| x.state == UploadState::Uploading))
        {
            return;
        }
        let text = draft.get_untracked();
        if text.trim().is_empty() {
            if untrack(|| ctx.has_attached()) {
                ctx.send(t(T::SendAttachedOnly).to_owned(), shell);
            }
            return;
        }
        match mention::outgoing(&text) {
            Outgoing::OpenMcpSettings => {
                draft.set(String::new());
                to_mcp.run(());
            }
            Outgoing::Send(text) => {
                ctx.chat.sent.set_value(true);
                draft.set(String::new());
                // While a run is going this queues the message.
                ctx.send(text, shell);
            }
        }
    };
    let send_key = send;
    let send_chip = send;
    let sources = Sources::load();
    let pick_files = RwSignal::new(0u32);
    let stage_files = Callback::new(move |files: Vec<web_sys::File>| {
        let (items, notice) = admit(files);
        if let Some(n) = notice {
            ctx.notice.set(Some(n));
        }
        if items.is_empty() {
            return;
        }
        ctx.chat.uploads.update(|u| u.extend(items));
        upload_staged(ctx);
    });
    let retry_upload = Callback::new(move |_id: String| upload_staged(ctx));
    let mention_files = Signal::derive(move || {
        ctx.files
            .with(|f| f.iter().map(|f| f.path.clone()).collect::<Vec<_>>())
    });
    let uploading = move || {
        ctx.chat
            .uploads
            .with(|u| u.iter().any(|x| x.state == UploadState::Uploading))
    };
    provide_context(sources);
    let saved = SavedSkills {
        runs: Memo::new(move |_| {
            ctx.items
                .with(|items| SkillLoop::of(&loop_rows(items)).saved_runs)
        }),
        added: RwSignal::new(Vec::new()),
    };
    provide_context(saved);
    // A Save as skill turn that installed its skill, live or in the chat
    // loaded: the project has it, so none of its conversations offers the
    // chip again. A turn that ended without one leaves the chip.
    let saved_here = Memo::new(move |_| {
        ctx.items.with(|items| {
            items.iter().any(|i| match &i.kind {
                ItemKind::Assistant(turn) => turn.with(|t| saved.of(sources, t).is_some()),
                ItemKind::User(_) => false,
            })
        })
    });
    provide_context(SkillInstalled(saved_here));
    Effect::new(move |_| {
        if saved_here.get() {
            mark_skill_saved(&ctx.project_id.get_value());
        }
    });
    // A Save as skill turn that ended well: load the skills again.
    let pane_tasks = Tasks::here();
    Effect::new(move |prev: Option<Option<String>>| {
        let now = ctx.live_run.get();
        if let Some(run) = &now {
            saved.live(run);
        }
        if let Some(Some(ended)) = prev
            && now.as_ref() != Some(&ended)
        {
            if saved.runs.with_untracked(|r| r.contains(&ended)) {
                reload_skills_after(ended, sources, saved, pane_tasks);
            } else {
                saved.landed(&ended, None);
            }
        }
        now
    });
    // "Quote": text selected in the transcript goes into the composer.
    let quote = RwSignal::new(None::<(f64, f64, String)>);
    let read_selection = move || {
        let sel = web_sys::window().and_then(|w| w.get_selection().ok().flatten());
        let picked = sel.and_then(|sel| {
            let text: String = sel.to_string().into();
            let text = text.trim().to_owned();
            if text.is_empty() || sel.range_count() == 0 {
                return None;
            }
            let inside = sel
                .anchor_node()
                .and_then(|n| n.parent_element())
                .and_then(|e| e.closest(".msg").ok().flatten())
                .is_some();
            let rect = sel.get_range_at(0).ok()?.get_bounding_client_rect();
            inside.then(|| (rect.left(), rect.top(), text))
        });
        quote.set(picked);
    };

    // Track C2: library assets are copied into the project and attached.
    let import_library = Callback::new(move |assets: Vec<super::library_picker::LibraryAsset>| {
        let project = ctx.project_id.get_value();
        ctx.tasks.spawn(async move {
            match super::library_picker::apply_to_project(&project, &assets).await {
                Ok(paths) => ctx
                    .tools
                    .attachments
                    .update(|a| crate::workspace::add_missing(a, paths)),
                Err(e) => ctx.notice.set(Some(e)),
            }
        });
    });
    view! {
        <section class="chat" aria-label=t(T::Chat)>
            <ConversationBar ctx=ctx/>
            <div
                class="messages"
                node_ref=list_ref
                data-testid="messages"
                on:mouseup=move |_| read_selection()
                on:keyup=move |_| read_selection()
                on:wheel=move |ev| follow.on_wheel(&ev)
                on:scroll=move |_| {
                    quote.set(None);
                    follow.on_scroll();
                }
            >
                {move || {
                    // A missing project in words, not "Not found (HTTP 404)";
                    // one that does not exist will not load on a retry.
                    let (text, retry) = match ctx.phase.get() {
                        StudioPhase::Failed(e) => (e, true),
                        StudioPhase::Gone => (t(T::ProjectGone).to_owned(), false),
                        StudioPhase::Loading | StudioPhase::Ready => return None,
                    };
                    Some(view! {
                    <div class="msg-error load-error" role="alert" data-testid="load-error">
                        {icon(Glyph::Warning)}
                        <div class="load-error-body">
                            <strong>{t(T::ProjectLoadFailed)}</strong>
                            <span>{text}</span>
                            <div class="row">
                                {retry.then(|| view! {
                                    <button class="btn small" data-testid="load-retry" on:click=move |_| {
                                        ctx.tasks.spawn(ctx.load(shell));
                                    }>{icon(Glyph::Refresh)}{t(T::NextRetry)}</button>
                                })}
                                <a class="btn small ghost" href="/projects">{icon(Glyph::Projects)}{t(T::AllProjects)}</a>
                            </div>
                        </div>
                    </div>
                    })
                }}
                <For
                    each=move || ctx.items.get()
                    key=|item| item.id.clone()
                    children=move |item| match item.kind {
                        ItemKind::User(text) => view! { <UserBubble text=text/> }.into_any(),
                        // A keep turn (#602): one row, no agent output.
                        ItemKind::Assistant(turn) if turn.with_untracked(|t| t.keep.is_some()) => {
                            view! { <super::keep_row::KeepRow turn=turn/> }.into_any()
                        }
                        ItemKind::Assistant(turn) => {
                            let id = item.id.clone();
                            let id_last = item.id.clone();
                            // A form can be answered only on the latest turn.
                            let is_last = Signal::derive(move || {
                                ctx.items.with(|items| items.last().is_some_and(|i| i.id == id_last))
                            });
                            view! { <AssistantView turn=turn is_last=is_last item_id=id/> }.into_any()
                        }
                    }
                />
                <Show when=move || ctx.items.with(Vec::is_empty) && !ctx.phase.with(StudioPhase::unusable)>
                    <div class="empty-state compact chat-empty" data-testid="chat-empty">
                        <span class="empty-icon">{icon(Glyph::Chat)}</span>
                        <strong>{t(T::DescribeChangeTitle)}</strong>
                        <p>{t(T::DescribeChange)}</p>
                        <div class="starter-prompts">
                            {[T::StarterLanding, T::StarterDashboard, T::StarterDeck]
                                .into_iter()
                                .map(|key| view! {
                                    <button class="chip" data-testid="starter-prompt" on:click=move |_| {
                                        draft.update(|d| *d = crate::chat::seed_draft(d, t(key)));
                                        focus_composer();
                                    }>{icon(Glyph::Sparkle)}{t(key)}</button>
                                })
                                .collect_view()}
                        </div>
                    </div>
                </Show>
                <JumpToLatest follow=follow composer="[data-testid=composer]"/>
            </div>
            {move || quote.get().map(|(x, y, text)| view! {
                <button
                    class="btn small quote-btn"
                    data-testid="quote-selection"
                    style=format!("left:{x:.0}px;top:{:.0}px", (y - 36.0).max(4.0))
                    on:mousedown=|ev| ev.prevent_default()
                    on:click=move |_| {
                        let quoted: String = text.lines().map(|l| format!("> {l}\n")).collect();
                        draft.update(|d| {
                            if !d.trim().is_empty() {
                                d.push_str("\n\n");
                            }
                            d.push_str(&quoted);
                            d.push('\n');
                        });
                        if let Some(sel) = web_sys::window().and_then(|w| w.get_selection().ok().flatten()) {
                            let _ = sel.remove_all_ranges();
                        }
                        quote.set(None);
                        focus_composer();
                    }
                >
                    {icon(Glyph::Comment)}{t(T::QuoteSelection)}
                </button>
            })}
            <PlanPill ctx=ctx/>
            <QueueStack ctx=ctx/>
            <CommentChips ctx=ctx send=Callback::new(move |()| send_chip())/>
            <ContextChips context=ctx.chat.context draft=draft/>
            <UploadTray
                uploads=ctx.chat.uploads
                ready=ctx.tools.attachments
                base=Signal::derive(move || Some(ctx.base()))
                on_retry=retry_upload
            />
            <DeliverableWarning ctx=ctx/>
            <super::agent_w3::AskModeWarning/>
            <super::turn_card::CompareMarked/>
            <div class="composer">
                <MentionArea
                    draft=draft
                    class="composer-input"
                    testid="composer"
                    aria_label=t(T::Chat)
                    placeholder=Signal::derive(|| t(T::ComposerPlaceholder).to_owned())
                    rows=3
                    sources=sources
                    files=mention_files
                    context=ctx.chat.context
                    on_file=Callback::new(move |path: String| {
                        ctx.tools.attachments.update(|a| crate::workspace::add_missing(a, vec![path]));
                    })
                    on_submit=Callback::new(move |()| send_key())
                    on_files=stage_files
                    on_mcp_settings=to_mcp
                    on_notice=Callback::new(move |m: String| ctx.notice.set(Some(m)))
                    on_library=import_library
                    disabled=Signal::derive(move || ctx.phase.with(StudioPhase::unusable))
                />
                <FilePicker trigger=pick_files on_files=stage_files/>
                <div class="composer-actions">
                    <PlusMenu
                        sources=sources
                        context=ctx.chat.context
                        draft=draft
                        on_attach=Callback::new(move |()| pick_files.update(|n| *n += 1))
                        up=true
                        toolbox=true
                        on_library=import_library
                    >
                        <super::chat_ops::ContextFolders ctx=ctx/>
                        <super::chat_ops::SaveAsSkill ctx=ctx/>
                    </PlusMenu>
                    // The mode of the next message, so beside Send (#566).
                    <super::agent_w3::ModePicker ctx=ctx/>
                    <ModelPicker up=true/>
                    <super::chat_ops::DesignSystemSwitch ctx=ctx/>
                    <Show when=move || ctx.live_run.get().is_some()>
                        <button class="btn small ghost danger" data-testid="stop" aria-label=t(T::Stop) on:click=move |_| ctx.cancel()>
                            {icon(Glyph::Stop)}
                            <span class="btn-label">{t(T::Stop)}</span>
                        </button>
                    </Show>
                    <span class="spacer"></span>
                    {move || {
                        let live = ctx.live_run.get().is_some();
                        let label = if live { t(T::Queue) } else { t(T::Send) };
                        view! {
                            <button
                                class=if live { "btn small send-btn is-queue" } else { "btn small primary send-btn" }
                                data-testid="send"
                                aria-label=label
                                disabled=move || (draft.with(|d| d.trim().is_empty()) && !ctx.has_attached()) || uploading() || ctx.phase.with(StudioPhase::unusable)
                                on:click=move |_| send()
                            >
                                {icon(if live { Glyph::Queue } else { Glyph::Send })}
                                <span class="btn-label">{label}</span>
                            </button>
                        }
                    }}
                </div>
            </div>
            <super::chat_ops::ChatResizer ctx=ctx/>
        </section>
    }
}

#[component]
fn ConversationBar(ctx: StudioCtx) -> impl IntoView {
    let memory_open = RwSignal::new(false);
    view! {
        <div class="pane-head conversation-bar">
            <span class="conversation-ico">{icon(Glyph::Chat)}</span>
            // Which project this is first; the conversation under it.
            <div class="conversation-names">
                // Only once the project is there: an empty heading says nothing.
                {move || ctx.project.with(|p| p.as_ref().map(|p| p.name.clone())).map(|name| view! {
                    <h1 class="studio-project" data-testid="studio-project-name" title=name.clone()>{name.clone()}</h1>
                })}
                <select
                    class="conversation-select"
                    data-testid="conversation"
                    aria-label=t(T::Conversation)
                    disabled=move || ctx.live_run.get().is_some()
                    on:change=live(move |ev| {
                        let id = event_target_value(&ev);
                        ctx.tasks.spawn(ctx.open_conversation(id));
                    })
                >
                    {move || {
                        let current = ctx.conversation_id.get();
                        let side = ctx.side.conversation_id.get();
                        let list = ctx.conversations.get();
                        main_conversations(&list, side.as_deref())
                            .into_iter()
                            .map(|(c, n)| {
                                let selected = current.as_deref() == Some(c.id.as_str());
                                view! {
                                    <option value=c.id.clone() selected=selected>{conversation_title(c, n)}</option>
                                }
                            })
                            .collect_view()
                    }}
                </select>
            </div>
            <button
                class="icon-btn"
                aria-label=t(T::NewConversation)
                data-tip=t(T::NewConversation)
                data-tip-pos="left"
                data-testid="new-conversation"
                disabled=move || ctx.live_run.get().is_some()
                on:click=move |_| ctx.new_conversation(None)
            >
                {icon(Glyph::Add)}
            </button>
            // One ⋯ for the rest (#566); the memory it opens sits here, out
            // of the menu, so closing the menu keeps what is typed in it.
            <super::chat_ops::ConversationMenu ctx=ctx memory_open=memory_open/>
            <super::agent_w3::MemoryPanel ctx=ctx open=memory_open/>
        </div>
    }
}

/// Whether the live turn's process line is on screen. The process line is
/// where a run shows its progress; the plan pill stands in for it only
/// while it is scrolled out of view, so the run's progress shows once.
#[derive(Clone, Copy)]
struct LiveLineInView(RwSignal<bool>);

/// "Step N/M" over the composer while the agent works through a plan and
/// the turn's own process line is out of view.
#[component]
fn PlanPill(ctx: StudioCtx) -> impl IntoView {
    let in_view = expect_context::<LiveLineInView>().0;
    move || {
        ctx.live_run.get()?;
        if in_view.get() {
            return None;
        }
        let turn = ctx.items.with(|items| {
            items.iter().rev().find_map(|i| match &i.kind {
                ItemKind::Assistant(t) => Some(*t),
                ItemKind::User(_) => None,
            })
        })?;
        turn.with(|tn| {
            let (n, m, step) = plan_progress(&tn.todos)?;
            Some(view! {
                <div class="plan-pill" data-testid="plan-pill" role="status">
                    <span class="spinner"></span>
                    <strong>{tf(T::StepOf, &[&n.to_string(), &m.to_string()])}</strong>
                    <span class="muted">{step.active_form.clone()}</span>
                </div>
            })
        })
    }
}

#[component]
fn QueueStack(ctx: StudioCtx) -> impl IntoView {
    let shell = Shell::get();
    let editing = RwSignal::new(None::<String>);
    let dragging = RwSignal::new(None::<usize>);
    move || {
        let queue = ctx.queue.get();
        if queue.is_empty() {
            return None;
        }
        let n = queue.len();
        let can_steer = ctx.can_steer(shell);
        // After a Stop (or Contour going away) the queue waits for the user
        // instead of starting a run on its own (UI-003), even while a
        // message sent past it runs.
        let hold = ctx.queue_held.get();
        let held = hold.is_some();
        let title = if let Some(why) = hold {
            let hint = match why {
                QueueHold::Stopped => T::QueueHeldHint,
                QueueHold::LinkLost => T::QueueHeldLinkHint,
            };
            view! {
                <span class="queue-title" data-testid="queue-held">
                    {icon(Glyph::Queue)}
                    <strong>{if n == 1 { t(T::QueueWaitingOne).to_owned() } else { tf(T::QueueWaitingMany, &[&n.to_string()]) }}</strong>
                    <span class="subtle" data-testid="queue-held-hint">{t(hint)}</span>
                    <span class="queue-held-actions">
                        <button class="btn small primary" data-testid="queue-send" on:click=move |_| ctx.release_queue(shell)>
                            {icon(Glyph::Send)}{t(T::Send)}
                        </button>
                        <button class="btn small" data-testid="queue-discard" on:click=move |_| ctx.discard_queue()>
                            {t(T::Discard)}
                        </button>
                    </span>
                </span>
            }
            .into_any()
        } else {
            view! {
                <span class="queue-title">{icon(Glyph::Queue)}<strong>{t(T::Queued)}</strong><span class="subtle">{t(T::QueuedHint)}</span></span>
            }
            .into_any()
        };
        Some(view! {
            <div class="queue" class:held=held data-testid="queue" aria-label=t(T::Queued)>
                {title}
                {queue
                    .into_iter()
                    .enumerate()
                    .map(|(i, q)| {
                        let id = q.id.clone();
                        let (id_edit, id_save, id_del, id_steer) = (id.clone(), id.clone(), id.clone(), id.clone());
                        let is_editing = editing.get_untracked().as_deref() == Some(id.as_str());
                        view! {
                            <div
                                class="queued"
                                data-testid="queued"
                                draggable="true"
                                on:dragstart=move |_| dragging.set(Some(i))
                                on:dragover=|ev| ev.prevent_default()
                                on:drop=move |ev| {
                                    ev.prevent_default();
                                    if let Some(from) = dragging.get_untracked() {
                                        ctx.queue.update(|q| move_item(q, from, i));
                                    }
                                    dragging.set(None);
                                }
                            >
                                {if is_editing {
                                    view! {
                                        <textarea
                                            class="input"
                                            rows="2"
                                            prop:value=q.text.clone()
                                            on:change=live(move |ev| {
                                                let text = event_target_value(&ev);
                                                ctx.queue.update(|q| {
                                                    if let Some(item) = q.iter_mut().find(|x| x.id == id_save) {
                                                        item.text = text;
                                                    }
                                                });
                                                editing.set(None);
                                            })
                                        ></textarea>
                                    }.into_any()
                                } else {
                                    view! { <span class="queued-text">{q.text.clone()}</span> }.into_any()
                                }}
                                <div class="queued-actions">
                                    <button class="icon-btn small" data-tip=t(T::MoveUp) aria-label=t(T::MoveUp) disabled=i == 0
                                        on:click=move |_| ctx.queue.update(|q| move_item(q, i, i.saturating_sub(1)))>{icon(Glyph::ChevronUp)}</button>
                                    <button class="icon-btn small" data-tip=t(T::MoveDown) aria-label=t(T::MoveDown) disabled=i + 1 == n
                                        on:click=move |_| ctx.queue.update(|q| move_item(q, i, i + 1))>{icon(Glyph::ChevronDown)}</button>
                                    <button class="icon-btn small" data-tip=t(T::Edit) aria-label=t(T::Edit)
                                        on:click=move |_| editing.set(Some(id_edit.clone()))>{icon(Glyph::Rename)}</button>
                                    {can_steer.then(|| view! {
                                        <button class="btn small" title=t(T::SteerHint) data-testid="steer"
                                            on:click=move |_| ctx.steer(id_steer.clone())>{icon(Glyph::ArrowRight)}{t(T::Steer)}</button>
                                    })}
                                    <button class="icon-btn small danger" data-tip=t(T::Delete) data-tip-pos="left" aria-label=t(T::Delete)
                                        on:click=move |_| ctx.drop_queued(&id_del)>{icon(Glyph::Close)}</button>
                                </div>
                            </div>
                        }
                    })
                    .collect_view()}
            </div>
        })
    }
}

/// Comments that go with the next message: a line that says so, with the
/// composer's own Send (or Queue while a run goes), then a chip per comment.
#[component]
fn CommentChips(ctx: StudioCtx, send: Callback<()>) -> impl IntoView {
    let uploading = move || {
        ctx.chat
            .uploads
            .with(|u| u.iter().any(|x| x.state == UploadState::Uploading))
    };
    move || {
        let attached: Vec<_> = ctx.comments.with(|c| {
            c.iter()
                .filter(|c| c.status == CommentStatus::Attached)
                .cloned()
                .collect()
        });
        if attached.is_empty() {
            return None;
        }
        let n = attached.len();
        let goes = if n == 1 {
            t(T::CommentsGoNextOne).to_owned()
        } else {
            tf(T::CommentsGoNextMany, &[&n.to_string()])
        };
        Some(view! {
            <div class="comment-chips" aria-label=t(T::CommentsAttached)>
                <div class="comment-chips-head" data-testid="comment-chips-head">
                    {icon(Glyph::Comment)}
                    <span>{goes}</span>
                    {move || {
                        let live = ctx.live_run.get().is_some();
                        view! {
                            <button
                                type="button"
                                class="btn small ghost"
                                data-testid="comment-chips-send"
                                disabled=move || uploading() || ctx.phase.with(StudioPhase::unusable)
                                on:click=move |_| send.run(())
                            >
                                {icon(if live { Glyph::Queue } else { Glyph::Send })}
                                {if live { t(T::Queue) } else { t(T::Send) }}
                            </button>
                        }
                    }}
                </div>
                {attached
                    .into_iter()
                    .map(|c| {
                        let id = c.id.clone();
                        view! {
                            <span class="chip comment-chip" data-testid="comment-chip" title=c.file_path.clone()>
                                {icon(Glyph::Comment)}
                                // The colon stays with the label: the chip's gap
                                // would put a space before it ("h1 :").
                                <strong>{format!("{}:", comment_label(&c))}</strong>
                                // Its own span: a flex box draws no ellipsis (#595).
                                <span class="truncate">{c.note.clone()}</span>
                                <button
                                    class="chip-x"
                                    title=t(T::Detach)
                                    aria-label=t(T::Detach)
                                    on:click=move |_| ctx.set_comment_status(&id, CommentStatus::Open)
                                >
                                    {icon(Glyph::Close)}
                                </button>
                            </span>
                        }
                    })
                    .collect_view()}
            </div>
        })
    }
}

#[component]
fn UserBubble(text: String) -> impl IntoView {
    if question_form::is_answers_message(&text) {
        let body: String = text.lines().skip(1).collect::<Vec<_>>().join("\n");
        return view! {
            <div class="msg user answers">
                <span class="answers-label">{icon(Glyph::Check)}{t(T::Answers)}</span>
                <pre>{body}</pre>
            </div>
        }
        .into_any();
    }
    view! { <div class="msg user" data-testid="user-msg">{text}</div> }.into_any()
}

#[component]
fn AssistantView(
    turn: RwSignal<AssistantTurn>,
    is_last: Signal<bool>,
    item_id: String,
) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let marks = expect_context::<super::turn_card::TurnMarks>();
    let state = move || turn.with(|t| t.state);
    let item_id = StoredValue::new(item_id);
    let clock = RunClock::new(turn);
    // The run of a turn that ended well: it shows as a card (#620).
    let card_run = Memo::new(move |_| {
        turn.with(|tn| {
            tn.run_id
                .clone()
                .filter(|_| tn.state == crate::chat::TurnState::Succeeded)
        })
    });
    let card = move || card_run.with(Option::is_some);
    // Opening words, the process (plan, thinking, tool calls), the reply.
    let layout = Memo::new(move |_| turn.with(AssistantTurn::layout));
    let blocks = move |part: fn(&TurnLayout) -> &Vec<Block>| {
        layout.with(|l| {
            part(l)
                .iter()
                .cloned()
                .map(|b| render_block(b, turn, is_last))
                .collect_view()
        })
    };
    view! {
        <div class="msg assistant" data-testid="assistant-msg" data-state=move || format!("{:?}", state()).to_lowercase()>
            <super::agent_w3::JuryTheater turn=turn/>
            <super::media_rows::MediaRows turn=turn/>
            {move || blocks(|l| &l.intro)}
            <Show when=move || layout.with(|l| !l.process.is_empty())>
                <Process turn=turn layout=layout clock=clock is_last=is_last/>
            </Show>
            {move || blocks(|l| &l.reply)}
            // One result line: the status, and for a turn that wrote one
            // file its name, Open and Download. More files list under it.
            // With a process, its line shows the run's progress and clock;
            // the status line then speaks only to screen readers. A turn
            // that ended well is one card (#620): its preview, the status
            // over its number, Compare, Undo and `⋯` on one row.
            <div class="turn-result" class:turn-card=card>
                {move || card_run.get().map(|run| view! {
                    <super::turn_card::TurnThumb run=run page=turn.with_untracked(written_page)/>
                })}
                <RunLine turn=turn clock=clock quiet=Signal::derive(move || layout.with(|l| !l.process.is_empty()))/>
                <Show when=card fallback=move || view! { <super::chat_ops::ResultFile turn=turn/> }>
                    // Line 1: the status and the turn's number; line 2: the
                    // file (its Open) or the page, and the run time.
                    <span class="turn-card-num" data-testid="turn-number">
                        {move || card_run.with(|r| r.as_ref().and_then(|r| marks.numbers.with(|n| n.get(r).copied())))
                            .map(|n| tf(T::TurnNumber, &[&n.to_string()]))}
                    </span>
                    <span class="turn-card-sub">
                        <super::chat_ops::ResultFile turn=turn card=true/>
                        <span class="subtle">{move || turn.with(|tn| clock.run_ms(tn).map(clock_text))}</span>
                    </span>
                </Show>
                <super::undo_turn::UndoTurn turn=turn/>
                <Show when=card>
                    <super::turn_card::TurnMore turn=turn item_id=item_id.get_value()/>
                </Show>
            </div>
            <super::chat_ops::TurnFiles turn=turn/>
            <TurnSkills turn=turn/>
            // After "Done", as the next-step card's actions are.
            <SavedSkillActions turn=turn/>
            // A turn that never ran (no run) has no agent output to show.
            <Show when=move || turn.with(|tn| matches!(run_phase(tn), RunPhase::Failed) && tn.run_id.is_some())>
                <RunLog turn=turn/>
            </Show>
            // Nothing to retry or set up in a deleted project (QA-076).
            <Show when=move || is_last.get() && ctx.live_run.get().is_none() && !ctx.phase.with(StudioPhase::is_gone)>
                <super::chat_ops::ContinueTasks turn=turn/>
                <NextSteps turn=turn item_id=item_id.get_value()/>
            </Show>
            <Show when=move || !turn.with(|t| t.state.is_live()) && ctx.live_run.get().is_none()>
                <super::chat_ops::ReconnectTurn turn=turn/>
            </Show>
            // A card has Copy and Branch from here in its `⋯`.
            <Show when=move || !card() && !turn.with(|t| t.state.is_live()) && ctx.live_run.get().is_none()>
                <div class="msg-actions">
                    <super::chat_ops::CopyTurn turn=turn/>
                    <button
                        class="btn ghost small"
                        data-testid="fork"
                        on:click=move |_| ctx.new_conversation(Some(item_id.get_value()))
                    >
                        {icon(Glyph::Fork)}
                        {t(T::Fork)}
                    </button>
                </div>
            </Show>
        </div>
    }
}

/// One status line per turn: starting, working (step N of M), done (files
/// written), failed or stopped. `data-phase` mirrors it for tests. The line
/// stays one element while the run goes on, so screen readers announce each
/// change of its live region. `quiet`: while working, the line is read out
/// but not shown, as the process line above shows the same progress.
#[component]
fn RunLine(turn: RwSignal<AssistantTurn>, clock: RunClock, quiet: Signal<bool>) -> impl IntoView {
    let studio = expect_context::<StudioCtx>().phase;
    let line = Memo::new(move |_| {
        turn.with(|tn| match run_phase(tn) {
            RunPhase::Starting => ("starting", None, t(T::RunStarting).to_owned(), None),
            RunPhase::Working { step } => (
                "working",
                None,
                match step {
                    Some((n, m)) => tf(T::RunStep, &[&n.to_string(), &m.to_string()]),
                    None => t(T::RunWorking).to_owned(),
                },
                Some(working_detail(tn, clock.run_ms(tn))),
            ),
            RunPhase::Done { files } => (
                "done",
                Some(Glyph::CheckCircle),
                t(T::RunDone).to_owned(),
                // One file: its name, with Open and Download beside the
                // line (`ResultFile`), not a card of one row.
                match (super::chat_ops::result_file(tn), files) {
                    (Some((path, _)), _) => {
                        Some(path.rsplit('/').next().unwrap_or(&path).to_owned())
                    }
                    (None, 0) => None,
                    (None, 1) => Some(t(T::RunFileWritten).to_owned()),
                    (None, n) => Some(tf(T::RunFilesWritten, &[&n.to_string()])),
                },
            ),
            RunPhase::Failed => (
                "failed",
                Some(Glyph::Warning),
                t(T::RunFailed).to_owned(),
                Some(super::api::with_ref(
                    t(match fail_cause(tn) {
                        // The project was deleted meanwhile (QA-076): the
                        // agent and the link are fine.
                        _ if studio.with(StudioPhase::is_gone) => T::ProjectGone,
                        FailCause::Agent => T::RunFailedHint,
                        FailCause::CutOff => T::RunAppClosedHint,
                        // Sent while Contour was unreachable: it never ran.
                        FailCause::Unreachable => T::DaemonUnreachable,
                    })
                    .to_owned(),
                    // The run's lines in the daemon log carry its id.
                    run_ref(tn),
                )),
            ),
            RunPhase::Stopped => (
                "stopped",
                Some(Glyph::Stop),
                t(T::Stopped).to_owned(),
                // QA-114: not "Lost the connection"; the change may have landed.
                stopped_by_quit(tn).then(|| t(T::RunQuitHint).to_owned()),
            ),
        })
    });
    let phase = move || line.with(|l| l.0);
    view! {
        <div class=move || {
            let quiet = phase() == "working" && quiet.get();
            format!("run-status {}{}", phase(), if quiet { " quiet" } else { "" })
        } role="status" aria-live="polite" data-testid="run-state" data-phase=phase>
            {move || match line.with(|l| l.1) {
                Some(g) => icon(g).into_any(),
                None => view! { <span class="spinner"></span> }.into_any(),
            }}
            <strong>{move || line.with(|l| l.2.clone())}</strong>
            {move || line.with(|l| l.3.clone()).map(|d| view! { <span class="muted">{d}</span> })}
        </div>
    }
}

/// The first characters of a run's id, as shown beside its failure: a
/// grep of `daemon.log` for them finds the run's lines (`run_id=…`).
fn run_ref(turn: &AssistantTurn) -> Option<&str> {
    turn.run_id.as_deref().map(|id| id.get(..8).unwrap_or(id))
}

/// "Writing index.html · last: hero.css · 1:23": what the run does now, the
/// last file it wrote, and how long it has run.
fn working_detail(turn: &AssistantTurn, run_ms: Option<i64>) -> String {
    let act = activity(turn);
    let mut parts = vec![activity_text(&act)];
    if let Some(file) = last_file(turn).filter(|f| {
        !matches!(&act, Activity::Writing(w) | Activity::Editing(w)
                | Activity::Streaming { file: w, .. } if w == f)
    }) {
        parts.push(tf(T::ActLastFile, &[&file]));
    }
    if let Some(ms) = run_ms {
        parts.push(clock_text(ms));
    }
    parts.join(" · ")
}

/// What the run does now, in words.
pub fn activity_text(act: &Activity) -> String {
    match act {
        Activity::Waiting => t(T::ActWaiting).to_owned(),
        Activity::Thinking => t(T::ActThinking).to_owned(),
        Activity::Replying => t(T::ActReplying).to_owned(),
        Activity::Compacting => t(T::ActCompacting).to_owned(),
        Activity::Writing(f) => tf(T::ActWriting, &[f]),
        Activity::Editing(f) => tf(T::ActEditing, &[f]),
        Activity::Streaming { file, bytes, edit } => tf(
            if *edit {
                T::ActEditingSize
            } else {
                T::ActWritingSize
            },
            &[file, &super::lib_ui::size_label(*bytes)],
        ),
        Activity::Reading(f) => tf(T::ActReading, &[f]),
        Activity::Command => t(T::ActCommand).to_owned(),
        Activity::Tool(name) => tf(T::ActTool, &[name]),
    }
}

/// A run time in ms as a clock (`1:23`); negative spans read as `0:00`.
fn clock_text(ms: i64) -> String {
    elapsed(u64::try_from(ms / 1000).unwrap_or(0))
}

/// Now, in epoch ms.
fn now_ms() -> i64 {
    // Epoch ms are whole and far inside i64.
    #[allow(clippy::cast_possible_truncation)]
    let now = js_sys::Date::now() as i64;
    now
}

/// A turn's run clock as this window sees it, shared by the process line
/// and the status line: when the window saw the run start and stop (a run
/// sent from here has no stored start yet), and a wall clock that ticks
/// each second while the run is live.
#[derive(Clone, Copy)]
struct RunClock {
    seen: RwSignal<(Option<i64>, Option<i64>)>,
    now: RwSignal<i64>,
}

impl RunClock {
    fn new(turn: RwSignal<AssistantTurn>) -> Self {
        let clock = Self {
            seen: RwSignal::new((None, None)),
            now: RwSignal::new(now_ms()),
        };
        let live = Memo::new(move |_| turn.with(|t| t.state.is_live()));
        // Stops while the window is hidden; shown again, it ticks at once (#389).
        let ticker = StoredValue::new(None::<super::visible::Ticker>);
        Effect::new(move |_| {
            let at = now_ms();
            if live.get() {
                if clock.seen.with_untracked(|s| s.0.is_none()) {
                    clock.seen.set((Some(at), None));
                }
                clock.now.set(at);
                if ticker.get_value().is_none() {
                    let tick = move || clock.now.set(now_ms());
                    ticker.set_value(Some(super::visible::every_shown(
                        std::time::Duration::from_secs(1),
                        tick,
                    )));
                }
            } else {
                if clock
                    .seen
                    .with_untracked(|s| s.0.is_some() && s.1.is_none())
                {
                    clock.seen.update(|s| s.1 = Some(at));
                }
                if let Some(h) = ticker.get_value() {
                    h.stop();
                    ticker.set_value(None);
                }
            }
        });
        on_cleanup(move || {
            if let Some(h) = ticker.get_value() {
                h.stop();
            }
        });
        clock
    }

    /// The run time of `turn` (see [`run_time_ms`]), tracked.
    fn run_ms(self, turn: &AssistantTurn) -> Option<i64> {
        run_time_ms(turn, self.seen.get(), self.now.get())
    }
}

/// The process line. While the run goes on (`live`: where it is and what
/// it does): "Step 2 of 3 · Writing the page · 0:12", the one place that
/// shows the run's progress. Once over: "Worked for 1:23 · 4 steps"
/// ("Worked" when its time is not known).
fn process_summary(live: Option<(String, String)>, run_ms: Option<i64>, steps: usize) -> String {
    let mut parts = Vec::new();
    if let Some((at, doing)) = live {
        parts.push(at);
        parts.push(doing);
        parts.extend(run_ms.map(clock_text));
        return parts.join(" · ");
    }
    match run_ms {
        Some(ms) => parts.push(tf(T::ProcessWorkedFor, &[&clock_text(ms)])),
        None => parts.push(t(T::ProcessWorked).to_owned()),
    }
    match steps {
        0 => {}
        1 => parts.push(t(T::ProcessOneStep).to_owned()),
        n => parts.push(tf(T::ProcessSteps, &[&n.to_string()])),
    }
    parts.join(" · ")
}

/// A turn's planning and execution as one task: the plan, thinking and
/// tool calls in the order the agent worked, under one line with the run
/// time (counting while the run goes on, frozen once over) and the number
/// of steps. Open while it runs, when it did not succeed and while its plan
/// has steps left ([`AssistantTurn::process_open`]); folded otherwise, so
/// the reply and the files below it stand out. Opening or folding it by
/// hand lasts until that changes.
#[component]
fn Process(
    turn: RwSignal<AssistantTurn>,
    layout: Memo<TurnLayout>,
    clock: RunClock,
    is_last: Signal<bool>,
) -> impl IntoView {
    let live = Memo::new(move |_| turn.with(|t| t.state.is_live()));
    let open = Memo::new(move |_| turn.with(AssistantTurn::process_open));
    let summary = move || {
        let steps = layout.with(TurnLayout::steps);
        turn.with(|tn| {
            let now = tn.state.is_live().then(|| match plan_progress(&tn.todos) {
                Some((n, m, step)) => (
                    tf(T::RunStep, &[&n.to_string(), &m.to_string()]),
                    step.active_form.clone(),
                ),
                None => (t(T::RunWorking).to_owned(), activity_text(&activity(tn))),
            });
            process_summary(now, clock.run_ms(tn), steps)
        })
    };
    let line = NodeRef::<leptos::html::Summary>::new();
    watch_in_view(line, live);
    view! {
        <details class="process" class:live=live data-testid="process" prop:open=open>
            <summary data-testid="process-summary" node_ref=line>
                {move || if live.get() {
                    view! { <span class="spinner"></span> }.into_any()
                } else {
                    icon(Glyph::History).into_any()
                }}
                <span class="process-title">{summary}</span>
                {icon(Glyph::ChevronDown)}
            </summary>
            <div class="process-steps">
                {move || layout.with(|l| {
                    l.process
                        .iter()
                        .cloned()
                        .map(|step| match step {
                            Step::Plan => turn.with(|tn| view! { <PlanList todos=tn.todos.clone()/> }).into_any(),
                            Step::Block(b) => render_block(b, turn, is_last),
                        })
                        .collect_view()
                })}
            </div>
        </details>
    }
}

type ViewCallback = Closure<dyn FnMut(js_sys::Array, web_sys::IntersectionObserver)>;

/// Keeps [`LiveLineInView`] up to date while the `line` of a live turn is
/// mounted: on screen or not. Turns that are over leave it alone.
fn watch_in_view(line: NodeRef<leptos::html::Summary>, live: Memo<bool>) {
    use web_sys::{IntersectionObserver, IntersectionObserverEntry};
    let Some(LiveLineInView(in_view)) = use_context::<LiveLineInView>() else {
        return;
    };
    let observer = StoredValue::new(None::<SendWrapper<(IntersectionObserver, ViewCallback)>>);
    let stop = move || {
        observer.update_value(|o| {
            if let Some(o) = o.take() {
                o.0.disconnect();
            }
        });
    };
    Effect::new(move |_| {
        let Some(el) = line.get() else { return };
        if !live.get() {
            if observer.with_value(Option::is_some) {
                stop();
                in_view.set(false);
            }
            return;
        }
        if observer.with_value(Option::is_some) {
            return;
        }
        let on_view = ViewCallback::new(move |entries: js_sys::Array, _| {
            if let Some(e) = entries
                .iter()
                .filter_map(|e| e.dyn_into::<IntersectionObserverEntry>().ok())
                .next_back()
            {
                in_view.set(e.is_intersecting());
            }
        });
        if let Ok(obs) = IntersectionObserver::new(on_view.as_ref().unchecked_ref()) {
            obs.observe(&el);
            observer.set_value(Some(SendWrapper::new((obs, on_view))));
        }
    });
    on_cleanup(move || {
        if observer.with_value(Option::is_some) {
            stop();
            in_view.set(false);
        }
    });
}

/// A failed turn's agent output (what it wrote to stderr), read from the
/// run's log: the whole story behind the one line above. A turn reopened
/// from history gets its error message back from the same log.
#[component]
fn RunLog(turn: RwSignal<AssistantTurn>) -> impl IntoView {
    // `Err`: the log could not be read, which is not an agent that said
    // nothing.
    let log = RwSignal::new(None::<Result<String, ()>>);
    let tasks = Tasks::here();
    match turn.with_untracked(|t| t.run_id.clone()) {
        None => log.set(Some(Ok(String::new()))),
        Some(id) => tasks.spawn(async move {
            let url = format!("/api/runs/{}/events", super::api::seg(&id));
            let record = super::api::get_text(&url)
                .await
                .map(|sse| crate::events::run_record(&sse));
            if let Ok(rec) = &record {
                turn.try_update(|t| {
                    t.failure = t.failure.or(rec.failure);
                    if let Some(error) = &rec.error
                        && !t.blocks.iter().any(|b| matches!(b, Block::Error(_)))
                    {
                        t.blocks.push(Block::Error(error.clone()));
                    }
                });
            }
            log.try_set(Some(record.map(|r| r.stderr).map_err(drop)));
        }),
    }
    view! {
        <details class="run-log" data-testid="run-log">
            <summary>{icon(Glyph::Terminal)}{t(T::AgentOutput)}{icon(Glyph::ChevronDown)}</summary>
            {move || match log.get() {
                None => view! { <p class="muted">{t(T::Loading)}</p> }.into_any(),
                Some(Err(())) => {
                    view! { <p class="muted" data-testid="run-log-failed">{t(T::AgentOutputFailed)}</p> }.into_any()
                }
                Some(Ok(text)) if text.trim().is_empty() => {
                    view! { <p class="muted">{t(T::AgentOutputEmpty)}</p> }.into_any()
                }
                Some(Ok(text)) => view! { <pre class="run-log-text" data-testid="run-log-text">{text}</pre> }.into_any(),
            }}
        </details>
    }
}

/// Under a Save as skill turn that installed its skill: open it in the
/// Library, or mention it in the composer as a suggestion's chip does.
/// Which skill: [`SavedSkills::of`] (after a reload, from the files the
/// turn wrote, so the row is there too).
/// Names come from the visible text (axe `label-content-name-mismatch`).
#[component]
fn SavedSkillActions(turn: RwSignal<AssistantTurn>) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let sources = use_context::<Sources>();
    let saved = use_context::<SavedSkills>();
    let open_page = super::leave_guard::use_open_after_click();
    let ids = Memo::new(move |_| {
        let (sources, saved) = (sources?, saved?);
        turn.with(|t| saved.of(sources, t)).map(|id| vec![id])
    });
    let ids = move || ids.get();
    move || {
        let open_page = open_page.clone();
        ids().map(|ids| {
            ids.into_iter()
                .map(|id| {
                    let open_page = open_page.clone();
                    let (open_id, use_id) = (id.clone(), id.clone());
                    view! {
                        <div class="next-actions saved-skill" data-testid="saved-skill" data-id=id.clone()>
                            <span class="next-label">{tf(T::SkillInstalledNamed, &[&id])}</span>
                            <button class="btn ghost small next-action" data-testid="saved-skill-use"
                                on:click=move |_| {
                                    let Some(c) = sources.and_then(|s| s.skill_untracked(&use_id)) else { return };
                                    ctx.draft.update(|d| *d = mention::append_token(d, &c));
                                    super::composer::stage(ctx.chat.context, c);
                                    focus_composer();
                                }>
                                {icon(Glyph::Magic)}{tf(T::UseSkillMention, &[&id])}
                            </button>
                            <button class="btn ghost small next-action" data-testid="saved-skill-open"
                                on:click=move |_| open_page(&format!("/skills?skill={}", super::api::seg(&open_id)))>
                                {icon(Glyph::ArrowRight)}{t(T::OpenSkill)}
                            </button>
                        </div>
                    }
                })
                .collect_view()
        })
    }
}

/// The skills the turn's agent got ("Skills: a, b (from project)"), each
/// opening its page, and a warning for each `@` skill that is gone (the
/// agent did not get it). Nothing for a turn without skills, or one stored
/// before they were kept. Names come from the visible text (axe
/// `label-content-name-mismatch`).
#[component]
fn TurnSkills(turn: RwSignal<AssistantTurn>) -> impl IntoView {
    use od_contracts::{SkillSource, TurnSkillKind};
    let open_page = super::leave_guard::use_open_after_click();
    let skills = Memo::new(move |_| turn.with(|t| t.skills.clone()));
    move || {
        let skills = skills.get();
        let (got, gone): (Vec<_>, Vec<_>) = skills.into_iter().partition(|s| s.found);
        let open_page = open_page.clone();
        let got = (!got.is_empty()).then(|| {
            let items = got
                .into_iter()
                .map(|s| {
                    let open_page = open_page.clone();
                    let open = format!("/skills?skill={}", super::api::seg(&s.id));
                    let from = match s.source {
                        SkillSource::Mention => None,
                        SkillSource::Project => Some(T::TurnSkillFromProject),
                        SkillSource::Plugin => Some(T::TurnSkillFromPlugin),
                    };
                    // Only a skill has a page; a Remix project's design
                    // template is named, not linked.
                    let name = if s.kind == Some(TurnSkillKind::Skill) {
                        view! {
                            <button class="btn ghost small" on:click=move |_| open_page(&open)>
                                {s.id.clone()}
                            </button>
                        }
                        .into_any()
                    } else {
                        view! { <span class="turn-skill-name small">{s.id.clone()}</span> }.into_any()
                    };
                    let kind = match s.kind {
                        Some(TurnSkillKind::DesignTemplate) => "design_template",
                        _ => "skill",
                    };
                    view! {
                        <li data-testid="turn-skill" data-id=s.id.clone() data-source=source_name(s.source) data-kind=kind>
                            {name}
                            {from.map(|k| view! { <span class="muted small">{t(k)}</span> })}
                        </li>
                    }
                })
                .collect_view();
            view! {
                <div class="turn-skills" data-testid="turn-skills">
                    <span class="next-label">{t(T::TurnSkills)}</span>
                    <ul>{items}</ul>
                </div>
            }
        });
        let gone = gone
            .into_iter()
            .map(|s| {
                view! {
                    <p class="warn-text" data-testid="turn-skill-missing" data-id=s.id.clone()
                        data-source=source_name(s.source)>
                        {icon(Glyph::Warning)}{tf(missing_key(s.source), &[&s.id])}
                    </p>
                }
            })
            .collect_view();
        view! { {got}{gone} }
    }
}

/// A turn skill's source as `data-source` names it.
fn source_name(source: od_contracts::SkillSource) -> &'static str {
    match source {
        od_contracts::SkillSource::Mention => "mention",
        od_contracts::SkillSource::Project => "project",
        od_contracts::SkillSource::Plugin => "plugin",
    }
}

/// The warning for a skill that is gone, by where it came from: only one
/// the user picked was typed as `@x`; the project's and a plugin's skill
/// come along unasked, on every turn.
fn missing_key(source: od_contracts::SkillSource) -> T {
    match source {
        od_contracts::SkillSource::Mention => T::TurnSkillNotFound,
        od_contracts::SkillSource::Project => T::TurnSkillProjectNotFound,
        od_contracts::SkillSource::Plugin => T::TurnSkillPluginNotFound,
    }
}

/// Suggested next steps under the latest finished turn: chips that fill the
/// composer (the lint fix, the agent's suggestions, Retry), then small
/// actions (open the page, comment, export, toolbox).
#[component]
fn NextSteps(turn: RwSignal<AssistantTurn>, item_id: String) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let sources = use_context::<Sources>();
    let shell = Shell::get();
    let open_page = super::leave_guard::use_open_after_click();
    let tasks = Tasks::here();
    let item_id = StoredValue::new(item_id);
    // The user message this turn answered, and its files, for a retry:
    // what it sent and, when that is a prepared turn, the name it showed.
    let asked = move || {
        ctx.items.with_untracked(|items| {
            let i = items.iter().position(|i| i.id == item_id.get_value())?;
            items[..i].iter().rev().find_map(ChatItem::retry)
        })
    };
    // The lint of the page the turn wrote, again when the page changes.
    let page = Memo::new(move |_| turn.with(written_page));
    let lint = RwSignal::new(PageLintSlot::default());
    Effect::new(move |_| {
        ctx.preview_rev.track();
        let Some(path) = page.get() else { return };
        let ticket = lint
            .try_update_untracked(PageLintSlot::begin)
            .unwrap_or_default();
        let url = format!("{}/lint/{}", ctx.base(), super::api::file_path(&path));
        tasks.spawn(async move {
            let res = super::api::get::<LintResponse>(&url).await.ok();
            // `try_`: the turn may be gone; `land` drops an older answer.
            let _ = lint.try_update(|l| l.land(ticket, path, res));
        });
    });
    // Seeds the composer; what the user typed there stays.
    let fill = move |text: String| {
        ctx.draft.update(|d| *d = crate::chat::seed_draft(d, &text));
        focus_composer();
    };
    // "Save as skill" offered (behind `⋯`) from the second turn that wrote
    // a page on, until one succeeded or, before it moved there, its chip
    // was dismissed (this project).
    let chip_dismissed = {
        let project = ctx.project_id.get_value();
        skill_chip_dismissed(&project) || skill_saved(&project)
    };
    let skill_loop = Memo::new(move |_| ctx.items.with(|items| SkillLoop::of(&loop_rows(items))));
    let installed = use_context::<SkillInstalled>();
    // What the row shows. The lint runs again on every preview reload and
    // lands the same answer: an equal row is not built again, so `⋯` open
    // stays open (#400 review).
    let row = Memo::new(move |_| {
        let (steps, holding) = lint.with(|l| {
            let state = page.with(|p| l.state(p.as_deref()));
            let holding = page.with(Option::is_some) && state == PageLint::Pending;
            (turn.with(|tn| next_steps(tn, state)), holding)
        });
        // Not while the page's lint runs: the chip comes with the others.
        let steps_wrote = steps.iter().any(|s| matches!(s, NextStep::Open(_)));
        let wrote_page = steps_wrote && sources.is_some();
        let offer_skill = skill_loop.with(|l| {
            crate::toolbox::offer_skill_save(
                wrote_page && turn.with(|tn| tn.state == crate::chat::TurnState::Succeeded),
                l.succeeded,
                installed.is_some_and(|i| i.0.get()),
                chip_dismissed,
            )
        }) && !holding;
        (steps, holding, steps_wrote, wrote_page, offer_skill)
    });
    // Outside the row: a row built again (a step changed) keeps `⋯` open.
    let more_open = RwSignal::new(false);
    move || {
        let (steps, holding, steps_wrote, wrote_page, offer_skill) = row.get();
        if steps.is_empty() && !offer_skill {
            more_open.set(false);
            return None;
        }
        Some({
            // While the page's lint runs, an empty row keeps the buttons'
            // place: nothing moves when they come with the fix first.
            if holding {
                // No `⋯` now: it does not open by itself when it is back.
                more_open.set(false);
                return Some(
                    view! {
                        <div class="next-steps" data-testid="next-steps" aria-label=t(T::NextSteps)>
                            <div class="next-row next-chips-pending" data-testid="next-chips" data-pending="true" aria-hidden="true"></div>
                        </div>
                    }
                    .into_any(),
                );
            }
            let (shown, more) = split_steps(steps);
            let extra = steps_wrote || wrote_page || offer_skill || !more.is_empty();
            let run_step = {
                let open_page = open_page.clone();
                move |step: &NextStep| match step {
                    NextStep::Fix(fix) => fill(fix.prompt.clone()),
                    NextStep::Suggest(text) => fill(text.clone()),
                    NextStep::Prompt(f) => fill(
                        match f {
                            Followup::Mobile => t(T::FollowupMobile),
                            Followup::Variations => t(T::FollowupVariations),
                        }
                        .to_owned(),
                    ),
                    NextStep::Retry => match asked() {
                        Some(Retry::Own { text, files }) => {
                            ctx.tools
                                .attachments
                                .update(|a| crate::workspace::add_missing(a, files));
                            ctx.send(text, shell);
                        }
                        Some(Retry::Prepared { text, shown }) => {
                            ctx.send_prepared(text, shown, shell)
                        }
                        None => {}
                    },
                    NextStep::Comment => ctx.set_comment_mode(true),
                    NextStep::Open(path) => {
                        ctx.open_file(path);
                        ctx.show_code.set(false);
                    }
                    NextStep::Settings => open_page("/settings"),
                }
            };
            let buttons = shown
                .into_iter()
                .map(|step| {
                    let run_step = run_step.clone();
                    let (glyph, label, testid) = step_face(&step);
                    if step == NextStep::Comment {
                        return view! {
                            <button class="btn ghost small next-action" data-testid=testid on:click=move |_| run_step(&step)>
                                {icon(glyph)}{label}
                            </button>
                        }
                        .into_any();
                    }
                    // Retry waits for Contour to be back, then turns on by
                    // itself (UI-008).
                    let offline = matches!(step, NextStep::Retry);
                    view! {
                        <button class="chip next-step" data-testid=testid on:click=move |_| run_step(&step)
                            disabled=move || offline && ctx.link_down.get()
                            title=move || (offline && ctx.link_down.get()).then(|| t(T::RetryWaitsForLink))>
                            {icon(glyph)}<span class="next-text">{label}</span>
                        </button>
                    }
                    .into_any()
                })
                .collect_view();
            if !extra {
                more_open.set(false);
            }
            let menu = extra.then(|| {
                let run_step = run_step.clone();
                view! {
                    <NextMore open=more_open more=more run_step=run_step export=steps_wrote toolbox=wrote_page offer_skill=offer_skill/>
                }
            });
            view! {
                <div class="next-steps" data-testid="next-steps" aria-label=t(T::NextSteps)>
                    <div class="next-row" data-testid="next-chips">{buttons}{menu}</div>
                </div>
            }
            .into_any()
        })
    }
}

/// Next-step buttons under a turn, at most.
const SHOWN_STEPS: usize = 3;

/// Which next steps show as buttons and which wait behind `⋯`: the chips
/// first, in [`next_steps`]'s order (the lint fix leads), then Comment, at
/// most [`SHOWN_STEPS`] in all. Open is neither: the Done line opens the
/// file the turn wrote (designer audit 30/11, 7 actions in a row).
fn split_steps(steps: Vec<NextStep>) -> (Vec<NextStep>, Vec<NextStep>) {
    let comment = steps.contains(&NextStep::Comment);
    let mut chips: Vec<NextStep> = steps
        .into_iter()
        .filter(|s| !matches!(s, NextStep::Open(_) | NextStep::Comment))
        .collect();
    let room = if comment {
        SHOWN_STEPS - 1
    } else {
        SHOWN_STEPS
    };
    let more = chips.split_off(room.min(chips.len()));
    if comment {
        chips.push(NextStep::Comment);
    }
    (chips, more)
}

/// A next step's icon, label and test id, as a button or a menu item.
fn step_face(step: &NextStep) -> (Glyph, String, &'static str) {
    match step {
        NextStep::Fix(fix) => (Glyph::Warning, fix_label(fix), "next-fix"),
        NextStep::Suggest(text) => (Glyph::ArrowRight, text.clone(), "next-suggestion"),
        NextStep::Prompt(Followup::Mobile) => {
            (Glyph::Phone, t(T::NextMobile).to_owned(), "next-mobile")
        }
        NextStep::Prompt(Followup::Variations) => (
            Glyph::Sparkle,
            t(T::NextVariations).to_owned(),
            "next-variations",
        ),
        NextStep::Retry => (Glyph::Refresh, t(T::NextRetry).to_owned(), "next-retry"),
        NextStep::Settings => (
            Glyph::Settings,
            t(T::NextSettings).to_owned(),
            "next-settings",
        ),
        NextStep::Comment => (Glyph::Comment, t(T::NextComment).to_owned(), "next-comment"),
        NextStep::Open(path) => (
            Glyph::Eye,
            tf(T::NextOpen, &[path.rsplit('/').next().unwrap_or(path)]),
            "next-open",
        ),
    }
}

/// `⋯` after the next-step buttons: the steps past them, Export, the
/// toolbox's featured actions and Save as skill. Each item closes the menu.
/// `open` is the caller's: this is built again when the steps change.
#[component]
fn NextMore<F>(
    open: RwSignal<bool>,
    more: Vec<NextStep>,
    run_step: F,
    export: bool,
    toolbox: bool,
    offer_skill: bool,
) -> impl IntoView
where
    F: Fn(&NextStep) + Clone + 'static,
{
    let ctx = expect_context::<StudioCtx>();
    let sources = use_context::<Sources>();
    let shell = Shell::get();
    let more = StoredValue::new(more);
    let run_step = StoredValue::new_local(run_step);
    // Up, over the turn it belongs to: the latest turn ends the list.
    view! {
        <MoreMenu open=open label=t(T::MoreActions) testid="next-more" list_testid="next-more-menu"
            wrap_class="next-more" menu_class="up left" small=true pressed=true>
            {more.get_value().into_iter().map(|step| {
                let (glyph, label, testid) = step_face(&step);
                let label = view! { <span class="next-text">{label}</span> };
                menu_item(glyph, label, testid, move |_| {
                    open.set(false);
                    run_step.with_value(|run| run(&step));
                })
            }).collect_view()}
            // The way out: on a phone the Export menu sits on the
            // Preview pane, so this opens it there.
            {export.then(|| menu_item(Glyph::Export, t(T::Export), "next-export", move |_| {
                open.set(false);
                ctx.pane.set(super::studio::NarrowPane::Preview);
                ctx.export_open.set(true);
            }))}
            {toolbox.then(|| crate::toolbox::FEATURED.iter().filter_map(|id| crate::toolbox::find(id)).map(|a| view! {
                <button class="menu-item" role="menuitem" data-testid="next-toolbox" data-action=a.id
                    on:click=move |_| {
                        open.set(false);
                        if let Some(sources) = sources {
                            super::composer::apply_toolbox(a, sources, ctx.chat.context, ctx.draft);
                        }
                    }>
                    {icon(Glyph::Sparkle)}{t(a.title)}
                </button>
            }).collect_view())}
            {offer_skill.then(|| menu_item(Glyph::Sparkle, t(T::SaveAsSkill), "next-save-skill", move |_| {
                open.set(false);
                super::chat_ops::save_as_skill(ctx, shell);
            }))}
        </MoreMenu>
    }
}

/// "Fix 2 issues: emoji icon, raw hex", naming at most three rules, and
/// the page when the turn wrote more than one.
fn fix_label(fix: &FixStep) -> String {
    const SHOWN: usize = 3;
    let mut rules = fix
        .rules
        .iter()
        .take(SHOWN)
        .map(|id| crate::guide::lint_rule_label(id))
        .collect::<Vec<_>>()
        .join(", ");
    if fix.rules.len() > SHOWN {
        rules.push_str(&format!(", +{}", fix.rules.len() - SHOWN));
    }
    let count = fix.count.to_string();
    let page = fix.page.rsplit('/').next().unwrap_or(&fix.page);
    match (fix.count, fix.names_page) {
        (1, false) => tf(T::NextFixOne, &[&rules]),
        (_, false) => tf(T::NextFixMany, &[&count, &rules]),
        (1, true) => tf(T::NextFixOneIn, &[page, &rules]),
        (_, true) => tf(T::NextFixManyIn, &[&count, page, &rules]),
    }
}

/// Puts the caret in the chat composer.
pub(super) fn focus_composer() {
    focus_selector("[data-testid=composer]");
}

/// Focuses the first element matching `selector`.
pub(super) fn focus_selector(selector: &str) {
    use wasm_bindgen::JsCast;
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.query_selector(selector).ok().flatten())
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = el.focus();
    }
}

#[component]
fn PlanList(todos: Vec<crate::chat::Todo>) -> impl IntoView {
    view! {
        <details class="plan" open=true>
            <summary>{icon(Glyph::Plan)}{t(T::Plan)}{icon(Glyph::ChevronDown)}</summary>
            <ol>
                {todos
                    .into_iter()
                    .map(|td| {
                        let (mark, class) = match td.status {
                            TodoStatus::Completed => (icon(Glyph::Check).into_any(), "done"),
                            TodoStatus::InProgress => (view! { <span class="plan-dot"></span> }.into_any(), "doing"),
                            TodoStatus::Pending => (view! { <span class="plan-ring"></span> }.into_any(), "todo"),
                        };
                        view! { <li class=class><span class="plan-mark">{mark}</span><span>{td.content}</span></li> }
                    })
                    .collect_view()}
            </ol>
        </details>
    }
}

pub(super) fn render_block(
    block: Block,
    turn: RwSignal<AssistantTurn>,
    is_last: Signal<bool>,
) -> AnyView {
    if !block.shows() {
        return ().into_any();
    }
    match block {
        Block::Text(text) => {
            let prose = question_form::split(&crate::chat::readable_prose(&text))
            .into_iter()
            .map(|seg| match seg {
                // An answer that is only its page shows no empty box.
                Segment::Text(t) if t.trim().is_empty() => ().into_any(),
                Segment::Text(t) => {
                    view! { <div class="md" inner_html=markdown::to_html(&t)></div> }.into_any()
                }
                Segment::Form(form) => {
                    let enabled = Signal::derive(move || {
                        is_last.get() && !turn.with(|t| t.state.is_live())
                    });
                    view! { <QuestionFormView form=form enabled=enabled/> }.into_any()
                }
                Segment::PendingForm => {
                    view! { <div class="form-pending"><span class="spinner"></span>{t(T::PreparingQuestions)}</div> }
                        .into_any()
                }
            })
            .collect_view();
            view! { {prose}<UnsavedFiles turn=turn text=text/> }.into_any()
        }
        Block::Thinking(text) => view! {
            <details class="thinking">
                <summary>{icon(Glyph::Thinking)}{t(T::Thinking)}{icon(Glyph::ChevronDown)}</summary>
                <pre>{text}</pre>
            </details>
        }
        .into_any(),
        Block::Tool(call) => {
            let live = Signal::derive(move || turn.with(|t| t.state.is_live()));
            view! { <ToolRow call=call live=live/> }.into_any()
        }
        Block::Error(message) => view! { <div class="msg-error" role="alert">{icon(Glyph::Warning)}<span>{message}</span></div> }.into_any(),
        Block::NotSent(lines) => {
            let lines = lines.into_iter().map(|line| view! { <span>{line}</span> });
            view! {
                <div class="msg-note" role="status" data-testid="files-not-sent">
                    {icon(Glyph::Warning)}<div>{lines.collect_view()}</div>
                </div>
            }
            .into_any()
        }
        Block::Steered(text) => view! { <div class="steered">{icon(Glyph::ArrowRight)}{tf(T::Steered, &[&text])}</div> }.into_any(),
    }
}

/// The files an answer held that were not written
/// ([`AssistantTurn::unsaved_files`]): closed rows that open on the code,
/// with Copy, so a page paid for is not lost.
#[component]
fn UnsavedFiles(turn: RwSignal<AssistantTurn>, text: String) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let tasks = Tasks::here();
    let files = Memo::new(move |_| turn.with(|t| t.unsaved_files(&text)));
    let used_tools = Memo::new(move |_| turn.with(AssistantTurn::used_tools));
    move || {
        let label = if used_tools.get() {
            T::ArtifactInAnswer
        } else {
            T::ArtifactNotSaved
        };
        files
            .get()
            .into_iter()
            .map(|(name, code)| {
                let copied = code.clone();
                let copy = move |_| {
                    let code = copied.clone();
                    tasks.spawn(async move {
                        if super::lib_ui::copy_text(&code).await.is_ok() {
                            ctx.notice.set(Some(t(T::CopiedMessage).to_owned()));
                        }
                    });
                };
                view! {
                    <details class="run-log" data-testid="unsaved-file">
                        <summary>{icon(Glyph::Code)}{tf(label, &[&name])}{icon(Glyph::ChevronDown)}</summary>
                        <button class="btn ghost small" on:click=copy>{icon(Glyph::Duplicate)}{t(T::Copy)}</button>
                        <pre class="run-log-text">{code}</pre>
                    </details>
                }
            })
            .collect_view()
    }
}

/// What a tool call did, in words: the agents' own tool names
/// (`TodoWrite`, `Bash`) mean nothing to most people. Unknown tools keep
/// their name.
fn tool_label(name: &str) -> String {
    let key = match name {
        "TodoWrite" | "update_plan" => T::ToolPlan,
        "Write" | "write_file" => T::ToolWrote,
        "Edit" | "MultiEdit" | "edit_file" => T::ToolEdited,
        "Read" | "read_file" => T::ToolRead,
        "Bash" | "shell" | "command_execution" => T::ToolRan,
        "Glob" | "Grep" | "LS" | "list_directory" => T::ToolSearched,
        other => return other.to_owned(),
    };
    t(key).to_owned()
}

/// The label and summary of a tool row. The engine's `+N more` row (files
/// changed outside the file tools past its row limit) reads as a localized
/// count, never as its internal tool name or English description.
fn tool_texts(call: &ToolCall) -> (String, String) {
    if call.name == crate::chat::MORE_FILES_TOOL {
        let n = call.files.unwrap_or(0).to_string();
        return (tf(T::UnlistedFiles, &[&n]), String::new());
    }
    (tool_label(&call.name), call.summary.clone())
}

/// One tool call. A call still without a result once the run is over
/// (the agent never reported back) stops spinning and shows a plain ring.
#[component]
fn ToolRow(call: ToolCall, live: Signal<bool>) -> impl IntoView {
    let result = call.result;
    let class = move || match result {
        None if live.get() => "tool running",
        None => "tool ended",
        Some(false) => "tool ok",
        Some(true) => "tool failed",
    };
    let mark = move || match result {
        None if live.get() => icon(Glyph::Loader).into_any(),
        None => view! { <span class="plan-ring"></span> }.into_any(),
        Some(false) => icon(Glyph::Check).into_any(),
        Some(true) => icon(Glyph::Failed).into_any(),
    };
    let (label, summary) = tool_texts(&call);
    let title = if call.name == crate::chat::MORE_FILES_TOOL {
        label.clone()
    } else {
        call.name.clone()
    };
    view! {
        <div class=class>
            <span class="tool-icon">{mark}</span>
            <span class="tool-name" title=title>{label}</span>
            <span class="tool-summary mono">{summary}</span>
        </div>
    }
}

#[component]
fn QuestionFormView(form: QuestionForm, enabled: Signal<bool>) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let shell = Shell::get();
    let answers = RwSignal::new(Answers::new());
    let submitted = RwSignal::new(false);
    let missing = RwSignal::new(Vec::<String>::new());
    let form = StoredValue::new(form);
    let active = move || enabled.get() && !submitted.get();

    let submit = move |_| {
        let (msg, gaps) = form.with_value(|f| {
            answers.with_untracked(|a| {
                (
                    format_answers(f, a),
                    missing_required(f, a)
                        .into_iter()
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                )
            })
        });
        if !gaps.is_empty() {
            missing.set(gaps);
            return;
        }
        submitted.set(true);
        // The answers are the form's, not the composer's draft.
        ctx.send_prepared(msg, None, shell);
    };

    view! {
        <form class="qform" data-testid="question-form" on:submit=|ev| ev.prevent_default()>
            {form.with_value(|f| (!f.title.is_empty()).then(|| view! { <h2>{f.title.clone()}</h2> }))}
            {form
                .with_value(|f| f.questions.clone())
                .into_iter()
                .map(|q| view! { <QuestionField q=q answers=answers active=Signal::derive(active)/> })
                .collect_view()}
            {move || {
                let m = missing.get();
                (!m.is_empty()).then(|| view! { <p class="error-text">{tf(T::PleaseAnswer, &[&m.join(", ")])}</p> })
            }}
            <div class="row end">
                <button
                    type="button"
                    class="btn primary"
                    data-testid="qform-submit"
                    disabled=move || !active()
                    on:click=submit
                >
                    {move || if submitted.get() {
                        view! { {icon(Glyph::Check)}{t(T::Sent)} }.into_any()
                    } else {
                        view! { {t(T::SendAnswers)}{icon(Glyph::Send)} }.into_any()
                    }}
                </button>
            </div>
        </form>
    }
}

#[component]
fn QuestionField(q: Question, answers: RwSignal<Answers>, active: Signal<bool>) -> impl IntoView {
    let id = q.id.clone();
    let set_one = {
        let id = id.clone();
        move |v: String| {
            answers.update(|a| {
                a.insert(id.clone(), vec![v]);
            })
        }
    };
    let control = match q.kind {
        QuestionKind::Radio | QuestionKind::Checkbox => {
            let multi = q.kind == QuestionKind::Checkbox;
            q.options
                .iter()
                .map(|o| {
                    let id = id.clone();
                    let value = o.value.clone();
                    let value_checked = o.value.clone();
                    let id_checked = id.clone();
                    view! {
                        <label class="opt">
                            <input
                                type=if multi { "checkbox" } else { "radio" }
                                name=id.clone()
                                disabled=move || !active.get()
                                prop:checked=move || answers.with(|a| a.get(&id_checked).is_some_and(|v| v.contains(&value_checked)))
                                on:change=live(move |_| answers.update(|a| {
                                    let entry = a.entry(id.clone()).or_default();
                                    if multi {
                                        if let Some(i) = entry.iter().position(|v| *v == value) {
                                            entry.remove(i);
                                        } else {
                                            entry.push(value.clone());
                                        }
                                    } else {
                                        *entry = vec![value.clone()];
                                    }
                                }))
                            />
                            <span>{o.label.clone()}</span>
                        </label>
                    }
                })
                .collect_view()
                .into_any()
        }
        QuestionKind::Select => view! {
            <select disabled=move || !active.get() on:change=live(move |ev| set_one(event_target_value(&ev)))>
                <option value="">{t(T::Choose)}</option>
                {q.options.iter().map(|o| view! { <option value=o.value.clone()>{o.label.clone()}</option> }).collect_view()}
            </select>
        }
        .into_any(),
        QuestionKind::Textarea => view! {
            <textarea
                class="input"
                rows="3"
                placeholder=q.placeholder.clone()
                disabled=move || !active.get()
                on:input=live(move |ev| set_one(event_target_value(&ev)))
            ></textarea>
        }
        .into_any(),
        QuestionKind::Text => view! {
            <input
                class="input"
                placeholder=q.placeholder.clone()
                disabled=move || !active.get()
                on:input=live(move |ev| set_one(event_target_value(&ev)))
            />
        }
        .into_any(),
    };
    view! {
        <fieldset class="qfield">
            <legend>{q.label.clone()}{q.required.then_some(" *")}</legend>
            <div class=if q.kind.has_options() { "opts" } else { "" }>{control}</div>
        </fieldset>
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChatItem, LoopRow, Retry, SkillLoop, ToolCall, process_summary, saved_skill_id,
        split_steps, tool_label, tool_texts,
    };

    #[test]
    fn at_most_three_next_steps_show_the_fix_first_and_the_rest_wait_behind_more() {
        use crate::guide::{FixStep, Followup, NextStep};
        let fix = NextStep::Fix(FixStep {
            count: 1,
            rules: vec!["slide-theme-missing".to_owned()],
            page: "deck.html".to_owned(),
            names_page: false,
            prompt: "fix it".to_owned(),
        });
        let say = |s: &str| NextStep::Suggest(s.to_owned());
        // As `next_steps` gives them for a turn that wrote a page.
        let steps = vec![
            NextStep::Open("deck.html".to_owned()),
            NextStep::Comment,
            fix.clone(),
            say("a"),
            say("b"),
        ];
        assert_eq!(
            split_steps(steps),
            (vec![fix, say("a"), NextStep::Comment], vec![say("b")]),
            "the fix leads, Comment ends the row, Open is on the Done line"
        );
        let steps = vec![
            NextStep::Open("p.html".to_owned()),
            NextStep::Comment,
            NextStep::Prompt(Followup::Mobile),
            NextStep::Prompt(Followup::Variations),
        ];
        let (shown, more) = split_steps(steps);
        assert_eq!(shown.len(), 3);
        assert!(more.is_empty());
        // A failed turn: Retry and Settings, nothing behind More.
        assert_eq!(
            split_steps(vec![NextStep::Retry, NextStep::Settings]),
            (vec![NextStep::Retry, NextStep::Settings], vec![])
        );
        // No page: up to three chips, no Comment.
        let (shown, more) = split_steps(vec![say("a"), say("b"), say("c"), say("d")]);
        assert_eq!((shown.len(), more), (3, vec![say("d")]));
    }

    #[test]
    fn a_file_being_written_reads_with_its_size_and_is_not_also_the_last_file() {
        use crate::chat::{AssistantTurn, Block, InFlight, TurnState};
        let mut turn = AssistantTurn {
            state: TurnState::Running,
            ..AssistantTurn::new()
        };
        turn.blocks.push(Block::Tool(ToolCall {
            id: "a".into(),
            name: "Write".into(),
            summary: "hero.css".into(),
            path: Some("/p/hero.css".into()),
            result: Some(false),
            files: None,
            edited: None,
        }));
        turn.in_flight = Some(InFlight {
            id: "b".into(),
            name: "Write".into(),
            path: "/p/may-cafe-landing.html".into(),
            bytes: 14 * 1024,
        });
        assert_eq!(
            super::working_detail(&turn, None),
            "Writing may-cafe-landing.html · 14 KB · last: hero.css"
        );
        turn.blocks.push(Block::Tool(ToolCall {
            id: "c".into(),
            name: "Write".into(),
            summary: "may-cafe-landing.html".into(),
            path: Some("/p/may-cafe-landing.html".into()),
            result: Some(false),
            files: None,
            edited: None,
        }));
        if let Some(call) = turn.in_flight.as_mut() {
            call.name = "Edit".into();
        }
        assert_eq!(
            super::working_detail(&turn, None),
            "Editing may-cafe-landing.html · 14 KB"
        );
    }

    /// Only a skill the user picked was typed as `@x`; the project's and
    /// a plugin's come unasked and are named for where they came from.
    #[test]
    fn a_gone_skill_is_named_for_where_it_came_from() {
        use crate::i18n::Locale;
        use od_contracts::SkillSource::{Mention, Plugin, Project};
        let text = |source| super::missing_key(source).text(Locale::En);
        assert!(text(Mention).starts_with("@{0} "));
        assert_eq!(
            text(Project),
            "Project skill {0} was not found; the agent did not get it"
        );
        assert_eq!(
            text(Plugin),
            "Plugin skill {0} was not found; the agent did not get it"
        );
        for &locale in Locale::ALL {
            for source in [Project, Plugin] {
                let s = super::missing_key(source).text(locale);
                assert!(!s.contains('@'), "{locale:?}: {s}");
            }
        }
        // The languages read from `locales/` at run time.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../od-ui/locales");
        for file in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{e}")) {
            let text = std::fs::read_to_string(file.unwrap_or_else(|e| panic!("{e}")).path())
                .unwrap_or_else(|e| panic!("{e}"));
            for line in text.lines().filter(|l| {
                l.starts_with("TurnSkillProjectNotFound =")
                    || l.starts_with("TurnSkillPluginNotFound =")
            }) {
                assert!(!line.contains('@'), "{line}");
            }
        }
    }

    #[test]
    fn the_skill_loop_counts_design_turns_and_finds_save_as_skill_ones() {
        let asked = |sent: Option<&str>| LoopRow::Asked {
            sent: sent.map(str::to_owned),
        };
        let turn = |run: &str, succeeded: bool, only_skill: bool| LoopRow::Turn {
            run_id: Some(run.to_owned()),
            succeeded,
            only_skill,
        };
        let skill = crate::toolbox::skill_authoring_prompt("Tea", crate::i18n::Locale::En);
        let rows = vec![
            asked(None),
            turn("r1", true, false),
            asked(None),
            turn("r2", false, false),
            asked(Some("Write DESIGN.md")),
            turn("r3", true, false),
        ];
        let l = SkillLoop::of(&rows);
        assert_eq!(
            (l.succeeded, l.saved_runs.is_empty()),
            (2, true),
            "a failed turn does not count"
        );
        // The request names it; a failed try is no save.
        let mut with_skill = rows.clone();
        with_skill.extend([
            asked(Some(&skill)),
            turn("r4", false, true),
            asked(Some(&skill)),
            turn("r5", true, true),
        ]);
        let l = SkillLoop::of(&with_skill);
        assert_eq!(
            (l.succeeded, l.saved_runs.as_slice()),
            (2, &["r5".to_owned()][..])
        );
        // Known by its files alone (the request not kept), it is one too.
        let l = SkillLoop::of(&[asked(None), turn("r6", true, true)]);
        assert_eq!(
            (l.succeeded, l.saved_runs.as_slice()),
            (0, &["r6".to_owned()][..])
        );
        // The request marks only the turn that answers it.
        let l = SkillLoop::of(&[
            asked(Some(&skill)),
            turn("r7", true, false),
            asked(None),
            turn("r8", true, false),
        ]);
        assert_eq!(
            (l.succeeded, l.saved_runs.as_slice()),
            (1, &["r7".to_owned()][..])
        );
    }

    #[test]
    fn the_saved_skill_is_the_personal_one_the_turn_added() {
        let v = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        // Listed Personal skills; `ad-creative` is bundled.
        let personal = |id: &str| {
            ["tea", "tea-2", "Tea-House"]
                .into_iter()
                .find(|p| od_contracts::name_key(p) == od_contracts::name_key(id))
                .map(str::to_owned)
        };
        let pick = |added: Option<&[&str]>, written: &[&str]| {
            let added = added.map(v);
            saved_skill_id(added.as_deref(), &v(written), personal)
        };
        // In the Studio it ran in: what came into the list, not the file
        // (written as `tea`, a 409, renamed by `mv` and `sed` to `tea-2`).
        assert_eq!(pick(Some(&["tea-2"]), &["tea"]), Some("tea-2".into()));
        // Nothing came in (a 409, no other try): no skill, even though
        // another `tea` is listed.
        assert_eq!(pick(Some(&[]), &["tea"]), None);
        // Two came in (another window installed one): the one it wrote.
        assert_eq!(
            pick(Some(&["tea-2", "tea"]), &["tea-2"]),
            Some("tea-2".into())
        );
        // Reloaded: the last one it wrote that is listed as Personal, by
        // the daemon's name comparison.
        assert_eq!(pick(None, &["tea", "tea-2"]), Some("tea-2".into()));
        assert_eq!(pick(None, &["tea-house"]), Some("Tea-House".into()));
        // A bundled skill of the same name is never the one saved.
        assert_eq!(pick(None, &["ad-creative"]), None);
        assert_eq!(pick(Some(&["ad-creative"]), &["ad-creative"]), None);
    }

    #[test]
    fn a_retry_sends_the_request_and_shows_the_name_again() {
        let plain = ChatItem::user("u1".into(), "make a page".into())
            .with_attachments(vec!["a.png".into()]);
        assert_eq!(
            plain.retry(),
            Some(Retry::Own {
                text: "make a page".into(),
                files: vec!["a.png".into()]
            })
        );
        let prepared = ChatItem::user("u2".into(), "Save as skill".into())
            .with_sent(Some("# Save this project as a skill …".into()));
        assert_eq!(
            prepared.retry(),
            Some(Retry::Prepared {
                text: "# Save this project as a skill …".into(),
                shown: Some("Save as skill".into()),
            })
        );
        // Finalize shows its request: still prepared, nothing else shown.
        let finalize = ChatItem::user("u3".into(), "Write DESIGN.md".into())
            .with_sent(Some("Write DESIGN.md".into()));
        assert_eq!(
            finalize.retry(),
            Some(Retry::Prepared {
                text: "Write DESIGN.md".into(),
                shown: None,
            })
        );
    }

    #[test]
    fn the_process_line_says_how_long_and_how_many_steps() {
        let now = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
        assert_eq!(
            process_summary(now("Step 2 of 3", "Writing the page"), Some(12_400), 3),
            "Step 2 of 3 · Writing the page · 0:12",
            "while live: where, what, the clock; no step count"
        );
        assert_eq!(
            process_summary(now("Working", "Running a command"), None, 1),
            "Working · Running a command"
        );
        assert_eq!(
            process_summary(None, Some(83_000), 4),
            "Worked for 1:23 · 4 steps"
        );
        assert_eq!(process_summary(None, None, 2), "Worked · 2 steps");
        assert_eq!(
            process_summary(None, Some(-5), 1),
            "Worked for 0:00 · 1 step"
        );
    }

    #[test]
    fn tools_read_as_what_they_did() {
        assert_eq!(tool_label("TodoWrite"), "Updated plan");
        assert_eq!(tool_label("Write"), "Wrote");
        assert_eq!(tool_label("MultiEdit"), "Edited");
        assert_eq!(tool_label("mcp__contour__list"), "mcp__contour__list");
    }

    #[test]
    fn the_more_files_row_never_shows_its_internal_name() {
        let call = ToolCall {
            id: "turn-file-more".into(),
            name: crate::chat::MORE_FILES_TOOL.into(),
            summary: "+70 more files changed outside the file tools".into(),
            path: None,
            result: Some(false),
            files: Some(70),
            edited: None,
        };
        let (label, summary) = tool_texts(&call);
        assert_eq!(label, "+70 more files not listed");
        assert!(summary.is_empty());
        assert!(!label.contains("TurnFilesMore"));
    }
}
