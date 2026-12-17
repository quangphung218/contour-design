//! Track W3-agent UI (spec 1.1, 1.5): session mode toggle, side chat panel,
//! project memory panel, Design Jury switch and theater, conversation
//! export, and the warning for agents that can hang in "Ask first" mode.

use super::chat_view::{ChatItem, ItemKind, render_block};
use super::downloads::download;
use super::follow::{JumpToLatest, StickToBottom};
use super::icons::{Glyph, icon};
use super::sse::Sse;
use super::studio::StudioCtx;
use super::tasks::{Tasks, live};
use super::{Shell, api};
use crate::chat::{AssistantTurn, Block, TurnState};
use crate::events::{
    ChatRequest, CreateRunResponse, MessageRole, MessagesResponse, RunFrame, decode_frame,
};
use crate::i18n::{Locale, T, t, tf};
use crate::settings::PermissionMode;
use leptos::prelude::*;
use od_contracts::{
    ConversationResponse, CritiqueReport, CritiqueSettings, CritiqueStatus, MemoryEntry,
    MemoryResponse, MemorySource, PanelRole, SessionMode,
};
use send_wrapper::SendWrapper;
use serde_json::json;

/// Agents whose CLI can block on an approval prompt the daemon never
/// answers when the permission mode is "ask" (decision: keep the runtime,
/// warn in the UI).
const ASK_MODE_HANGS: [&str; 6] = ["copilot", "qwen", "amp", "qoder", "aider", "antigravity"];

/// A side-chat turn runs in chat mode whatever its conversation was
/// switched to in the main pane: a side question never edits files.
fn side_turn(req: ChatRequest) -> ChatRequest {
    ChatRequest {
        session_mode: Some(SessionMode::Chat),
        ..req
    }
}

fn mode_label(mode: SessionMode) -> (&'static str, &'static str) {
    match mode {
        SessionMode::Design => (t(T::ModeDesign), t(T::ModeDesignHint)),
        SessionMode::Chat => (t(T::ModeChat), t(T::ModeChatHint)),
        SessionMode::Plan => (t(T::ModePlan), t(T::ModePlanHint)),
    }
}

fn mode_id(mode: SessionMode) -> &'static str {
    match mode {
        SessionMode::Design => "design",
        SessionMode::Chat => "chat",
        SessionMode::Plan => "plan",
    }
}

/// Whether `title` names a side chat conversation, in any UI language.
pub fn is_side_chat_title(title: Option<&str>) -> bool {
    title.is_some_and(|t| Locale::ALL.iter().any(|l| T::SideChat.text(*l) == t))
}

impl StudioCtx {
    /// Switches the open conversation's mode; the next run uses it.
    pub fn set_session_mode(self, mode: SessionMode) {
        self.session_mode.set(mode);
        let Some(cid) = self.conversation_id.get_untracked() else {
            return;
        };
        self.tasks.spawn(async move {
            let path = format!("{}/conversations/{}", self.base(), api::seg(&cid));
            match api::patch::<_, ConversationResponse>(&path, &json!({ "sessionMode": mode }))
                .await
            {
                Ok(r) => self.conversations.update(|list| {
                    if let Some(c) = list.iter_mut().find(|c| c.id == r.conversation.id) {
                        *c = r.conversation;
                    }
                }),
                Err(e) => self
                    .notice
                    .set(Some(self.failed_to(T::SessionModeFailed, &e))),
            }
        });
    }

    /// Loads the project's Design Jury switch and memory.
    pub fn load_w3(self) {
        self.tasks.spawn(async move {
            if let Ok(s) = api::get::<CritiqueSettings>(&format!("{}/critique", self.base())).await
            {
                self.jury.set(s.enabled);
            }
        });
        self.reload_memory();
    }

    /// The settled jury report (with the shipped file) is stored when the
    /// run is finalized, just after its `end`: read it back.
    pub fn settle_jury(self, turn: RwSignal<AssistantTurn>) {
        let (Some(cid), Some(id)) = (
            self.conversation_id.get_untracked(),
            self.items.with_untracked(|items| {
                items.iter().find_map(|i| match &i.kind {
                    ItemKind::Assistant(t) if *t == turn => Some(i.id.clone()),
                    _ => None,
                })
            }),
        ) else {
            return;
        };
        self.tasks.spawn(async move {
            let path = format!("{}/conversations/{}/messages", self.base(), api::seg(&cid));
            for _ in 0..30 {
                let stored = api::get::<MessagesResponse>(&path)
                    .await
                    .ok()
                    .and_then(|r| r.messages.into_iter().find(|m| m.id == id))
                    .filter(|m| m.ended_at.is_some());
                if let Some(m) = stored {
                    let settled = AssistantTurn::from_stored(&m).critique;
                    if settled.is_some() {
                        turn.update(|t| t.critique = settled);
                    }
                    return;
                }
                gloo_timers::future::TimeoutFuture::new(100).await;
            }
        });
    }

    pub fn reload_memory(self) {
        self.tasks.spawn(async move {
            if let Ok(r) = api::get::<MemoryResponse>(&format!("{}/memory", self.base())).await {
                self.memory.set(r.memory);
            }
        });
    }
}

