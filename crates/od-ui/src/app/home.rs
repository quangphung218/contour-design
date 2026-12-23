//! Home: the brief box (output type tabs, the brief, "Start from" for the
//! design system and template), template cards for the type (#665), and
//! recent work with its state (#567). All templates have their own page.

use super::composer::{
    ContextChips, FilePicker, MentionArea, PENDING_ATTACHMENTS, PENDING_CONTEXT, PlusMenu,
    SentFile, Sources, Upload, UploadState, UploadTray, admit, claim_uploads,
    close_on_press_outside, settle_upload, upload_files,
};
use super::desktop;
use super::ds_create::CreateFlow;
use super::icons::{Glyph, icon};
use super::lazy_frame::LazyFrame;
use super::lib_ui::{menu_item, query_param, tint};
use super::tasks::{Tasks, detached, live};
use super::{Shell, api};
use crate::i18n::{T, t, tf};
use crate::intent::{
    ASPECTS, AUDIO_KINDS, CARDS, CARDS_NEW_USER, Chip, HomeIntent, MediaOptions, RESOLUTIONS,
    chip_for_template, home_cards, is_sample_of, replacement_template, templates_for,
};
use crate::mention::Candidate;
use crate::settings::AppConfig;
use crate::template_find;
use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_query_map};
use od_contracts::{CreateProjectResponse, DesignSystemSummary, SkillSummary};

/// `localStorage` keys of the brief and design system not sent yet (the
/// original's keys); a design system stored as "" is "none" picked. The
/// template is stored with the type it was picked under: "<type> <id>".
const PROMPT_KEY: &str = "open-design:home-composer:prompt";
const DESIGN_SYSTEM_KEY: &str = "open-design:home-composer:design-system";
const TEMPLATE_KEY: &str = "open-design:home-composer:template";

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

fn stored(key: &str) -> Option<String> {
    storage()?.get_item(key).ok().flatten()
}

/// Keeps `value` under `key` while it is set; `None` removes it.
fn store(key: &str, value: Option<&str>) {
    if let Some(s) = storage() {
        let _ = match value {
            Some(v) => s.set_item(key, v),
            None => s.remove_item(key),
        };
    }
}

