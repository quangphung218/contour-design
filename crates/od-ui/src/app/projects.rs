//! Projects page (spec 1.1, #568): grid and list views with a status chip
//! on every card, a cover that shows the brief of a project with no page
//! yet, one row of filter chips with counts (state and type), sort (with
//! "Last opened"), search over projects and conversations, multi-select
//! delete (⋯ ▸ Select…), rename, duplicate, project instructions, the
//! new-project panel, and Import ▾: Claude Design ZIP and "Open folder"
//! (the native picker on desktop, a path field in a browser).

use super::icons::{Glyph, icon};
use super::lazy_frame::LazyFrame;
use super::lib_ui::{CardCheck, KindLabel, Modal, MoreMenu, danger_item, menu_item};
use super::manage::{self, CardState, Filter, RunState, Sort, Tag};
use super::menu_scrim::MenuScrim;
use super::new_project::NewProjectPanel;
use super::tasks::{Tasks, live};
use super::{ago, api, desktop};
use crate::i18n::{T, t, tf};
use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::use_navigate;
use od_contracts::{
    CreateProjectResponse, DuplicateProjectResponse, OkResponse, Project, ProjectResponse,
    ProjectsResponse,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// How often run states refresh while the page is open.
const STATUS_POLL: Duration = Duration::from_secs(5);
/// Search waits this long after the last key.
const SEARCH_DEBOUNCE_MS: u32 = 200;
const VIEW_KEY: &str = "od.projects.view";
const SORT_KEY: &str = "od.projects.sort";
/// Longest project instructions, as the original.
const MAX_INSTRUCTIONS: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Grid,
    List,
}