/// "Design ▾" in the composer: the session mode of the next message, as
/// a menu (#566; it was a row of its own over the chat). Off while a run
/// goes, as the mode is the conversation's.
#[component]
pub fn ModePicker(ctx: StudioCtx) -> impl IntoView {
    let open = RwSignal::new(false);
    let wrap = NodeRef::<leptos::html::Div>::new();
    super::composer::close_on_press_outside(open, wrap);
    let menu = NodeRef::<leptos::html::Div>::new();
    let current = move || mode_label(ctx.session_mode.get());
    view! {
        <div class="menu-wrap mode-picker" node_ref=wrap data-testid="session-mode">
            <button
                class="btn small ghost"
                class:active=move || open.get()
                data-testid="mode-picker"
                data-current=move || mode_id(ctx.session_mode.get())
                aria-haspopup="menu"
                aria-expanded=move || open.get().to_string()
                // The name holds the shown mode (WCAG 2.5.3).
                aria-label=move || format!("{}: {}", t(T::SessionMode), current().0)
                data-tip=move || current().1
                disabled=move || ctx.live_run.get().is_some()
                on:click=move |_| open.update(|o| *o = !*o)
            >
                <span class="btn-label-keep">{move || current().0}</span>
                {icon(Glyph::ChevronDown)}
            </button>
            <Show when=move || open.get()>
                <super::menu_scrim::MenuFocus menu=menu on_close=move || open.set(false)/>
                <div class="menu up mode-menu" role="menu" aria-label=t(T::SessionMode) node_ref=menu
                    on:keydown=move |ev| super::focus::menu_keys(&ev, ".menu-item")>
                    {[SessionMode::Design, SessionMode::Chat, SessionMode::Plan]
                        .into_iter()
                        .map(|m| {
                            let (label, hint) = mode_label(m);
                            view! {
                                <button
                                    class="menu-item"
                                    role="menuitemradio"
                                    data-mode=mode_id(m)
                                    aria-checked=move || (ctx.session_mode.get() == m).to_string()
                                    disabled=move || ctx.live_run.get().is_some()
                                    on:click=move |_| {
                                        open.set(false);
                                        ctx.set_session_mode(m);
                                    }
                                >
                                    <span class="mode-item">
                                        <span>{label}</span>
                                        <span class="subtle small-text">{hint}</span>
                                    </span>
                                    <span class="menu-hint">{move || (ctx.session_mode.get() == m).then(|| icon(Glyph::Check))}</span>
                                </button>
                            }
                        })
                        .collect_view()}
                </div>
            </Show>
        </div>
    }
}

/// Turns the Design Jury on or off for the project; a failed save puts
/// it back and says so.
pub(super) fn toggle_jury(ctx: StudioCtx) {
    let next = !ctx.jury.get_untracked();
    ctx.jury.set(next);
    ctx.tasks.spawn(async move {
        let path = format!("{}/critique", ctx.base());
        if let Err(e) =
            api::put::<_, CritiqueSettings>(&path, &CritiqueSettings { enabled: next }).await
        {
            ctx.jury.set(!next);
            let what = if next {
                T::JuryOnFailed
            } else {
                T::JuryOffFailed
            };
            ctx.notice.set(Some(ctx.failed_to(what, &e)));
        }
    });
}

/// The project memory, opened from the chat's ⋯ (`open`). It lives in the
/// chat header, not in that menu: closing the menu keeps what is typed.
#[component]
pub fn MemoryPanel(ctx: StudioCtx, open: RwSignal<bool>) -> impl IntoView {
    let draft = RwSignal::new(String::new());
    let base = move || format!("{}/memory", ctx.base());
    let apply = move |res: Result<MemoryResponse, api::HttpError>| match res {
        Ok(r) => ctx.memory.set(r.memory),
        Err(e) => ctx.notice.set(Some(ctx.failed_to(T::MemoryFailed, &e))),
    };
    let add = move || {
        let text = draft.get_untracked().trim().to_owned();
        if text.is_empty() {
            return;
        }
        draft.set(String::new());
        ctx.tasks.spawn(async move {
            apply(api::post(&base(), &json!({ "text": text })).await);
        });
    };
    let remove = move |id: String| {
        ctx.tasks.spawn(async move {
            apply(api::delete(&format!("{}/{}", base(), api::seg(&id))).await);
        });
    };
    let clear = move |_| {
        ctx.tasks.spawn(async move {
            match api::delete::<serde_json::Value>(&base()).await {
                Ok(_) => ctx.memory.set(Vec::new()),
                Err(e) => ctx.notice.set(Some(ctx.failed_to(T::MemoryFailed, &e))),
            }
        });
    };
    // Closed: focus back on the ⋯ it was opened from.
    let close = move || {
        open.set(false);
        focus_testid("conversation-menu");
    };
    view! {
        <Show when=move || open.get()>
            {
            let panel = NodeRef::<leptos::html::Div>::new();
            super::focus::focus_while_open(panel, |p| p.query_selector(super::focus::FIRST_ITEM).ok().flatten());
            view! {
            <div class="menu popover memory-panel" data-testid="memory-panel" role="dialog" aria-label=t(T::Memory) node_ref=panel
                // One listener for the panel: Esc closes it, Enter in the
                // field adds the fact (no listener inside one for the
                // same event, tests/nested_listeners.rs).
                on:keydown=move |ev: web_sys::KeyboardEvent| {
                    if ev.is_composing() {
                        return;
                    }
                    if ev.key() == "Escape" {
                        ev.prevent_default();
                        close();
                    } else if ev.key() == "Enter"
                        && ev
                            .target()
                            .and_then(|t| wasm_bindgen::JsCast::dyn_into::<web_sys::Element>(t).ok())
                            .and_then(|e| e.get_attribute("data-testid"))
                            .as_deref()
                            == Some("memory-input")
                    {
                        ev.prevent_default();
                        add();
                    }
                }>
                <div class="popover-head">
                    <strong>{icon(Glyph::Memory)}{t(T::Memory)}</strong>
                    <button class="icon-btn small" data-testid="memory-close" aria-label=t(T::Close) on:click=move |_| close()>{icon(Glyph::Close)}</button>
                </div>
                <p class="muted small-text">{t(T::MemoryHint)}</p>
                <ul class="memory-list">
                    {move || {
                        let list = ctx.memory.get();
                        if list.is_empty() {
                            return view! { <li class="memory-empty subtle">{t(T::MemoryEmpty)}</li> }.into_any();
                        }
                        list.into_iter().map(|m| memory_row(m, remove)).collect_view().into_any()
                    }}
                </ul>
                <div class="row">
                    <input
                        class="input"
                        data-testid="memory-input"
                        placeholder=t(T::MemoryPlaceholder)
                        prop:value=move || draft.get()
                        on:input=live(move |ev| draft.set(event_target_value(&ev)))
                    />
                    <button class="btn small primary" data-testid="memory-add" on:click=move |_| add()>
                        {icon(Glyph::Add)}
                        {t(T::MemoryAdd)}
                    </button>
                </div>
                <Show when=move || ctx.memory.with(|m| !m.is_empty())>
                    <button class="btn small ghost danger memory-clear" data-testid="memory-clear" on:click=clear>
                        {icon(Glyph::Delete)}
                        {t(T::MemoryClear)}
                    </button>
                </Show>
            </div>
            }
            }
        </Show>
    }
}