#[component]
pub fn Home() -> impl IntoView {
    let shell = Shell::get();
    let tasks = Tasks::here();
    let navigate = use_navigate();
    // What was typed and picked here last, until it is sent.
    let brief = RwSignal::new(stored(PROMPT_KEY).unwrap_or_default());
    // `?skill=` from the Skills page ("Use"): the project runs that skill,
    // not the template picked before.
    let skill_pick = RwSignal::new(query_param("skill"));
    let kept = stored(TEMPLATE_KEY).and_then(|v| {
        let (key, id) = v.split_once(' ')?;
        let c = Chip::ALL.into_iter().find(|c| c.key() == key)?;
        Some((c, id.to_owned()))
    });
    // The template a skill to use replaces: its sample goes too, once the
    // list says what it is. Until then it stays stored with the brief.
    let (kept, replaced) = match skill_pick.with_untracked(Option::is_some) {
        true => (None, kept.map(|(_, id)| id)),
        false => (kept, None),
    };
    let replaced = RwSignal::new(replaced);
    let kept_chip = kept.as_ref().map(|(c, _)| *c);
    let chip = RwSignal::new(kept_chip.unwrap_or(Chip::Prototype));
    // A chip picked from "More" shows in the row beside the first four.
    let chip_picked = RwSignal::new(kept_chip.is_some());
    let media = RwSignal::new(MediaOptions::defaults(chip.get_untracked()));
    let template = RwSignal::new(kept.map(|(_, id)| id));
    Effect::new(move |_| {
        let pick = template.with(|t| t.as_ref().map(|id| format!("{} {id}", chip.get().key())));
        if pick.is_some() || replaced.with(Option::is_none) {
            store(TEMPLATE_KEY, pick.as_deref());
        }
    });
    // `?ds=` from the Design systems page, else the one picked last, else
    // the default for new chats.
    let design_system = RwSignal::new(
        query_param("ds")
            .map(Some)
            .or_else(|| stored(DESIGN_SYSTEM_KEY).map(|v| Some(v).filter(|v| !v.is_empty())))
            .unwrap_or_else(|| {
                shell
                    .config
                    .with_untracked(|c| c.as_ref().and_then(AppConfig::default_design_system))
            }),
    );
    let ds_picked = StoredValue::new(stored(DESIGN_SYSTEM_KEY).is_some());
    Effect::new(move |_| {
        brief.with(|b| store(PROMPT_KEY, Some(b.as_str()).filter(|b| !b.is_empty())));
    });
    // Stored once picked by hand, so the default for new chats still
    // follows Settings until then.
    Effect::new(move |first: Option<()>| {
        let ds = design_system.get();
        if first.is_some() || ds_picked.get_value() {
            ds_picked.set_value(true);
            store(DESIGN_SYSTEM_KEY, Some(ds.as_deref().unwrap_or_default()));
        }
    });
    let working_dir = RwSignal::new(None::<String>);
    // The "+" menu's Home items: the design system dialog, the folder path
    // form (browser only), and the system just created.
    let ds_open = RwSignal::new(false);
    let folder = RwSignal::new(None::<String>);
    let ds_created = RwSignal::new(None::<String>);
    // "Design system X created" is about X: picking another one retires it.
    Effect::new(move |_| {
        let now = design_system.get();
        if ds_created.get_untracked().is_some_and(|c| Some(c) != now) {
            ds_created.set(None);
        }
    });
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let brief_ref = NodeRef::<leptos::html::Textarea>::new();
    let uploads = RwSignal::new(Vec::<Upload>::new());
    let uploaded = RwSignal::new(Vec::<String>::new());
    let context = RwSignal::new(Vec::<Candidate>::new());
    let sources = Sources::load();
    let pick_files = RwSignal::new(0u32);
    // New Design (⌘N, File ▸ New Design, the palette) asked for the brief:
    // here once it shows, or at once when Home already does (#451).
    Effect::new(move |_| {
        if shell.focus_brief.get()
            && let Some(el) = brief_ref.get()
        {
            shell.focus_brief.set(false);
            let _ = el.focus();
        }
    });
    let super::new_project::Catalog {
        skills,
        templates,
        templates_failed,
        systems,
    } = super::new_project::catalog_resources();

    // The sample brief a template put in the box goes with that template:
    // whatever takes or changes the template asks this first, while the
    // template is still the one picked. Any other brief is the user's.
    let is_sample = move |id: Option<&str>| {
        brief.with_untracked(|b| {
            templates.with_untracked(|l| l.as_ref().is_some_and(|l| is_sample_of(id, b, l)))
        })
    };
    let sample_in_box = move || template.with_untracked(|t| is_sample(t.as_deref()));
    // The template goes, with its sample.
    let drop_template = move || {
        if sample_in_box() {
            brief.set(String::new());
        }
        template.set(None);
    };
    // "+" ▸ Create plugin: the authoring plugin mentioned, then the ask.
    // No template makes a plugin: a sample goes, a brief typed stays above.
    let create_plugin = Callback::new(move |()| {
        drop_template();
        let mut text = String::new();
        if let Some(c) = sources.plugin("od-plugin-authoring") {
            text.push_str(&crate::mention::token(&c));
            super::composer::stage(context, c);
        }
        text.push_str(t(T::CreatePluginPrompt));
        text.push(' ');
        brief.update(|b| *b = crate::chat::seed_draft(b, &text));
        if let Some(el) = brief_ref.get_untracked() {
            let _ = el.focus();
        }
    });
    // One way in for a card, a `?template=` link and the palette.
    let start_from = move |s: &SkillSummary, c: Chip| {
        // A film shows its own ratio and length, else the chip's defaults
        // as the chip buttons set; never the selects' first options (1:1,
        // 3 s), which were not sent (QA-055). A template of the type
        // already picked leaves the options set for it.
        if c != chip.get_untracked() || s.film.is_some() {
            media.set(MediaOptions::for_film(c, s.film));
        }
        chip.set(c);
        chip_picked.set(true);
        let free = brief.with_untracked(|b| b.trim().is_empty()) || sample_in_box();
        template.set(Some(s.info.id.clone()));
        if free {
            brief.set(s.info.example_prompt.clone());
        }
    };
    // The template kept from the last visit, once the list says what it is.
    let settle = move |list: &[SkillSummary]| {
        if let Some(id) = replaced.get_untracked() {
            if is_sample(Some(&id)) {
                brief.set(String::new());
            }
            replaced.set(None);
        }
        let film = match template.with_untracked(|t| {
            let id = t.as_ref()?;
            list.iter().find(|s| s.info.id == *id)
        }) {
            Some(s) => s.film,
            // Gone: what its sample was is not known, so the brief stays.
            None => {
                template.set(None);
                None
            }
        };
        let c = chip.get_untracked();
        if film.is_some() && media.with_untracked(|m| *m == MediaOptions::defaults(c)) {
            media.set(MediaOptions::for_film(c, film));
        }
    };
    // `?template=` from the Templates page or the palette, applied once the
    // list loads. Read from the router each time it changes: the palette
    // opens it on Home too, where nothing mounts again. Then it leaves the
    // address, so the same pick made again is a change again.
    let query = use_query_map();
    let wanted = Memo::new(move |_| query.with(|q| q.get("template")).filter(|v| !v.is_empty()));
    Effect::new({
        let navigate = navigate.clone();
        move |settled: Option<bool>| {
            let Some(list) = templates.get() else {
                return false;
            };
            // A failed read says nothing of what was kept.
            if settled != Some(true) && !templates_failed.get_untracked() {
                settle(&list);
            }
            let Some(id) = wanted.get() else {
                return true;
            };
            let find = |id: &str| list.iter().find(|s| s.info.id == id);
            // The key of an output type Home no longer has: its template.
            if let Some(s) = find(&id).or_else(|| find(replacement_template(&id)?)) {
                start_from(s, chip_for_template(s));
            }
            navigate(
                "/",
                NavigateOptions {
                    replace: true,
                    scroll: false,
                    ..NavigateOptions::default()
                },
            );
            true
        }
    });
    // A card: picked, or put back when it was the one picked. Picked, the
    // focus goes to the brief, where Enter creates; on the card, Enter
    // would put it back.
    let pick_card = Callback::new(move |s: SkillSummary| {
        if template.with_untracked(|t| t.as_ref() == Some(&s.info.id)) {
            drop_template();
        } else {
            start_from(&s, chip.get_untracked());
            if let Some(el) = brief_ref.get_untracked() {
                let _ = el.focus();
            }
        }
    });
    // A pick in "Start from": the brief stays, unless it is the sample of
    // the template picked before.
    let pick_template = Callback::new(move |id: Option<String>| {
        if sample_in_box() {
            let sample = templates.with_untracked(|l| {
                let s = l
                    .as_ref()?
                    .iter()
                    .find(|s| Some(&s.info.id) == id.as_ref())?;
                Some(s.info.example_prompt.clone())
            });
            brief.set(sample.unwrap_or_default());
        }
        template.set(id);
    });

    // Read once, for the recent row and for how many cards show.
    let projects = super::projects::recent_projects();
    let has_projects = Memo::new(move |_| {
        projects.with(|l| Some(super::projects::recent(l.as_deref()?).is_some()))
    });
    let catalogue = media_catalogue();

    let chip_templates = Signal::derive(move || -> Option<Vec<SkillSummary>> {
        templates.get().map(|t| templates_for(chip.get(), &t))
    });

    // One placeholder, the same whatever the chip: the typed carousel of
    // example briefs was removed in beta.87 (decision #17).
    let placeholder = t(T::BriefPlaceholder).to_owned();

    let set_chip = move |c: Chip| {
        chip.set(c);
        chip_picked.set(true);
        drop_template();
        media.set(MediaOptions::defaults(c));
    };

    // A template kept from the last visit says what the project is only once
    // the list came.
    let waits_for_template =
        Memo::new(move |_| template.with(Option::is_some) && templates.with(Option::is_none));

    let submit = move || {
        if busy.get_untracked() || waits_for_template.get_untracked() {
            return;
        }
        let text = brief.get_untracked();
        if text.trim().is_empty() {
            return;
        }
        let staged = context.get_untracked();
        let extras = crate::mention::extras(&staged, &text);
        let intent = HomeIntent {
            brief: text,
            chip: chip.get_untracked(),
            design_system_id: design_system.get_untracked(),
            template_id: template
                .get_untracked()
                .or_else(|| skill_pick.get_untracked()),
            media: media.get_untracked(),
            linked_dirs: working_dir.get_untracked().into_iter().collect(),
        };
        let mut all = skills.get_untracked().unwrap_or_default();
        all.extend(templates.get_untracked().unwrap_or_default());
        let req = intent.create_request(&all);
        busy.set(true);
        error.set(None);
        let navigate = navigate.clone();
        // The project, its files and the metadata staging them go through
        // even if Home is left meanwhile; only the view and the way into
        // the Studio wait for it. A file that did not make it is said
        // wherever the user is then.
        let todo = claim_uploads(uploads);
        let mut files = uploaded.get_untracked();
        let work = async move {
            let res = api::post::<_, CreateProjectResponse>("/api/projects", &req)
                .await
                .map_err(|e| api::failure(T::ProjectCreateFailed, &e))?;
            let base = format!("/api/projects/{}", api::seg(&res.project.id));
            let sent = upload_files(&base, todo).await;
            // A card removed from the tray meanwhile is not attached, nor
            // reported; Home left, the tray is gone and every file counts.
            let kept = |s: &SentFile| {
                uploads
                    .try_with_untracked(|u| u.iter().any(|x| x.id == s.item.id))
                    .unwrap_or(true)
            };
            let mut failed: Vec<String> = sent
                .iter()
                .filter(|s| kept(s))
                .filter_map(|s| {
                    s.result
                        .as_ref()
                        .err()
                        .map(|(_, e)| format!("{}: {e}", s.item.name))
                })
                .collect();
            for s in sent.iter().filter(|s| kept(s)) {
                if let Ok(path) = &s.result {
                    crate::workspace::add_missing(&mut files, vec![path.clone()]);
                }
            }
            let live: Vec<Candidate> = staged
                .into_iter()
                .filter(|c| extras.message.contains(&format!("@{}", c.label)))
                .collect();
            if !files.is_empty() || !live.is_empty() {
                let mut meta = res.project.metadata.clone().unwrap_or_default();
                if !files.is_empty() {
                    meta.extra
                        .insert(PENDING_ATTACHMENTS.to_owned(), serde_json::json!(files));
                }
                if !live.is_empty() {
                    meta.extra
                        .insert(PENDING_CONTEXT.to_owned(), serde_json::json!(live));
                }
                // Not stored: the Studio's first message goes without them,
                // so the notice says so (#442).
                if let Err(e) = api::patch::<_, serde_json::Value>(
                    &base,
                    &serde_json::json!({ "metadata": meta }),
                )
                .await
                {
                    failed.push(api::failure(T::PendingAttachFailed, &e));
                }
            }
            // Sent: the next visit starts from a blank brief.
            store(PROMPT_KEY, None);
            store(TEMPLATE_KEY, None);
            store(DESIGN_SYSTEM_KEY, None);
            if !failed.is_empty() {
                shell.notice.set(Some(failed.join(" · ")));
            }
            Ok((res.project.id, sent))
        };
        tasks.spawn_then(
            work,
            move |res: Result<(String, Vec<SentFile>), String>| match res {
                Ok((id, sent)) => {
                    for s in sent {
                        settle_upload(uploads, uploaded, s);
                    }
                    navigate(&format!("/projects/{id}"), Default::default());
                }
                Err(e) => {
                    // No project to upload to: the files wait for the next try.
                    uploads.update(|u| {
                        for x in u.iter_mut().filter(|x| x.state == UploadState::Uploading) {
                            x.state = UploadState::Waiting;
                        }
                    });
                    error.set(Some(e));
                    busy.set(false);
                }
            },
        );
    };
    let submit_key = submit.clone();

    let stage_files = Callback::new(move |files: Vec<web_sys::File>| {
        let (items, notice) = admit(files);
        error.set(notice);
        uploads.update(|u| u.extend(items));
    });

    // Names what the chip shown as picked makes (Prototype until another
    // is picked): a title rotating through other kinds said "slide decks"
    // beside the Prototype chip.
    let title = move || tf(T::HomeTitleCreate, &[&chip.get().title_noun()]);

    // Track C2: no project yet, so library assets go up with the first
    // turn like attached files.
    let import_library = Callback::new(move |assets: Vec<super::library_picker::LibraryAsset>| {
        tasks.spawn(async move {
            match super::library_picker::as_files(&assets).await {
                Ok(files) => stage_files.run(files),
                Err(e) => error.set(Some(e)),
            }
        });
    });

    view! {
        <section class="home">
            <div class="home-inner">
                <header class="home-hero">
                    <h1 class="home-title" data-testid="home-title">{title}</h1>
                    <p class="home-sub">{t(T::HomeSubtitle)}</p>
                </header>
                <div class="composer-card">
                    // What kind first, then what to say, what to start from, go.
                    <ChipRow chip=chip picked=chip_picked set_chip=Callback::new(set_chip) catalogue=catalogue/>
                    <ContextChips context=context draft=brief/>
                    <UploadTray uploads=uploads ready=uploaded base=Signal::derive(|| None::<String>) on_retry=Callback::new(|_id: String| {})/>
                    <MentionArea
                        draft=brief
                        class="brief"
                        testid="brief"
                        aria_label=t(T::HomeTitle)
                        placeholder=placeholder
                        rows=3
                        sources=sources
                        files=Signal::derive(Vec::new)
                        context=context
                        on_file=Callback::new(|_p: String| {})
                        on_submit=Callback::new(move |()| submit_key())
                        on_files=stage_files
                        on_mcp_settings=Callback::new(move |()| {
                            if let Some(w) = web_sys::window() {
                                let _ = w.location().set_href("/integrations");
                            }
                        })
                        on_notice=Callback::new(move |m: String| error.set(Some(m)))
                        node_ref=brief_ref
                        on_library=import_library
                    />
                    <FilePicker trigger=pick_files on_files=stage_files/>
                    <div class="composer-bar">
                        <PlusMenu
                            sources=sources
                            context=context
                            draft=brief
                            on_attach=Callback::new(move |()| pick_files.update(|n| *n += 1))
                            on_library=import_library
                        >
                            <HomeActions ds_open=ds_open folder=folder on_plugin=create_plugin error=error tasks=tasks/>
                            <WorkingDirItems dir=working_dir tasks=tasks/>
                        </PlusMenu>
                        <StartFrom
                            design_system=design_system
                            template=template
                            systems=systems
                            templates=chip_templates
                            working_dir=working_dir
                            brief=brief
                            on_template=pick_template
                        />
                        <span class="spacer"></span>
                        <KeyHints/>
                        <button
                            class="btn primary send-btn"
                            data-testid="create"
                            disabled=move || busy.get() || waits_for_template.get() || brief.with(|b| b.trim().is_empty())
                            on:click=move |_| submit()
                        >
                            {move || if busy.get() {
                                view! { <span class="spinner on-accent"></span>{t(T::Creating)} }.into_any()
                            } else {
                                view! { {t(T::Create)}{icon(Glyph::ArrowRight)} }.into_any()
                            }}
                        </button>
                    </div>
                    <MediaBar chip=chip media=media catalogue=catalogue/>
                </div>
                <div class="composer-foot">
                    {move || ds_created.get().map(|id| {
                        let name = systems.with(|l| {
                            l.as_ref()
                                .and_then(|l| l.iter().find(|s| s.id == id))
                                .map_or_else(|| id.clone(), |s| crate::i18n::rebrand(&s.title).into_owned())
                        });
                        view! {
                            <p class="ds-status ok" data-testid="ds-status">{icon(Glyph::CheckCircle)}{tf(T::DesignSystemCreated, &[&name])}</p>
                        }
                    })}
                    {move || skill_pick.get().map(|id| view! {
                        <span class="chip active" data-testid="home-skill">
                            {icon(Glyph::Book)}
                            {tf(T::UsingSkill, &[&id])}
                            <button class="icon-btn small" aria-label=t(T::Remove) on:click=move |_| skill_pick.set(None)>
                                {icon(Glyph::Close)}
                            </button>
                        </span>
                    })}
                    <FromFolderForm typing=folder/>
                    {move || working_dir.get().map(|d| {
                        let name = d.rsplit('/').next().unwrap_or(&d).to_owned();
                        view! {
                            <span class="chip comment-chip" data-testid="working-dir-chip" title=d.clone()>
                                {icon(Glyph::Folder)}{name.clone()}
                                <button type="button" class="chip-x" aria-label=t(T::WorkingDirClear) on:click=move |_| working_dir.set(None)>
                                    {icon(Glyph::Close)}
                                </button>
                            </span>
                        }
                    })}
                </div>
                {move || error.get().map(|e| view! { <p class="error-text" role="alert">{e}</p> })}
                <TemplateCards chip=chip templates=templates template=template has_projects=has_projects on_pick=pick_card/>
                // Recent work with its state; none for a new user.
                <super::projects::RecentStrip projects=projects/>
            </div>
            // Same dialog as the Design systems page: every source, not
            // only a description.
            <Show when=move || ds_open.get()>
                <CreateFlow
                    systems=Signal::derive(move || systems.get().unwrap_or_default())
                    on_close=Callback::new(move |()| ds_open.set(false))
                    on_created=Callback::new(move |id: String| {
                        ds_open.set(false);
                        systems.refetch();
                        design_system.set(Some(id.clone()));
                        ds_created.set(Some(id));
                    })
                />
            </Show>
        </section>
    }
}

