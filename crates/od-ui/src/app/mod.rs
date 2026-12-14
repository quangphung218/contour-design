//! The browser app: routes, shared context and pages.

mod automations;
mod byok_form;
mod commands;
mod docs_page;
mod home;
mod integrations;
mod mcp_settings;
mod memory_settings;

mod new_project;
mod notify;
mod onboarding;
mod onboarding_brand;
mod palette;
mod projects;
mod quick_menu;
mod settings_page;
mod templates_page;
mod tooltip;
mod updates;

// The shared shell (#581): `super::api::…` in the screens below keeps its path.
pub use od_ui_core::Shell;
use od_ui_core::{APP_NAME, ago, native_shell, store_flag, stored_flag};
use od_ui_core::{
    api, desktop, downloads, focus, icons, lazy_frame, leave_guard, lib_ui, menu_scrim, sse, tasks,
    visible,
};
// The Studio and the Library screens (#581).
use od_ui_library::{ds_create, ds_page, manage, media_page, plugins_page};
use od_ui_studio::{
    AppSlots, agent_w3, composer, export_menu, library_picker, presenter, shortcuts, studio,
    switcher, terminal,
};

use crate::i18n::{self, Locale, T, t, tf};
use crate::settings::Theme;
use icons::{Glyph, icon};
use leptos::prelude::*;
use leptos_router::components::{A, Route, Router, Routes};
use leptos_router::hooks::{use_location, use_navigate};
use leptos_router::path;
use tasks::Tasks;

/// Fetches `locales/<tag>.txt` (copied next to the bundle) and installs
/// it. A failed fetch installs an empty table: the app shows English
/// rather than retrying on every render.
async fn load_dict(locale: Locale) {
    let path = format!("/locales/{}.txt", locale.tag());
    let text = match api::get_text(&path).await {
        Ok(text) => text,
        Err(e) => {
            leptos::logging::warn!("{path}: {e}");
            String::new()
        }
    };
    let unknown = i18n::install_dict(locale, text);
    if !unknown.is_empty() {
        leptos::logging::warn!("{path}: unknown keys {unknown:?}");
    }
}

fn apply_theme(theme: Theme) {
    if desktop::is_desktop() {
        desktop::set_theme(theme.as_str());
    }
    let root = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element());
    if let Some(root) = root {
        let _ = match theme {
            Theme::System => root.remove_attribute("data-theme"),
            t => root.set_attribute("data-theme", t.as_str()),
        };
    }
}

#[component]
pub fn App() -> impl IntoView {
    let shell = Shell::new();
    provide_context(shell);
    provide_context(AppSlots {
        studio: RwSignal::new(None),
        exports: export_menu::Exports::new(),
    });
    api::watch_gone(shell.gone);
    // Every `data-tip` shows in one box above the app (tooltip.rs).
    tooltip::install();
    let tasks = Tasks::here();
    shell.load_config();
    shell.reload_agents();
    Effect::new(move |_| {
        if let Some(theme) = shell.config.with(|c| c.as_ref().map(|c| c.theme)) {
            apply_theme(theme);
        }
    });

    // Strings are read once per render: a language change rebuilds the app.
    // Wait for settings (a local call) so the first paint is already in the
    // user's language. A memo: saving settings must not rebuild the app.
    // A language outside en/vi first fetches its strings file. The first
    // paint waits for it (painting English, then rebuilding, would drop
    // the first screen's pending requests); a later switch keeps showing
    // the previous language until the file arrives.
    let ready = Memo::new(move |_| shell.config.with(Option::is_some));
    let dict_loaded = RwSignal::new(0u32);
    let painted = StoredValue::new(false);
    Effect::new(move |_| {
        let wanted = shell.locale.get();
        if !i18n::has_dict(wanted) {
            tasks.spawn(async move {
                load_dict(wanted).await;
                dict_loaded.update(|n| *n += 1);
            });
        }
    });
    move || {
        if !ready.get() {
            return None;
        }
        dict_loaded.track();
        let wanted = shell.locale.get();
        let locale = if i18n::has_dict(wanted) {
            wanted
        } else if painted.get_value() {
            i18n::locale()
        } else {
            return None;
        };
        painted.set_value(true);
        i18n::set_locale(locale);
        if desktop::is_desktop() {
            desktop::set_menu_labels(&native_shell::menu_labels(locale));
        }
        if let Some(root) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.document_element())
        {
            let _ = root.set_attribute("lang", locale.tag());
            let _ = root.set_attribute("dir", if locale.is_rtl() { "rtl" } else { "ltr" });
        }
        Some(view! { <Shelled/> })
    }
}