/// Focuses the element with `data-testid` `id` on the next frame, if it
/// shows.
pub(super) fn focus_testid(id: &'static str) {
    request_animation_frame(move || {
        let el = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| {
                d.query_selector(&format!("[data-testid={id}]"))
                    .ok()
                    .flatten()
            })
            .and_then(|el| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(el).ok());
        if let Some(el) = el {
            let _ = el.focus();
        }
    });
}

fn memory_row(m: MemoryEntry, remove: impl Fn(String) + Copy + 'static) -> impl IntoView {
    let id = m.id.clone();
    view! {
        <li class="memory-item" data-testid="memory-item">
            <span class="memory-text">{m.text}</span>
            {(m.source == MemorySource::Chat).then(|| view! { <span class="chip small-chip">{t(T::MemoryFromChat)}</span> })}
            <button
                class="icon-btn small danger"
                aria-label=t(T::Delete)
                data-testid="memory-delete"
                on:click=move |_| remove(id.clone())
            >
                {icon(Glyph::Close)}
            </button>
        </li>
    }
}

/// Downloads the open conversation as `format` (`md` or `json`).
pub(super) fn export_transcript(ctx: StudioCtx, format: &'static str) {
    let Some(cid) = ctx.conversation_id.get_untracked() else {
        return;
    };
    ctx.tasks.spawn(async move {
        let path = format!(
            "{}/conversations/{}/transcript?format={format}",
            ctx.base(),
            api::seg(&cid)
        );
        match api::get_bytes(&path).await {
            Ok(bytes) => {
                let short: String = cid.chars().take(8).collect();
                let mime = if format == "json" {
                    "application/json"
                } else {
                    "text/markdown"
                };
                download(&bytes, &format!("conversation-{short}.{format}"), mime);
            }
            Err(e) => ctx.notice.set(Some(ctx.failed_to(T::TranscriptFailed, &e))),
        }
    });
}

/// Copilot and Qwen in "Ask first" mode can block on a prompt nobody
/// answers until the idle timeout.
#[component]
pub fn AskModeWarning() -> impl IntoView {
    let shell = expect_context::<Shell>();
    move || {
        let ask = shell.config.with(|c| {
            c.as_ref()
                .is_some_and(|c| c.agent_permission_mode == PermissionMode::Ask)
        });
        // Tracked: the warning follows a settings change.
        shell.agents.track();
        let agent = shell
            .config
            .with(|c| c.as_ref().and_then(|c| c.agent_id.clone()))
            .or_else(|| shell.agent_id())?;
        (ask && ASK_MODE_HANGS.contains(&agent.as_str())).then(|| {
            let name = shell
                .agents
                .with(|a| match a {
                    Some(Ok(list)) => list.iter().find(|x| x.id == agent).map(|x| x.name.clone()),
                    _ => None,
                })
                .unwrap_or(agent);
            view! {
                <p class="warning-text" role="alert" data-testid="ask-mode-warning">
                    {icon(Glyph::Warning)}
                    <span>{tf(T::AskModeWarning, &[&name])}</span>
                </p>
            }
        })
    }
}

fn role_label(role: PanelRole) -> &'static str {
    match role {
        PanelRole::Designer => t(T::RoleDesigner),
        PanelRole::Critic => t(T::RoleCritic),
        PanelRole::Brand => t(T::RoleBrand),
        PanelRole::A11y => t(T::RoleA11y),
        PanelRole::Copy => t(T::RoleCopy),
    }
}

fn score(v: f64) -> String {
    format!("{v:.1}")
}