/// Home's own items in the "+" menu: start a design system, a plugin, or a
/// project over a folder. Each closes the menu, so the folder import runs
/// on Home's `tasks`.
#[component]
fn HomeActions(
    ds_open: RwSignal<bool>,
    folder: RwSignal<Option<String>>,
    on_plugin: Callback<()>,
    error: RwSignal<Option<String>>,
    tasks: Tasks,
) -> impl IntoView {
    let navigate = use_navigate();
    let menu = expect_context::<super::composer::PlusMenuOpen>().0;
    let close = move || menu.set(false);
    let pick_folder = move |_| {
        close();
        if desktop::is_desktop() {
            let navigate = navigate.clone();
            tasks.spawn_then(
                async move {
                    match desktop::pick_folder().await {
                        Some(d) => Some(import_folder(d).await),
                        None => None,
                    }
                },
                move |res| match res {
                    Some(Ok(path)) => navigate(&path, Default::default()),
                    Some(Err(e)) => error.set(Some(e)),
                    None => {}
                },
            );
        } else {
            folder.set(Some(String::new()));
        }
    };
    view! {
        <div class="menu-sep" role="presentation">{t(T::StartFrom)}</div>
        <button type="button" class="menu-item" role="menuitem" data-testid="ds-new"
            aria-haspopup="dialog" on:click=move |ev| { super::focus::to_menu_button(&ev); close(); ds_open.set(true); }>
            {icon(Glyph::DesignSystem)}{t(T::NewDesignSystem)}
        </button>
        {menu_item(Glyph::Plugin, t(T::CreatePlugin), "action-create-plugin", move |_| { close(); on_plugin.run(()); })}
        <button type="button" class="menu-item" role="menuitem" data-testid="action-from-folder"
            on:click=pick_folder>
            // Not the working directory's icon: this one leaves for a new project.
            {icon(Glyph::FolderAdd)}{t(T::FromFolder)}
        </button>
    }
}

