//! Command palette (Cmd/Ctrl+K): pages, projects, templates, theme, help
//! and, inside a Studio, its files and commands, behind one fuzzy search. The quick
//! switcher (Cmd/Ctrl+P) stays the fast path for files alone.

use super::icons::{Glyph, icon};
use super::studio::{StudioCtx, file_glyph};
use super::switcher::QuickList;
use super::tasks;
use super::{Shell, api, terminal};
use crate::fuzzy;
use crate::i18n::{T, t, tf};
use crate::settings::Theme;
use crate::template_find::{palette_label, palette_words};
use leptos::prelude::*;
use od_contracts::{DesignTemplatesResponse, ProjectsResponse, SkillSummary};

/// Rows shown at most.
const MAX_RESULTS: usize = 60;
/// Projects listed before the user types.
const RECENT_PROJECTS: usize = 5;
/// The results list's id: the input's `aria-controls`, and the stem of each
/// option's id for its `aria-activedescendant`.
const PALETTE_LIST: &str = "palette-list";

#[derive(Clone)]
enum Action {
    Go(&'static str),
    NewProject,
    Project(String),
    /// Home, starting from this template.
    Template(String),
    File(String),
    Theme(Theme),
    Shortcuts,
    QuickOpen,
    ToggleFiles,
    FindInProject,
    ToggleCode,
    Comment,
    Terminal,
    Conversation,
}

#[derive(Clone)]
struct Command {
    group: T,
    label: String,
    glyph: Glyph,
    /// Shortcut shown on the right.
    keys: Option<String>,
    /// What finds it instead of its label (a template: its type and id
    /// too). Such a row comes after every other match.
    words: Option<String>,
    action: Action,
}

fn command(group: T, label: impl Into<String>, glyph: Glyph, action: Action) -> Command {
    Command {
        group,
        label: label.into(),
        glyph,
        keys: None,
        words: None,
        action,
    }
}

fn with_keys(mut c: Command, keys: &str) -> Command {
    c.keys = Some(keys.to_owned());
    c
}

/// Every command that applies right now, in display order.
fn commands(
    studio: Option<StudioCtx>,
    projects: &[od_contracts::Project],
    templates: &[SkillSummary],
    typed: bool,
) -> Vec<Command> {
    let m = super::shortcuts::modifier();
    let mut out = vec![
        // File ▸ New Design's key (#451).
        with_keys(
            command(
                T::PaletteActions,
                t(T::NewProject),
                Glyph::Add,
                Action::NewProject,
            ),
            &format!("{m}N"),
        ),
        command(
            T::PaletteActions,
            t(T::NavHome),
            Glyph::Home,
            Action::Go("/"),
        ),
        command(
            T::PaletteActions,
            t(T::NavProjects),
            Glyph::Projects,
            Action::Go("/projects"),
        ),
        command(
            T::PaletteActions,
            t(T::NavAutomations),
            Glyph::Automations,
            Action::Go("/automations"),
        ),
        command(
            T::PaletteActions,
            t(T::NavSettings),
            Glyph::Settings,
            Action::Go("/settings"),
        ),
        command(
            T::PaletteActions,
            t(T::ThemeLightCommand),
            Glyph::Sun,
            Action::Theme(Theme::Light),
        ),
        command(
            T::PaletteActions,
            t(T::ThemeDarkCommand),
            Glyph::Moon,
            Action::Theme(Theme::Dark),
        ),
        command(
            T::PaletteActions,
            t(T::ThemeSystemCommand),
            Glyph::System,
            Action::Theme(Theme::System),
        ),
        with_keys(
            command(
                T::PaletteActions,
                t(T::KeyboardShortcuts),
                Glyph::Keyboard,
                Action::Shortcuts,
            ),
            "?",
        ),
    ];
    if let Some(ctx) = studio {
        let s = T::PaletteStudio;
        out.extend([
            with_keys(
                command(s, t(T::QuickOpen), Glyph::Search, Action::QuickOpen),
                &format!("{m}P"),
            ),
            with_keys(
                command(
                    s,
                    t(T::ToggleFilesPanel),
                    Glyph::FilesPanel,
                    Action::ToggleFiles,
                ),
                &format!("{m}B"),
            ),
            with_keys(
                command(s, t(T::FindInProject), Glyph::Search, Action::FindInProject),
                &format!("{m}⇧F"),
            ),
            command(s, t(T::TogglePreviewCode), Glyph::Code, Action::ToggleCode),
            command(s, t(T::CommentMode), Glyph::Comment, Action::Comment),
            with_keys(
                command(s, t(T::NewConversation), Glyph::Chat, Action::Conversation),
                &format!("{m}⇧N"),
            ),
            command(s, t(T::NewTerminal), Glyph::Terminal, Action::Terminal),
        ]);
        // Files only once the user types: the empty list stays short.
        if typed {
            ctx.files.with_untracked(|files| {
                out.extend(files.iter().map(|f| {
                    command(
                        T::Files,
                        f.path.clone(),
                        file_glyph(&f.path),
                        Action::File(f.path.clone()),
                    )
                }));
            });
        }
    }
    let shown = if typed {
        projects.len()
    } else {
        RECENT_PROJECTS
    };
    out.extend(projects.iter().take(shown).map(|p| {
        command(
            T::NavProjects,
            p.name.clone(),
            Glyph::Projects,
            Action::Project(p.id.clone()),
        )
    }));
    // Templates, as files, only once the user types.
    if typed {
        out.extend(templates.iter().map(|s| Command {
            words: Some(palette_words(s)),
            ..command(
                T::NavTemplates,
                crate::i18n::rebrand(&palette_label(s)).into_owned(),
                Glyph::Grid,
                Action::Template(s.info.id.clone()),
            )
        }));
    }
    out
}

/// `commands` matching `query`, best first; all of them, in order, when
/// the query is empty.
fn filter(query: &str, all: Vec<Command>) -> Vec<Command> {
    if query.trim().is_empty() {
        return all.into_iter().take(MAX_RESULTS).collect();
    }
    let q = query.trim();
    let mut scored: Vec<(bool, i64, usize, Command)> = all
        .into_iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let score = match &c.words {
                None => fuzzy::words(q, &c.label)?,
                Some(w) if fuzzy::contains_words(q, w) => fuzzy::score(q, &c.label).unwrap_or(0),
                Some(_) => return None,
            };
            Some((c.words.is_some(), score, i, c))
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    scored
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, _, _, c)| c)
        .collect()
}