/// The Design Jury of one turn: a lane per panelist with its score per
/// round, the composite per round against the threshold, and the outcome.
#[component]
pub fn JuryTheater(turn: RwSignal<AssistantTurn>) -> impl IntoView {
    use crate::jury_replay::{self, Speed};
    let ctx = expect_context::<StudioCtx>();
    // Track C2: Interrupt (button or Esc) and a client-side Replay.
    let pending = RwSignal::new(false);
    let replay = RwSignal::new(None::<usize>);
    let speed = RwSignal::new(Speed::Fast);
    let tick = StoredValue::new(0u32);
    let tasks = Tasks::here();
    let interrupt = move || {
        let (running, run_id) = turn.with_untracked(|t| {
            let running = t.state.is_live()
                && t.critique
                    .as_ref()
                    .is_some_and(|c| c.status == CritiqueStatus::Running);
            (running, t.run_id.clone())
        });
        let Some(run_id) = run_id.filter(|_| running && !pending.get_untracked()) else {
            return;
        };
        pending.set(true);
        let path = format!("{}/critique/{}/interrupt", ctx.base(), api::seg(&run_id));
        tasks.spawn(async move {
            // Only a refusal re-enables it: the run's end settles the theater.
            if let Err(e) = api::post::<_, serde_json::Value>(&path, &serde_json::json!({})).await {
                pending.set(false);
                ctx.notice.set(Some(ctx.failed_to(T::JuryStopFailed, &e)));
            }
        });
    };
    let esc = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() != "Escape" || super::studio::is_editing(&ev) {
            return;
        }
        let dialog_open = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.query_selector("[role=dialog]").ok().flatten())
            .is_some();
        if !dialog_open {
            interrupt();
        }
    });
    on_cleanup(move || esc.remove());
    // Steps the replay at the chosen speed; a newer step cancels an older.
    Effect::new(move |_| {
        let (Some(at), speed) = (replay.get(), speed.get()) else {
            return;
        };
        let len = turn.with_untracked(|t| {
            t.critique
                .as_ref()
                .map_or(0, |r| jury_replay::frames(r).len())
        });
        tick.update_value(|n| *n += 1);
        let mine = tick.get_value();
        let Some(to) = jury_replay::next(at, len, speed) else {
            return;
        };
        tasks.spawn(async move {
            if speed == Speed::Fast {
                gloo_timers::future::TimeoutFuture::new(Speed::FAST_MS).await;
            }
            if tick.get_value() == mine && replay.get_untracked().is_some() {
                replay.set(Some(to));
            }
        });
    });
    move || {
        let (report, is_live) = turn.with(|t| Some((t.critique.clone()?, t.state.is_live())))?;
        if let Some(at) = replay.get() {
            let frames = jury_replay::frames(&report);
            let frame = frames.get(at).cloned().unwrap_or(report);
            let bar = view! {
                <span class="jury-controls">
                    <span class="badge outline">{t(T::JuryReadOnly)}</span>
                    <select class="small select-auto" data-testid="jury-replay-speed" aria-label=t(T::JuryReplaySpeed)
                        on:change=live(move |ev| speed.set(Speed::parse(&event_target_value(&ev))))>
                        {Speed::ALL.into_iter().map(|s| view! {
                            <option value=s.key() selected=move || speed.get() == s>{t(match s {
                                Speed::Paused => T::JuryPaused,
                                Speed::Fast => T::JuryFast,
                                Speed::Instant => T::JuryInstant,
                            })}</option>
                        }).collect_view()}
                    </select>
                    <span class="muted small mono" data-testid="jury-replay-step">{format!("{}/{}", at + 1, frames.len())}</span>
                    <button class="btn ghost small" data-testid="jury-replay-close" on:click=move |_| replay.set(None)>
                        {icon(Glyph::Close)}{t(T::JuryReplayExit)}
                    </button>
                </span>
            }
            .into_any();
            return Some(theater(ctx, frame, true, bar, true));
        }
        let running = is_live && report.status == CritiqueStatus::Running;
        let can_replay = !is_live && !report.rounds.is_empty();
        let controls = view! {
            <span class="jury-controls">
                {running.then(|| view! {
                    <button class="btn ghost small danger" data-testid="jury-interrupt"
                        disabled=move || pending.get()
                        on:click=move |_| interrupt()>
                        {icon(Glyph::Stop)}
                        {move || if pending.get() { t(T::JuryInterrupting) } else { t(T::JuryInterrupt) }}
                    </button>
                })}
                {can_replay.then(|| view! {
                    <button class="btn ghost small" data-testid="jury-replay"
                        on:click=move |_| { speed.set(Speed::Fast); replay.set(Some(0)); }>
                        {icon(Glyph::Play)}{t(T::JuryReplay)}
                    </button>
                })}
            </span>
        }
        .into_any();
        Some(theater(ctx, report, is_live, controls, false))
    }
}

fn theater(
    ctx: StudioCtx,
    report: CritiqueReport,
    live: bool,
    controls: AnyView,
    replaying: bool,
) -> impl IntoView {
    // A stream that ended before the settled report arrived.
    let status = if !live && report.status == CritiqueStatus::Running {
        CritiqueStatus::Interrupted
    } else {
        report.status
    };
    let composite = report.composite.map(score).unwrap_or_else(|| "–".into());
    let ship_round = report
        .ship_round
        .or_else(|| report.rounds.last().map(|r| r.n))
        .unwrap_or(0)
        .to_string();
    let outcome = match status {
        CritiqueStatus::Running => t(T::JuryReviewing).to_owned(),
        CritiqueStatus::Shipped => tf(T::JuryShipped, &[&ship_round, &composite]),
        CritiqueStatus::BelowThreshold => tf(T::JuryBelow, &[&ship_round, &composite]),
        CritiqueStatus::Interrupted => tf(T::JuryInterrupted, &[&composite]),
        CritiqueStatus::Degraded => tf(
            T::JuryDegraded,
            &[report.degraded_reason.as_deref().unwrap_or("?")],
        ),
    };
    let status_class = format!("jury-status {}", serde_status(status));
    let lanes = PanelRole::ALL
        .into_iter()
        .map(|role| {
            let scores: Vec<String> = report
                .rounds
                .iter()
                .filter_map(|r| r.panelists.iter().find(|p| p.role == role))
                .map(|p| p.score.map(score).unwrap_or_else(|| "·".into()))
                .collect();
            let latest = report
                .rounds
                .iter()
                .rev()
                .find_map(|r| r.panelists.iter().find(|p| p.role == role));
            let fixes = latest.map_or(0, |p| p.must_fix.len());
            let notes = latest.map(|p| p.notes.clone()).unwrap_or_default();
            // The designer drafts and does not score: show its intent.
            let scores = if role == PanelRole::Designer {
                vec![notes.chars().take(80).collect()]
            } else {
                scores
            };
            view! {
                <li class="jury-lane" data-testid="jury-lane" data-role=role.as_str() title=notes>
                    <span class="jury-role">{role_label(role)}</span>
                    <span class="jury-scores" class:mono=role != PanelRole::Designer>{scores.join(" → ")}</span>
                    {(fixes > 0).then(|| view! { <span class="jury-fix">{tf(T::JuryMustFix, &[&fixes.to_string()])}</span> })}
                </li>
            }
        })
        .collect_view();
    let ticker = report
        .rounds
        .iter()
        .map(|r| {
            let pass = r.composite.is_some_and(|c| c >= report.threshold);
            view! {
                <span class="jury-round" class:pass=pass data-testid="jury-round">
                    {tf(T::JuryRound, &[&r.n.to_string()])}": "
                    <strong>{r.composite.map(score).unwrap_or_else(|| "…".into())}</strong>
                </span>
            }
        })
        .collect_view();
    let artifact = report.artifact_path.clone();
    view! {
        <section class="jury" data-testid="jury" data-status=serde_status(status) data-replay=replaying.to_string()>
            <header class="jury-head">
                <strong>{icon(Glyph::Jury)}{t(T::DesignJury)}</strong>
                {controls}
                <span class="muted">{format!("≥ {}", score(report.threshold))}</span>
            </header>
            <ul class="jury-lanes">{lanes}</ul>
            <div class="jury-ticker">{ticker}</div>
            <p class=status_class data-testid="jury-outcome">
                {(status == CritiqueStatus::Running).then(|| view! { <span class="spinner"></span> })}
                {outcome}
            </p>
            {artifact.map(|path| {
                let open = path.clone();
                view! {
                    <button class="btn ghost small" data-testid="jury-artifact" on:click=move |_| ctx.open_file(&open)>
                        {t(T::JuryOpenArtifact)}" · "<span class="mono">{path}</span>
                    </button>
                }
            })}
        </section>
    }
}