/// A project over an existing folder (the files stay where they are); the
/// path of its Studio.
async fn import_folder(dir: String) -> Result<String, String> {
    let r = api::post::<_, CreateProjectResponse>(
        "/api/import/folder",
        &serde_json::json!({ "baseDir": dir }),
    )
    .await
    .map_err(|e| api::failure(T::ImportZipFailed, &e))?;
    Ok(format!("/projects/{}", r.project.id))
}

fn chip_glyph(c: Chip) -> Glyph {
    match c {
        Chip::Prototype => Glyph::Prototype,
        Chip::WebClone => Glyph::Globe,
        Chip::MobileApp => Glyph::Phone,
        Chip::Deck => Glyph::Deck,
        Chip::Image => Glyph::FileImage,
        Chip::Video => Glyph::Video,
        Chip::Audio => Glyph::Audio,
        Chip::Motion => Glyph::Film,
    }
}

/// The output type tabs on top of the brief box: the primary chips, the
/// rest under "⋯" (the picked one joins the row). A radio group: the arrow
/// keys move the pick.
#[component]
fn ChipRow(
    chip: RwSignal<Chip>,
    picked: RwSignal<bool>,
    set_chip: Callback<Chip>,
    catalogue: LocalResource<MediaCatalogue>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let wrap = NodeRef::<leptos::html::Div>::new();
    // Esc is the menu's own (`MenuFocus`).
    close_on_press_outside(open, wrap);
    let menu = NodeRef::<leptos::html::Div>::new();
    let chip_button = move |c: Chip| {
        view! {
            <button
                type="button"
                class="kind-tab"
                class:active=move || chip.get() == c
                role="radio"
                data-testid="chip"
                data-chip=c.key()
                aria-checked=move || (chip.get() == c).to_string() tabindex=move || super::focus::roving(chip.get() == c)
                on:click=move |_| set_chip.run(c)
            >
                {icon(chip_glyph(c))}
                {t(c.label_key())}
            </button>
        }
    };
    view! {
        <div class="kind-tabs" role="radiogroup" on:keydown=move |ev| super::focus::group_keys(&ev, true) aria-label=t(T::OutputType)>
            {Chip::PRIMARY.into_iter().map(chip_button).collect_view()}
            {move || {
                let c = chip.get();
                (picked.get() && !Chip::PRIMARY.contains(&c)).then(|| chip_button(c))
            }}
            <div class="menu-wrap" node_ref=wrap>
                // The icon alone, named by its label and tip.
                <button type="button" class="kind-tab kind-more" data-testid="chip-more" aria-haspopup="menu"
                    aria-expanded=move || open.get().to_string() aria-label=t(T::ChipMore) data-tip=t(T::ChipMore)
                    on:click=move |_| open.update(|o| *o = !*o)>
                    {icon(Glyph::More)}
                </button>
                <Show when=move || open.get()>
                    <super::menu_scrim::MenuFocus menu=menu on_close=move || open.set(false)/>
                    <div class="menu left" role="menu" data-testid="chip-menu" aria-label=t(T::ChipMore) node_ref=menu
                        on:keydown=move |ev| super::focus::menu_keys(&ev, ".menu-item")>
                        {Chip::ALL[Chip::PRIMARY.len()..].iter().map(|&c| view! {
                            <button class="menu-item" role="menuitemradio" data-testid="chip-option" data-chip=c.key()
                                aria-checked=move || (chip.get() == c).to_string()
                                on:click=move |_| { open.set(false); set_chip.run(c); }>
                                {icon(chip_glyph(c))}{t(c.label_key())}
                                {move || c.media().and_then(|m| m.model)
                                    .filter(|surface| catalogue.with(|l| l.as_ref().is_some_and(|l| l.needs_key(surface))))
                                    .map(|_| view! { <span class="menu-hint" data-testid="chip-needs-key">{t(T::ApiKeyRequired)}</span> })}
                                // Its place is kept: the key hints line up.
                                <span class="menu-check">{move || (chip.get() == c).then(|| icon(Glyph::Check))}</span>
                            </button>
                        }).collect_view()}
                    </div>
                </Show>
            </div>
        </div>
    }
}

/// The media catalogue as Home reads it (`GET /api/media/models`).
#[derive(Clone, Default)]
struct MediaCatalogue {
    /// `(surface, id, label)` of each model.
    models: Vec<(String, String, String)>,
    /// The surfaces a provider with a key can make; `None` when the
    /// catalogue could not be read.
    ready: Option<Vec<String>>,
}

impl MediaCatalogue {
    fn read(v: &serde_json::Value) -> Self {
        let list = |key: &str| v[key].as_array().cloned().unwrap_or_default();
        let with_key: Vec<String> = list("providers")
            .iter()
            .filter(|p| p["configured"] == true)
            .filter_map(|p| p["id"].as_str().map(str::to_owned))
            .collect();
        let mut models = Vec::new();
        let mut ready = Vec::new();
        for m in list("models") {
            let (Some(surface), Some(id)) = (m["surface"].as_str(), m["id"].as_str()) else {
                continue;
            };
            // Motion's own renderer is no model that films a clip.
            if id != "hyperframes-html" && with_key.iter().any(|p| m["provider"] == p.as_str()) {
                ready.push(surface.to_owned());
            }
            models.push((
                surface.to_owned(),
                id.to_owned(),
                m["label"].as_str().unwrap_or_default().to_owned(),
            ));
        }
        Self {
            models,
            ready: Some(ready),
        }
    }