impl View {
    fn id(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::List => "list",
        }
    }

    /// A view saved before (the board view was removed in beta.87, any
    /// other word) opens the grid.
    fn parse(s: &str) -> Self {
        match s {
            "list" => Self::List,
            _ => Self::Grid,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hit {
    kind: String,
    project_id: String,
    project_name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    snippet: Option<String>,
    updated_at: i64,
}

#[derive(Debug, Deserialize)]
struct HitsResponse {
    hits: Vec<Hit>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecentView {
    project_id: String,
}

#[derive(Debug, Deserialize)]
struct ViewsResponse {
    views: Vec<RecentView>,
}

/// Page state shared by the views.
#[derive(Clone, Copy)]
struct Page {
    projects: RwSignal<Option<Vec<Project>>>,
    /// Every project's run state, read every few seconds: the chips on the
    /// cards and the counts follow it.
    statuses: RwSignal<BTreeMap<String, manage::Status>>,
    /// The states a state chip filters by: the ones read when the chip was
    /// picked or the list loaded, and at a poll while nothing would be lost
    /// (`Page::poll_states`). A poll that moved a card out of the chip
    /// rebuilds every card, and a rename being typed or a delete being
    /// asked on one would go.
    filter_states: RwSignal<BTreeMap<String, manage::Status>>,
    /// The cards holding what a rebuild would drop: a rename open, a delete
    /// asked, their menu or their instructions open.
    holding: RwSignal<BTreeSet<String>>,
    selecting: RwSignal<bool>,
    selected: RwSignal<BTreeSet<String>>,
    error: RwSignal<Option<String>>,
    /// What an action did: projects deleted, or what a copy does not hold.
    notice: RwSignal<Option<String>>,
    /// The copy a Duplicate on this page just made: its card opens with
    /// the Rename box, so it is told apart from the original at once.
    /// Cleared when that rename ends (saved or cancelled).
    fresh: RwSignal<Option<String>>,
    /// The card whose rename was just saved, or whose ⋯ ▸ Select… started
    /// the select mode a delete just ended: the reload rebuilds every card,
    /// and this one's menu button takes the focus back.
    refocus: RwSignal<Option<String>>,
    /// Projects being copied (#439): their card says so and takes no
    /// second Duplicate until the daemon answers. Here, not in the card:
    /// a reload meanwhile builds the cards again.
    duplicating: RwSignal<BTreeSet<String>>,
    /// The card whose ⋯ ▸ Select… started select mode: its box takes the
    /// focus once it is there, then this clears.
    select_focus: RwSignal<Option<String>>,
    /// The card whose ⋯ ▸ Select… started select mode, kept: leaving the
    /// mode from the selection bar gives the focus back to its ⋯.
    select_from: RwSignal<Option<String>>,
    /// The page's tasks: a row's work that ends in a reload runs here, as
    /// the reload replaces the rows.
    tasks: Tasks,
}

impl Page {
    fn reload(self) {
        self.tasks.spawn(async move {
            match api::get::<ProjectsResponse>("/api/projects").await {
                Ok(r) => {
                    self.projects.set(Some(r.projects));
                    self.take_statuses(manage::fetch_statuses().await);
                    self.snapshot_states();
                }
                Err(e) => self.error.set(Some(e.to_string())),
            }
        });
    }

    /// Keeps the states read, when read and changed: a failed read keeps
    /// the last ones, and the same ones again wake nothing.
    fn take_statuses(self, read: Option<BTreeMap<String, manage::Status>>) {
        if let Some(read) = read
            && self.statuses.with_untracked(|s| *s != read)
        {
            self.statuses.set(read);
        }
    }

    /// A state chip filters by the states read now.
    fn snapshot_states(self) {
        let now = self.statuses.get_untracked();
        if self.filter_states.with_untracked(|s| *s != now) {
            self.filter_states.set(now);
        }
    }

    /// After a poll: a state chip filters by the states read now, unless
    /// that could rebuild the cards under the user (a card holds something,
    /// select mode is on, or the focus is on a card). Then the chip's list
    /// waits for the next poll, and its count and its cards agree again.
    fn poll_states(self) {
        let held = self.holding.with_untracked(|h| !h.is_empty())
            || self.selecting.get_untracked()
            || focus_on_a_card();
        if !held {
            self.snapshot_states();
        }
    }

    /// Leaves select mode from the selection bar (Esc, Cancel, a delete
    /// done): the focus, if it was on the bar or on nothing, goes to the ⋯
    /// of the card that started the mode, or to the search field once that
    /// card is gone; never to the page (`BODY`). `rebuilt`: a reload is
    /// about to build the cards again (a delete done), and the ⋯ found now
    /// goes with them (the list has no keys): the card's refocus Effect
    /// gives the focus to its new ⋯ once it is built (`refocus`).
    fn leave_select(self, rebuilt: bool) {
        self.selecting.set(false);
        self.selected.set(BTreeSet::new());
        let from = self.select_from.get_untracked();
        let doc = document();
        let free = doc.active_element().is_none_or(|a| {
            doc.body().is_some_and(|b| *b == a)
                || a.closest(".selection-bar").ok().flatten().is_some()
        });
        if !free {
            return;
        }
        let menu = from.as_ref().and_then(|id| {
            let cards = doc.query_selector_all("[data-testid=project-card]").ok()?;
            (0..cards.length())
                .filter_map(|i| cards.item(i))
                .filter_map(|n| wasm_bindgen::JsCast::dyn_into::<web_sys::Element>(n).ok())
                .find(|c| c.get_attribute("data-project").as_deref() == Some(id.as_str()))?
                .query_selector("[data-testid=project-card-menu]")
                .ok()
                .flatten()
        });
        if rebuilt && menu.is_some() {
            self.refocus.set(from);
            return;
        }
        let to = menu.or_else(|| {
            doc.query_selector("[data-testid=project-search]")
                .ok()
                .flatten()
        });
        if let Some(to) =
            to.and_then(|e| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(e).ok())
        {
            let _ = to.focus();
        }
    }

    /// The run state of the card of `id`; a project with none never ran.
    fn state(self, id: &str) -> RunState {
        self.statuses
            .with(|s| s.get(id).map_or(RunState::NotStarted, |s| s.state))
    }
}

#[component]
pub fn Projects() -> impl IntoView {
    let navigate = use_navigate();
    let page = Page {
        projects: RwSignal::new(None),
        statuses: RwSignal::new(BTreeMap::new()),
        filter_states: RwSignal::new(BTreeMap::new()),
        selecting: RwSignal::new(false),
        selected: RwSignal::new(BTreeSet::new()),
        error: RwSignal::new(None),
        notice: RwSignal::new(None),
        fresh: RwSignal::new(None),
        refocus: RwSignal::new(None),
        duplicating: RwSignal::new(BTreeSet::new()),
        select_focus: RwSignal::new(None),
        select_from: RwSignal::new(None),
        holding: RwSignal::new(BTreeSet::new()),
        tasks: Tasks::here(),
    };
    let tasks = page.tasks;
    page.reload();
    // Stops while the window is hidden; shown again, it reads at once (#389).
    super::visible::every_shown(STATUS_POLL, move || {
        tasks.spawn(async move {
            page.take_statuses(manage::fetch_statuses().await);
            page.poll_states();
        });
    })
    .until_cleanup();

    let query = RwSignal::new(String::new());
    let filter = RwSignal::new(Filter::All);
    let sort = RwSignal::new(Sort::parse(&manage::stored(SORT_KEY).unwrap_or_default()));
    let view = RwSignal::new(View::parse(&manage::stored(VIEW_KEY).unwrap_or_default()));
    let recent = RwSignal::new(Vec::<String>::new());
    let hits = RwSignal::new(Vec::<Hit>::new());
    let panel = RwSignal::new(false);
    let import_open = RwSignal::new(false);
    let confirm_bulk = RwSignal::new(false);
    // The projects the trash could not take, selected, wait for the
    // user's word to go for good (#449).
    let bulk_for_good = RwSignal::new(false);
    let notice = page.notice;

    // Search over projects, conversations and messages, debounced.
    let search_seq = StoredValue::new(0u32);
    Effect::new(move |_| {
        let q = query.get();
        search_seq.update_value(|n| *n += 1);
        let seq = search_seq.get_value();
        if q.trim().is_empty() {
            hits.set(Vec::new());
            return;
        }
        tasks.spawn(async move {
            gloo_timers::future::TimeoutFuture::new(SEARCH_DEBOUNCE_MS).await;
            if search_seq.get_value() != seq {
                return;
            }
            let path = format!("/api/search?q={}", api::seg(q.trim()));
            if let Ok(r) = api::get::<HitsResponse>(&path).await
                && search_seq.get_value() == seq
            {
                hits.set(r.hits);
            }
        });
    });
    // "Last opened" orders by the Studios opened last, read when picked
    // (also when it was the sort saved).
    Effect::new(move |_| {
        if sort.get() == Sort::LastOpened {
            tasks.spawn(async move {
                if let Ok(r) = api::get::<ViewsResponse>("/api/recently-viewed").await {
                    recent.set(r.views.into_iter().map(|v| v.project_id).collect());
                }
            });
        }
    });

    // A state chip reads `filter_states`, not the live states: see there.
    let shown = Memo::new(move |_| {
        let list = page.projects.get()?;
        let mut out = manage::filtered(&list, None, &query.get(), sort.get());
        if sort.get() == Sort::LastOpened {
            recent.with(|r| manage::by_last_opened(&mut out, r));
        }
        let f = filter.get();
        if f.by_state() {
            page.filter_states.with(|s| out.retain(|p| f.matches(p, s)));
        } else if f != Filter::All {
            out.retain(|p| f.matches(p, &BTreeMap::new()));
        }
        Some(out)
    });
    // The count of each chip, from the live states.
    let counts = Memo::new(move |_| {
        page.projects.with(|p| {
            let list = p.as_deref().unwrap_or_default();
            page.statuses.with(|s| Filter::counts(list, s))
        })
    });
    // A selected card the filter or the search hides is no longer
    // selected: a delete takes only what the user sees.
    Effect::new(move |_| {
        let Some(list) = shown.get() else {
            return;
        };
        let hidden = page
            .selected
            .with_untracked(|sel| sel.iter().any(|id| !list.iter().any(|p| &p.id == id)));
        if hidden {
            page.selected
                .update(|sel| sel.retain(|id| list.iter().any(|p| &p.id == id)));
        }
    });
    let pick_filter = move |f: Filter| {
        page.snapshot_states();
        filter.set(f);
    };
    // Esc leaves select mode, unless the key is for a field, a menu or a
    // dialog (they take it first, `MenuScrim` in the capture phase).
    let esc = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() != "Escape"
            || ev.default_prevented()
            || ev.is_composing()
            || !page.selecting.get_untracked()
        {
            return;
        }
        // The key's target, not the focus now: a rename box takes its Esc
        // first and is gone (the focus on the body) by the time it is here.
        let target = ev
            .target()
            .and_then(|t| wasm_bindgen::JsCast::dyn_into::<web_sys::Element>(t).ok());
        if target.as_ref().is_some_and(esc_belongs_to) {
            return;
        }
        let card = target
            .as_ref()
            .and_then(|a| a.closest("[data-testid=project-card]").ok().flatten());
        confirm_bulk.set(false);
        bulk_for_good.set(false);
        let Some(card) = card else {
            // From the selection bar: its buttons go with the mode.
            page.leave_select(false);
            return;
        };
        page.selecting.set(false);
        page.selected.set(BTreeSet::new());
        // The focus stays on the card it was on: its ⋯ button, as the box
        // it was on goes.
        if let Some(menu) = Some(card)
            .and_then(|c| {
                c.query_selector("[data-testid=project-card-menu]")
                    .ok()
                    .flatten()
            })
            .and_then(|m| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(m).ok())
        {
            let _ = menu.focus();
        }
    });
    on_cleanup(move || esc.remove());

    // Imports `dir` and opens its Studio.
    let nav = navigate.clone();
    let import = move |dir: String| {
        let navigate = nav.clone();
        tasks.spawn(async move {
            match api::post::<_, CreateProjectResponse>(
                "/api/import/folder",
                &json!({ "baseDir": dir }),
            )
            .await
            {
                Ok(r) => navigate(&format!("/projects/{}", r.project.id), Default::default()),
                Err(e) => page.error.set(Some(api::failure(T::ImportZipFailed, &e))),
            }
        });
    };
    let path_field = RwSignal::new(None::<String>);
    let import_pick = import.clone();
    let open_folder = move |_| {
        if !desktop::is_desktop() {
            path_field.update(|f| {
                *f = if f.is_some() {
                    None
                } else {
                    Some(String::new())
                }
            });
            return;
        }
        let import = import_pick.clone();
        tasks.spawn(async move {
            if let Some(dir) = desktop::pick_folder().await {
                import(dir);
            }
        });
    };
    let import_typed = move || {
        if let Some(dir) = path_field.get_untracked().filter(|d| !d.trim().is_empty()) {
            import(dir.trim().to_owned());
        }
    };
    let import_key = import_typed.clone();

    // Claude Design ZIP import.
    let zip_input = NodeRef::<leptos::html::Input>::new();
    let importing = RwSignal::new(false);
    let nav_zip = navigate.clone();
    let on_zip = move |_| {
        let Some(input) = zip_input.get_untracked() else {
            return;
        };
        let Some(file) = input.files().and_then(|f| f.get(0)) else {
            return;
        };
        input.set_value("");
        let navigate = nav_zip.clone();
        importing.set(true);
        tasks.spawn_then(async move { import_zip(&file).await }, move |res| {
            match res {
                Ok(id) => navigate(&format!("/projects/{id}"), Default::default()),
                Err(e) => page.error.set(Some(e)),
            }
            importing.set(false);
        });
    };

    let delete_selected = move |permanent: bool| {
        // Only the cards shown (the prune above keeps it so).
        let ids: Vec<String> = shown.with_untracked(|list| {
            page.selected.with_untracked(|sel| {
                list.iter()
                    .flatten()
                    .filter(|p| sel.contains(&p.id))
                    .map(|p| p.id.clone())
                    .collect()
            })
        });
        confirm_bulk.set(false);
        bulk_for_good.set(false);
        let total = ids.len();
        let asked = ids.clone();
        tasks.spawn_then(
            async move {
                // `?permanent=true` only once the user said so.
                let how = if permanent { "?permanent=true" } else { "" };
                let mut failed = 0usize;
                let mut no_trash = BTreeSet::new();
                for id in &ids {
                    let path = format!("/api/projects/{}{how}", api::seg(id));
                    match api::delete::<OkResponse>(&path).await {
                        Ok(_) => {}
                        Err(e) if !permanent && e.trash_unavailable() => {
                            no_trash.insert(id.clone());
                        }
                        Err(_) => failed += 1,
                    }
                }
                (failed, no_trash)
            },
            move |(failed, no_trash): (usize, BTreeSet<String>)| {
                let deleted = total - failed - no_trash.len();
                let done = if permanent {
                    tf(T::FilesDeleted, &[&deleted.to_string()])
                } else {
                    tf(T::DeletedProjects, &[&deleted.to_string()])
                };
                notice.set(Some(if failed == 0 {
                    done
                } else {
                    tf(
                        T::DeletedProjectsPartial,
                        &[&deleted.to_string(), &failed.to_string()],
                    )
                }));
                if no_trash.is_empty() {
                    // The card that started the mode may be gone with them.
                    if page
                        .select_from
                        .with_untracked(|f| f.as_ref().is_some_and(|f| asked.contains(f)))
                    {
                        page.select_from.set(None);
                    }
                    page.leave_select(true);
                } else {
                    // Still selected, they are asked about once more.
                    page.selected.set(no_trash);
                    bulk_for_good.set(true);
                }
                page.reload();
            },
        );
    };

    let set_view = move |v: View| {
        view.set(v);
        manage::store(VIEW_KEY, v.id());
    };
    let view_button = move |v: View, glyph: Glyph, label: T| {
        view! {
            <button
                class="seg"
                data-testid=format!("view-{}", v.id())
                aria-label=t(label)
                data-tip=t(label)
                aria-pressed=move || (view.get() == v).to_string()
                class:active=move || view.get() == v
                on:click=move |_| set_view(v)
            >
                {icon(glyph)}
            </button>
        }
    };

    view! {
        <section class="page wide projects-page">
            <header class="page-head">
                <div class="page-title">
                    <h1>{t(T::ProjectsTitle)}</h1>
                    {move || page.projects.with(|p| p.as_ref().filter(|l| !l.is_empty()).map(|l| {
                        view! { <span class="count-badge">{l.len()}</span> }
                    }))}
                </div>
                <div class="row">
                    <input
                        type="file"
                        accept=".zip,application/zip"
                        class="visually-hidden"
                        tabindex="-1"
                        aria-hidden="true"
                        aria-label=t(T::ImportZip)
                        data-testid="import-zip-input"
                        node_ref=zip_input
                        on:change=live(on_zip)
                    />
                    // Import ZIP and Open folder, behind one button (#568).
                    <div class="menu-wrap">
                        <button
                            class="btn"
                            class:active=move || import_open.get()
                            data-testid="import-menu"
                            aria-haspopup="menu"
                            aria-expanded=move || import_open.get().to_string()
                            disabled=move || importing.get()
                            on:click=move |_| import_open.update(|o| *o = !*o)
                        >
                            {move || if importing.get() {
                                view! { <span class="spinner"></span>{t(T::ImportingZip)} }.into_any()
                            } else {
                                view! { {icon(Glyph::Add)}{t(T::ImportMenu)}{icon(Glyph::ChevronDown)} }.into_any()
                            }}
                        </button>
                        <Show when=move || import_open.get()>
                            <MenuScrim on_close=move || import_open.set(false)/>
                            <div class="menu" role="menu" data-testid="import-menu-list" aria-label=t(T::ImportMenu)
                                on:keydown=move |ev| super::focus::menu_keys(&ev, ".menu-item")>
                                <button class="menu-item" role="menuitem" data-testid="import-zip" data-tip=t(T::ImportZipTitle)
                                    on:click=move |_| {
                                        import_open.set(false);
                                        if let Some(input) = zip_input.get_untracked() {
                                            input.click();
                                        }
                                    }>
                                    {icon(Glyph::Zip)}{t(T::ImportZip)}
                                </button>
                                <button class="menu-item" role="menuitem" data-testid="open-folder"
                                    on:click={
                                        let open_folder = open_folder.clone();
                                        move |ev| { import_open.set(false); open_folder(ev); }
                                    }>
                                    {icon(Glyph::FolderOpen)}{t(T::OpenFolder)}
                                </button>
                            </div>
                        </Show>
                    </div>
                    <button class="btn primary" data-testid="new-project" aria-haspopup="dialog" on:click=move |_| panel.set(true)>
                        {icon(Glyph::Add)}{t(T::NewProject)}
                    </button>
                </div>
            </header>
            {move || {
                path_field
                    .get()
                    .is_some()
                    .then(|| {
                        let import_typed = import_typed.clone();
                        let import_key = import_key.clone();
                        view! {
                            <div class="card padded folder-field">
                                <label class="field">
                                    <span>{t(T::FolderPathLabel)}</span>
                                    <input
                                        class="input mono"
                                        data-testid="folder-path"
                                        placeholder=t(T::FolderPathPlaceholder)
                                        prop:value=move || path_field.get().unwrap_or_default()
                                        on:input=live(move |ev| path_field.set(Some(event_target_value(&ev))))
                                        on:keydown=move |ev: web_sys::KeyboardEvent| {
                                            if ev.key() == "Enter" {
                                                import_key();
                                            }
                                        }
                                    />
                                    <span class="muted">{t(T::FolderHint)}</span>
                                </label>
                                <button class="btn primary" data-testid="folder-import" on:click=move |_| import_typed()>
                                    {t(T::OpenAsProject)}
                                </button>
                            </div>
                        }
                    })
            }}

            <div class="projects-toolbar">
                <label class="search-field grow">
                    {icon(Glyph::Search)}
                    <input
                        class="input"
                        type="search"
                        data-testid="project-search"
                        aria-label=t(T::SearchProjects)
                        placeholder=t(T::SearchProjectsPlaceholder)
                        prop:value=move || query.get()
                        on:input=live(move |ev| query.set(event_target_value(&ev)))
                    />
                </label>
                <div class="segmented icons" role="group" aria-label=t(T::ViewMode)>
                    {view_button(View::Grid, Glyph::Grid, T::ViewGrid)}
                    {view_button(View::List, Glyph::List, T::ViewList)}
                </div>
            </div>
            <div class="projects-filters">
                // One choice: a state or a type (#568). Each chip says how
                // many projects it holds, 0 too.
                <div class="chips filter-chips" role="radiogroup" aria-label=t(T::ProjectFilters)
                    data-testid="project-filters"
                    on:keydown=move |ev| super::focus::group_keys(&ev, true)>
                    {Filter::CHIPS.into_iter().enumerate().map(|(i, f)| {
                        let count = move || counts.with(|c| c[i]);
                        let on = move || filter.get() == f;
                        // Outside `view!`: a `>` in an attribute ends the tag.
                        let shown = move || i < Filter::ALWAYS || count() != 0 || on();
                        view! {
                            <Show when=shown>
                                <button class="chip" role="radio" data-testid=format!("filter-{}", f.id())
                                    aria-checked=move || on().to_string()
                                    tabindex=move || super::focus::roving(on())
                                    on:click=move |_| pick_filter(f)>
                                    {match f {
                                        Filter::State(s) => Some(icon(s.glyph())),
                                        _ => None,
                                    }}
                                    {f.label()}
                                    <span class="chip-count" data-testid="filter-count">{count}</span>
                                </button>
                            </Show>
                        }
                    }).collect_view()}
                </div>
                <select
                    class="sort-select"
                    data-testid="project-sort"
                    aria-label=t(T::SortBy)
                    on:change=live(move |ev| {
                        let s = Sort::parse(&event_target_value(&ev));
                        sort.set(s);
                        manage::store(SORT_KEY, s.id());
                    })
                >
                    {Sort::ALL.into_iter().map(|s| view! {
                        <option value=s.id() selected=move || sort.get() == s>{s.label()}</option>
                    }).collect_view()}
                </select>
            </div>

            <Show when=move || page.selecting.get()>
                <div class="selection-bar card" data-testid="selection-bar" role="region" aria-label=t(T::SelectMode)>
                    <strong>{move || tf(T::SelectedCount, &[&page.selected.with(BTreeSet::len).to_string()])}</strong>
                    <span class="spacer"></span>
                    {move || if bulk_for_good.get() {
                        view! {
                            <span class="confirm" data-testid="delete-for-good-text">{tf(T::ConfirmDeleteProjectsForGood, &[&page.selected.with(BTreeSet::len).to_string()])}</span>
                            <button class="btn small" on:click=move |_| {
                                bulk_for_good.set(false);
                                page.leave_select(false);
                            }>{t(T::Cancel)}</button>
                            <button class="btn small danger" data-testid="confirm-delete-for-good" on:click=move |_| delete_selected(true)>{t(T::DeleteForGood)}</button>
                        }.into_any()
                    } else if confirm_bulk.get() {
                        view! {
                            <span class="confirm">{tf(T::ConfirmDeleteSelected, &[&page.selected.with(BTreeSet::len).to_string()])}</span>
                            <button class="btn small" on:click=move |_| {
                                confirm_bulk.set(false);
                                // Its button goes with the question.
                                super::focus::focus_testid_next_frame("delete-selected");
                            }>{t(T::Cancel)}</button>
                            <button class="btn small danger" data-testid="confirm-delete-selected" on:click=move |_| delete_selected(false)>{t(T::MoveToTrash)}</button>
                        }.into_any()
                    } else {
                        view! {
                            <button class="btn small ghost" data-testid="selection-cancel" on:click=move |_| page.leave_select(false)>{t(T::Cancel)}</button>
                            <button
                                class="btn small danger"
                                data-testid="delete-selected"
                                disabled=move || page.selected.with(BTreeSet::is_empty)
                                on:click=move |_| confirm_bulk.set(true)
                            >{icon(Glyph::Delete)}{t(T::DeleteSelected)}</button>
                        }.into_any()
                    }}
                </div>
            </Show>

            {move || notice.get().map(|n| view! { <p class="ok-text" role="status" data-testid="projects-notice">{n}</p> })}
            {move || page.error.get().map(|e| view! { <p class="error-text" role="alert">{e}</p> })}
            <SearchHits hits=hits query=query/>

            {move || match (shown.get(), view.get()) {
                (None, _) => view! {
                    <div class="project-grid large">
                        {(0..6).map(|_| view! { <div class="skeleton card-skeleton"></div> }).collect_view()}
                    </div>
                }.into_any(),
                (Some(list), _) if list.is_empty() => {
                    let none_at_all = page.projects.with(|p| p.as_ref().is_some_and(Vec::is_empty));
                    if none_at_all {
                        return view! {
                            <div class="empty-state">
                                <span class="empty-icon">{icon(Glyph::Projects)}</span>
                                <strong>{t(T::ProjectsEmptyTitle)}</strong>
                                <p>{t(T::ProjectsEmptyBody)}</p>
                                <A href="/" attr:class="btn primary">{icon(Glyph::Add)}{t(T::NewProject)}</A>
                            </div>
                        }.into_any();
                    }
                    // A chip or a search with nothing in it: what it would
                    // hold, and the way back to every project.
                    let f = filter.get();
                    let hint = if query.with(|q| q.trim().is_empty()) { f.empty_hint() } else { Filter::All.empty_hint() };
                    view! {
                        <div class="empty-state" data-testid="projects-empty-filter">
                            <span class="empty-icon">{icon(Glyph::Projects)}</span>
                            <strong>{t(T::NoProjectsMatch)}</strong>
                            <p>{hint}</p>
                            <button class="btn" data-testid="filter-show-all" on:click=move |_| {
                                query.set(String::new());
                                pick_filter(Filter::All);
                            }>{t(T::ShowAllProjects)}</button>
                        </div>
                    }.into_any()
                }
                (Some(list), View::List) => view! {
                    <ul class="project-list" data-testid="project-list">
                        {list.into_iter().map(|p| view! { <ProjectRow project=p page=page compact=true/> }).collect_view()}
                    </ul>
                }.into_any(),
                (Some(list), View::Grid) => view! {
                    <div class="project-grid large" data-testid="project-grid">
                        {list.into_iter().map(|p| view! { <ProjectRow project=p page=page compact=false/> }).collect_view()}
                    </div>
                }.into_any(),
            }}
            <Show when=move || panel.get()>
                <NewProjectPanel open=panel/>
            </Show>
        </section>
    }
}

/// `POST /api/import/claude-design` with `file`; the new project's id. A
/// failure says the import failed: an internal one says to try again, not
/// "HTTP 500" (QA-081).
async fn import_zip(file: &web_sys::File) -> Result<String, String> {
    let retry = || api::try_again_text(t(T::ImportZipFailed));
    let form = web_sys::FormData::new().map_err(|_| retry())?;
    form.append_with_blob_and_filename("file", file, &file.name())
        .map_err(|_| retry())?;
    let body: Value = api::post_form("/api/import/claude-design", form)
        .await
        .map_err(|e| api::failure(T::ImportZipFailed, &e))?;
    body["project"]["id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(retry)
}

/// Search results under the toolbar: projects, conversations, messages.
#[component]
fn SearchHits(hits: RwSignal<Vec<Hit>>, query: RwSignal<String>) -> impl IntoView {
    move || {
        let list = hits.get();
        if query.with(|q| q.trim().is_empty()) || list.is_empty() {
            return None;
        }
        Some(view! {
            <div class="card search-hits" data-testid="search-hits">
                <span class="eyebrow">{t(T::SearchResults)}</span>
                <ul>
                    {list.into_iter().map(|h| {
                        let (glyph, kind) = match h.kind.as_str() {
                            "project" => (Glyph::Projects, t(T::HitProject)),
                            "conversation" => (Glyph::Chat, t(T::HitConversation)),
                            _ => (Glyph::Comment, t(T::HitMessage)),
                        };
                        let title = h.title.clone().unwrap_or_else(|| t(T::UntitledConversation).to_owned());
                        let in_conversation = h.kind != "project";
                        view! {
                            <li>
                                <A href=format!("/projects/{}", h.project_id) attr:class="search-hit" attr:data-testid="search-hit" attr:data-kind=h.kind.clone()>
                                    {icon(glyph)}
                                    <span class="grow">
                                        <span class="hit-title">
                                            {h.project_name.clone()}
                                            {in_conversation.then(|| view! { <span class="subtle">" · "{title}</span> })}
                                        </span>
                                        {h.snippet.clone().map(|s| view! { <span class="hit-snippet">{s}</span> })}
                                    </span>
                                    <KindLabel text=kind/>
                                    <span class="subtle small">{ago(h.updated_at)}</span>
                                </A>
                            </li>
                        }
                    }).collect_view()}
                </ul>
            </div>
        })
    }
}

/// A project's cover: its film's middle frame when the project's entry is a
/// video (a Motion render, UI-013), else its entry page (`entryFile` from
/// the list) rendered small once it scrolls into view, else its brief
/// (`manage::brief_of`) on a tint of its own, with a line on its run state
/// when `state` is given (#568). Public for Home (#567).
#[component]
pub fn ProjectCover(
    project: Project,
    /// The run state the brief cover speaks of; none for no such line.
    #[prop(optional, into)]
    state: Option<Signal<RunState>>,
) -> impl IntoView {
    let raw = |path: &str| {
        format!(
            "/api/projects/{}/raw/{}",
            api::seg(&project.id),
            api::file_path(path)
        )
    };
    let src = project.entry_file.as_deref().map(raw);
    let film = project
        .metadata
        .as_ref()
        .and_then(|m| m.entry_file.as_deref())
        .filter(|f| is_video_path(f))
        .map(raw);
    let brief = manage::brief_of(&project);
    let tint = cover_tint(&project.id);
    // A film that is gone or will not decode falls back to the page.
    let film_failed = RwSignal::new(false);
    view! {
        <span class="cover project-cover" aria-hidden="true">
            {move || match (film.clone().filter(|_| !film_failed.get()), src.clone()) {
                (Some(film), _) => view! {
                    <video class="cover-video" src=film muted=true playsinline=true preload="metadata"
                        tabindex="-1" data-testid="project-cover-video"
                        on:loadedmetadata=show_poster_frame
                        on:durationchange=show_poster_frame
                        on:error=move |_| film_failed.set(true)></video>
                }.into_any(),
                (None, Some(src)) => view! { <LazyFrame src=src/> }.into_any(),
                (None, None) => {
                    let brief = brief.clone();
                    view! {
                        <span class=format!("brief-cover tint-{tint}") data-testid="project-brief-cover">
                            {match brief {
                                Some(b) => view! { <span class="brief-text">{format!("\u{201c}{b}\u{201d}")}</span> }.into_any(),
                                None => view! { <span class="brief-text empty">{t(T::NoBriefYet)}</span> }.into_any(),
                            }}
                            {state.map(|st| view! {
                                <span class="brief-line" data-testid="project-brief-line">
                                    {move || icon(CardState::of(st.get()).glyph())}
                                    <span>{move || CardState::of(st.get()).cover_line()}</span>
                                </span>
                            })}
                        </span>
                    }.into_any()
                }
            }}
        </span>
    }
}

/// One of the four cover tints, the same for a project every time.
fn cover_tint(id: &str) -> u32 {
    id.bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)))
        % 4
}