fn serde_status(status: CritiqueStatus) -> &'static str {
    match status {
        CritiqueStatus::Running => "running",
        CritiqueStatus::Shipped => "shipped",
        CritiqueStatus::BelowThreshold => "below_threshold",
        CritiqueStatus::Interrupted => "interrupted",
        CritiqueStatus::Degraded => "degraded",
    }
}

/// The side chat: its own conversation in chat mode, with the same agent,
/// in a panel opened from a round button at the workspace's bottom right.
#[derive(Clone, Copy)]
pub struct SideChat {
    /// The panel is open.
    pub open: RwSignal<bool>,
    pub conversation_id: RwSignal<Option<String>>,
    pub items: RwSignal<Vec<ChatItem>>,
    pub live_run: RwSignal<Option<String>>,
    /// What is typed in the panel: here, not in the panel, so closing it
    /// keeps the text.
    pub draft: RwSignal<String>,
    /// An answer ended while the panel was closed and is not seen yet.
    pub unseen: RwSignal<bool>,
    loaded: StoredValue<bool>,
    stream: StoredValue<Option<SendWrapper<Sse>>>,
}

impl SideChat {
    pub(crate) fn new() -> Self {
        Self {
            open: RwSignal::new(false),
            conversation_id: RwSignal::new(None),
            items: RwSignal::new(Vec::new()),
            live_run: RwSignal::new(None),
            draft: RwSignal::new(String::new()),
            unseen: RwSignal::new(false),
            loaded: StoredValue::new(false),
            stream: StoredValue::new(None),
        }
    }

    pub fn close_stream(self) {
        self.stream.set_value(None);
    }

    /// Opens the panel, loading its history the first time.
    pub fn show(self, ctx: StudioCtx) {
        self.open.set(true);
        self.unseen.set(false);
        if self.loaded.get_value() {
            return;
        }
        self.loaded.set_value(true);
        let Some(cid) = self.conversation_id.get_untracked() else {
            return;
        };
        ctx.tasks.spawn(async move {
            let path = format!("{}/conversations/{}/messages", ctx.base(), api::seg(&cid));
            let Ok(res) = api::get::<MessagesResponse>(&path).await else {
                return;
            };
            // A keep turn's row (#602) belongs to the main chat's undo.
            let items = res
                .messages
                .iter()
                .filter_map(|m| match m.role {
                    MessageRole::User => Some(ChatItem::user(m.id.clone(), m.content.clone())),
                    MessageRole::Assistant => Some(ChatItem::assistant(
                        m.id.clone(),
                        RwSignal::new(AssistantTurn::from_stored(m)),
                    )),
                    MessageRole::Keep => None,
                })
                .collect();
            self.items.set(items);
        });
    }