/// The read and archive state of the message center, gone with it
/// (decision #10): removed once, at start-up.
fn forget_inbox() {
    if let Some(Ok(Some(s))) = web_sys::window().map(|w| w.local_storage()) {
        let _ = s.remove_item("od.inbox.read");
        let _ = s.remove_item("od.inbox.archived");
    }
}

/// `/inbox`, the message center's page before decision #10: an old link or
/// bookmark opens Projects, in its place in the history (Back leaves it).
#[component]
fn OldInbox() -> impl IntoView {
    let options = leptos_router::NavigateOptions {
        replace: true,
        ..Default::default()
    };
    view! { <leptos_router::components::Redirect path="/projects" options=options/> }
}

#[component]
fn Shelled() -> impl IntoView {
    let mac = is_mac_desktop();
    let shell = Shell::get();
    let slots = AppSlots::get();
    forget_inbox();
    // App-wide keys: Cmd/Ctrl+K palette, `?` shortcuts help.
    let keys = window_event_listener(leptos::ev::keydown, move |ev| {
        let modifier = ev.ctrl_key() || ev.meta_key();
        if modifier && !ev.alt_key() && !ev.shift_key() && ev.key().eq_ignore_ascii_case("k") {
            ev.prevent_default();
            shell.shortcuts.set(false);
            shell.palette.update(|p| *p = !*p);
        } else if (ev.key() == "?"
            && !modifier
            && !studio::is_editing(&ev)
            && !shell.palette.get_untracked())
            // Help ▸ Keyboard Shortcuts' key in the app, here too (QA-050).
            || (modifier && !ev.alt_key() && ev.key() == "/")
        {
            ev.prevent_default();
            shell.shortcuts.update(|s| *s = !*s);
        } else if ev.key() == "Escape" && shell.shortcuts.get_untracked() {
            shell.shortcuts.set(false);
        } else if modifier && !ev.alt_key() && !ev.shift_key() && ev.key() == "," {
            // The quick menu opens it, inside the router (leave guard).
            ev.prevent_default();
            quick_menu::request_settings();
        } else if modifier
            && !ev.alt_key()
            && !ev.shift_key()
            && ev.key().eq_ignore_ascii_case("b")
            && slots.studio.with_untracked(Option::is_none)
        {
            // In the Studio, Cmd/Ctrl+B shows or hides the files instead.
            ev.prevent_default();
            if let Some(w) = web_sys::window()
                && let Ok(e) = web_sys::Event::new(TOGGLE_SIDEBAR_EVENT)
            {
                let _ = w.dispatch_event(&e);
            }
        }
    });
    // Desktop menu items the page carries out (Help, Settings).
    let menu = window_event_listener(
        leptos::ev::Custom::<web_sys::CustomEvent>::new("od:menu"),
        move |ev| match ev.detail().as_string().as_deref() {
            // File ▸ Open Folder…: the shell imported the folder; its
            // Studio opens through the leave guard. A full load, as the
            // palette's: the Studio reads its project once.
            Some(open) if open.starts_with(OPEN_PROJECT_MENU) => {
                let path = format!("/projects/{}", api::seg(&open[OPEN_PROJECT_MENU.len()..]));
                leave_guard::leave_then(shell, move |release| {
                    release.now();
                    if let Some(w) = web_sys::window() {
                        let _ = w.location().assign(&path);
                    }
                });
            }
            Some("shortcuts") => shell.shortcuts.set(true),
            Some("palette") => shell.palette.set(true),
            // Settings, Help ▸ Documentation and Report Issue: the quick menu.
            // View ▸ Reload (⌘R): the shell restarts the page unless it
            // answers; the leave guard asks first if work would be lost.
            Some("reload") => {
                desktop::reload_ack();
                leave_guard::leave_then(shell, |release| {
                    release.now();
                    if let Some(w) = web_sys::window() {
                        let _ = w.location().reload();
                    }
                });
            }
            _ => {}
        },
    );
    // In the app, `<a target="_blank">` web links open in the system
    // browser (QA-044).
    let links = desktop::is_desktop().then(|| {
        window_event_listener(leptos::ev::click, |ev| {
            native_shell::route_new_window_links(&ev);
        })
    });
    on_cleanup(move || {
        keys.remove();
        menu.remove();
        if let Some(links) = links {
            links.remove();
        }
    });
    view! {
        <Router>
            <OnboardingGate/>
            <leave_guard::LeaveGuard/>
            <commands::AppCommands/>
            <Show when=move || shell.palette.get()>
                <palette::CommandPalette/>
            </Show>
            <Show when=move || shell.shortcuts.get()>
                <shortcuts::ShortcutsDialog/>
            </Show>
            <updates::UpdateDialog/>
            <ViewTracker/>
            {desktop::is_desktop().then(|| view! { <DialogGateReset/> })}
            <ScrollReset/>
            <notify::RunWatcher/>
            <memory_settings::MemoryToast/>
            <ShellNotice/>
            <div class="app">
                {mac.then(|| view! { <div class="titlebar" data-tauri-drag-region=""></div> })}
                <ConfigUnreadable/>
                <div class="app-body">
                    <Sidebar/>
                    <main class="main" id="main">
                        <Routes fallback=|| view! { <NotFound/> }>
                            <Route path=path!("/") view=home::Home/>
                            <Route path=path!("/projects") view=projects::Projects/>
                            <Route path=path!("/projects/:id") view=studio::Studio/>
                            <Route path=path!("/onboarding") view=onboarding::Onboarding/>
                            <Route path=path!("/settings") view=settings_page::SettingsPage/>
                            <Route path=path!("/automations") view=automations::Automations/>
                            <Route path=path!("/design-systems") view=ds_page::DesignSystemsPage/>
                            <Route path=path!("/plugins") view=plugins_page::PluginsPage/>
                            <Route path=path!("/skills") view=plugins_page::SkillsPage/>
                            <Route path=path!("/media") view=media_page::MediaPage/>
                            <Route path=path!("/templates") view=templates_page::TemplatesPage/>
                            <Route path=path!("/integrations") view=integrations::Integrations/>
                            <Route path=path!("/inbox") view=OldInbox/>
                            <Route path=path!("/present/:id") view=presenter::Presenter/>
                            <Route path=path!("/docs") view=docs_page::DocsPage/>
                        </Routes>
                    </main>
                </div>
            </div>
        </Router>
    }
}