/// Seeks a cover film to its middle: a Motion film fades in from a dark
/// stage, so its first frames are blank. The middle is where `od media
/// scaffold` puts the poster (`data-poster-time`). For `loadedmetadata`
/// and `durationchange`: see [`poster_seek`].
fn show_poster_frame(ev: leptos::ev::Event) {
    use wasm_bindgen::JsCast;
    let Some(video) = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::HtmlMediaElement>().ok())
    else {
        return;
    };
    if let Some(at) = poster_seek(video.duration()) {
        video.set_current_time(at);
    }
}

/// Past the end of any film: seeking there makes the browser find the
/// length of one whose header has none.
const FAR_END_S: f64 = 1e101;

/// Where to seek a cover film of `duration` seconds as the video reports
/// it: the middle. A film with no length in its header (a recorded WebM
/// says infinity) first goes past its end, where the browser finds the
/// length and fires `durationchange`, which brings it back to the middle.
fn poster_seek(duration: f64) -> Option<f64> {
    if duration.is_finite() && duration > 0.0 {
        Some(duration / 2.0)
    } else if duration == f64::INFINITY {
        Some(FAR_END_S)
    } else {
        None
    }
}

/// A file the cover can show as a film.
fn is_video_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".mp4", ".webm", ".mov", ".m4v"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// The status chip of a card: one of the five words of
/// [`CardState`], with the run state itself in `data-status`. Public for
/// Home (#567).
#[component]
pub fn StatusBadge(#[prop(into)] state: Signal<RunState>) -> impl IntoView {
    let chip = move || CardState::of(state.get());
    view! {
        <span
            class=move || format!("{} status-chip", chip().badge_class())
            data-testid="project-status"
            data-status=move || state.get().as_str()
            data-chip=move || chip().id()
        >
            {move || if chip() == CardState::Running {
                view! { <span class="status-dot" aria-hidden="true"></span> }.into_any()
            } else {
                icon(chip().glyph()).into_any()
            }}
            {move || chip().label()}
        </span>
    }
}