    fn send(self, ctx: StudioCtx, text: String) {
        let text = text.trim().to_owned();
        if text.is_empty() || self.live_run.get_untracked().is_some() {
            return;
        }
        let shell = ctx.shell;
        let (user_id, assistant_id) = (api::random_id(), api::random_id());
        let turn = RwSignal::new(AssistantTurn::new());
        self.items.update(|items| {
            items.push(ChatItem::user(user_id.clone(), text.clone()));
            items.push(ChatItem::assistant(assistant_id.clone(), turn));
        });
        let Some(agent_id) = shell.agent_id() else {
            fail(turn, t(T::NoAgentSelected).to_owned());
            return;
        };
        self.live_run.set(Some(String::new()));
        // Both requests run to their end even if the Studio goes; only the
        // side chat's update waits on it.
        let base = ctx.base();
        let project_id = ctx.project_id.get_value();
        let known = self.conversation_id.get_untracked();
        let req = ChatRequest {
            agent_id,
            message: text,
            project_id: ctx.project_id.get_value(),
            user_message_id: Some(user_id),
            assistant_message_id: Some(assistant_id),
            client_request_id: Some(api::random_id()),
            model: shell
                .config
                .with_untracked(|c| c.as_ref().and_then(|c| c.model.clone())),
            locale: Some(shell.locale.get_untracked().tag().to_owned()),
            ..ChatRequest::default()
        };
        let work = async move {
            let (cid, created) = match known {
                Some(cid) => (cid, None),
                None => {
                    let body = json!({ "title": t(T::SideChat), "sessionMode": "chat" });
                    let path = format!("{base}/conversations");
                    match api::post::<_, ConversationResponse>(&path, &body).await {
                        Ok(r) => (r.conversation.id.clone(), Some(r.conversation.id)),
                        Err(e) => return (None, Err(e)),
                    }
                }
            };
            let req = ChatRequest {
                conversation_id: Some(cid),
                sent_at: Some(js_sys::Date::now() as i64),
                ..req
            };
            let run = api::post::<_, CreateRunResponse>("/api/runs", &side_turn(req)).await;
            // Not a call on the project's path: the project is named here
            // (deleted from another tab, QA-076).
            if let Err(e) = &run {
                api::note_project(&project_id, e);
            }
            (created, run.map(|r| r.run_id))
        };
        ctx.tasks.spawn_then(work, move |(created, run)| {
            if let Some(id) = created {
                self.conversation_id.set(Some(id));
                ctx.reload_conversations();
            }
            match run {
                Ok(run_id) => self.attach(ctx, run_id, turn),
                Err(e) => {
                    fail(turn, ctx.failed_to(T::MessageFailed, &e));
                    self.live_run.set(None);
                }
            }
        });
    }

    fn attach(self, ctx: StudioCtx, run_id: String, turn: RwSignal<AssistantTurn>) {
        self.live_run.set(Some(run_id.clone()));
        let url = format!("/api/runs/{}/events", api::seg(&run_id));
        let stream = Sse::open(
            &url,
            &["start", "agent", "error", "end"],
            move |name, data| {
                let frame = decode_frame(name, &data);
                let ended = matches!(frame, RunFrame::End(_));
                turn.update(|t| t.apply(frame));
                if ended {
                    self.finish(ctx);
                }
            },
            move || {
                if turn.with_untracked(|t| t.state.is_live()) {
                    fail(turn, t(T::LostRunStream).to_owned());
                }
                self.finish(ctx);
            },
        );
        match stream {
            Some(s) => self.stream.set_value(Some(SendWrapper::new(s))),
            None => {
                fail(turn, t(T::CannotOpenRunStream).to_owned());
                self.live_run.set(None);
            }
        }
    }

    fn finish(self, ctx: StudioCtx) {
        self.live_run.set(None);
        if !self.open.get_untracked() {
            self.unseen.set(true);
        }
        self.stream.with_value(|s| {
            if let Some(s) = s {
                s.close();
            }
        });
        ctx.tasks.spawn(async move {
            self.stream.set_value(None);
        });
        // A side question may still touch files (or memory).
        ctx.refresh_files();
        ctx.reload_memory();
    }

    /// Stops the side question's run. The request goes whatever the panel
    /// does; a refusal says so in the Studio while it is there (#442), and
    /// leaves the turn as it is: the run still goes.
    fn cancel(self, ctx: StudioCtx) {
        let Some(run_id) = self.live_run.get_untracked().filter(|r| !r.is_empty()) else {
            return;
        };
        let path = format!("/api/runs/{}/cancel", api::seg(&run_id));
        ctx.tasks.spawn_then(
            async move { api::post::<_, serde_json::Value>(&path, &json!({})).await },
            move |res| {
                if let Err(e) = res {
                    ctx.notice.set(Some(ctx.failed_to(T::StopFailed, &e)));
                }
            },
        );
    }
}

fn fail(turn: RwSignal<AssistantTurn>, message: String) {
    turn.update(|t| {
        t.blocks.push(Block::Error(message));
        t.state = TurnState::Failed;
    });
}

/// The side chat's round button, at the preview's bottom right (CSS moves
/// it clear of the preview's own panels). Only while the chat column is
/// hidden (CSS, #566): with it shown, the chat's ⋯ opens the side chat. A dot on it says an answer is on
/// its way or came while the panel was closed.
#[component]
pub fn SideChatFab(ctx: StudioCtx) -> impl IntoView {
    let side = ctx.side;
    let focus = super::files_panel::FilesUi::get().focus;
    // Under 481 px the Studio shows one pane at a time (the CSS).
    let one_pane = RwSignal::new(one_pane_window());
    let resize =
        window_event_listener(leptos::ev::resize, move |_| one_pane.set(one_pane_window()));
    on_cleanup(move || resize.remove());
    let chat_hidden = move || {
        ctx.chat.collapsed.get()
            || focus.get()
            || (one_pane.get() && ctx.pane.get() != super::studio::NarrowPane::Chat)
    };
    let news = move || {
        if side.live_run.with(Option::is_some) {
            "live"
        } else if side.unseen.get() {
            "unseen"
        } else {
            "none"
        }
    };
    view! {
        <Show when=chat_hidden>
        <button
            class="side-fab"
            data-testid="side-chat-fab"
            aria-label=t(T::SideChatHint)
            data-tip=t(T::SideChatHint)
            aria-expanded=move || side.open.get().to_string()
            aria-controls="side-chat-panel"
            data-news=news
            on:click=move |_| side.show(ctx)
        >
            {icon(Glyph::SideChat)}
            <Show when=move || news() != "none">
                <span class="fab-dot" aria-hidden="true"></span>
            </Show>
        </button>
        </Show>
    }
}

/// Whether the window shows one Studio pane at a time (the CSS breakpoint).
fn one_pane_window() -> bool {
    web_sys::window()
        .and_then(|w| w.match_media("(max-width: 480px)").ok().flatten())
        .is_some_and(|m| m.matches())
}