    /// No provider of `surface` has a key yet.
    fn needs_key(&self, surface: &str) -> bool {
        self.ready
            .as_ref()
            .is_some_and(|r| !r.iter().any(|s| s == surface))
    }
}

fn media_catalogue() -> LocalResource<MediaCatalogue> {
    LocalResource::new(|| async {
        api::get::<serde_json::Value>("/api/media/models")
            .await
            .map(|v| MediaCatalogue::read(&v))
            .unwrap_or_default()
    })
}

/// Ratio, resolution, duration and audio type for media chips.
#[component]
fn MediaBar(
    chip: RwSignal<Chip>,
    media: RwSignal<MediaOptions>,
    catalogue: LocalResource<MediaCatalogue>,
) -> impl IntoView {
    move || {
        let c = chip.get();
        let spec = c.media()?;
        let opts = media.get();
        let select = |testid: &'static str,
                      glyph: Glyph,
                      label: T,
                      values: Vec<(String, String)>,
                      current: String,
                      set: Callback<String>| {
            view! {
                <label class="picker" data-tip=t(label) data-tip-pos="top">
                    {icon(glyph)}
                    <select data-testid=testid aria-label=t(label) on:change=live(move |ev| set.run(event_target_value(&ev)))>
                        {values.into_iter().map(|(v, l)| {
                            let selected = v == current;
                            view! { <option value=v selected=selected>{l}</option> }
                        }).collect_view()}
                    </select>
                </label>
            }
        };
        Some(view! {
            <div class="media-bar" data-testid="media-bar">
                {spec.model.map(|surface| {
                    let mut values = vec![(String::new(), t(T::DefaultChoice).to_owned())];
                    values.extend(
                        catalogue
                            .get()
                            .unwrap_or_default()
                            .models
                            .into_iter()
                            .filter(|(s, _, _)| s == surface)
                            .map(|(_, id, label)| (id, label)),
                    );
                    select(
                        "media-model", Glyph::Agent, T::Model, values,
                        opts.model.clone().unwrap_or_default(),
                        Callback::new(move |v: String| media.update(|m| m.model = Some(v).filter(|v| !v.is_empty()))),
                    )
                })}
                {spec.aspect.then(|| select(
                    "media-aspect", Glyph::AspectRatio, T::MediaRatio,
                    ASPECTS.iter().map(|a| ((*a).to_owned(), (*a).to_owned())).collect(),
                    opts.aspect.clone().unwrap_or_default(),
                    Callback::new(move |v: String| media.update(|m| m.aspect = Some(v))),
                ))}
                {spec.resolution.then(|| select(
                    "media-resolution", Glyph::Hd, T::MediaResolution,
                    RESOLUTIONS.iter().map(|r| ((*r).to_owned(), r.to_uppercase())).collect(),
                    opts.resolution.clone().unwrap_or_default(),
                    Callback::new(move |v: String| media.update(|m| m.resolution = Some(v))),
                ))}
                {spec.audio_kind.then(|| select(
                    "media-audio-kind", Glyph::Audio, T::MediaAudioKind,
                    AUDIO_KINDS.iter().map(|k| ((*k).to_owned(), t(if *k == "sfx" { T::AudioSfx } else { T::AudioSpeech }).to_owned())).collect(),
                    opts.audio_kind.clone().unwrap_or_default(),
                    Callback::new(move |v: String| media.update(|m| m.set_audio_kind(&v))),
                ))}
                {spec.notes.then(|| view! {
                    <input
                        class="input small media-notes"
                        data-testid="media-notes"
                        placeholder=t(T::MediaNotes)
                        aria-label=t(T::MediaNotes)
                        prop:value=opts.notes.clone().unwrap_or_default()
                        on:change=live(move |ev| {
                            let v = event_target_value(&ev);
                            media.update(|m| m.notes = Some(v));
                        })
                    />
                })}
                {(!spec.durations.is_empty()).then(|| select(
                    "media-duration", Glyph::Queue, T::MediaDuration,
                    opts.durations(c).into_iter().map(|d| (d.to_string(), tf(T::SecondsN, &[&d.to_string()]))).collect(),
                    opts.duration.map(|d| d.to_string()).unwrap_or_default(),
                    Callback::new(move |v: String| media.update(|m| m.duration = v.parse().ok())),
                ))}
            </div>
        })
    }
}

/// "Start from a template": cards with a picture for the chosen type
/// ([`home_cards`]), 4, or 12 for a user with no project, and the way to
/// all templates. Nothing for a website clone: it starts from an address.
#[component]
fn TemplateCards(
    chip: RwSignal<Chip>,
    templates: LocalResource<Vec<SkillSummary>>,
    template: RwSignal<Option<String>>,
    /// `None` until the projects are read.
    has_projects: Memo<Option<bool>>,
    on_pick: Callback<SkillSummary>,
) -> impl IntoView {
    // `None` while the templates load.
    let cards = Memo::new(move |_| -> Option<Vec<SkillSummary>> {
        let max = if has_projects.get() == Some(false) {
            CARDS_NEW_USER
        } else {
            CARDS
        };
        templates.with(|l| Some(home_cards(chip.get(), l.as_ref()?, max)))
    });
    let loading = move || cards.with(Option::is_none);
    let any = Memo::new(move |_| cards.with(|c| c.as_ref().is_none_or(|c| !c.is_empty())));
    view! {
        <Show when=move || any.get()>
            <section class="home-section home-templates" data-testid="home-templates">
                <div class="section-head">
                    <h2 id="home-templates-title">{t(T::HomeTemplates)}</h2>
                    <span class="spacer"></span>
                    <A href="/templates" attr:class="btn ghost small" attr:data-testid="home-all-templates">
                        {t(T::AllTemplates)}
                        {icon(Glyph::ChevronRight)}
                    </A>
                </div>
                <div class="home-template-grid" role="group" aria-labelledby="home-templates-title"
                    aria-busy=move || loading().to_string()>
                    <Show when=loading>
                        {(0..CARDS).map(|_| view! { <div class="skeleton home-template-skeleton" data-testid="home-template-loading"></div> }).collect_view()}
                    </Show>
                    // Keyed: 4 cards growing to 12 keep their pictures.
                    <For each=move || cards.get().unwrap_or_default() key=|s| s.info.id.clone() let:s>
                        <TemplateCard card=s template=template on_pick=on_pick/>
                    </For>
                </div>
            </section>
        </Show>
    }
}