/// How many recent projects Home lists.
const RECENT: usize = 6;

/// Home's "Continue where you left off": the newest projects, each with its
/// run state (a project that never ran shows its brief on its cover).
/// Nothing at all until the list comes, and nothing for a user with no
/// project: no heading over an empty space (#567).
#[component]
pub fn RecentStrip(
    /// [`recent_projects`].
    projects: RwSignal<Option<Vec<Project>>>,
) -> impl IntoView {
    let statuses = RwSignal::new(BTreeMap::<String, manage::Status>::new());
    Tasks::here().spawn(async move {
        statuses.set(manage::fetch_statuses().await.unwrap_or_default());
    });
    // The cards read `projects` only: the states coming in later change
    // each card's chip, not the cards (whose covers would load again).
    move || {
        let shown = projects.with(|l| recent(l.as_deref()?))?;
        Some(view! {
            <section class="home-section home-recent" data-testid="recent-projects">
                <div class="section-head">
                    <h2>{t(T::ContinueWhereLeftOff)}</h2>
                    <span class="spacer"></span>
                    <A href="/projects" attr:class="btn ghost small">
                        {t(T::AllProjects)}
                        {icon(Glyph::ChevronRight)}
                    </A>
                </div>
                <div class="project-grid">
                    {shown.into_iter()
                        .map(|p| {
                            let id = p.id.clone();
                            let state = Signal::derive(move || {
                                statuses.with(|s| s.get(&id).map_or(RunState::NotStarted, |s| s.state))
                            });
                            view! { <ProjectCard project=p state=state/> }
                        })
                        .collect_view()}
                </div>
            </section>
        })
    }
}