#[component]
pub fn CommandPalette() -> impl IntoView {
    let shell = Shell::get();
    let slots = super::AppSlots::get();
    let navigate = super::leave_guard::use_leave();
    let query = RwSignal::new(String::new());
    let projects = LocalResource::new(|| async {
        let mut list = api::get::<ProjectsResponse>("/api/projects")
            .await
            .map(|r| r.projects)
            .unwrap_or_default();
        list.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        list
    });
    let templates = LocalResource::new(|| async {
        api::get::<DesignTemplatesResponse>("/api/design-templates")
            .await
            .map(|r| r.design_templates)
            .unwrap_or_default()
    });
    let results = Signal::derive(move || {
        let typed = query.with(|q| !q.trim().is_empty());
        let all = projects.with(|p| {
            templates.with(|s| {
                commands(
                    slots.studio.get(),
                    p.as_deref().unwrap_or(&[]),
                    s.as_deref().unwrap_or(&[]),
                    typed,
                )
            })
        });
        query.with(|q| filter(q, all))
    });
    // Closed on the next task: closing inside a click would drop the
    // listeners the same click still reaches on its way up (microtasks run
    // between listeners, so a spawned future is not late enough).
    let close = move || {
        tasks::detached(async move {
            gloo_timers::future::TimeoutFuture::new(0).await;
            shell.palette.set(false);
        });
    };
    let run = move |action: Action| {
        close();
        let studio = slots.studio.get_untracked();
        match action {
            Action::Go(path) => navigate(path),
            Action::NewProject => {
                // Home focuses the brief once it shows, after a leave
                // question too (a timed retry gave up after 1 s).
                shell.focus_brief.set(true);
                navigate("/");
            }
            Action::Project(id) => {
                let path = format!("/projects/{}", api::seg(&id));
                // The Studio reads its project once: switching from one
                // Studio to another reloads the page.
                if studio.is_some() {
                    super::leave_guard::leave_then(shell, move |release| {
                        release.now();
                        if let Some(w) = web_sys::window() {
                            let _ = w.location().assign(&path);
                        }
                    });
                } else {
                    navigate(&path);
                }
            }
            Action::Template(id) => {
                shell.focus_brief.set(true);
                navigate(&format!("/?template={}", api::seg(&id)));
            }
            Action::Theme(theme) => {
                let next = shell.config.get_untracked().map(|mut c| {
                    c.theme = theme;
                    c
                });
                if let Some(next) = next {
                    // A refused save is said; the theme stays the one
                    // in effect (#476).
                    tasks::detached(async move {
                        if let Err(e) = shell.save_config(next).await {
                            shell.notice.set(Some(e));
                        }
                    });
                }
            }
            Action::Shortcuts => shell.shortcuts.set(true),
            Action::File(path) => {
                if let Some(ctx) = studio {
                    ctx.open_file(&path);
                }
            }
            Action::QuickOpen => {
                if let Some(ctx) = studio {
                    ctx.switcher_open.set(true);
                }
            }
            Action::ToggleFiles => {
                if let Some(ctx) = studio {
                    ctx.toggle_files();
                }
            }
            Action::FindInProject => {
                if let Some(ctx) = studio {
                    ctx.find.show();
                }
            }
            Action::ToggleCode => {
                if let Some(ctx) = studio {
                    ctx.show_code.update(|c| *c = !*c);
                }
            }
            Action::Comment => {
                if let Some(ctx) = studio {
                    ctx.set_comment_mode(!ctx.comment_mode.get_untracked());
                }
            }
            Action::Conversation => {
                if let Some(ctx) = studio {
                    ctx.new_conversation(None);
                }
            }
            Action::Terminal => {
                if let Some(ctx) = studio {
                    terminal::open(ctx);
                }
            }
        }
    };
    view! {
        <QuickList
            query=query
            results=results
            class="switcher palette"
            label=t(T::CommandPalette)
            testid="command-palette"
            glyph=Glyph::Command
            input_testid="palette-input"
            placeholder=t(T::PalettePlaceholder)
            list_id=PALETTE_LIST
            list_label=t(T::PaletteResults)
            item_testid="palette-item"
            item=|c: Command| view! {
                {icon(c.glyph)}
                <span class="switcher-path">{c.label}</span>
                <span class="palette-group subtle">{t(c.group)}</span>
                {c.keys.map(|k| view! { <kbd>{k}</kbd> })}
            }
            on_pick=move |c: Command| run(c.action)
            on_close=close
            empty=move || tf(T::PaletteEmpty, &[&query.get()])
            foot=|| view! {
                <div class="palette-foot subtle">
                    <span><kbd>"↑"</kbd><kbd>"↓"</kbd>{t(T::PaletteMove)}</span>
                    <span><kbd>"Enter"</kbd>{t(T::PaletteRun)}</span>
                    <span><kbd>"?"</kbd>{t(T::KeyboardShortcuts)}</span>
                </div>
            }
        />
    }
}