/// Focuses the side chat's round button once it shows again; with the
/// chat column shown it has none (#566), and focus goes back to the chat's
/// ⋯, where the side chat was opened from.
fn focus_fab() {
    request_animation_frame(|| {
        let shown = |sel: &str| {
            web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.query_selector(sel).ok().flatten())
                .and_then(|el| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(el).ok())
                // `display: none` has no offset parent.
                .filter(|el| el.offset_parent().is_some())
        };
        if let Some(el) = shown("[data-testid=side-chat-fab]")
            .or_else(|| shown("[data-testid=conversation-menu]"))
        {
            let _ = el.focus();
        }
    });
}

/// The side chat panel while it is open, over the workspace's bottom
/// right (a full-screen sheet on a phone). Closing it keeps what is typed
/// and the answer on its way: both live in [`SideChat`], not here.
#[component]
pub fn SideChatPanel(ctx: StudioCtx) -> impl IntoView {
    type KeyCallback = wasm_bindgen::closure::Closure<dyn FnMut(web_sys::KeyboardEvent)>;
    let side = ctx.side;
    // What the phone sheet made inert, given back when it closes.
    let held = StoredValue::new_local(Vec::<web_sys::Element>::new());
    let release = move || {
        let _ = held.try_update_value(|v| {
            for el in v.drain(..) {
                let _ = el.remove_attribute("inert");
            }
        });
    };
    let close = move || {
        release();
        side.open.set(false);
        focus_fab();
    };
    // The sheet covers the window: what is under it takes no focus, no
    // click and no screen reader while it is open.
    let sheet = RwSignal::new(is_sheet());
    let resize = window_event_listener(leptos::ev::resize, move |_| sheet.set(is_sheet()));
    Effect::new(move |_| {
        let trap = side.open.get() && sheet.get();
        release();
        if trap {
            request_animation_frame(move || {
                let still = side.open.try_get_untracked() == Some(true)
                    && sheet.try_get_untracked() == Some(true);
                if let Some(panel) = panel_element().filter(|_| still) {
                    let made = inert_outside(&panel);
                    let _ = held.try_update_value(|v| v.extend(made));
                }
            });
        }
    });
    // The panel's keys, on the window's capture phase and stopped there
    // (as `MenuScrim`): Esc inside the panel closes it and reaches no other
    // Esc handler (the Studio's present, comment mode and tools, a running
    // Design Jury, the composer's menus). An IME composing keeps its Esc.
    // On the phone sheet, Tab and Shift+Tab go round inside the panel.
    let key = KeyCallback::new(move |ev: web_sys::KeyboardEvent| {
        if side.open.try_get_untracked() != Some(true) {
            return;
        }
        let Some(panel) = panel_element() else {
            return;
        };
        match ev.key().as_str() {
            "Escape" if !ev.is_composing() && target_inside(&ev, &panel) => {
                ev.stop_immediate_propagation();
                ev.prevent_default();
                close();
            }
            "Tab" if sheet.try_get_untracked() == Some(true) => tab_round(&ev, &panel),
            _ => {}
        }
    });
    if let Some(w) = web_sys::window() {
        let _ = w.add_event_listener_with_callback_and_bool(
            "keydown",
            wasm_bindgen::JsCast::unchecked_ref(key.as_ref()),
            true,
        );
    }
    let key = StoredValue::new_local(key);
    on_cleanup(move || {
        resize.remove();
        release();
        if let Some(w) = web_sys::window() {
            key.with_value(|k| {
                let _ = w.remove_event_listener_with_callback_and_bool(
                    "keydown",
                    wasm_bindgen::JsCast::unchecked_ref(k.as_ref()),
                    true,
                );
            });
        }
    });
    view! {
        <Show when=move || side.open.get()>
            <SideChatView ctx=ctx on_close=Callback::new(move |()| close())/>
        </Show>
    }
}

/// The panel shows as a full-window sheet (the CSS breakpoint).
fn is_sheet() -> bool {
    web_sys::window()
        .and_then(|w| w.match_media("(max-width: 640px)").ok().flatten())
        .is_some_and(|m| m.matches())
}

fn panel_element() -> Option<web_sys::Element> {
    web_sys::window()?
        .document()?
        .query_selector("[data-testid=side-chat]")
        .ok()
        .flatten()
}

fn target_inside(ev: &web_sys::KeyboardEvent, panel: &web_sys::Element) -> bool {
    ev.target()
        .and_then(|t| wasm_bindgen::JsCast::dyn_into::<web_sys::Node>(t).ok())
        .is_some_and(|n| panel.contains(Some(&n)))
}

/// Makes inert every element beside `panel` and beside each of its
/// ancestors up to `<body>`; returns those it changed (not ones already
/// inert, which stay so).
fn inert_outside(panel: &web_sys::Element) -> Vec<web_sys::Element> {
    let mut made = Vec::new();
    let mut el = panel.clone();
    while let Some(parent) = el.parent_element() {
        if parent.tag_name() == "BODY" {
            break;
        }
        let kids = parent.children();
        for i in 0..kids.length() {
            if let Some(kid) = kids
                .item(i)
                .filter(|k| *k != el && !k.has_attribute("inert"))
            {
                let _ = kid.set_attribute("inert", "");
                made.push(kid);
            }
        }
        el = parent;
    }
    made
}