/// Every project, for Home; `None` until read, and after a failed read:
/// that says nothing about whether the user has projects.
pub fn recent_projects() -> RwSignal<Option<Vec<Project>>> {
    let projects = RwSignal::new(None);
    Tasks::here().spawn(async move {
        if let Ok(r) = api::get::<ProjectsResponse>("/api/projects").await {
            projects.set(Some(r.projects));
        }
    });
    projects
}

/// The projects Home's recent row shows, newest first; none for no project.
pub fn recent(list: &[Project]) -> Option<Vec<Project>> {
    let mut shown = manage::filtered(list, None, "", Sort::Newest);
    shown.truncate(RECENT);
    (!shown.is_empty()).then_some(shown)
}

/// A project card linking to its Studio (Home's recent row): the Projects
/// card without its menu, with the same status chip and cover (#568).
#[component]
pub fn ProjectCard(project: Project, state: Signal<RunState>) -> impl IntoView {
    let tag = Tag::of(&project);
    let href = format!("/projects/{}", project.id);
    let id = project.id.clone();
    view! {
        <A href=href attr:class="project-card card interactive" attr:data-project=id>
            <ProjectCover project=project.clone() state=state/>
            <span class="project-body">
                <span class="project-name">{project.name.clone()}</span>
                <span class="project-meta">
                    <StatusBadge state=state/>
                    <KindLabel glyph=tag.glyph() text=tag.label()/>
                    <span>{ago(project.updated_at)}</span>
                </span>
            </span>
        </A>
    }
}