/// One notice on every page while a settings file is there but cannot be
/// read (`configUnreadable`, `mediaConfigUnreadable` in [`Shell::config`]):
/// the daemon refuses every save over it, so each line names its file and
/// where to fix it (#476). It goes once the file reads again and the
/// config is read again (a reload, a save). A row above the page, outside
/// `<main>`: the page under it is never built again for it.
#[component]
fn ConfigUnreadable() -> impl IntoView {
    let shell = Shell::get();
    let flags = Memo::new(move |_| {
        shell.config.with(|c| {
            c.as_ref().map_or((false, false), |c| {
                (c.config_unreadable, c.media_config_unreadable)
            })
        })
    });
    // In the app the data folder is one menu away (Help ▸ Show Data Folder).
    let where_hint = move || {
        desktop::is_desktop().then(|| {
            let menu = format!("{} ▸ {}", t(T::Help), t(T::MenuShowDataFolder));
            view! { <span class="muted">{tf(T::ConfigFileWhere, &[&menu])}</span> }
        })
    };
    view! {
        <Show when=move || flags.with(|(app, media)| *app || *media)>
            <div class="config-unreadable" role="alert" data-testid="config-unreadable">
                <span class="ico">{icon(Glyph::Warning)}</span>
                <div class="config-unreadable-lines">
                    <Show when=move || flags.with(|(app, _)| *app)>
                        <p data-testid="app-config-unreadable">
                            {t(T::AppConfigUnreadable)}" "
                            <a href="/settings">{t(T::OpenSettings)}</a>" "
                            {where_hint}
                        </p>
                    </Show>
                    <Show when=move || flags.with(|(_, media)| *media)>
                        <p data-testid="media-config-unreadable">
                            {t(T::MediaConfigUnreadable)}" "
                            <a href="/media?tab=providers">{t(T::MediaProviders)}</a>" "
                            {where_hint}
                        </p>
                    </Show>
                </div>
            </div>
        </Show>
    }
}

/// How long [`ShellNotice`] stays, ms.
const SHELL_NOTICE_MS: u32 = 8000;