/// Tab past the last control (Shift+Tab before the first, or from outside)
/// goes round to the other end of the panel.
fn tab_round(ev: &web_sys::KeyboardEvent, panel: &web_sys::Element) {
    const FOCUSABLE: &str = "button:not([disabled]), textarea:not([disabled]), \
        input:not([disabled]), select:not([disabled]), a[href], [tabindex]:not([tabindex='-1'])";
    let Ok(list) = panel.query_selector_all(FOCUSABLE) else {
        return;
    };
    let items: Vec<web_sys::HtmlElement> = (0..list.length())
        .filter_map(|i| list.item(i))
        .filter_map(|n| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(n).ok())
        .filter(|e| {
            let r = e.get_bounding_client_rect();
            r.width() > 0.0 || r.height() > 0.0
        })
        .collect();
    let (Some(first), Some(last)) = (items.first(), items.last()) else {
        return;
    };
    let active = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.active_element());
    let at = |e: &web_sys::HtmlElement| active.as_ref() == Some(e.as_ref());
    let inside = active
        .as_ref()
        .is_some_and(|a| panel.contains(Some(a.as_ref())));
    let to = if !inside {
        Some(if ev.shift_key() { last } else { first })
    } else if ev.shift_key() && at(first) {
        Some(last)
    } else if !ev.shift_key() && at(last) {
        Some(first)
    } else {
        None
    };
    if let Some(el) = to {
        ev.prevent_default();
        let _ = el.focus();
    }
}

#[component]
pub fn SideChatView(ctx: StudioCtx, on_close: Callback<()>) -> impl IntoView {
    let side = ctx.side;
    let draft = side.draft;
    let list_ref = NodeRef::<leptos::html::Div>::new();
    let composer = NodeRef::<leptos::html::Textarea>::new();
    let follow = StickToBottom::new(list_ref);
    // Opened: the caret goes to the end of what was typed before.
    Effect::new(move |_| {
        if let Some(el) = composer.get() {
            request_animation_frame(move || {
                let _ = el.focus();
                let end = u32::try_from(el.value().encode_utf16().count()).unwrap_or(u32::MAX);
                let _ = el.set_selection_range(end, end);
            });
        }
    });
    Effect::new(move |prev: Option<Option<String>>| {
        let last = side.items.with(|items| {
            if let Some(ItemKind::Assistant(turn)) = items.last().map(|i| &i.kind) {
                turn.track();
            }
            items.last().map(|i| i.id.clone())
        });
        list_ref.track();
        follow.changed(prev.is_none_or(|p| p != last));
        last
    });
    let send = move || {
        let text = draft.get_untracked();
        if text.trim().is_empty() || side.live_run.get_untracked().is_some() {
            return;
        }
        draft.set(String::new());
        side.send(ctx, text);
    };
    // Forms belong to the main chat; here they only show.
    let never = Signal::derive(|| false);
    view! {
        <section class="side-chat" id="side-chat-panel" data-testid="side-chat" aria-label=t(T::SideChat)>
            <div class="side-chat-head">
                {icon(Glyph::SideChat)}
                <span class="side-chat-title">{t(T::SideChat)}</span>
                <span class="spacer"></span>
                <button class="icon-btn" data-testid="side-chat-close" aria-label=t(T::Close) data-tip=t(T::Close) data-tip-pos="left" on:click=move |_| on_close.run(())>
                    {icon(Glyph::Close)}
                </button>
            </div>
            <p class="mode-hint">{t(T::SideChatHint)}</p>
            <div class="messages" node_ref=list_ref data-testid="side-messages" on:wheel=move |ev| follow.on_wheel(&ev) on:scroll=move |_| follow.on_scroll()>
                <For
                    each=move || side.items.get()
                    key=|item| item.id.clone()
                    children=move |item| match item.kind {
                        ItemKind::User(text) => view! { <div class="msg user" data-testid="side-user-msg">{text}</div> }.into_any(),
                        ItemKind::Assistant(turn) => view! {
                            <div class="msg assistant" data-testid="side-assistant-msg"
                                data-state=move || format!("{:?}", turn.with(|t| t.state)).to_lowercase()>
                                {move || turn.with(|tn| tn.blocks.iter().cloned().map(|b| render_block(b, turn, never)).collect_view())}
                                {move || turn.with(|tn| tn.state.is_live().then(|| view! {
                                    <div class="run-status" role="status"><span class="spinner"></span>{t(T::Working)}</div>
                                }))}
                            </div>
                        }.into_any(),
                    }
                />
                <JumpToLatest follow=follow composer="[data-testid=side-composer]"/>
            </div>
            <div class="composer">
                <textarea
                    class="composer-input"
                    data-testid="side-composer"
                    node_ref=composer
                    rows="2"
                    placeholder=t(T::SideChatPlaceholder)
                    prop:value=move || draft.get()
                    on:input=live(move |ev| draft.set(event_target_value(&ev)))
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        if ev.key() == "Enter" && !ev.shift_key() && !ev.is_composing() {
                            ev.prevent_default();
                            send();
                        }
                    }
                ></textarea>
                <div class="composer-actions">
                    <Show when=move || side.live_run.get().is_some()>
                        <button class="btn small ghost danger" on:click=move |_| side.cancel(ctx)>{icon(Glyph::Stop)}{t(T::Stop)}</button>
                    </Show>
                    <span class="spacer"></span>
                    <button
                        class="btn small primary send-btn"
                        data-testid="side-send"
                        disabled=move || side.live_run.get().is_some() || draft.with(|d| d.trim().is_empty())
                        on:click=move |_| send()
                    >
                        {icon(Glyph::Send)}
                        {t(T::Send)}
                    </button>
                </div>
            </div>
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_turns_are_pinned_to_chat_mode() {
        let req = ChatRequest {
            session_mode: Some(SessionMode::Design),
            message: "why?".into(),
            ..ChatRequest::default()
        };
        let sent = side_turn(req);
        assert_eq!(sent.session_mode, Some(SessionMode::Chat));
        assert_eq!(sent.message, "why?");
    }
}