#[component]
fn ProjectRow(project: Project, page: Page, compact: bool) -> impl IntoView {
    let row = Tasks::here();
    let id = StoredValue::new(project.id.clone());
    let name = RwSignal::new(project.name.clone());
    let fresh = page
        .fresh
        .with_untracked(|f| f.as_deref() == Some(project.id.as_str()));
    let editing = RwSignal::new(fresh);
    // Rename picked from the card's menu: the box takes the focus when it
    // mounts, the name selected to type over.
    let rename_asked = StoredValue::new(false);
    let rename_box = NodeRef::<leptos::html::Input>::new();
    // The copy just made: its name selected, ready to type over. Only when
    // the focus is where the Duplicate left it (`focus_left_by_a_card`),
    // never taken from a field the user went to meanwhile.
    Effect::new(move |_| {
        if let Some(input) = rename_box.get() {
            if std::mem::take(&mut *rename_asked.write_value()) {
                let _ = input.focus();
                input.select();
                return;
            }
            if !fresh {
                return;
            }
            let free = focus_left_by_a_card();
            if free {
                let _ = input.focus();
                input.select();
            }
        }
    });
    // A rename of the copy just made, saved or cancelled: the next reload
    // builds its card closed.
    let settle = move || {
        if fresh {
            page.fresh.set(None);
        }
    };
    let confirming = RwSignal::new(false);
    // The trash could not take it: the question is now whether to delete
    // it for good (#449).
    let for_good = RwSignal::new(false);
    let instructions_open = RwSignal::new(false);
    let instructions = RwSignal::new(project.custom_instructions.clone().unwrap_or_default());
    let tag = Tag::of(&project);
    let imported = project.metadata.as_ref().and_then(|m| m.base_dir.clone());
    let is_imported = imported.is_some();
    let updated = project.updated_at;
    let state = Memo::new(move |_| page.state(&id.get_value()));
    let menu_open = RwSignal::new(false);
    // What a rebuild of the cards would drop holds a chip's list as it is
    // (`Page::poll_states`).
    let key = project.id.clone();
    Effect::new(move |_| {
        let holds = editing.get() || confirming.get() || menu_open.get() || instructions_open.get();
        let key = key.clone();
        page.holding
            .try_update(|h| if holds { h.insert(key) } else { h.remove(&key) });
    });
    let key = project.id.clone();
    on_cleanup(move || {
        page.holding.try_update(|h| h.remove(&key));
    });
    let checked = move || page.selected.with(|s| s.contains(&id.get_value()));
    let toggle_select = move || {
        page.selected.update(|s| {
            let key = id.get_value();
            if !s.remove(&key) {
                s.insert(key);
            }
        });
    };

    // The last name the daemon accepted: a refused rename goes back to it.
    let saved = StoredValue::new(project.name.clone());
    let rename = move || {
        settle();
        editing.set(false);
        let Some(new_name) = rename_input(&name.get_untracked()) else {
            name.set(saved.get_value());
            page.error.set(Some(t(T::ProjectNameRequired).to_string()));
            return;
        };
        name.set(new_name.clone());
        page.refocus.set(Some(id.get_value()));
        let path = format!("/api/projects/{}", api::seg(&id.get_value()));
        // On the page's tasks: a reload meanwhile replaces this row.
        page.tasks.spawn(async move {
            match api::patch::<_, ProjectResponse>(&path, &json!({ "name": new_name })).await {
                Ok(_) => {
                    if row.alive() {
                        saved.set_value(new_name);
                    }
                    page.error.set(None);
                }
                Err(e) => {
                    if row.alive() {
                        name.set(saved.get_value());
                    }
                    page.error.set(Some(api::failure(T::RenameFailed, &e)));
                }
            }
            page.reload();
        });
    };
    let rename_key = rename;
    // The rename box and the delete question go when done: the focus goes
    // back to the card's menu button, not to the page.
    let menu_button = NodeRef::<leptos::html::Button>::new();
    // Built again by the reload after a rename it saved: the focus goes
    // back to this card's menu, unless the user went elsewhere meanwhile.
    Effect::new(move |_| {
        if let Some(b) = menu_button.get()
            && page
                .refocus
                .with_untracked(|r| r.as_deref() == Some(id.get_value().as_str()))
        {
            page.refocus.set(None);
            let free = focus_left_by_a_card();
            if free {
                let _ = b.focus();
            }
        }
    });
    // The frame may come after the card went (a reload after the Save
    // built the cards again; a hidden window holds frames back): its
    // NodeRef is disposed then, and the refocus Effect above takes over.
    let back_to_menu = move || {
        request_animation_frame(move || {
            if let Some(b) = menu_button.try_get_untracked().flatten() {
                let _ = b.focus();
            }
        });
    };
    let cancel_rename = move || {
        settle();
        name.set(saved.get_value());
        editing.set(false);
        back_to_menu();
    };
    let copying = move || page.duplicating.with(|d| d.contains(&id.get_value()));
    let duplicate = move |_| {
        let key = id.get_value();
        // One copy at a time: a second click while it runs makes no other.
        let started = page
            .duplicating
            .try_update(|d| d.insert(key.clone()))
            .unwrap_or(false);
        if !started {
            return;
        }
        let path = format!("/api/projects/{}/duplicate", api::seg(&key));
        // Named in the user's language; the daemon adds " (2)" when taken.
        let body = json!({ "name": tf(T::CopyOf, &[&saved.get_value()]) });
        page.tasks.spawn_then(
            async move {
                let res = api::post::<_, DuplicateProjectResponse>(&path, &body).await;
                // Kept first: this page may have been left meanwhile, and
                // the copy's Studio says it then.
                if let Ok(r) = &res {
                    od_ui_core::copy_note::keep(r);
                }
                res
            },
            move |res| {
                match res {
                    Ok(r) => {
                        page.notice.set(od_ui_core::copy_note::take(&r.project.id));
                        page.fresh.set(Some(r.project.id));
                    }
                    Err(e) => page.error.set(Some(api::failure(T::DuplicateFailed, &e))),
                }
                page.duplicating.update(|d| {
                    d.remove(&key);
                });
                page.reload();
            },
        );
    };
    let delete = move |_| {
        let permanent = for_good.get_untracked();
        // `?permanent=true` only once the user said so.
        let how = if permanent { "?permanent=true" } else { "" };
        let path = format!("/api/projects/{}{how}", api::seg(&id.get_value()));
        page.tasks.spawn(async move {
            match api::delete::<OkResponse>(&path).await {
                Ok(_) => {}
                // Nothing changed: the card asks whether to delete it for
                // good, while it is there.
                Err(e) if !permanent && e.trash_unavailable() => {
                    if row.alive() {
                        for_good.set(true);
                    } else {
                        page.error.set(Some(api::failure(T::DeleteFailed, &e)));
                    }
                    return;
                }
                Err(e) => page.error.set(Some(api::failure(T::DeleteFailed, &e))),
            }
            page.reload();
        });
    };
    let href = move || format!("/projects/{}", id.get_value());
    let project_id = project.id.clone();

    view! {
        <article
            class=if compact { "project-row card" } else { "project-card card interactive" }
            class:selected=checked
            data-testid="project-card"
            data-project=project_id
            data-tag=tag.id()
            data-fresh=fresh.then_some("true")
        >
            <Show when=move || page.selecting.get()>
                // Only in select mode, so the box shows on every card.
                <CardCheck label=t(T::SelectProject) testid="project-select" checked=Signal::derive(checked)
                    shown=true on_toggle=Callback::new(move |()| toggle_select())/>
                <SelectFocus page=page id=id.get_value()/>
            </Show>
            <A href=href attr:class="cover-link" attr:tabindex="-1" attr:aria-hidden="true">
                <ProjectCover project=project.clone() state=state/>
            </A>
            <div class="project-body">
                {move || {
                    if editing.get() {
                        view! {
                            <input
                                class="input small"
                                node_ref=rename_box
                                data-testid="project-rename"
                                aria-label=t(T::Rename)
                                prop:value=move || name.get()
                                on:input=live(move |ev| name.set(event_target_value(&ev)))
                                on:keydown={
                                    move |ev: web_sys::KeyboardEvent| {
                                        if ev.key() == "Enter" {
                                            rename_key();
                                            back_to_menu();
                                        } else if ev.key() == "Escape" {
                                            cancel_rename();
                                        }
                                    }
                                }
                            />
                        }
                            .into_any()
                    } else {
                        view! {
                            <A href=href attr:class="project-name">
                                {move || name.get()}
                            </A>
                        }
                            .into_any()
                    }
                }}
                <div class="project-meta">
                    // Every card, one chip (#568).
                    <StatusBadge state=state/>
                    <KindLabel glyph=tag.glyph() text=tag.label() testid="project-tag"/>
                    {move || copying().then(|| view! {
                        <span class="muted" role="status" data-testid="project-duplicating">
                            <span class="spinner"></span>{t(T::Duplicating)}
                        </span>
                    })}
                    <span>{ago(updated)}</span>
                    // Always shown, so a keyboard or a touch reaches it.
                    <MoreMenu open=menu_open label=t(T::ProjectActions) testid="project-card-menu" list_testid="project-card-menu-list"
                        wrap_class="project-more" small=true button_ref=menu_button anchored=true>
                        {menu_item(Glyph::Rename, t(T::Rename), "project-rename-item", move |_| {
                            menu_open.set(false);
                            rename_asked.set_value(true);
                            editing.set(true);
                        })}
                        <button class="menu-item" role="menuitem" data-testid="project-instructions" aria-haspopup="dialog"
                            on:click=move |ev| { super::focus::to_menu_button(&ev); menu_open.set(false); instructions_open.set(true); }>
                            {icon(Glyph::Notes)}{t(T::ProjectInstructions)}
                        </button>
                        <button class="menu-item" role="menuitem" data-testid="project-duplicate" disabled=copying
                            on:click=move |ev| { menu_open.set(false); duplicate(ev); }>
                            {icon(Glyph::Duplicate)}{t(T::Duplicate)}
                        </button>
                        // Starts multi-select with this card picked; its box
                        // takes the focus (`Space` picks, `Esc` leaves).
                        {menu_item(Glyph::MultiSelect, t(T::SelectProjects), "project-select-item", move |_| {
                            menu_open.set(false);
                            page.selected.set(BTreeSet::from([id.get_value()]));
                            page.selecting.set(true);
                            page.select_focus.set(Some(id.get_value()));
                            page.select_from.set(Some(id.get_value()));
                        })}
                        <div class="menu-sep"></div>
                        {danger_item(Glyph::Delete, t(T::Delete), "project-delete", move |_| { menu_open.set(false); confirming.set(true); })}
                    </MoreMenu>
                </div>
                {move || instructions.with(|i| !i.trim().is_empty()).then(|| view! {
                    <span class="project-path" data-testid="instructions-active">{icon(Glyph::Notes)}<span class="truncate" title=t(T::InstructionsActive)>{t(T::InstructionsActive)}</span></span>
                })}
                {imported.map(|d| {
                    let full = d.clone();
                    view! { <span class="project-path mono" title=full>{icon(Glyph::FolderOpen)}<span class="truncate">{d}</span></span> }
                })}
            </div>
            // Only while renaming or asking before a delete.
            <Show when=move || editing.get() || confirming.get()>
                <div class="project-actions">
                    {move || {
                        if confirming.get() {
                            // A folder the user opened stays; Contour's own
                            // goes to the trash, or for good once asked.
                            let (question, act) = if for_good.get() {
                                (tf(T::ConfirmDeleteProjectsForGood, &["1"]), t(T::DeleteForGood))
                            } else if is_imported {
                                (t(T::ConfirmRemoveImported).to_owned(), t(T::Remove))
                            } else {
                                (t(T::ConfirmDeleteProject).to_owned(), t(T::MoveToTrash))
                            };
                            view! {
                                <span class="confirm" data-testid="project-delete-question">{question}</span>
                                <span class="spacer"></span>
                                <button class="btn small" on:click=move |_| { confirming.set(false); for_good.set(false); back_to_menu(); }>{t(T::Cancel)}</button>
                                <button class="btn small danger" data-testid="project-delete-confirm" on:click=delete>{act}</button>
                            }
                                .into_any()
                        } else {
                            view! {
                                <span class="spacer"></span>
                                <button class="btn small" on:click=move |_| cancel_rename()>{t(T::Cancel)}</button>
                                <button class="btn small primary" data-testid="project-rename-save" on:click=move |_| { rename(); back_to_menu(); }>
                                    {icon(Glyph::Check)}{t(T::Save)}
                                </button>
                            }
                                .into_any()
                        }
                    }}
                </div>
            </Show>
            <Show when=move || instructions_open.get()>
                <InstructionsDialog id=id.get_value() text=instructions open=instructions_open row=row/>
            </Show>
        </article>
    }
}