/// [`Shell::notice`] as a toast the user can close; it leaves by itself
/// after [`SHELL_NOTICE_MS`] unless a newer one replaced it. In the Studio
/// it is the Studio's notice instead, so the two never stack.
#[component]
fn ShellNotice() -> impl IntoView {
    let shell = Shell::get();
    let slots = AppSlots::get();
    Effect::new(move |_| {
        // A Studio open has a toast of its own in the same corner: the
        // text goes there, one toast region at a time.
        if let Some(studio) = slots.studio.get()
            && let Some(text) = shell.notice.get()
        {
            studio.notice.try_set(Some(text));
            shell.notice.set(None);
        }
    });
    lib_ui::auto_clear(Tasks::here(), shell.notice, SHELL_NOTICE_MS);
    view! { <lib_ui::ErrorToast text=shell.notice testid="shell-notice" on_close=Callback::new(move |()| shell.notice.set(None))/> }
}

/// The desktop shell's `od:menu` detail for File ▸ Open Folder…: this,
/// then the id of the project the folder was imported as.
const OPEN_PROJECT_MENU: &str = "open-project:";

/// Window event that toggles the sidebar (Cmd/Ctrl+B, desktop menu).
const TOGGLE_SIDEBAR_EVENT: &str = "od:toggle-sidebar";

/// `localStorage` keys of the sidebar state: the Studio has its own, since
/// it wants the room and starts collapsed.
const SIDEBAR_KEY: &str = "od.sidebar.collapsed";
const SIDEBAR_STUDIO_KEY: &str = "od.sidebar.studio-collapsed";

/// Below this width the sidebar starts as an icon rail (it took 23% of a
/// 1024 px window), unless the user chose otherwise.
const RAIL_BELOW_PX: f64 = 1200.0;

fn window_is_narrow() -> bool {
    web_sys::window()
        .and_then(|w| w.inner_width().ok())
        .and_then(|v| v.as_f64())
        .is_some_and(|w| w < RAIL_BELOW_PX)
}

/// Whether the sidebar is a rail: the user's saved choice, else the
/// context's default (the Studio's, or a narrow window).
fn rail_by_default(saved: Option<bool>, default: bool) -> bool {
    saved.unwrap_or(default)
}

/// An address no page answers: say so, and the way back.
#[component]
fn NotFound() -> impl IntoView {
    view! {
        <section class="page not-found" data-testid="not-found">
            <div class="empty-state">
                <span class="empty-icon">{icon(Glyph::Search)}</span>
                <h1>{t(T::PageNotFound)}</h1>
                <p>{t(T::PageNotFoundBody)}</p>
                <A href="/" attr:class="btn primary" attr:data-testid="go-home">{icon(Glyph::Home)}{t(T::GoToHome)}</A>
            </div>
        </section>
    }
}

