//! Message center, local edition: the original's message center shows
//! remote platform notices; here the notices that make sense offline are
//! the app's own (runs that finished, failed or were canceled, also those
//! started by automations), with read and archive state per browser.
//!
//! One [`Feed`] app-wide holds the messages and that state: the page
//! (`/inbox`) and the sidebar's [`Bell`] show the same. The run watcher
//! (`notify.rs`) hands it each poll's runs; the feed polls nothing itself.

use super::icons::{Glyph, icon};
use super::leave_guard::use_open_after_click;
use super::manage::{local_time, store, stored};
use super::tasks::Tasks;
use super::{ago, api};
use crate::i18n::{T, t, tf};
use leptos::html::Div;
use leptos::prelude::*;
use leptos_router::components::A;
use od_contracts::{ProjectsResponse, RunInfo, RunStatus};
use std::collections::{BTreeMap, BTreeSet};

const READ_KEY: &str = "od.inbox.read";
const ARCHIVED_KEY: &str = "od.inbox.archived";
/// Messages kept in view.
const MAX_MESSAGES: usize = 100;
/// Messages the bell's popup lists; the page lists them all.
const BELL_MESSAGES: usize = 20;

fn id_set(key: &str) -> BTreeSet<String> {
    parse_ids(stored(key).as_deref())
}

fn parse_ids(v: Option<&str>) -> BTreeSet<String> {
    v.map(|v| {
        v.split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    })
    .unwrap_or_default()
}

fn save_set(key: &str, set: &BTreeSet<String>) {
    store(key, &set.iter().cloned().collect::<Vec<_>>().join(","));
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    id: String,
    status: RunStatus,
    project_id: Option<String>,
    project: String,
    /// What was asked, when the run belongs to a conversation.
    prompt: Option<String>,
    at: i64,
}

/// Longest title, in characters, before it is cut.
const TITLE_CHARS: usize = 60;

/// A message's title: the first line of what was asked, cut to
/// [`TITLE_CHARS`]; `None` when nothing was asked (an automation run).
fn title_of(prompt: Option<&str>) -> Option<String> {
    let line = prompt?.lines().map(str::trim).find(|l| !l.is_empty())?;
    if line.chars().count() <= TITLE_CHARS {
        return Some(line.to_owned());
    }
    let cut: String = line.chars().take(TITLE_CHARS - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// The messages of `runs`: the ended ones, newest first, at most
/// [`MAX_MESSAGES`]. A project missing from `names` was deleted.
fn messages_of(runs: &[RunInfo], names: &BTreeMap<String, String>) -> Vec<Message> {
    let mut list: Vec<Message> = runs
        .iter()
        .filter(|r| r.status.is_terminal())
        .map(|r| Message {
            id: r.id.clone(),
            status: r.status,
            project: r
                .project_id
                .as_ref()
                .and_then(|p| names.get(p).cloned())
                .unwrap_or_else(|| t(T::DeletedProject).to_owned()),
            project_id: r.project_id.clone().filter(|p| names.contains_key(p)),
            prompt: r.prompt.clone(),
            at: r.ended_at.unwrap_or(r.created_at),
        })
        .collect();
    list.sort_by_key(|a| std::cmp::Reverse(a.at));
    list.truncate(MAX_MESSAGES);
    list
}

/// The ended runs of `before` and `runs`, one per id (the later read
/// wins), newest first, at most [`MAX_MESSAGES`]: the messages show no
/// more.
fn with_ended(before: Option<&[RunInfo]>, runs: &[RunInfo]) -> Vec<RunInfo> {
    let mut by_id: BTreeMap<&str, &RunInfo> = BTreeMap::new();
    for r in before.unwrap_or_default().iter().chain(runs) {
        if r.status.is_terminal() {
            by_id.insert(&r.id, r);
        }
    }
    let mut list: Vec<RunInfo> = by_id.into_values().cloned().collect();
    list.sort_by_key(|r| std::cmp::Reverse(r.ended_at.unwrap_or(r.created_at)));
    list.truncate(MAX_MESSAGES);
    list
}

/// [`with_ended`] for the run watcher's tests.
#[cfg(test)]
pub(crate) fn with_ended_for_tests(before: &[RunInfo], runs: &[RunInfo]) -> Vec<RunInfo> {
    with_ended(Some(before), runs)
}

/// Messages neither read nor archived.
fn unread_in(list: &[Message], read: &BTreeSet<String>, archived: &BTreeSet<String>) -> usize {
    list.iter()
        .filter(|m| !read.contains(&m.id) && !archived.contains(&m.id))
        .count()
}

/// The count a badge shows: up to 9, then "9+".
fn badge_text(n: usize) -> String {
    if n > 9 {
        "9+".to_owned()
    } else {
        n.to_string()
    }
}

/// Projects of `runs` whose name was never asked for: a project made
/// since the last read. One already asked for and not found stays a
/// deleted project; it is not asked for again on every poll.
fn unasked<'a>(runs: &'a [RunInfo], asked: &BTreeSet<String>) -> Vec<&'a str> {
    runs.iter()
        .filter_map(|r| r.project_id.as_deref())
        .filter(|p| !asked.contains(*p))
        .collect()
}

