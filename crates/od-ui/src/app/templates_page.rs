//! Templates (spec 1.4): design templates with filters (type, platform,
//! scenario, search) and a large preview (fullscreen, Use, Remix, open in a
//! new tab, download); image and video prompt templates (Copy prompt,
//! Generate); and templates the user saved from a project.

use super::api;
use super::export_menu::download;
use super::files_panel::anchor_style;
use super::icons::{Glyph, icon};
use super::lazy_frame::LazyFrame;
use super::lib_ui::{KindLabel, Modal, copy_text, query_param};
use super::menu_scrim::MenuScrim;
use super::tasks::{Tasks, live};
use crate::i18n::{T, locale, t, tf};
use leptos::prelude::*;
use leptos_router::hooks::use_navigate;
use od_contracts::{
    DesignTemplatesResponse, Platform, Project, ProjectsResponse, SkillMode, SkillSummary,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Design,
    Image,
    Video,
    Mine,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PromptTemplate {
    pub id: String,
    pub surface: String,
    pub title: String,
    pub summary: String,
    pub category: String,
    pub tags: Vec<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub aspect: Option<String>,
    pub source: Value,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub source_project_id: Option<String>,
    pub file_count: usize,
    pub created_at: i64,
}

/// The type a template is filed under. A `template`-mode template (a
/// dashboard) is a page that opens as a prototype project, so it is filed
/// under Prototype: a "Template" type on a page of templates says nothing.
/// A template's kind as the cards show it (Templates and Home alike):
/// its label and icon.
pub(crate) fn kind_of(m: SkillMode) -> (Glyph, String) {
    let key = mode_key(m);
    let glyph = match key.as_str() {
        "deck" => Glyph::Deck,
        "image" => Glyph::FileImage,
        "video" => Glyph::Film,
        "audio" => Glyph::Audio,
        _ => Glyph::Prototype,
    };
    (glyph, mode_label(&key))
}

fn mode_key(m: SkillMode) -> String {
    if m == SkillMode::Template {
        return "prototype".to_owned();
    }
    serde_json::to_value(m)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The type chips' order: pages first, then media; any other type after.
const TYPE_ORDER: [&str; 5] = ["prototype", "deck", "image", "video", "audio"];

fn type_rank(key: &str) -> (usize, &str) {
    let rank = TYPE_ORDER.iter().position(|k| *k == key);
    (rank.unwrap_or(TYPE_ORDER.len()), key)
}

fn mode_label(m: &str) -> String {
    match m {
        "prototype" => t(T::ChipPrototype).to_owned(),
        "deck" => t(T::ChipDeck).to_owned(),
        "image" => t(T::Image).to_owned(),
        "video" => t(T::Video).to_owned(),
        "audio" => t(T::SurfaceAudio).to_owned(),
        other => other.to_owned(),
    }
}

use crate::intent::in_locale;

/// The name on a template card (see [`crate::intent::template_name`]).
pub(crate) fn name_of(s: &SkillSummary) -> String {
    crate::intent::template_name(s)
}

fn description_of(s: &SkillSummary) -> String {
    let text = in_locale(s.info.description_i18n.as_ref()).unwrap_or(&s.info.description);
    crate::i18n::rebrand(text).into_owned()
}

fn example_url(id: &str) -> String {
    format!("/api/design-templates/{}/example", api::seg(id))
}

#[component]
pub fn TemplatesPage() -> impl IntoView {
    let tab = RwSignal::new(match query_param("tab").as_deref() {
        Some("image") => Tab::Image,
        Some("video") => Tab::Video,
        Some("mine") => Tab::Mine,
        _ => Tab::Design,
    });
    let templates = LocalResource::new(|| async {
        api::get::<DesignTemplatesResponse>("/api/design-templates")
            .await
            .map(|r| r.design_templates)
            .unwrap_or_default()
    });
    let prompts = LocalResource::new(|| async {
        api::get::<Value>("/api/prompt-templates")
            .await
            .ok()
            .and_then(|v| {
                serde_json::from_value::<Vec<PromptTemplate>>(v["promptTemplates"].clone()).ok()
            })
            .unwrap_or_default()
    });
    let tab_button = move |k: Tab, label: T, key: &'static str| {
        view! {
            <button class="seg" role="tab" data-testid=format!("tpl-tab-{key}") class:active=move || tab.get() == k aria-selected=move || (tab.get() == k).to_string() tabindex=move || super::focus::roving(tab.get() == k) on:click=move |_| tab.set(k)>
                <span class="seg-label">{t(label)}</span>
            </button>
        }
    };
    view! {
        <section class="page wide lib-page" data-testid="templates-page">
            <header class="page-head">
                <div class="page-title">
                    <h1>{t(T::NavTemplates)}</h1>
                    <p class="page-sub">{t(T::TemplatesPageSub)}</p>
                </div>
            </header>
            <div class="segmented lib-tabs" role="tablist" on:keydown=move |ev| super::focus::group_keys(&ev, true)>
                {tab_button(Tab::Design, T::DesignTemplates, "design")}
                {tab_button(Tab::Image, T::ImagePrompts, "image")}
                {tab_button(Tab::Video, T::VideoPrompts, "video")}
                {tab_button(Tab::Mine, T::MyTemplates, "mine")}
            </div>
            {move || match tab.get() {
                Tab::Design => view! { <DesignTemplates templates=templates/> }.into_any(),
                Tab::Image => view! { <PromptGallery prompts=prompts surface="image"/> }.into_any(),
                Tab::Video => view! { <PromptGallery prompts=prompts surface="video"/> }.into_any(),
                Tab::Mine => view! { <MyTemplates/> }.into_any(),
            }}
        </section>
    }
}

#[component]
fn DesignTemplates(templates: LocalResource<Vec<SkillSummary>>) -> impl IntoView {
    let mode = RwSignal::new(String::new());
    let platform = RwSignal::new(String::new());
    let scenario = RwSignal::new(String::new());
    let query = RwSignal::new(String::new());
    let search_ref = NodeRef::<leptos::html::Input>::new();
    let preview = RwSignal::new(None::<SkillSummary>);
    let filters_open = RwSignal::new(false);
    let filters_pos = RwSignal::new(String::new());

    let all = move || templates.get().unwrap_or_default();
    let modes = Memo::new(move |_| {
        let mut m: Vec<String> = all().iter().map(|s| mode_key(s.info.mode)).collect();
        m.sort_by(|a, b| type_rank(a).cmp(&type_rank(b)));
        m.dedup();
        m
    });
    let scenarios = Memo::new(move |_| {
        let mut m: Vec<String> = all()
            .iter()
            .map(|s| s.info.scenario.clone())
            .filter(|s| !s.is_empty())
            .collect();
        m.sort();
        m.dedup();
        m
    });
    let visible = Memo::new(move |_| {
        let (md, pf, sc) = (mode.get(), platform.get(), scenario.get());
        let q = query.get().to_lowercase();
        let mut list: Vec<SkillSummary> = all()
            .into_iter()
            .filter(|s| md.is_empty() || mode_key(s.info.mode) == md)
            .filter(|s| match pf.as_str() {
                "mobile" => s.info.platform == Some(Platform::Mobile),
                "desktop" => s.info.platform != Some(Platform::Mobile),
                _ => true,
            })
            .filter(|s| sc.is_empty() || s.info.scenario == sc)
            .filter(|s| {
                q.is_empty()
                    || format!("{} {}", name_of(s), description_of(s))
                        .to_lowercase()
                        .contains(&q)
            })
            .collect();
        list.sort_by(|a, b| {
            let fa = a.info.featured.unwrap_or(f64::MAX);
            let fb = b.info.featured.unwrap_or(f64::MAX);
            // Then by the name on the card, not the id it came from.
            fa.total_cmp(&fb)
                .then_with(|| name_of(a).to_lowercase().cmp(&name_of(b).to_lowercase()))
        });
        list
    });

    view! {
        <div class="chips lib-chips" role="radiogroup" on:keydown=move |ev| super::focus::group_keys(&ev, true) aria-label=t(T::TemplateType)>
            <button class="chip" role="radio" aria-checked=move || mode.get().is_empty().to_string() tabindex=move || super::focus::roving(mode.get().is_empty()) class:active=move || mode.get().is_empty() on:click=move |_| mode.set(String::new())>{t(T::AllFilter)}</button>
            {move || modes.get().into_iter().map(|m| {
                let a = m.clone();
                let b = m.clone();
                let c = m.clone();
                let d = m.clone();
                view! {
                    <button class="chip" role="radio" data-testid="tpl-type" aria-checked=move || (mode.get() == a).to_string() tabindex=move || super::focus::roving(mode.get() == d) class:active=move || mode.get() == b on:click=move |_| mode.set(c.clone())>{mode_label(&m)}</button>
                }
            }).collect_view()}
        </div>
        <div class="lib-toolbar">
            <label class="lib-search">
                {icon(Glyph::Search)}
                <input class="input small" type="search" data-testid="tpl-search" node_ref=search_ref placeholder=t(T::SearchTemplates) aria-label=t(T::SearchTemplates)
                    prop:value=move || query.get() on:input=live(move |ev| query.set(event_target_value(&ev)))/>
            </label>
            // Device and industry: one "Filters" pop-up, so the page keeps
            // one row of type chips and one of search.
            <div class="menu-wrap">
                <button class="btn small" data-testid="tpl-filters" aria-haspopup="true"
                    aria-expanded=move || filters_open.get().to_string()
                    on:click=move |ev| { filters_pos.set(anchor_style(&ev, true)); filters_open.update(|o| *o = !*o); }>
                    {icon(Glyph::Tweaks)}{t(T::Filters)}
                    {move || {
                        let n = usize::from(!platform.get().is_empty()) + usize::from(!scenario.get().is_empty());
                        (n > 0).then(|| view! { <span class="count-badge" data-testid="tpl-filters-count">{n}</span> })
                    }}
                    {icon(Glyph::ChevronDown)}
                </button>
                <Show when=move || filters_open.get()>
                    <MenuScrim on_close=move || filters_open.set(false)/>
                    <div class="menu filter-pop" role="group" aria-label=t(T::Filters) data-testid="tpl-filters-pop" style=move || filters_pos.get()>
                        <label class="field">
                            <span>{t(T::Platform)}</span>
                            <select class="input small" data-testid="tpl-platform" prop:value=move || platform.get() on:change=live(move |ev| platform.set(event_target_value(&ev)))>
                                <option value="">{t(T::AllDevices)}</option>
                                <option value="desktop">{t(T::Desktop)}</option>
                                <option value="mobile">{t(T::Mobile)}</option>
                            </select>
                        </label>
                        <label class="field">
                            <span>{t(T::Industry)}</span>
                            <select class="input small" data-testid="tpl-scenario" prop:value=move || scenario.get() on:change=live(move |ev| scenario.set(event_target_value(&ev)))>
                                <option value="">{t(T::AllIndustries)}</option>
                                {move || scenarios.get().into_iter().map(|s| {
                                    let label = scenario_label(&s);
                                    view! { <option value=s.clone()>{label}</option> }
                                }).collect_view()}
                            </select>
                        </label>
                    </div>
                </Show>
            </div>
            <span class="count-badge">{move || tf(T::TemplatesCount, &[&visible.with(Vec::len).to_string()])}</span>
        </div>
        <div class="template-grid lib-template-grid" data-testid="tpl-grid">
            {move || match templates.get() {
                None => (0..8).map(|_| view! { <div class="skeleton template-skeleton"></div> }).collect_view().into_any(),
                Some(_) if visible.with(Vec::is_empty) => view! {
                    <div class="empty-state compact tpl-empty" data-testid="tpl-empty">
                        <span class="empty-icon">{icon(Glyph::Search)}</span>
                        <p>{t(T::NoMatches)}</p>
                        <button class="btn small" data-testid="tpl-clear-filters" on:click=move |_| {
                            mode.set(String::new());
                            platform.set(String::new());
                            scenario.set(String::new());
                            query.set(String::new());
                            // The button goes with the empty grid: focus to
                            // the search box, not to the page.
                            if let Some(el) = search_ref.get_untracked() {
                                let _ = el.focus();
                            }
                        }>{t(T::ClearFilters)}</button>
                    </div>
                }.into_any(),
                Some(_) => visible.get().into_iter().map(|s| {
                    let open = s.clone();
                    let open_key = s.clone();
                    let name = name_of(&s);
                    let thumb = s.has_example.then(|| example_url(&s.info.id));
                    let tint = format!("cover tint-{}", super::lib_ui::tint(&s.info.id));
                    let has_thumb = thumb.is_some();
                    view! {
                        <div class="template-card" role="button" tabindex="0" data-testid="tpl-card"
                            on:click=move |_| preview.set(Some(open.clone()))
                            on:keydown=move |ev: web_sys::KeyboardEvent| if ev.key() == "Enter" || ev.key() == " " { ev.prevent_default(); preview.set(Some(open_key.clone())); }>
                            <span class=tint class:thumb-cover=has_thumb aria-hidden="true">
                                {match thumb {
                                    Some(src) => view! { <LazyFrame src=src/> }.into_any(),
                                    None => view! { <span class="cover-glyph">{icon(Glyph::Grid)}</span> }.into_any(),
                                }}
                            </span>
                            <span class="template-body">
                                <span class="template-name">{name}</span>
                                <span class="template-desc">{description_of(&s)}</span>
                                {let (glyph, kind) = kind_of(s.info.mode); view! { <KindLabel glyph=glyph text=kind/> }}
                            </span>
                        </div>
                    }
                }).collect_view().into_any(),
            }}
        </div>
        {move || preview.get().map(|s| view! { <TemplatePreview template=s on_close=Callback::new(move |()| preview.set(None))/> })}
    }
}

#[component]
fn TemplatePreview(template: SkillSummary, on_close: Callback<()>) -> impl IntoView {
    let tasks = Tasks::here();
    let navigate = use_navigate();
    let open_page = super::leave_guard::use_open_after_click();
    let id = template.info.id.clone();
    let name = name_of(&template);
    let src = example_url(&id);
    let stage = NodeRef::<leptos::html::Div>::new();
    let notice = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let prompt = template
        .info
        .example_prompt_i18n
        .as_ref()
        .and_then(|m| m.get(locale().tag()))
        .cloned()
        .unwrap_or_else(|| template.info.example_prompt.clone());

    let use_it = {
        let id = id.clone();
        let open_page = open_page.clone();
        move |_| open_page(&format!("/?template={}", api::seg(&id)))
    };
    let remix = {
        let id = id.clone();
        let name = name.clone();
        let navigate = navigate.clone();
        move |_| {
            let id = id.clone();
            let name = name.clone();
            let navigate = navigate.clone();
            busy.set(true);
            tasks.spawn(async move {
                match api::post::<_, Value>(
                    &format!("/api/design-templates/{}/remix", api::seg(&id)),
                    &json!({ "name": name }),
                )
                .await
                {
                    Ok(v) => navigate(
                        &format!(
                            "/projects/{}",
                            v["project"]["id"].as_str().unwrap_or_default()
                        ),
                        Default::default(),
                    ),
                    Err(e) => {
                        busy.set(false);
                        notice.set(Some(api::failure(T::ProjectCreateFailed, &e)));
                    }
                }
            });
        }
    };
    let open_tab = {
        let src = src.clone();
        move |_| super::desktop::open_new_window(&src, "_blank", "")
    };
    let save_html = {
        let src = src.clone();
        let name = name.clone();
        move |_| {
            let src = src.clone();
            let name = name.clone();
            // The download goes on if the preview is closed meanwhile.
            tasks.spawn_then(
                async move {
                    let bytes = api::get_bytes(&src).await?;
                    let _ = download(&bytes, &format!("{name}.html"), "text/html");
                    Ok(())
                },
                move |res: api::ApiResult<()>| {
                    if let Err(e) = res {
                        notice.set(Some(api::failure(T::DownloadFailed, &e)));
                    }
                },
            );
        }
    };
    let fullscreen = move |_| {
        if let Some(el) = stage.get_untracked() {
            let _ = el.request_fullscreen();
        }
    };
    let copy_prompt = {
        let prompt = prompt.clone();
        move |_| {
            let p = prompt.clone();
            tasks.spawn(async move {
                notice.set(Some(match copy_text(&p).await {
                    Ok(()) => t(T::Copied).to_owned(),
                    Err(e) => e,
                }));
            });
        }
    };
    view! {
        <Modal title=name.clone() subtitle=description_of(&template) glyph=Glyph::Grid wide=true testid="tpl-preview" on_close=on_close>
            <div class="dialog-body tpl-preview-body">
                <div class="tpl-stage" node_ref=stage>
                    {if template.has_example {
                        view! { <iframe class="kit-frame large" sandbox="" src=src.clone() title=name.clone() data-testid="tpl-frame"></iframe> }.into_any()
                    } else {
                        view! { <div class="empty-state"><span class="empty-icon">{icon(Glyph::Grid)}</span><p>{t(T::NoExample)}</p></div> }.into_any()
                    }}
                </div>
                <aside class="tpl-side">
                    <div class="row wrap">
                        {let (glyph, kind) = kind_of(template.info.mode); view! { <KindLabel glyph=glyph text=kind/> }}
                        {(!template.info.scenario.is_empty()).then(|| view! { <span class="badge outline">{scenario_label(&template.info.scenario)}</span> })}
                    </div>
                    {(!prompt.is_empty()).then(|| view! {
                        <h4>{t(T::ExampleBrief)}</h4>
                        <p class="prompt-preview">{prompt.clone()}</p>
                        <button class="btn small ghost" on:click=copy_prompt.clone()>{icon(Glyph::Duplicate)}{t(T::CopyPrompt)}</button>
                    })}
                    {move || notice.get().map(|n| view! { <p class="subtle small" role="status">{n}</p> })}
                </aside>
            </div>
            <div class="dialog-foot">
                {template.has_example.then(|| view! {
                    <button class="btn ghost" data-testid="tpl-fullscreen" on:click=fullscreen>{icon(Glyph::Fullscreen)}{t(T::Fullscreen)}</button>
                    <button class="btn ghost" data-testid="tpl-open-tab" on:click=open_tab.clone()>{icon(Glyph::ExternalLink)}{t(T::OpenInNewTab)}</button>
                    <button class="btn ghost" data-testid="tpl-download" on:click=save_html.clone()>{icon(Glyph::Download)}{t(T::DownloadHtml)}</button>
                })}
                <span class="spacer"></span>
                {template.has_example.then(|| view! {
                    <button class="btn" data-testid="tpl-remix" disabled=move || busy.get() on:click=remix.clone()>{icon(Glyph::Fork)}{t(T::Remix)}</button>
                })}
                <button class="btn primary" data-testid="tpl-use" on:click=use_it>{icon(Glyph::ArrowRight)}{t(T::UseTemplate)}</button>
            </div>
        </Modal>
    }
}

#[component]
fn PromptGallery(
    prompts: LocalResource<Vec<PromptTemplate>>,
    surface: &'static str,
) -> impl IntoView {
    let tasks = Tasks::here();
    let open_page = super::leave_guard::use_open_after_click();
    let category = RwSignal::new(String::new());
    let query = RwSignal::new(String::new());
    let copied = RwSignal::new(None::<String>);
    let mine = move || {
        prompts
            .get()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.surface == surface)
            .collect::<Vec<_>>()
    };
    let categories = Memo::new(move |_| {
        let mut c: Vec<String> = mine().into_iter().map(|p| p.category).collect();
        c.sort();
        c.dedup();
        c
    });
    view! {
        <div class="lib-toolbar">
            <label class="lib-search">
                {icon(Glyph::Search)}
                <input class="input small" type="search" data-testid="prompt-search" placeholder=t(T::SearchPrompts) aria-label=t(T::SearchPrompts)
                    prop:value=move || query.get() on:input=live(move |ev| query.set(event_target_value(&ev)))/>
            </label>
            <select class="select-auto small" aria-label=t(T::Category) prop:value=move || category.get() on:change=live(move |ev| category.set(event_target_value(&ev)))>
                <option value="">{t(T::AllCategories)}</option>
                {move || categories.get().into_iter().map(|c| view! { <option value=c.clone()>{c.clone()}</option> }).collect_view()}
            </select>
        </div>
        <div class="prompt-grid" data-testid="prompt-grid">
            {move || {
                let q = query.get().to_lowercase();
                let cat = category.get();
                mine().into_iter()
                    .filter(|p| cat.is_empty() || p.category == cat)
                    .filter(|p| q.is_empty() || format!("{} {} {}", p.title, p.summary, p.tags.join(" ")).to_lowercase().contains(&q))
                    .map(|p| {
                        let id = p.id.clone();
                        let path = format!("/api/prompt-templates/{}/{}", surface, api::seg(&p.id));
                        let go = format!("/media?template={}/{}", surface, api::seg(&p.id));
                        let open_page = open_page.clone();
                        let license = p.source["license"].as_str().unwrap_or_default().to_owned();
                        let author = p.source["author"].as_str().map(str::to_owned);
                        let id_copied = id.clone();
                        view! {
                            <article class="card padded prompt-card" data-testid="prompt-card">
                                <span class=format!("prompt-cover tint-{}", super::lib_ui::tint(&p.id)) aria-hidden="true">{icon(if surface == "video" { Glyph::Video } else { Glyph::Image })}</span>
                                <h3>{p.title.clone()}</h3>
                                <p class="muted small">{p.summary.clone()}</p>
                                <div class="row wrap">
                                    <span class="badge outline">{p.category.clone()}</span>
                                    {p.aspect.clone().map(|a| view! { <span class="badge outline">{a}</span> })}
                                    {p.model.clone().map(|m| view! { <span class="badge outline">{m}</span> })}
                                </div>
                                <p class="subtle small">{match author { Some(a) => format!("{a} · {license}"), None => license }}</p>
                                <div class="row end">
                                    <button class="btn small ghost" data-testid="prompt-copy" on:click=move |_| {
                                        let path = path.clone();
                                        let id = id.clone();
                                        tasks.spawn(async move {
                                            if let Ok(v) = api::get::<Value>(&path).await
                                                && copy_text(v["promptTemplate"]["prompt"].as_str().unwrap_or_default()).await.is_ok() {
                                                    copied.set(Some(id));
                                                }
                                        });
                                    }>
                                        {move || if copied.get().as_deref() == Some(id_copied.as_str()) { view! { {icon(Glyph::Check)}{t(T::Copied)} }.into_any() } else { view! { {icon(Glyph::Duplicate)}{t(T::CopyPrompt)} }.into_any() }}
                                    </button>
                                    <button class="btn small" data-testid="prompt-generate" on:click=move |_| open_page(&go)>{icon(Glyph::Sparkle)}{t(T::Generate)}</button>
                                </div>
                            </article>
                        }
                    })
                    .collect_view()
            }}
        </div>
    }
}