/// Put beside a card's select box: when ⋯ ▸ Select… on this card started
/// select mode, the box takes the focus once it is mounted, after the menu
/// closed and gave the focus back to ⋯ (an Effect, not a frame later: a
/// list built again keeps its nodes, so a frame may find another card).
#[component]
fn SelectFocus(page: Page, id: String) -> impl IntoView {
    let anchor = NodeRef::<leptos::html::Span>::new();
    Effect::new(move |_| {
        let Some(el) = anchor.get() else {
            return;
        };
        if page.select_focus.get().as_deref() != Some(id.as_str()) {
            return;
        }
        page.select_focus.set(None);
        let input = web_sys::Element::from(el)
            .parent_element()
            .and_then(|card| {
                card.query_selector("[data-testid=project-select]")
                    .ok()
                    .flatten()
            })
            .and_then(|i| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(i).ok());
        if let Some(input) = input {
            let _ = input.focus();
        }
    });
    view! { <span hidden node_ref=anchor></span> }
}

/// Whether an Esc pressed on `el` is for it, not for select mode: a field
/// that takes text, or anything in a menu or a dialog. `el` may be out of
/// the page already (its handler closed it); `closest` still walks the
/// tree it was in.
fn esc_belongs_to(el: &web_sys::Element) -> bool {
    let tag = el.tag_name().to_ascii_lowercase();
    let text_input = tag == "input"
        && !matches!(
            el.get_attribute("type").as_deref(),
            Some("checkbox" | "radio" | "button" | "submit")
        );
    text_input
        || matches!(tag.as_str(), "textarea" | "select")
        || el
            .get_attribute("contenteditable")
            .is_some_and(|v| v != "false")
        || el
            .closest("[role=menu], [role=dialog], [role=alertdialog]")
            .ok()
            .flatten()
            .is_some()
}