/// Left navigation: brand, pages in three groups, the Settings button at
/// the bottom (`quick_menu`). Collapses to an
/// icon rail; the choice is remembered per context (Studio or the rest).
#[component]
fn Sidebar() -> impl IntoView {
    let shell = Shell::get();
    let location = use_location();
    let in_studio = Memo::new(move |_| {
        location
            .pathname
            .with(|p| p.starts_with("/projects/") && p.len() > "/projects/".len())
    });
    // The user's own choice, once made (`None`: never toggled here).
    let collapsed = RwSignal::new(stored_flag(SIDEBAR_KEY));
    let studio_collapsed = RwSignal::new(stored_flag(SIDEBAR_STUDIO_KEY));
    let narrow = RwSignal::new(window_is_narrow());
    let resize = window_event_listener(leptos::ev::resize, move |_| {
        let now = window_is_narrow();
        if narrow.get_untracked() != now {
            narrow.set(now);
        }
    });
    on_cleanup(move || resize.remove());
    let rail = move || {
        if in_studio.get() {
            rail_by_default(studio_collapsed.get(), true)
        } else {
            rail_by_default(collapsed.get(), narrow.get())
        }
    };
    let toggle = move |_: ()| {
        let (signal, key, default) = if in_studio.get_untracked() {
            (studio_collapsed, SIDEBAR_STUDIO_KEY, true)
        } else {
            (collapsed, SIDEBAR_KEY, narrow.get_untracked())
        };
        // From what is shown: a narrow window's rail opens on the first press.
        let next = !rail_by_default(signal.get_untracked(), default);
        signal.set(Some(next));
        store_flag(key, next);
    };
    let toggle_key = window_event_listener(
        leptos::ev::Custom::<web_sys::Event>::new(TOGGLE_SIDEBAR_EVENT),
        move |_| toggle(()),
    );
    on_cleanup(move || toggle_key.remove());
    let tip = move |label: &'static str| move || rail().then_some(label);
    let link = move |href: &'static str, glyph: Glyph, label: T, exact: bool| {
        let label = t(label);
        view! {
            // The label is hidden on the rail: the link keeps its name.
            <A href=href exact=exact attr:class="nav-link" attr:aria-label=label attr:data-tip=tip(label) attr:data-tip-pos="right">
                {icon(glyph)}
                <span class="nav-label">{label}</span>
            </A>
        }
    };
    // Pages grouped by what they are for; the group name shows only beside
    // the labels (the rail hides both).
    let group = |name: T, links: AnyView| {
        let name = t(name);
        view! {
            <div class="nav-group" role="group" aria-label=name>
                <span class="nav-group-label nav-label" aria-hidden="true">{name}</span>
                {links}
            </div>
        }
    };
    view! {
        <aside class="sidebar" class:rail=rail>
            <div class="sidebar-top">
                <A href="/" attr:class="brand" attr:aria-label=APP_NAME>
                    {brand_mark("brand-mark")}
                    <span class="brand-name">{APP_NAME}</span>
                </A>
                <button
                    class="icon-btn sidebar-toggle"
                    aria-label=move || if rail() { t(T::ExpandSidebar) } else { t(T::CollapseSidebar) }
                    data-tip=move || if rail() { t(T::ExpandSidebar) } else { t(T::CollapseSidebar) }
                    data-tip-pos="right"
                    on:click=move |_| toggle(())
                >
                    {move || icon(if rail() { Glyph::SidebarUnfold } else { Glyph::SidebarFold })}
                </button>
            </div>
            <div class="sidebar-search">
                <button
                    class="palette-trigger"
                    data-testid="open-palette"
                    // The name holds the shown text and shortcut (WCAG 2.5.3);
                    // the rail and a narrow window hide them, so it stays set.
                    aria-label=format!("{} {}K", t(T::PaletteTrigger), shortcuts::modifier())
                    data-tip=tip(t(T::CommandPalette))
                    data-tip-pos="right"
                    on:click=move |_| shell.palette.set(true)
                >
                    {icon(Glyph::Search)}
                    <span class="nav-label">{t(T::PaletteTrigger)}</span>
                    // Keeps "command Ctrl+K" apart in the read text.
                    {" "}
                    <kbd class="nav-label">{format!("{}K", shortcuts::modifier())}</kbd>
                </button>
            </div>
            <nav class="sidenav" aria-label=t(T::MainNavigation)>
                {group(T::NavGroupCreate, view! {
                    {link("/", Glyph::Home, T::NavHome, true)}
                    {link("/projects", Glyph::Projects, T::NavProjects, false)}
                    {link("/templates", Glyph::Grid, T::NavTemplates, false)}
                }.into_any())}
                {group(T::NavGroupLibrary, view! {
                    {link("/design-systems", Glyph::DesignSystem, T::NavDesignSystems, false)}
                    {link("/skills", Glyph::Book, T::NavSkills, false)}
                    {link("/plugins", Glyph::Plugin, T::NavPlugins, false)}
                    {link("/media", Glyph::Image, T::NavMedia, false)}
                }.into_any())}
                {group(T::NavGroupAutomate, view! {
                    {link("/automations", Glyph::Automations, T::NavAutomations, false)}
                    {link("/integrations", Glyph::Mcp, T::NavIntegrations, false)}
                }.into_any())}
            </nav>
            // Settings and everything around it (theme, language, shortcuts,
            // Help) behind one button, out of the pages' scroll: a short
            // window scrolls the pages, the button stays.
            <div class="sidebar-foot">
                <quick_menu::QuickMenu rail=Signal::derive(rail)/>
            </div>
        </aside>
    }
}

/// The Contour mark (one stroke, `currentColor`) in a tile of class `class`.
pub(crate) fn brand_mark(class: &'static str) -> impl IntoView {
    view! { <span class=class aria-hidden="true" inner_html=include_str!("../../assets/contour-mark.svg")></span> }
}

/// The Tauri window on macOS draws its traffic lights over the page
/// (overlay title bar), so the shell reserves a draggable strip for them.
fn is_mac_desktop() -> bool {
    let mac = web_sys::window()
        .and_then(|w| w.navigator().user_agent().ok())
        .is_some_and(|ua| ua.contains("Mac OS"));
    let on = mac && desktop::is_desktop();
    if on
        && let Some(root) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.document_element())
    {
        let _ = root.set_attribute("data-shell", "mac");
    }
    on
}