#[component]
fn MyTemplates() -> impl IntoView {
    let tasks = Tasks::here();
    let navigate = use_navigate();
    let saved = RwSignal::new(None::<Vec<Saved>>);
    let projects = RwSignal::new(Vec::<Project>::new());
    let project = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let reload = move || {
        tasks.spawn(async move {
            match api::get::<Value>("/api/templates").await {
                Ok(v) => saved.set(serde_json::from_value(v["templates"].clone()).ok()),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    reload();
    tasks.spawn(async move {
        if let Ok(r) = api::get::<ProjectsResponse>("/api/projects").await {
            projects.set(r.projects);
        }
    });
    let save = move |_| {
        let body = json!({
            "name": name.get_untracked(),
            "description": description.get_untracked(),
            "sourceProjectId": project.get_untracked(),
        });
        tasks.spawn(async move {
            match api::post::<_, Value>("/api/templates", &body).await {
                Ok(_) => {
                    error.set(None);
                    name.set(String::new());
                    description.set(String::new());
                    reload();
                }
                Err(e) => error.set(Some(api::failure(T::MdSaveFailed, &e))),
            }
        });
    };
    view! {
        <div class="card padded form-card" data-testid="tpl-save-form">
            <h2 class="card-title">{icon(Glyph::Add)}{t(T::SaveProjectAsTemplate)}</h2>
            <div class="gen-options">
                <label class="field">
                    <span>{t(T::ProjectLabel)}</span>
                    <select class="input" data-testid="tpl-save-project" prop:value=move || project.get() on:change=live(move |ev| {
                        let v = event_target_value(&ev);
                        if name.with_untracked(String::is_empty)
                            && let Some(p) = projects.with_untracked(|l| l.iter().find(|p| p.id == v).cloned()) {
                                name.set(p.name);
                            }
                        project.set(v);
                    })>
                        <option value="">{t(T::ChooseProject)}</option>
                        {move || projects.get().into_iter().map(|p| view! { <option value=p.id.clone()>{p.name.clone()}</option> }).collect_view()}
                    </select>
                </label>
                <label class="field">
                    <span>{t(T::TemplateName)}</span>
                    <input class="input" data-testid="tpl-save-name" prop:value=move || name.get() on:input=live(move |ev| name.set(event_target_value(&ev)))/>
                </label>
            </div>
            <label class="field">
                <span>{t(T::Description)}</span>
                <input class="input" data-testid="tpl-save-description" prop:value=move || description.get() on:input=live(move |ev| description.set(event_target_value(&ev)))/>
            </label>
            {move || error.get().map(|e| view! { <p class="error-text" role="alert">{e}</p> })}
            <div class="row end">
                <button class="btn primary" data-testid="tpl-save" disabled=move || project.with(String::is_empty) || name.with(|n| n.trim().is_empty()) on:click=save>{t(T::SaveAsTemplate)}</button>
            </div>
        </div>
        <ul class="routine-list saved-list" data-testid="tpl-saved">
            {move || match saved.get() {
                None => view! { <li class="skeleton routine-skeleton"></li> }.into_any(),
                Some(list) if list.is_empty() => view! {
                    <li class="empty-state compact"><span class="empty-icon">{icon(Glyph::Grid)}</span><p>{t(T::NoSavedTemplates)}</p></li>
                }.into_any(),
                Some(list) => list.into_iter().map(|s| {
                    let id = s.id.clone();
                    let id_del = s.id.clone();
                    let navigate = navigate.clone();
                    view! {
                        <li class="card routine" data-testid="tpl-saved-row">
                            <div class="row routine-head">
                                <span class="routine-icon">{icon(Glyph::Grid)}</span>
                                <div class="grow">
                                    <strong>{s.name.clone()}</strong>
                                    <p class="subtle small">{tf(T::FilesCount, &[&s.file_count.to_string()])}" · "{super::ago(s.created_at)}</p>
                                </div>
                                <button class="btn small primary" data-testid="tpl-saved-use" on:click=move |_| {
                                    let id = id.clone();
                                    let navigate = navigate.clone();
                                    tasks.spawn(async move {
                                        match api::post::<_, Value>(&format!("/api/templates/{}/use", api::seg(&id)), &json!({})).await {
                                            Ok(v) => navigate(&format!("/projects/{}", v["project"]["id"].as_str().unwrap_or_default()), Default::default()),
                                            Err(e) => error.set(Some(api::failure(T::ProjectCreateFailed, &e))),
                                        }
                                    });
                                }>{icon(Glyph::ArrowRight)}{t(T::UseTemplate)}</button>
                                <button class="icon-btn danger" aria-label=t(T::Delete) data-testid="tpl-saved-delete" on:click=move |_| {
                                    let id = id_del.clone();
                                    tasks.spawn(async move {
                                        let _ = api::delete::<Value>(&format!("/api/templates/{}", api::seg(&id))).await;
                                        reload();
                                    });
                                }>{icon(Glyph::Delete)}</button>
                            </div>
                            {s.description.clone().filter(|d| !d.is_empty()).map(|d| view! { <p class="muted">{d}</p> })}
                        </li>
                    }
                }).collect_view().into_any(),
            }}
        </ul>
    }
}

/// An industry id as words: `customer-success` → "Customer success",
/// acronyms in capitals (`hr` → "HR").
pub(super) fn scenario_label(id: &str) -> String {
    const ACRONYMS: &[&str] = &["ai", "b2b", "b2c", "crm", "hr", "it", "seo", "ui", "ux"];
    id.split('-')
        .filter(|w| !w.is_empty())
        .enumerate()
        .map(|(i, w)| {
            if ACRONYMS.contains(&w) {
                w.to_uppercase()
            } else if i == 0 {
                let mut chars = w.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().chain(chars).collect())
                    .unwrap_or_default()
            } else {
                w.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, set_locale};

    #[test]
    fn a_template_mode_template_is_filed_under_prototype() {
        assert_eq!(mode_key(SkillMode::Template), "prototype");
        assert_eq!(mode_key(SkillMode::Deck), "deck");
        let mut keys = vec!["video", "audio", "deck", "zine", "image", "prototype"];
        keys.sort_by(|a, b| type_rank(a).cmp(&type_rank(b)));
        assert_eq!(
            keys,
            ["prototype", "deck", "image", "video", "audio", "zine"]
        );
    }

    #[test]
    fn industries_read_as_words_with_acronyms_in_capitals() {
        assert_eq!(scenario_label("hr"), "HR");
        assert_eq!(scenario_label("ai"), "AI");
        assert_eq!(scenario_label("code-migration"), "Code migration");
        assert_eq!(scenario_label("b2b-sales"), "B2B sales");
        assert_eq!(scenario_label("marketing"), "Marketing");
    }
    use std::collections::BTreeMap;

    #[test]
    fn a_language_without_the_text_shows_english() {
        let map: BTreeMap<String, String> = [
            ("en".to_owned(), "CRM table (live data)".to_owned()),
            ("zh-CN".to_owned(), "客户表".to_owned()),
        ]
        .into();
        set_locale(Locale::Vi);
        assert_eq!(
            in_locale(Some(&map)).map(String::as_str),
            Some("CRM table (live data)")
        );
        set_locale(Locale::ZhCn);
        assert_eq!(in_locale(Some(&map)).map(String::as_str), Some("客户表"));
        set_locale(Locale::En);
        assert_eq!(in_locale(None), None);
    }
}