/// The messages and their read and archive state, app-wide.
#[derive(Clone, Copy)]
pub struct Feed {
    /// The ended runs of the run watcher's last poll; `None` before it.
    runs: RwSignal<Option<Vec<RunInfo>>>,
    names: RwSignal<Option<BTreeMap<String, String>>>,
    /// Projects a names read was made for (see [`unasked`]).
    asked: StoredValue<BTreeSet<String>>,
    naming: StoredValue<bool>,
    read: RwSignal<BTreeSet<String>>,
    archived: RwSignal<BTreeSet<String>>,
    messages: Memo<Option<Vec<Message>>>,
    tasks: Tasks,
}

impl Feed {
    /// Made once, in the shell, before the run watcher.
    pub fn provide() {
        let runs = RwSignal::new(None::<Vec<RunInfo>>);
        let names = RwSignal::new(None::<BTreeMap<String, String>>);
        let messages = Memo::new(move |_| {
            let names = names.get();
            runs.with(|r| {
                let r = r.as_ref()?;
                // A run of a project waits for the names; none: nothing to wait for.
                if names.is_none() && r.iter().any(|r| r.project_id.is_some()) {
                    return None;
                }
                Some(messages_of(r, &names.unwrap_or_default()))
            })
        });
        let feed = Self {
            runs,
            names,
            asked: StoredValue::new(BTreeSet::new()),
            naming: StoredValue::new(false),
            read: RwSignal::new(id_set(READ_KEY)),
            archived: RwSignal::new(id_set(ARCHIVED_KEY)),
            messages,
            tasks: Tasks::here(),
        };
        // Another window of the app marked or archived.
        let other =
            window_event_listener(leptos::ev::storage, move |ev| match ev.key().as_deref() {
                Some(READ_KEY) => feed.read.set(parse_ids(ev.new_value().as_deref())),
                Some(ARCHIVED_KEY) => feed.archived.set(parse_ids(ev.new_value().as_deref())),
                _ => {}
            });
        on_cleanup(move || other.remove());
        provide_context(feed);
    }

    #[must_use]
    pub fn get() -> Self {
        expect_context::<Self>()
    }

    /// The ended runs one poll saw (the run watcher), added to those
    /// before: a poll lists only the runs made lately (`notify.rs:Watch`).
    /// A run of a project not asked for yet reads the names.
    pub fn take_runs(self, runs: &[RunInfo]) {
        let Some(ended) = self
            .runs
            .try_with_untracked(|before| with_ended(before.as_deref(), runs))
        else {
            return;
        };
        let new_project = self
            .asked
            .try_with_value(|a| !unasked(&ended, a).is_empty())
            .unwrap_or(false);
        if self.runs.try_with_untracked(|r| r.as_ref() != Some(&ended)) == Some(true) {
            self.runs.set(Some(ended));
        }
        if new_project {
            self.read_names();
        }
    }

    /// Reads the project names again (a project renamed or deleted since):
    /// on opening the page or the bell, and for a new project. One read at
    /// a time; a run that comes during it asks again on the next poll.
    pub fn read_names(self) {
        if self.naming.try_get_value() != Some(false) {
            return;
        }
        self.naming.set_value(true);
        let ids: Vec<String> = self.runs.with_untracked(|r| {
            r.iter()
                .flatten()
                .filter_map(|r| r.project_id.clone())
                .collect()
        });
        self.asked.update_value(|a| a.extend(ids));
        self.tasks.spawn(async move {
            let got = api::get::<ProjectsResponse>("/api/projects")
                .await
                .map(|r| r.projects.into_iter().map(|p| (p.id, p.name)).collect());
            let _ = self.naming.try_set_value(false);
            match got {
                Ok(names) => {
                    self.names.try_set(Some(names));
                }
                // Unreadable: the messages show, each in a deleted project.
                Err(_) => {
                    self.names.try_update(|n| {
                        n.get_or_insert_default();
                    });
                }
            }
        });
    }