/// In the desktop app, dialogs the user blocked for one design show again
/// for the next (QA-064): opening another design changes the route, not
/// the page, so the shell's per-page reset never runs. The web app does
/// nothing.
#[component]
fn DialogGateReset() -> impl IntoView {
    let location = use_location();
    Effect::new(move |last: Option<Option<String>>| {
        let path = location.pathname.get();
        let last = last.flatten();
        if !desktop::opens_another_design(last.as_deref(), &path) {
            return last;
        }
        desktop::reset_dialog_gate();
        desktop::design_in_path(&path).map(str::to_owned)
    });
}

/// Records each Studio visit for "Recently viewed".
#[component]
fn ViewTracker() -> impl IntoView {
    let location = use_location();
    Effect::new(move |_| {
        let path = location.pathname.get();
        let Some(id) = path
            .strip_prefix("/projects/")
            .map(|rest| rest.split('/').next().unwrap_or_default().to_owned())
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        tasks::detached(async move {
            let _ = api::post::<_, serde_json::Value>(
                &format!("/api/projects/{}/viewed", api::seg(&id)),
                &serde_json::json!({}),
            )
            .await;
        });
    });
}

/// A new page opens at its top: `<main>` keeps its scroll position across
/// routes otherwise (scroll down onboarding, and Home opens scrolled past
/// the brief). A link to a section (`/settings#settings-about`) opens at
/// that section instead, also when it is the URL the app was loaded at.
/// Back and forward leave it alone.
#[component]
fn ScrollReset() -> impl IntoView {
    let location = use_location();
    let popped = StoredValue::new(false);
    let pop = window_event_listener(leptos::ev::popstate, move |_| popped.set_value(true));
    on_cleanup(move || pop.remove());
    Effect::new(move |prev: Option<(String, String)>| {
        let path = location.pathname.get();
        let hash = location.hash.get();
        let back_or_forward = std::mem::take(&mut *popped.write_value());
        let first = prev.is_none();
        let moved = prev.is_some_and(|(p, h)| p != path || h != hash);
        let anchor = hash.trim_start_matches('#').to_owned();
        // The first run is a full load (a typed URL, a reload, `set_href`):
        // the browser found no section to scroll to, the page renders later.
        if (moved || first) && !back_or_forward && !anchor.is_empty() {
            tasks::detached(scroll_to_anchor(anchor));
        } else if moved
            && !back_or_forward
            && let Some(main) = element_by_id("main")
        {
            main.set_scroll_top(0);
        }
        (path, hash)
    });
}

fn element_by_id(id: &str) -> Option<web_sys::Element> {
    web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(id))
}

/// Scrolls `<main>` to the element `id` once the page has rendered, and
/// again while sections above it finish loading and push it down, unless
/// the user has scrolled since.
async fn scroll_to_anchor(id: String) {
    let mut placed = None;
    for wait in [0, 150, 400, 1000] {
        gloo_timers::future::TimeoutFuture::new(wait).await;
        let Some(main) = element_by_id("main") else {
            return;
        };
        if placed.is_some_and(|top| top != main.scroll_top()) {
            return;
        }
        let Some(target) = element_by_id(&id) else {
            continue;
        };
        target.scroll_into_view();
        placed = Some(main.scroll_top());
    }
}

/// Sends first-time users to onboarding once settings are known.
#[component]
fn OnboardingGate() -> impl IntoView {
    let shell = Shell::get();
    let location = use_location();
    let navigate = use_navigate();
    Effect::new(move |_| {
        // A config that cannot be read is no first run: Settings says so.
        let done = shell.config.with(|c| c.as_ref().map(|c| !c.first_run()));
        // The bundled guide stays reachable: onboarding's agent setup links it.
        let path = location.pathname.get();
        if done == Some(false) && path != "/onboarding" && path != "/docs" {
            navigate("/onboarding", Default::default());
        }
    });
}

/// Mounts the app on `<body>`.
pub fn mount() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

#[cfg(test)]
mod sidebar_tests {
    use super::rail_by_default;

    #[test]
    fn a_narrow_window_starts_on_the_rail_unless_the_user_chose() {
        // Never toggled: the window decides.
        assert!(rail_by_default(None, true));
        assert!(!rail_by_default(None, false));
        // Chosen once: kept at any width.
        assert!(
            !rail_by_default(Some(false), true),
            "opened by the user on a narrow window"
        );
        assert!(
            rail_by_default(Some(true), false),
            "collapsed by the user on a wide window"
        );
    }
}