/// One card: the template's own page as its picture, and its name. Pressed
/// while it is what the design starts from.
#[component]
fn TemplateCard(
    card: SkillSummary,
    template: RwSignal<Option<String>>,
    on_pick: Callback<SkillSummary>,
) -> impl IntoView {
    let id = card.info.id.clone();
    let name = template_name(&card);
    let picked = {
        let id = id.clone();
        Signal::derive(move || template.with(|t| t.as_ref() == Some(&id)))
    };
    let cover = format!("cover tint-{}", tint(&id));
    let picture = card
        .has_example
        .then(|| format!("/api/design-templates/{}/example", api::seg(&id)));
    let loaded = RwSignal::new(false);
    let waiting = picture.is_some();
    let button = NodeRef::<leptos::html::Button>::new();
    // Put back, the card keeps the focus (WebKit focuses no button clicked).
    let press = move |_| {
        on_pick.run(card.clone());
        if !picked.get_untracked()
            && let Some(b) = button.get_untracked()
        {
            let _ = b.focus();
        }
    };
    view! {
        <button type="button" class="template-card" node_ref=button class:selected=picked data-testid="home-template" data-id=id
            aria-pressed=move || picked.get().to_string() on:click=press>
            <span class=cover class:thumb-cover=waiting class:skeleton=move || waiting && !loaded.get() aria-hidden="true">
                {match picture {
                    Some(src) => view! { <LazyFrame src=src loaded=loaded/> }.into_any(),
                    None => view! { <span class="cover-glyph">{icon(Glyph::Grid)}</span> }.into_any(),
                }}
                <Show when=move || picked.get()>
                    <span class="cover-check">{icon(Glyph::Check)}</span>
                </Show>
            </span>
            <span class="template-name">{name}</span>
        </button>
    }
}

/// The keys of the brief, in the box's bottom bar: Enter creates,
/// Shift+Enter starts a new line (no ⌘: the brief sends on Enter alone).
#[component]
fn KeyHints() -> impl IntoView {
    let shift = if super::commands::is_mac() {
        "⇧↵"
    } else {
        "Shift+↵"
    };
    view! {
        <span class="key-hints" data-testid="key-hints">
            <kbd>"↵"</kbd>" "{t(T::KeyCreate)}" · "<kbd>{shift}</kbd>" "{t(T::KeyNewLine)}
        </span>
    }
}

/// The name a pick of design system `id` shows: none for none picked or a
/// system no longer listed (the picker says "No design system" then),
/// "Loading…" while the list loads.
fn ds_shown(id: Option<&str>, systems: Option<&[DesignSystemSummary]>) -> Option<String> {
    let id = id?;
    let Some(list) = systems else {
        return Some(t(T::Loading).to_owned());
    };
    list.iter()
        .find(|s| s.id == id)
        .map(|s| crate::i18n::rebrand(&s.title).into_owned())
}

/// What "Start from" says: the design system and the template picked,
/// else "Blank".
fn start_from_label(ds: Option<&str>, template: Option<&str>) -> String {
    match (ds, template) {
        (None, None) => t(T::StartFromBlank).to_owned(),
        (Some(d), None) => d.to_owned(),
        (None, Some(tp)) => tp.to_owned(),
        (Some(d), Some(tp)) => format!("{d} · {tp}"),
    }
}