    fn unread(self) -> usize {
        self.messages.with(|m| {
            m.as_deref().map_or(0, |m| {
                self.read
                    .with(|r| self.archived.with(|a| unread_in(m, r, a)))
            })
        })
    }

    fn is_read(self, id: &str) -> bool {
        self.read.with(|r| r.contains(id))
    }

    fn is_archived(self, id: &str) -> bool {
        self.archived.with(|a| a.contains(id))
    }

    fn mark(self, id: &str) {
        self.read.update(|s| {
            s.insert(id.to_owned());
        });
        save_set(READ_KEY, &self.read.get_untracked());
    }

    fn mark_all(self) {
        let ids: Vec<String> = self
            .messages
            .with_untracked(|m| m.iter().flatten().map(|m| m.id.clone()).collect());
        self.read.update(|s| s.extend(ids));
        save_set(READ_KEY, &self.read.get_untracked());
    }

    /// Archives `id`, or moves it back when archived.
    fn archive(self, id: String) {
        self.archived.update(|s| {
            if !s.remove(&id) {
                s.insert(id);
            }
        });
        save_set(ARCHIVED_KEY, &self.archived.get_untracked());
    }
}

/// The state's icon, words and color class of a message.
fn face(m: &Message) -> (Glyph, &'static str, &'static str) {
    match m.status {
        RunStatus::Succeeded => (Glyph::CheckCircle, t(T::NotifyDone), "ok-text"),
        RunStatus::Failed => (Glyph::Failed, t(T::NotifyFailed), "error-text"),
        _ => (Glyph::Stop, t(T::RunStateCanceled), "muted"),
    }
}

/// A message's icon, title (or state), project and time: the page's rows
/// and the bell's.
fn summary(m: &Message) -> impl IntoView + use<> {
    let (glyph, state, class) = face(m);
    // Named by what was asked; the state is a badge.
    let title = title_of(m.prompt.as_deref());
    view! {
        <span class=class>{icon(glyph)}</span>
        <span class="grow">
            {match title {
                Some(title) => view! {
                    <strong class="inbox-title" data-testid="inbox-title">{title}</strong>
                    " "<span class=format!("badge outline {class}") data-testid="inbox-state">{state}</span>
                }.into_any(),
                None => view! { <strong data-testid="inbox-title">{state}</strong> }.into_any(),
            }}
            <span class="muted block small">{tf(T::InboxRunIn, &[&m.project])}" · "<span title=local_time(m.at)>{ago(m.at)}</span></span>
        </span>
    }
}