/// Project instructions: injected into every message of the project. The
/// save runs on the `row`'s tasks: closed meanwhile, the row still gets it.
#[component]
fn InstructionsDialog(
    id: String,
    text: RwSignal<String>,
    open: RwSignal<bool>,
    row: Tasks,
) -> impl IntoView {
    let dialog = Tasks::here();
    let draft = RwSignal::new(text.get_untracked());
    let error = RwSignal::new(None::<String>);
    let id = StoredValue::new(id);
    let save = move |_| {
        let value = draft.get_untracked();
        let path = format!("/api/projects/{}", api::seg(&id.get_value()));
        row.spawn(async move {
            let body = if value.trim().is_empty() {
                json!({ "customInstructions": null })
            } else {
                json!({ "customInstructions": value.trim() })
            };
            match api::patch::<_, ProjectResponse>(&path, &body).await {
                Ok(r) => {
                    text.set(r.project.custom_instructions.unwrap_or_default());
                    open.set(false);
                }
                Err(e) => {
                    if dialog.alive() {
                        error.set(Some(api::failure(T::MdSaveFailed, &e)));
                    }
                }
            }
        });
    };
    view! {
        <Modal title=t(T::ProjectInstructions).to_owned() subtitle=t(T::ProjectInstructionsHint).to_owned() glyph=Glyph::Notes
            testid="instructions-dialog" on_close=Callback::new(move |()| open.set(false))>
            <div class="dialog-body">
                <textarea
                    class="input"
                    rows="8"
                    maxlength=MAX_INSTRUCTIONS.to_string()
                    data-testid="instructions-text"
                    aria-label=t(T::ProjectInstructions)
                    placeholder=t(T::ProjectInstructionsPlaceholder)
                    prop:value=move || draft.get()
                    on:input=live(move |ev| draft.set(event_target_value(&ev)))
                ></textarea>
                <span class="muted small">{move || format!("{} / {MAX_INSTRUCTIONS}", draft.with(|d| d.chars().count()))}</span>
                {move || error.get().map(|e| view! { <p class="error-text" role="alert">{e}</p> })}
            </div>
            <div class="dialog-foot">
                <button class="btn ghost" on:click=move |_| open.set(false)>{t(T::Cancel)}</button>
                <button class="btn primary" data-testid="instructions-save" on:click=save>{t(T::Save)}</button>
            </div>
        </Modal>
    }
}

/// Whether the focus is where a card's own action left it: on nothing, or
/// on a card's menu button (a reload builds the cards again in the same
/// elements, so the button clicked keeps the focus). A field or a control
/// the user went to meanwhile keeps it.
fn focus_left_by_a_card() -> bool {
    let doc = document();
    doc.active_element().is_none_or(|a| {
        doc.body().is_some_and(|b| *b == a)
            || a.get_attribute("data-testid").as_deref() == Some("project-card-menu")
    })
}

/// Whether the focus is on a project card or in one: a rebuild of the
/// cards would move it to another card.
fn focus_on_a_card() -> bool {
    document().active_element().is_some_and(|a| {
        a.closest("[data-testid=project-card]")
            .ok()
            .flatten()
            .is_some()
    })
}

/// The name a rename sends: trimmed, `None` when nothing is left (the
/// daemon refuses a blank name).
fn rename_input(typed: &str) -> Option<String> {
    let name = typed.trim();
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_with_no_length_still_gets_its_middle_frame() {
        assert_eq!(poster_seek(4.0), Some(2.0));
        // A recorded WebM: no length until the browser has looked.
        assert_eq!(poster_seek(f64::INFINITY), Some(FAR_END_S));
        assert_eq!(poster_seek(f64::NAN), None);
        assert_eq!(poster_seek(0.0), None);
    }

    #[test]
    fn rename_input_trims_and_refuses_blank() {
        assert_eq!(rename_input("  Quán phở 🍜 "), Some("Quán phở 🍜".into()));
        assert_eq!(rename_input("   "), None);
        assert_eq!(rename_input(""), None);
    }

    #[test]
    fn a_saved_board_view_opens_the_grid() {
        // The board view was removed in beta.87: a browser that saved it
        // opens Projects on the grid, as for any word it does not know.
        assert_eq!(View::parse("board"), View::Grid);
        assert_eq!(View::parse("list"), View::List);
        assert_eq!(View::parse("grid"), View::Grid);
        assert_eq!(View::parse(""), View::Grid);
        assert_eq!(View::parse("kanban"), View::Grid);
        for v in [View::Grid, View::List] {
            assert_eq!(View::parse(v.id()), v, "{v:?} reads back");
        }
    }

    fn project(id: &str, updated: i64) -> Project {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "skillId": null, "designSystemId": null,
            "metadata": null, "createdAt": 1, "updatedAt": updated
        }))
        .unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn the_recent_row_is_newest_first_capped_and_absent_with_no_project() {
        assert!(recent(&[]).is_none(), "a new user gets no row");
        let list: Vec<Project> = (0..9).map(|i| project(&format!("p{i}"), i)).collect();
        let ids: Vec<String> = recent(&list).unwrap().into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["p8", "p7", "p6", "p5", "p4", "p3"]);
    }
}