/// "Start from": one button for what the design starts from (design
/// system, template, and the working folder when one is linked). Its panel
/// holds the two pickers it replaces, as they were, with the templates
/// that fit the brief. The panel stays in the page, hidden while closed,
/// so the picks keep their state; its focus and Esc live only while it is
/// open (`MenuFocus` in the `Show`), so a closed panel takes no key.
#[component]
fn StartFrom(
    design_system: RwSignal<Option<String>>,
    template: RwSignal<Option<String>>,
    systems: LocalResource<Vec<DesignSystemSummary>>,
    templates: Signal<Option<Vec<SkillSummary>>>,
    working_dir: RwSignal<Option<String>>,
    brief: RwSignal<String>,
    on_template: Callback<Option<String>>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let wrap = NodeRef::<leptos::html::Div>::new();
    close_on_press_outside(open, wrap);
    let panel = NodeRef::<leptos::html::Div>::new();
    let button = NodeRef::<leptos::html::Button>::new();
    let template_shown = move || {
        let id = template.get();
        templates.with(|l| match (l, id) {
            (Some(l), Some(id)) => l.iter().find(|s| s.info.id == id).map(template_name),
            _ => None,
        })
    };
    let label = move || {
        let ds = design_system.with(|id| systems.with(|l| ds_shown(id.as_deref(), l.as_deref())));
        start_from_label(ds.as_deref(), template_shown().as_deref())
    };
    // Up to three templates of this type that fit the brief, best first.
    let suggested = Memo::new(move |_| -> Vec<SkillSummary> {
        let list = templates.get().unwrap_or_default();
        brief.with(|b| template_find::suggest(b, &list))
    });
    let close = Callback::new(move |()| {
        open.set(false);
        if let Some(b) = button.get_untracked() {
            let _ = b.focus();
        }
    });
    view! {
        <div class="start-from" node_ref=wrap>
            <button
                type="button"
                class="start-from-btn"
                data-testid="start-from"
                aria-haspopup="dialog"
                aria-controls="start-from-panel"
                aria-expanded=move || open.get().to_string()
                title=label
                node_ref=button
                on:click=move |_| open.update(|o| *o = !*o)
            >
                <Swatches systems=systems selected=design_system/>
                <span class="start-from-text">
                    <span class="start-from-lead">{t(T::StartFromLabel)}": "</span>
                    <span data-testid="start-from-name">{label}</span>
                </span>
                {icon(Glyph::ChevronDown)}
            </button>
            <Show when=move || open.get()>
                <super::menu_scrim::MenuFocus menu=panel on_close=close/>
            </Show>
            <div
                class="start-from-panel"
                id="start-from-panel"
                role="dialog"
                aria-label=t(T::StartFromLabel)
                data-testid="start-from-panel"
                hidden=move || !open.get()
                node_ref=panel
            >
                <span class="start-from-cap">{t(T::DesignSystem)}</span>
                <label class="picker">
                    {icon(Glyph::DesignSystem)}
                    // The pick's name as shown, cut with an ellipsis;
                    // the select lies over it, unseen. WKWebView cuts
                    // a select's own text mid-letter (#452).
                    <span class="picker-shown" aria-hidden="true" data-testid="design-system-shown">{move || {
                        let Some(id) = design_system.get() else {
                            return t(T::NoneOption).to_owned();
                        };
                        systems.with(|l| match l {
                            None => t(T::Loading).to_owned(),
                            Some(l) => l.iter().find(|s| s.id == id).map_or_else(
                                || t(T::NoneOption).to_owned(),
                                |s| format!("{} · {}", crate::i18n::rebrand(&s.title), s.category),
                            ),
                        })
                    }}</span>
                    <select
                        data-testid="design-system"
                        aria-label=t(T::DesignSystem)
                        // The full name (the select may cut it), then the
                        // trademark note of a brand-named system.
                        title=move || {
                            // None picked: its label, in full on hover.
                            let Some(id) = design_system.get() else {
                                return Some(t(T::NoneOption).to_owned());
                            };
                            systems.with(|l| {
                                let s = l.as_ref()?.iter().find(|s| s.id == id)?;
                                let name = format!("{} · {}", crate::i18n::rebrand(&s.title), s.category);
                                Some(match s.brand.as_deref() {
                                    Some(b) => format!("{name}\n{}", brand_note(b)),
                                    None => name,
                                })
                            })
                        }
                        disabled=move || systems.with(Option::is_none)
                        on:change=live(move |ev| {
                            let v = event_target_value(&ev);
                            design_system.set(Some(v).filter(|v| !v.is_empty()));
                        })
                    >
                        <option value="">{t(T::NoneOption)}</option>
                        // While the list loads, the kept pick stays chosen,
                        // shown as loading (its name is not known yet).
                        {move || systems.get().is_none().then(|| design_system.get().map(|id| view! {
                            <option value=id selected=true>{t(T::Loading)}</option>
                        }))}
                        {move || {
                            systems
                                .get()
                                .unwrap_or_default()
                                .into_iter()
                                .map(|s| {
                                    let selected = design_system.get().as_deref() == Some(s.id.as_str());
                                    view! {
                                        <option value=s.id.clone() selected=selected title=s.brand.as_deref().map(brand_note)>
                                            {format!("{} · {}", crate::i18n::rebrand(&s.title), s.category)}
                                        </option>
                                    }
                                })
                                .collect_view()
                        }}
                    </select>
                </label>
                <span class="start-from-cap">{t(T::Template)}</span>
                <label class="picker">
                    {icon(Glyph::Grid)}
                    <span class="picker-shown" aria-hidden="true" data-testid="template-shown">{move || {
                        template_shown().unwrap_or_else(|| t(T::DefaultTemplate).to_owned())
                    }}</span>
                    <select
                        data-testid="template"
                        aria-label=t(T::Template)
                        title=move || template_shown().unwrap_or_else(|| t(T::DefaultTemplate).to_owned())
                        on:change=live(move |ev| {
                            let v = event_target_value(&ev);
                            on_template.run(Some(v).filter(|v| !v.is_empty()));
                        })
                    >
                        // The property on each option, not the attribute (an
                        // option picked by hand ignores it), nor a value on
                        // the select: that is set before the options of a
                        // type picked with its template are there.
                        <option value="" prop:selected=move || template.with(Option::is_none)>{t(T::DefaultTemplate)}</option>
                        {move || {
                            templates
                                .get()
                                .unwrap_or_default()
                                .into_iter()
                                .map(|s| {
                                    let id = s.info.id.clone();
                                    let picked = move || template.with(|t| t.as_ref() == Some(&id));
                                    view! { <option value=s.info.id.clone() prop:selected=picked>{template_name(&s)}</option> }
                                })
                                .collect_view()
                        }}
                    </select>
                </label>
                {move || {
                    let list = suggested.get();
                    (!list.is_empty()).then(|| view! {
                        <div class="start-from-suggested" data-testid="template-suggestions">
                            <span class="start-from-cap">{icon(Glyph::Sparkle)}{t(T::TemplatesSuggested)}</span>
                            {list.into_iter().map(|s| {
                                let id = s.info.id.clone();
                                let pressed = id.clone();
                                view! {
                                    <button type="button" class="start-from-suggestion" data-testid="template-suggestion" data-id=id.clone()
                                        aria-pressed=move || (template.get().as_deref() == Some(pressed.as_str())).to_string()
                                        on:click=move |_| on_template.run(Some(id.clone()))>
                                        {template_name(&s)}
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    })
                }}
                {move || working_dir.get().map(|d| {
                    let name = d.rsplit('/').next().unwrap_or(&d).to_owned();
                    view! {
                        <span class="start-from-cap">{t(T::WorkingDir)}</span>
                        <span class="start-from-dir" data-testid="start-from-dir" title=d.clone()>
                            {icon(Glyph::Folder)}<span class="grow">{name}</span>
                            <button type="button" class="icon-btn small" aria-label=t(T::WorkingDirClear) on:click=move |_| working_dir.set(None)>
                                {icon(Glyph::Close)}
                            </button>
                        </span>
                    }
                })}
            </div>
        </div>
    }
}

/// Working directory items of the Home "+" menu: choose or change the
/// folder, recent folders, remove it.
///
/// The menu may close while a folder is checked: the pick runs on Home's
/// `tasks`, and only touches this list's own signals while it is there.
#[component]
fn WorkingDirItems(dir: RwSignal<Option<String>>, tasks: Tasks) -> impl IntoView {
    let shell = Shell::get();
    let mine = Tasks::here();
    let typing = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    // Recent folders that still exist, checked when the menu opens.
    let recents = LocalResource::new(move || {
        let stored: Vec<String> = shell
            .config
            .with(|c| {
                c.as_ref()
                    .and_then(|c| c.extra.get(RECENT_DIRS_KEY).cloned())
            })
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        async move {
            if stored.is_empty() {
                return Vec::new();
            }
            api::post::<_, serde_json::Value>(
                "/api/linked-dirs/check",
                &serde_json::json!({ "paths": stored }),
            )
            .await
            .map(|v| {
                v["dirs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| d["path"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
        }
    });
    let choose = move |path: String| {
        tasks.spawn(async move {
            let checked = api::post::<_, serde_json::Value>(
                "/api/linked-dirs/check",
                &serde_json::json!({ "paths": [path] }),
            )
            .await;
            let entry = checked
                .as_ref()
                .ok()
                .map(|v| v["dirs"][0].clone())
                .unwrap_or_default();
            let Some(canonical) = entry["path"].as_str().map(str::to_owned) else {
                if mine.alive() {
                    error.set(Some(checked.err().map_or_else(
                        || entry["error"].as_str().unwrap_or_default().to_owned(),
                        |e| api::failure(T::LinkFolderFailed, &e),
                    )));
                }
                return;
            };
            if mine.alive() {
                error.set(None);
                typing.set(None);
            }
            dir.set(Some(canonical.clone()));
            // Detached: leaving Home right after the pick still records it.
            // Not recorded (an unreadable settings file) is said (#476).
            detached(async move {
                if let Err(e) = shell.add_recent_dir(&canonical).await {
                    shell.notice.set(Some(e));
                }
            });
        });
    };
    let pick = move |_| {
        if desktop::is_desktop() {
            tasks.spawn(async move {
                if let Some(d) = desktop::pick_folder().await {
                    choose(d);
                }
            });
        } else {
            typing.set(Some(String::new()));
        }
    };
    view! {
        <div class="menu-sep" role="presentation">{t(T::WorkingDir)}</div>
        {menu_item(Glyph::FolderOpen, move || if dir.with(Option::is_some) { t(T::WorkingDirReplace) } else { t(T::WorkingDirPick) }, "working-dir-pick", pick)}
        {move || typing.get().map(|value| view! {
            <div class="working-dir-field">
                <input class="input small mono" data-testid="working-dir-path" placeholder=t(T::FolderPathPlaceholder)
                    aria-label=t(T::FolderPathLabel) prop:value=value
                    on:input=live(move |ev| typing.set(Some(event_target_value(&ev))))
                    on:keydown=move |ev: web_sys::KeyboardEvent| if ev.key() == "Enter" {
                        ev.prevent_default();
                        choose(typing.get_untracked().unwrap_or_default().trim().to_owned());
                    }/>
                <button type="button" class="btn small primary" data-testid="working-dir-use"
                    on:click=move |_| choose(typing.get_untracked().unwrap_or_default().trim().to_owned())>
                    {t(T::WorkingDirUse)}
                </button>
            </div>
        })}
        {move || error.get().map(|e| view! { <p class="error-text small">{e}</p> })}
        {move || {
            let list = recents.get().unwrap_or_default();
            (!list.is_empty()).then(|| view! {
                <div class="menu-sep" role="presentation">{t(T::WorkingDirRecent)}</div>
                {list.into_iter().map(|d| {
                    let name = d.rsplit('/').next().unwrap_or(&d).to_owned();
                    let pick = d.clone();
                    view! {
                        <button type="button" class="menu-item" role="menuitem" data-testid="working-dir-recent" title=d.clone()
                            on:click=move |_| choose(pick.clone())>
                            {icon(Glyph::History)}<span class="mention-label">{name}</span>
                        </button>
                    }
                }).collect_view()}
            })
        }}
        <Show when=move || dir.with(Option::is_some)>
            {menu_item(Glyph::Close, t(T::WorkingDirClear), "working-dir-clear", move |_| dir.set(None))}
        </Show>
        <p class="menu-note subtle">{t(T::WorkingDirHint)}</p>
    }
}

/// "From folder" in a browser: the folder path to type (the desktop app
/// picks it with the system dialog instead). Open while `typing` is set.
#[component]
fn FromFolderForm(typing: RwSignal<Option<String>>) -> impl IntoView {
    let tasks = Tasks::here();
    let navigate = use_navigate();
    let error = RwSignal::new(None::<String>);
    let import = move || {
        let dir = typing.get_untracked().unwrap_or_default().trim().to_owned();
        let navigate = navigate.clone();
        tasks.spawn(async move {
            match import_folder(dir).await {
                Ok(path) => navigate(&path, Default::default()),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let import_key = import.clone();
    // Built when the form opens, not on each letter: a rebuilt field
    // would lose the focus and the caret.
    let open = Memo::new(move |_| typing.with(Option::is_some));
    let path_input = NodeRef::<leptos::html::Input>::new();
    super::focus::focus_on_mount(path_input);
    move || {
        open.get().then(|| {
            let import = import.clone();
            let import_key = import_key.clone();
            view! {
                <div class="from-folder" data-testid="from-folder-form">
                    <input class="input small mono" data-testid="from-folder-path" placeholder=t(T::FolderPathPlaceholder)
                        aria-label=t(T::FolderPathLabel) prop:value=move || typing.get().unwrap_or_default() node_ref=path_input
                        on:input=live(move |ev| typing.set(Some(event_target_value(&ev))))
                        on:keydown=move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
                            "Enter" => import_key(),
                            "Escape" => typing.set(None),
                            _ => {}
                        }/>
                    <button class="btn small primary" data-testid="from-folder-open" on:click=move |_| import()>
                        {t(T::OpenFolder)}
                    </button>
                    <button class="icon-btn small" aria-label=t(T::Close) on:click=move |_| typing.set(None)>{icon(Glyph::Close)}</button>
                    {move || error.get().map(|e| view! { <p class="error-text small">{e}</p> })}
                </div>
            }
        })
    }
}

/// Settings key of the recent working folders (the original's name).
const RECENT_DIRS_KEY: &str = "recentLinkedDirs";

/// The name on the card and in the picker
/// ([`template_find::card_name`]: the short name if the template has one).
fn template_name(s: &SkillSummary) -> String {
    crate::i18n::rebrand(&template_find::card_name(s)).into_owned()
}

/// The trademark note for a brand-named design system.
fn brand_note(brand: &str) -> String {
    tf(T::DsBrandNote, &[brand])
}

/// Hover text of the picked design system: what it looks like, then the
/// trademark note when it is named after a brand.
fn ds_tooltip(sys: &DesignSystemSummary) -> String {
    let about = crate::i18n::rebrand(&sys.description).into_owned();
    match sys.brand.as_deref() {
        Some(b) if about.is_empty() => brand_note(b),
        Some(b) => format!("{about}\n{}", brand_note(b)),
        None => about,
    }
}

#[component]
fn Swatches(
    systems: LocalResource<Vec<DesignSystemSummary>>,
    selected: RwSignal<Option<String>>,
) -> impl IntoView {
    move || {
        let id = selected.get()?;
        let sys = systems.get()?.into_iter().find(|s| s.id == id)?;
        let tip = ds_tooltip(&sys);
        Some(view! {
            <span class="swatches" title=tip>
                {sys
                    .swatches
                    .into_iter()
                    .map(|c| view! { <i style=format!("background:{c}")></i> })
                    .collect_view()}
            </span>
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picked_brand_system_shows_the_trademark_note() {
        let mut sys: DesignSystemSummary = serde_json::from_value(serde_json::json!({
            "id": "airbnb", "title": "Airbnb", "category": "E-Commerce & Retail",
            "summary": "Bundled OpenDesign package for Airbnb, derived from curated DESIGN.md.",
            "swatches": [], "surface": "web", "source": "built-in", "status": "published",
            "isEditable": false, "description": "Travel marketplace.", "brand": "Airbnb"
        }))
        .unwrap();
        let tip = ds_tooltip(&sys);
        assert!(tip.starts_with("Travel marketplace.\n"), "{tip}");
        assert!(
            tip.contains("Not affiliated with or endorsed by Airbnb"),
            "{tip}"
        );
        assert!(!tip.contains("package for"), "{tip}");
        sys.brand = None;
        assert_eq!(ds_tooltip(&sys), "Travel marketplace.");
    }

    fn system(id: &str, title: &str) -> DesignSystemSummary {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": title, "category": "Retail", "summary": "", "swatches": [],
            "surface": "web", "source": "built-in", "status": "published", "isEditable": false
        }))
        .unwrap()
    }

    #[test]
    fn a_media_type_needs_a_key_until_a_provider_of_it_has_one() {
        let list = |key: bool| {
            MediaCatalogue::read(&serde_json::json!({
                "models": [
                    {"id": "gpt-image-2", "label": "GPT Image", "provider": "openai", "surface": "image"},
                    {"id": "seedance", "label": "Seedance", "provider": "fal", "surface": "video"},
                    {"id": "hyperframes-html", "label": "Local", "provider": "hyperframes", "surface": "video"},
                ],
                "providers": [
                    {"id": "openai", "configured": key},
                    {"id": "fal", "configured": false},
                    {"id": "hyperframes", "configured": true},
                ],
            }))
        };
        assert!(list(false).needs_key("image"));
        assert!(!list(true).needs_key("image"));
        // The film renderer makes no clip: Video still asks for a key.
        assert!(list(true).needs_key("video"));
        assert_eq!(list(true).models.len(), 3);
        // Not read: nothing is claimed.
        assert!(!MediaCatalogue::default().needs_key("image"));
    }

    #[test]
    fn start_from_names_each_pick_and_blank_for_none() {
        assert_eq!(start_from_label(None, None), "Blank");
        assert_eq!(start_from_label(Some("Leaf"), None), "Leaf");
        assert_eq!(start_from_label(None, Some("Pitch")), "Pitch");
        assert_eq!(
            start_from_label(Some("Leaf"), Some("Pitch")),
            "Leaf · Pitch"
        );
    }

    #[test]
    fn a_kept_design_system_shows_loading_then_its_name_or_none_once_gone() {
        let list = [system("leaf", "Leaf & Kettle")];
        assert_eq!(ds_shown(None, Some(&list)), None);
        assert_eq!(ds_shown(Some("leaf"), None).as_deref(), Some("Loading…"));
        assert_eq!(
            ds_shown(Some("leaf"), Some(&list)).as_deref(),
            Some("Leaf & Kettle")
        );
        // Deleted since it was picked: the picker says none, so does this.
        assert_eq!(ds_shown(Some("gone"), Some(&list)), None);
    }
}