#[component]
pub fn Inbox() -> impl IntoView {
    let feed = Feed::get();
    let show_archived = RwSignal::new(false);
    feed.read_names();
    let unread = move || feed.unread();
    view! {
        <section class="page narrow" data-testid="inbox">
            <header class="page-head">
                <div class="page-title">
                    <h1>{t(T::MessageCenter)}</h1>
                    {move || (unread() > 0).then(|| view! { <span class="badge accent" data-testid="inbox-unread">{badge_text(unread())}</span> })}
                    <p class="page-sub">{t(T::MessageCenterIntro)}</p>
                </div>
                <div class="row">
                    <div class="segmented small" role="tablist" on:keydown=move |ev| super::focus::group_keys(&ev, true)>
                        <button class="seg" role="tab" aria-selected=move || (!show_archived.get()).to_string() tabindex=move || super::focus::roving(!show_archived.get()) class:active=move || !show_archived.get() on:click=move |_| show_archived.set(false)>{t(T::Inbox)}</button>
                        <button class="seg" role="tab" data-testid="inbox-archived-tab" aria-selected=move || show_archived.get().to_string() tabindex=move || super::focus::roving(show_archived.get()) class:active=move || show_archived.get() on:click=move |_| show_archived.set(true)>{t(T::Archived)}</button>
                    </div>
                    <button class="btn small" data-testid="inbox-mark-all" on:click=move |_| feed.mark_all()>{icon(Glyph::Check)}{t(T::MarkAllRead)}</button>
                </div>
            </header>
            {move || {
                let Some(list) = feed.messages.get() else {
                    return view! { <div class="skeleton routine-skeleton"></div> }.into_any();
                };
                let list: Vec<Message> = list.into_iter().filter(|m| feed.is_archived(&m.id) == show_archived.get()).collect();
                if list.is_empty() {
                    return view! {
                        <div class="card empty-state compact">
                            <span class="empty-icon">{icon(Glyph::Inbox)}</span>
                            <strong>{t(T::NoMessages)}</strong>
                            <p>{t(T::NoMessagesBody)}</p>
                        </div>
                    }.into_any();
                }
                view! {
                    <ul class="inbox-list">
                        {list.into_iter().map(|m| {
                            let id = m.id.clone();
                            let id_open = m.id.clone();
                            let id_archive = m.id.clone();
                            let href = m.project_id.clone().map(|p| format!("/projects/{p}"));
                            view! {
                                <li class="card inbox-item" class:unread=move || !feed.is_read(&id) data-testid="inbox-item">
                                    {summary(&m)}
                                    {href.map(|h| {
                                        let id = id_open.clone();
                                        view! { <A href=h attr:class="btn small" on:click=move |_| feed.mark(&id)>{t(T::OpenProject)}</A> }
                                    })}
                                    <button class="icon-btn small" data-testid="inbox-archive"
                                        aria-label=move || if show_archived.get() { t(T::Unarchive) } else { t(T::Archive) }
                                        data-tip=move || if show_archived.get() { t(T::Unarchive) } else { t(T::Archive) }
                                        on:click=move |_| feed.archive(id_archive.clone())>
                                        {icon(Glyph::Inbox)}
                                    </button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                }.into_any()
            }}
        </section>
    }
}

/// The bell beside search at the top of the sidebar: the unread count as a
/// badge (a dot on the rail), and the latest messages in a popup.
#[component]
pub fn Bell(#[prop(into)] rail: Signal<bool>) -> impl IntoView {
    let feed = Feed::get();
    // Made here, not in the popup: the page opens on the next task, after
    // the popup is gone.
    let open_page = use_open_after_click();
    let open = RwSignal::new(false);
    let wrap = NodeRef::<Div>::new();
    // Esc is the popup's own (`BellPop`): only while it is on top.
    super::composer::close_on_press_outside(open, wrap);
    let unread = move || feed.unread();
    let name = move || match unread() {
        0 => t(T::NavInbox).to_owned(),
        n => tf(T::MessagesUnread, &[&badge_text(n)]),
    };
    let go = Callback::new(move |href: String| {
        open.set(false);
        open_page(&href);
    });
    view! {
        <div class="menu-wrap bell" node_ref=wrap>
            <button
                class="icon-btn bell-trigger"
                data-testid="bell"
                aria-haspopup="dialog"
                aria-expanded=move || open.get().to_string()
                aria-label=name
                data-tip=t(T::NavInbox)
                data-tip-pos=move || if rail.get() { "right" } else { "bottom" }
                on:click=move |ev| {
                    // WebKit does not focus a clicked button: focus it, so
                    // the closed popup gives the focus back to it.
                    if let Some(b) = ev.current_target().and_then(|t| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(t).ok()) {
                        let _ = b.focus();
                    }
                    if !open.get_untracked() {
                        feed.read_names();
                    }
                    open.update(|o| *o = !*o);
                }
            >
                {icon(Glyph::Bell)}
                // The count is in the name; the badge is a picture of it.
                {move || (unread() > 0).then(|| view! {
                    <span class="bell-badge" data-testid="bell-badge" aria-hidden="true">{badge_text(unread())}</span>
                })}
            </button>
            <Show when=move || open.get()>
                <BellPop feed=feed go=go on_close=Callback::new(move |()| open.set(false)) scope=wrap/>
            </Show>
        </div>
    }
}

/// Inline style placing the popup under the bell, kept inside the window.
fn pop_style(scope: NodeRef<Div>) -> String {
    let Some(r) = scope
        .get_untracked()
        .map(|w| web_sys::Element::from(w).get_bounding_client_rect())
    else {
        return String::new();
    };
    let (top, left) = (r.bottom() + 6.0, r.left());
    format!(
        "top:{top}px;left:{left}px;width:min(360px, calc(100vw - {left}px - 8px));max-height:calc(100vh - {top}px - 8px)"
    )
}

/// The open popup: focus moves to its first message, the arrows go through
/// its controls, Esc closes it and nothing under it, and focus goes back to
/// the bell when it closes (as the quick menu's).
#[component]
fn BellPop(
    feed: Feed,
    go: Callback<String>,
    on_close: Callback<()>,
    scope: NodeRef<Div>,
) -> impl IntoView {
    super::menu_scrim::close_on_escape(on_close, move || {
        scope.get_untracked().map(web_sys::Element::from)
    });
    let pop = NodeRef::<Div>::new();
    super::focus::focus_while_open(pop, |p| {
        p.query_selector(".bell-open")
            .ok()
            .flatten()
            .or_else(|| p.query_selector(super::focus::FIRST_ITEM).ok().flatten())
    });
    let style = RwSignal::new(pop_style(scope));
    let resize = window_event_listener(leptos::ev::resize, move |_| style.set(pop_style(scope)));
    on_cleanup(move || resize.remove());
    // An archived row leaves: the focus stays in the popup, not on nothing.
    let refocus = move || {
        if let Some(p) = pop.get_untracked() {
            let _ = p.focus();
        }
    };
    let recent = move || {
        feed.messages.with(|m| {
            m.as_ref().map(|m| {
                m.iter()
                    .filter(|m| !feed.is_archived(&m.id))
                    .take(BELL_MESSAGES)
                    .cloned()
                    .collect::<Vec<_>>()
            })
        })
    };
    view! {
        <div class="menu bell-pop" role="dialog" data-testid="bell-pop" aria-label=t(T::MessageCenter)
            tabindex="-1" style=move || style.get()
            node_ref=pop on:keydown=move |ev| super::focus::menu_keys(&ev, POP_ITEMS)>
            <div class="bell-head">
                <strong class="grow">{t(T::MessageCenter)}</strong>
                <button class="btn ghost small" data-testid="bell-mark-all"
                    on:click=move |_| feed.mark_all()>
                    {icon(Glyph::Check)}{t(T::MarkAllRead)}
                </button>
            </div>
            {move || match recent() {
                None => view! { <div class="skeleton bell-skeleton"></div> }.into_any(),
                Some(list) if list.is_empty() => view! {
                    <p class="muted small bell-empty" data-testid="bell-empty">{t(T::NoMessages)}</p>
                }.into_any(),
                Some(list) => view! {
                    <ul class="bell-list">
                        {list.into_iter().map(|m| {
                            let id = m.id.clone();
                            let id_open = m.id.clone();
                            let id_archive = m.id.clone();
                            let href = m.project_id.clone().map(|p| format!("/projects/{p}"));
                            view! {
                                <li class="bell-item" class:unread=move || !feed.is_read(&id) data-testid="bell-item">
                                    <button class="bell-open" data-testid="bell-open"
                                        on:click=move |_| {
                                            feed.mark(&id_open);
                                            if let Some(h) = href.clone() { go.run(h); }
                                        }>
                                        {summary(&m)}
                                    </button>
                                    <button class="icon-btn small" data-testid="bell-archive"
                                        aria-label=t(T::Archive) data-tip=t(T::Archive) data-tip-pos="left"
                                        on:click=move |_| { feed.archive(id_archive.clone()); refocus(); }>
                                        {icon(Glyph::Inbox)}
                                    </button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                }.into_any(),
            }}
            <div class="bell-foot">
                <button class="btn ghost small" data-testid="bell-view-all" on:click=move |_| go.run("/inbox".to_owned())>
                    {t(T::ViewAllMessages)}
                </button>
            </div>
        </div>
    }
}

/// What the arrows go through: every control of the popup.
const POP_ITEMS: &str = ".bell-pop button";

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, status: RunStatus, project: Option<&str>, ended: i64) -> RunInfo {
        RunInfo {
            id: id.to_owned(),
            status,
            agent_id: "claude".to_owned(),
            project_id: project.map(str::to_owned),
            conversation_id: None,
            assistant_message_id: None,
            client_request_id: None,
            created_at: 0,
            ended_at: (status != RunStatus::Running).then_some(ended),
            last_event_id: 0,
            prompt: Some(format!("ask {id}")),
        }
    }

    #[test]
    fn a_message_is_titled_by_the_first_line_asked() {
        assert_eq!(
            title_of(Some("\n  A tea shop landing page\nwith a menu")).as_deref(),
            Some("A tea shop landing page")
        );
        let long = "word ".repeat(30);
        let title = title_of(Some(&long)).unwrap();
        assert_eq!(title.chars().count(), TITLE_CHARS);
        assert!(title.ends_with('…'));
        assert_eq!(title_of(Some("   ")), None);
        assert_eq!(title_of(None), None);
    }

    /// The ended runs, newest first, a deleted project with no link.
    #[test]
    fn messages_are_the_ended_runs_newest_first() {
        let names = BTreeMap::from([("p1".to_owned(), "Tea".to_owned())]);
        let runs = [
            run("a", RunStatus::Succeeded, Some("p1"), 10),
            run("b", RunStatus::Running, Some("p1"), 0),
            run("c", RunStatus::Failed, Some("gone"), 30),
            run("d", RunStatus::Canceled, None, 20),
        ];
        let list = messages_of(&runs, &names);
        let ids: Vec<&str> = list.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["c", "d", "a"]);
        assert_eq!(list[2].project, "Tea");
        assert_eq!(list[2].project_id.as_deref(), Some("p1"));
        assert_eq!(list[0].project_id, None, "a deleted project opens nothing");
        let many: Vec<RunInfo> = (0..150)
            .map(|i| run(&i.to_string(), RunStatus::Succeeded, None, i))
            .collect();
        assert_eq!(messages_of(&many, &names).len(), MAX_MESSAGES);
    }

    /// Read or archived does not count; the badge stops at 9+.
    #[test]
    fn the_unread_count_leaves_out_read_and_archived() {
        let runs: Vec<RunInfo> = ["a", "b", "c"]
            .iter()
            .map(|id| run(id, RunStatus::Succeeded, None, 1))
            .collect();
        let list = messages_of(&runs, &BTreeMap::new());
        let set = |ids: &[&str]| ids.iter().map(|s| (*s).to_owned()).collect::<BTreeSet<_>>();
        assert_eq!(unread_in(&list, &set(&[]), &set(&[])), 3);
        assert_eq!(unread_in(&list, &set(&["a"]), &set(&["b"])), 1);
        assert_eq!(unread_in(&list, &set(&["a", "b", "c"]), &set(&[])), 0);
        assert_eq!(badge_text(1), "1");
        assert_eq!(badge_text(9), "9");
        assert_eq!(badge_text(10), "9+");
        assert_eq!(parse_ids(Some("a,,b")), set(&["a", "b"]));
        assert_eq!(parse_ids(None), set(&[]));
    }

    /// A poll lists only the runs made lately: the ones before stay, a
    /// run read again replaces its copy, a run going is no message.
    #[test]
    fn ended_runs_add_up_over_polls() {
        let first = [
            run("a", RunStatus::Succeeded, None, 10),
            run("b", RunStatus::Running, None, 0),
        ];
        let kept = with_ended(None, &first);
        assert_eq!(
            kept.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["a"]
        );
        let next = [
            run("b", RunStatus::Failed, None, 20),
            run("a", RunStatus::Succeeded, Some("p1"), 10),
        ];
        let kept = with_ended(Some(&kept), &next);
        assert_eq!(
            kept.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert_eq!(
            kept[1].project_id.as_deref(),
            Some("p1"),
            "the later read wins"
        );
        assert_eq!(
            with_ended(Some(&kept), &[]),
            kept,
            "an empty poll keeps all"
        );
        let many: Vec<RunInfo> = (0..150)
            .map(|i| run(&i.to_string(), RunStatus::Succeeded, None, i))
            .collect();
        let kept = with_ended(None, &many);
        assert_eq!(kept.len(), MAX_MESSAGES);
        assert_eq!(kept[0].id, "149", "the newest stay");
    }

    /// Only a project never asked for reads the names: a deleted one,
    /// asked once and not found, does not on every poll.
    #[test]
    fn names_are_read_for_a_new_project_only() {
        let runs = [
            run("a", RunStatus::Succeeded, Some("p1"), 1),
            run("b", RunStatus::Succeeded, Some("gone"), 2),
            run("c", RunStatus::Succeeded, None, 3),
        ];
        let asked = |ids: &[&str]| ids.iter().map(|s| (*s).to_owned()).collect::<BTreeSet<_>>();
        assert_eq!(unasked(&runs, &asked(&[])), ["p1", "gone"]);
        assert!(unasked(&runs, &asked(&["p1", "gone"])).is_empty());
        assert_eq!(unasked(&runs, &asked(&["p1"])), ["gone"]);
    }
}
