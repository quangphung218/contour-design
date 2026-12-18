//! Media (spec 1.5): the library of every image, video and audio file
//! across projects (filter, search, upload, preview, delete, "Chat to
//! design"); generation through the providers the user configured, queued
//! (`/api/media/tasks`) with a live queue; provider keys; and HyperFrames
//! → MP4 for a project.

use super::downloads::download;
use super::icons::{Glyph, icon};
use super::lib_ui::{CardCheck, Modal, PageHead, SearchBox, query_param, size_label, upload};
use super::tasks::{self, Tasks, live};
use super::{ago, api};
use crate::i18n::{T, t, tf};
use leptos::prelude::*;
use leptos_router::hooks::use_navigate;
use od_contracts::{Project, ProjectsResponse};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

/// How often the queue refreshes while tasks are open.
const QUEUE_POLL: Duration = Duration::from_millis(1500);
/// The project that holds library uploads (daemon `LIBRARY_PROJECT_ID`).
const LIBRARY_PROJECT: &str = "media-library";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub project_id: String,
    pub project_name: String,
    pub path: String,
    pub kind: String,
    pub mime: String,
    pub size: u64,
    pub mtime: f64,
    pub uploaded: bool,
}

/// What tells one asset from another in the preview: its project and path.
fn preview_key(a: &Asset) -> String {
    format!("{}\n{}", a.project_id, a.path)
}

impl Asset {
    fn src(&self) -> String {
        format!(
            "/api/projects/{}/raw/{}",
            api::seg(&self.project_id),
            api::file_path(&self.path)
        )
    }

    fn key(&self) -> String {
        format!("{}/{}", self.project_id, self.path)
    }

    /// Where the file came from: "Uploaded" for an upload, "Generated"
    /// for a file Media generated into the library project (the daemon
    /// marks every file there `uploaded`; uploads alone are under
    /// `uploads/`, QA-078), else its project's name.
    fn origin(&self) -> String {
        if self.project_id != LIBRARY_PROJECT {
            self.project_name.clone()
        } else if self.uploaded && self.path.starts_with("uploads/") {
            t(T::Uploaded).to_owned()
        } else {
            t(T::GeneratedAsset).to_owned()
        }
    }

    fn file_name(&self) -> String {
        self.path
            .rsplit('/')
            .next()
            .unwrap_or(&self.path)
            .to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub project_id: String,
    pub status: String,
    pub request: Value,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub error: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Model {
    pub id: String,
    pub label: String,
    pub provider: String,
    pub surface: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Library,
    Generate,
    Queue,
    Providers,
    Mp4,
}

fn kind_glyph(kind: &str) -> Glyph {
    match kind {
        "video" => Glyph::Video,
        "audio" => Glyph::Audio,
        _ => Glyph::Image,
    }
}

fn status_label(status: &str) -> &'static str {
    match status {
        "queued" => t(T::TaskQueued),
        "running" => t(T::RunStateRunning),
        "done" => t(T::TaskDone),
        "canceled" => t(T::RunStateCanceled),
        "interrupted" => t(T::TaskInterrupted),
        _ => t(T::RunStateFailed),
    }
}

/// A failed task's error in words: the provider's message, not its raw
/// body, and for a refused key a way to Providers (QA-077).
fn task_error(raw: &str, on_providers: Callback<()>) -> impl IntoView + use<> {
    let e = crate::media_error::parse(raw);
    let text = match (&e.provider, e.status) {
        (Some(id), Some(status)) => {
            let name = PROVIDERS
                .iter()
                .find(|(pid, ..)| pid == id)
                .map_or(id.as_str(), |(_, name, _)| name);
            let message = if e.message.is_empty() {
                format!("HTTP {status}")
            } else {
                e.message.clone()
            };
            tf(T::MediaProviderError, &[name, &message])
        }
        _ => e.message.clone(),
    };
    view! {
        <p class="error-text small" data-testid="media-task-error">{text}</p>
        {e.key_refused().then(|| view! {
            <button class="btn small" data-testid="media-task-providers" on:click=move |_| on_providers.run(())>
                {icon(Glyph::Settings)}{t(T::SetUpProviders)}
            </button>
        })}
    }
}

/// Aspect ratios the providers accept.
const ASPECTS: [&str; 5] = ["1:1", "16:9", "9:16", "4:3", "3:4"];
/// Video lengths (seconds).
const VIDEO_LENGTHS: [u32; 6] = [3, 5, 8, 10, 15, 30];
/// Audio durations (seconds).
const AUDIO_DURATIONS: [u32; 6] = [5, 10, 15, 30, 60, 120];

#[component]
pub fn MediaPage() -> impl IntoView {
    let screen = Tasks::here();
    let template = query_param("template");
    // `?tab=providers`: Settings and the quick menu send media providers here.
    let tab = RwSignal::new(if template.is_some() {
        Tab::Generate
    } else if query_param("tab").as_deref() == Some("providers") {
        Tab::Providers
    } else {
        Tab::Library
    });
    let assets = RwSignal::new(None::<Vec<Asset>>);
    let tasks = RwSignal::new(Vec::<Task>::new());
    let projects = RwSignal::new(Vec::<Project>::new());
    let error = RwSignal::new(None::<String>);

    let reload_assets = move || {
        screen.spawn(async move {
            match api::get::<Value>("/api/library/assets").await {
                Ok(v) => assets.set(serde_json::from_value(v["assets"].clone()).ok()),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    let reload_tasks = move || {
        screen.spawn(async move {
            if let Ok(v) = api::get::<Value>("/api/media/tasks").await {
                let mut list: Vec<Task> =
                    serde_json::from_value(v["tasks"].clone()).unwrap_or_default();
                list.sort_by_key(|a| std::cmp::Reverse(a.created_at));
                let finished = tasks.with_untracked(|old| {
                    list.iter().any(|n| {
                        n.status == "done" && old.iter().any(|o| o.id == n.id && o.status != "done")
                    })
                });
                tasks.set(list);
                if finished {
                    reload_assets();
                }
            }
        });
    };
    let reload_projects = move || {
        screen.spawn(async move {
            if let Ok(r) = api::get::<ProjectsResponse>("/api/projects").await {
                projects.set(r.projects);
            }
        });
    };
    reload_assets();
    reload_tasks();
    reload_projects();
    // Stops while the window is hidden; shown again, it reads at once (#389).
    super::visible::every_shown(QUEUE_POLL, move || {
        if tasks.with_untracked(|l| {
            l.iter()
                .any(|t| matches!(t.status.as_str(), "queued" | "running"))
        }) {
            reload_tasks();
        }
    })
    .until_cleanup();
    let active = move || {
        tasks.with(|l| {
            l.iter()
                .filter(|t| matches!(t.status.as_str(), "queued" | "running"))
                .count()
        })
    };

    let tab_button = move |k: Tab, label: T, glyph: Glyph, key: &'static str| {
        view! {
            // Generate has no tab (its button is the page's main action):
            // while it shows, Library takes the Tab key into the tabs.
            <button class="seg" role="tab" data-testid=format!("media-tab-{key}") class:active=move || tab.get() == k aria-selected=move || (tab.get() == k).to_string()
                tabindex=move || super::focus::roving(tab.get() == k || (tab.get() == Tab::Generate && k == Tab::Library)) on:click=move |_| tab.set(k)>
                <span class="seg-label">{icon(glyph)}{t(label)}
                    {(k == Tab::Queue).then(|| view! { <Show when=move || { active() > 0 }><span class="badge accent">{active}</span></Show> })}
                </span>
            </button>
        }
    };

    view! {
        <section class="page wide lib-page" data-testid="media-page">
            <PageHead title=T::NavMedia sub=T::MediaPageSub>
                // The one way in to Generate: it has no tab of its own.
                <button class="btn primary" data-testid="media-new" aria-pressed=move || (tab.get() == Tab::Generate).to_string()
                    on:click=move |_| tab.set(Tab::Generate)>{icon(Glyph::Sparkle)}{t(T::GenerateMedia)}</button>
            </PageHead>
            <div class="segmented lib-tabs" role="tablist" on:keydown=move |ev| super::focus::group_keys(&ev, true)>
                {tab_button(Tab::Library, T::Library, Glyph::Grid, "library")}
                {tab_button(Tab::Queue, T::MediaQueue, Glyph::Queue, "queue")}
                {tab_button(Tab::Providers, T::Providers, Glyph::Settings, "providers")}
                {tab_button(Tab::Mp4, T::HyperframesMp4, Glyph::Video, "mp4")}
            </div>
            {move || error.get().map(|e| view! { <p class="error-text" role="alert">{e}</p> })}
            {move || match tab.get() {
                Tab::Library => view! { <LibraryView assets=assets projects=projects on_change=Callback::new(move |()| { reload_assets(); reload_projects(); })/> }.into_any(),
                Tab::Generate => view! {
                    <GenerateView projects=projects template=template.clone()
                        on_queued=Callback::new(move |()| { reload_tasks(); tab.set(Tab::Queue); })
                        on_providers=Callback::new(move |()| tab.set(Tab::Providers))/>
                }.into_any(),
                Tab::Queue => view! {
                    <QueueView tasks=tasks projects=projects on_change=Callback::new(move |()| reload_tasks())
                        on_providers=Callback::new(move |()| tab.set(Tab::Providers))/>
                }.into_any(),
                Tab::Providers => view! { <ProvidersView/> }.into_any(),
                Tab::Mp4 => view! { <Mp4View on_saved=Callback::new(move |()| reload_assets())/> }.into_any(),
            }}
        </section>
    }
}

#[component]
fn LibraryView(
    assets: RwSignal<Option<Vec<Asset>>>,
    projects: RwSignal<Vec<Project>>,
    on_change: Callback<()>,
) -> impl IntoView {
    let screen = Tasks::here();
    let navigate = use_navigate();
    let kind = RwSignal::new(String::new());
    let query = RwSignal::new(String::new());
    let project = RwSignal::new(String::new());
    let selected = RwSignal::new(Vec::<String>::new());
    let preview = RwSignal::new(None::<usize>);
    let chat_prompt = RwSignal::new(String::new());
    let notice = RwSignal::new(None::<Result<String, String>>);
    // A refused Delete in the preview, by the asset's key: said in the
    // preview while it shows that asset, the page notice being behind it.
    let preview_error = RwSignal::new(None::<(String, String)>);
    let upload_ref = NodeRef::<leptos::html::Input>::new();

    let visible = Memo::new(move |_| {
        let k = kind.get();
        let q = query.get().to_lowercase();
        let p = project.get();
        assets.with(|l| {
            l.iter()
                .flatten()
                .filter(|a| k.is_empty() || a.kind == k)
                .filter(|a| p.is_empty() || a.project_id == p)
                .filter(|a| {
                    q.is_empty()
                        || format!("{} {}", a.path, a.project_name)
                            .to_lowercase()
                            .contains(&q)
                })
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let previewed = Memo::new(move |_| {
        let i = preview.get()?;
        visible.with(|l| l.get(i).map(preview_key))
    });
    // Another asset shown (or the preview closed): an error said about the
    // last one goes.
    Effect::new(move |_| {
        // Read, not `track`: a Memo nobody read yet never fires.
        let _ = previewed.get();
        if preview_error.with_untracked(Option::is_some) {
            preview_error.set(None);
        }
    });
    let on_upload = move |ev: web_sys::Event| {
        let files = super::lib_ui::picked_files(&ev);
        if files.is_empty() {
            return;
        }
        screen.spawn(async move {
            match upload::<Value>("/api/library/upload", &files).await {
                Ok(_) => {
                    notice.set(Some(Ok(t(T::AssetsUploaded).to_owned())));
                    on_change.run(());
                }
                Err(e) => notice.set(Some(Err(e))),
            }
        });
    };
    // "Chat to design" in flight: a second press waits for it instead of
    // making a second project (as QA-074).
    let chatting = RwSignal::new(false);
    let chat = move |_| {
        if chatting.get_untracked() {
            return;
        }
        let picks: Vec<Value> = visible.with_untracked(|l| {
            l.iter()
                .filter(|a| selected.with_untracked(|s| s.contains(&a.key())))
                .map(|a| json!({ "projectId": a.project_id, "path": a.path }))
                .collect()
        });
        if picks.is_empty() {
            return;
        }
        let body = json!({ "assets": picks, "prompt": chat_prompt.get_untracked() });
        let navigate = navigate.clone();
        chatting.set(true);
        screen.spawn(async move {
            let res = api::post::<_, Value>("/api/library/chat", &body).await;
            chatting.set(false);
            match res {
                Ok(v) => navigate(
                    &format!(
                        "/projects/{}",
                        v["project"]["id"].as_str().unwrap_or_default()
                    ),
                    Default::default(),
                ),
                Err(e) => notice.set(Some(Err(api::failure(T::ProjectCreateFailed, &e)))),
            }
        });
    };
    let confirm_delete = RwSignal::new(false);
    let delete_selected = Callback::new(move |()| {
        confirm_delete.set(false);
        let picks: Vec<Asset> = visible.with_untracked(|l| {
            l.iter()
                .filter(|a| selected.with_untracked(|s| s.contains(&a.key())))
                .cloned()
                .collect()
        });
        // Every picked asset is deleted, Media left or not; the list and
        // the last error show only while it is there.
        let work = async move {
            let mut failed = None;
            for a in &picks {
                let path = format!(
                    "/api/projects/{}/files/{}",
                    api::seg(&a.project_id),
                    api::file_path(&a.path)
                );
                if let Err(e) = api::delete::<Value>(&path).await {
                    failed = Some(api::failure(T::DeleteFailed, &e));
                }
            }
            failed
        };
        screen.spawn_then(work, move |failed| {
            if let Some(e) = failed {
                notice.set(Some(Err(e)));
            }
            selected.set(Vec::new());
            on_change.run(());
        });
    });
    let toggle = move |key: String| {
        selected.update(|s| {
            if let Some(i) = s.iter().position(|k| *k == key) {
                s.remove(i);
            } else {
                s.push(key);
            }
        })
    };

    view! {
        <div class="lib-toolbar">
            <div class="chips" role="radiogroup" aria-label=t(T::Kind) on:keydown=move |ev| super::focus::group_keys(&ev, true)>
                {[("", T::AllFilter), ("image", T::Images), ("video", T::Videos), ("audio", T::SurfaceAudio)].into_iter().map(|(k, label)| view! {
                    <button class="chip" role="radio" data-testid=format!("media-kind-{}", if k.is_empty() { "all" } else { k })
                        aria-checked=move || (kind.get() == k).to_string() tabindex=move || super::focus::roving(kind.get() == k)
                        on:click=move |_| kind.set(k.to_owned())>{t(label)}</button>
                }).collect_view()}
            </div>
            <SearchBox query=query label=t(T::SearchMedia) testid="media-search"/>
            <select class="select-auto small" aria-label=t(T::ProjectLabel) prop:value=move || project.get() on:change=live(move |ev| project.set(event_target_value(&ev)))>
                <option value="">{t(T::AllProjectsFilter)}</option>
                {move || projects.get().into_iter().map(|p| view! { <option value=p.id.clone()>{p.name.clone()}</option> }).collect_view()}
            </select>
            <span class="spacer"></span>
            <input type="file" class="visually-hidden" tabindex="-1" aria-hidden="true" aria-label=t(T::UploadFiles) multiple accept="image/*,video/*,audio/*" node_ref=upload_ref data-testid="media-upload-input" on:change=live(on_upload)/>
            <button class="btn small" data-testid="media-upload" on:click=move |_| { if let Some(i) = upload_ref.get_untracked() { i.click(); } }>{icon(Glyph::Upload)}{t(T::Upload)}</button>
        </div>
        {move || notice.get().map(|n| match n {
            Ok(m) => view! { <p class="ok-text" role="status" data-testid="media-notice">{icon(Glyph::Check)}{m}</p> }.into_any(),
            Err(e) => view! { <p class="error-text" role="alert" data-testid="media-notice">{e}</p> }.into_any(),
        })}
        <Show when=move || selected.with(|s| !s.is_empty())>
            <div class="card padded selection-bar" data-testid="media-selection">
                <strong>{move || tf(T::SelectedCount, &[&selected.with(Vec::len).to_string()])}</strong>
                <input class="input small grow" data-testid="media-chat-prompt" placeholder=t(T::ChatToDesignPlaceholder)
                    prop:value=move || chat_prompt.get() on:input=live(move |ev| chat_prompt.set(event_target_value(&ev)))/>
                <button class="btn small primary" data-testid="media-chat" disabled=move || chatting.get() on:click=chat.clone()>{icon(Glyph::Chat)}{t(T::ChatToDesign)}</button>
                <button class="btn small ghost danger" data-testid="media-delete" on:click=move |_| confirm_delete.set(true)>{icon(Glyph::Delete)}{t(T::Delete)}</button>
                <button class="btn small ghost" on:click=move |_| selected.set(Vec::new())>{t(T::ClearSelection)}</button>
            </div>
        </Show>
        <Show when=move || confirm_delete.get()>
            <super::lib_ui::ConfirmBar message=tf(T::DeleteAssetsConfirm, &[&selected.with(Vec::len).to_string()]) testid="media-delete-confirm"
                on_confirm=delete_selected on_cancel=Callback::new(move |()| confirm_delete.set(false))/>
        </Show>
        <div class="media-grid" data-testid="media-grid">
            {move || match assets.get() {
                None => (0..8).map(|_| view! { <div class="skeleton media-skeleton"></div> }).collect_view().into_any(),
                Some(_) => {
                    let list = visible.get();
                    if list.is_empty() {
                        return view! {
                            <div class="empty-state">
                                <span class="empty-icon">{icon(Glyph::Image)}</span>
                                <strong>{t(T::MediaEmptyTitle)}</strong>
                                <p>{t(T::MediaEmptyBody)}</p>
                            </div>
                        }.into_any();
                    }
                    list.into_iter().enumerate().map(|(i, a)| {
                        let key = a.key();
                        let key_sel = key.clone();
                        let is_sel = move || selected.with(|s| s.contains(&key_sel));
                        let is_sel2 = is_sel.clone();
                        let src = a.src();
                        let thumb = match a.kind.as_str() {
                            "image" => view! { <img src=src.clone() alt=a.file_name() loading="lazy"/> }.into_any(),
                            "video" => view! { <video src=src.clone() preload="metadata" muted=true></video> }.into_any(),
                            _ => view! { <span class="media-audio-thumb">{icon(Glyph::Audio)}</span> }.into_any(),
                        };
                        view! {
                            <figure class="media-card" class:selected=is_sel data-testid="media-card" data-kind=a.kind.clone() data-path=a.path.clone()>
                                <button class="media-thumb" aria-label=a.file_name() on:click=move |_| preview.set(Some(i))>{thumb}</button>
                                <CardCheck label=t(T::SelectItem) testid="media-select" checked=Signal::derive(is_sel2)
                                    shown=Signal::derive(move || selected.with(|s| !s.is_empty()))
                                    on_toggle=Callback::new(move |()| toggle(key.clone()))/>
                                <figcaption>
                                    <span class="media-name">{icon(kind_glyph(&a.kind))}<span class="truncate" title=a.file_name()>{a.file_name()}</span></span>
                                    <span class="subtle small">{a.origin()}" · "{size_label(a.size)}</span>
                                </figcaption>
                            </figure>
                        }
                    }).collect_view().into_any()
                }
            }}
        </div>
        {move || preview.get().and_then(|i| visible.with(|l| l.get(i).cloned())).map(|a| {
            let count = visible.with(Vec::len);
            let i = preview.get_untracked().unwrap_or(0);
            view! { <AssetPreview asset=a index=i count=count preview=preview on_change=on_change library=screen notice=notice error=preview_error previewed=previewed/> }
        })}
    }
}

#[component]
fn AssetPreview(
    asset: Asset,
    index: usize,
    count: usize,
    preview: RwSignal<Option<usize>>,
    on_change: Callback<()>,
    /// The library's tasks: a delete only updates the library, and the
    /// preview may be closed or moved on meanwhile.
    library: Tasks,
    /// The library's notice, where a failed delete says why (#442) once
    /// the preview no longer shows the asset.
    notice: RwSignal<Option<Result<String, String>>>,
    /// The preview's own error line, by asset key (`preview_key`).
    error: RwSignal<Option<(String, String)>>,
    /// The key of the asset the preview shows now, if open.
    previewed: Memo<Option<String>>,
) -> impl IntoView {
    let key = preview_key(&asset);
    let shown_error = {
        let key = key.clone();
        move || {
            error.with(|e| {
                e.as_ref()
                    .filter(|(k, _)| *k == key)
                    .map(|(_, m)| m.clone())
            })
        }
    };
    let open_page = super::leave_guard::use_open_after_click();
    let src = asset.src();
    let stage = match asset.kind.as_str() {
        "image" => view! { <img class="media-stage" src=src.clone() alt=asset.file_name()/> }.into_any(),
        "video" => view! { <video class="media-stage" src=src.clone() controls=true></video> }.into_any(),
        _ => view! { <audio class="media-audio" data-testid="media-audio" src=src.clone() controls=true></audio> }.into_any(),
    };
    let pid = asset.project_id.clone();
    let open_project = move |_| open_page(&format!("/projects/{}", api::seg(&pid)));
    let dl = {
        let src = src.clone();
        let name = asset.file_name();
        let mime = asset.mime.clone();
        move |_| {
            let src = src.clone();
            let name = name.clone();
            let mime = mime.clone();
            // No signal touched: the download goes on if the preview closes.
            tasks::detached(async move {
                if let Ok(bytes) = api::get_bytes(&src).await {
                    let _ = download(&bytes, &name, &mime);
                }
            });
        }
    };
    let remove = {
        let a = asset.clone();
        let key = key.clone();
        move |_| {
            let key = key.clone();
            error.set(None);
            let path = format!(
                "/api/projects/{}/files/{}",
                api::seg(&a.project_id),
                api::file_path(&a.path)
            );
            library.spawn(async move {
                match api::delete::<Value>(&path).await {
                    // Gone already (404) is what was wanted.
                    Err(e) if e.status != 404 => {
                        let text = api::failure(T::DeleteFailed, &e);
                        // Closed or moved on meanwhile: the page says it.
                        let showing = previewed
                            .try_get_untracked()
                            .flatten()
                            .is_some_and(|k| k == key);
                        if showing {
                            error.set(Some((key, text)));
                        } else {
                            notice.set(Some(Err(text)));
                        }
                    }
                    _ => {
                        preview.set(None);
                        on_change.run(());
                    }
                }
            });
        }
    };
    let keydown = move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
        "ArrowRight" if index + 1 < count => preview.set(Some(index + 1)),
        "ArrowLeft" if index > 0 => preview.set(Some(index - 1)),
        _ => {}
    };
    // Outside `view!`: a `>` in an attribute there can end the tag.
    let at_end = index + 1 >= count;
    view! {
        <div on:keydown=keydown>
            <Modal title=asset.file_name() subtitle=asset.project_name.clone() glyph=kind_glyph(&asset.kind) wide=true testid="media-preview" on_close=Callback::new(move |()| preview.set(None))>
                <div class="dialog-body media-preview-body">
                    {stage}
                    <p class="subtle small">{asset.mime.clone()}" · "{size_label(asset.size)}" · "{ago(asset.mtime as i64)}</p>
                    {move || shown_error().map(|e| view! { <p class="error-text" role="alert" data-testid="media-preview-error">{e}</p> })}
                </div>
                <div class="dialog-foot">
                    <button class="icon-btn" aria-label=t(T::Previous) disabled=index == 0 on:click=move |_| preview.set(Some(index.saturating_sub(1)))>{icon(Glyph::ChevronLeft)}</button>
                    <button class="icon-btn" aria-label=t(T::Next) disabled=at_end on:click=move |_| preview.set(Some(index + 1))>{icon(Glyph::ChevronRight)}</button>
                    <span class="spacer"></span>
                    <button class="btn ghost danger" on:click=remove>{icon(Glyph::Delete)}{t(T::Delete)}</button>
                    <button class="btn" on:click=dl>{icon(Glyph::Download)}{t(T::Download)}</button>
                    <button class="btn primary" on:click=open_project>{icon(Glyph::Projects)}{t(T::OpenProject)}</button>
                </div>
            </Modal>
        </div>
    }
}

#[component]
fn GenerateView(
    projects: RwSignal<Vec<Project>>,
    template: Option<String>,
    on_queued: Callback<()>,
    on_providers: Callback<()>,
) -> impl IntoView {
    let screen = Tasks::here();
    let models = RwSignal::new(Vec::<Model>::new());
    let configured = RwSignal::new(Vec::<String>::new());
    let surface = RwSignal::new("image".to_owned());
    let model = RwSignal::new(String::new());
    let prompt = RwSignal::new(String::new());
    let aspect = RwSignal::new("1:1".to_owned());
    let length = RwSignal::new(5u32);
    let duration = RwSignal::new(10u32);
    let voice = RwSignal::new(String::new());
    let target = RwSignal::new(LIBRARY_PROJECT.to_owned());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    screen.spawn(async move {
        if let Ok(v) = api::get::<Value>("/api/media/models").await {
            models.set(serde_json::from_value(v["models"].clone()).unwrap_or_default());
            configured.set(
                v["providers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p["configured"] == true)
                    .filter_map(|p| p["id"].as_str().map(str::to_owned))
                    .collect(),
            );
        }
        if let Some((sf, id)) = template.as_deref().and_then(|t| t.split_once('/')) {
            let path = format!("/api/prompt-templates/{}/{}", api::seg(sf), api::seg(id));
            if let Ok(v) = api::get::<Value>(&path).await {
                let tpl = &v["promptTemplate"];
                surface.set(sf.to_owned());
                prompt.set(tpl["prompt"].as_str().unwrap_or_default().to_owned());
                if let Some(a) = tpl["aspect"].as_str() {
                    aspect.set(a.to_owned());
                }
                if let Some(m) = tpl["model"].as_str() {
                    model.set(m.to_owned());
                }
            }
        }
    });
    // Keep the model on one of the surface's models.
    Effect::new(move |_| {
        let sf = surface.get();
        let list = models.get();
        let current = model.get_untracked();
        if !list.iter().any(|m| m.surface == sf && m.id == current) {
            let pick = list
                .iter()
                .filter(|m| m.surface == sf)
                .find(|m| configured.with_untracked(|c| c.contains(&m.provider)))
                .or_else(|| list.iter().find(|m| m.surface == sf));
            if let Some(m) = pick {
                model.set(m.id.clone());
            }
        }
    });
    let provider_ready = move || {
        let id = model.get();
        models
            .with(|l| l.iter().find(|m| m.id == id).map(|m| m.provider.clone()))
            .is_some_and(|p| configured.with(|c| c.contains(&p)))
    };

    let submit = move |_| {
        let sf = surface.get_untracked();
        let mut body = json!({ "surface": sf, "model": model.get_untracked(), "prompt": prompt.get_untracked() });
        match sf.as_str() {
            "image" => body["aspect"] = json!(aspect.get_untracked()),
            "video" => {
                body["aspect"] = json!(aspect.get_untracked());
                body["length"] = json!(length.get_untracked());
            }
            _ => {
                body["duration"] = json!(duration.get_untracked());
                if !voice.with_untracked(|v| v.trim().is_empty()) {
                    body["voice"] = json!(voice.get_untracked().trim());
                }
            }
        }
        let pid = target.get_untracked();
        busy.set(true);
        // The request goes through even if Media is left meanwhile; only
        // the form's state waits for the screen.
        let work = async move {
            // The library project may not exist yet: uploading nothing would
            // fail, so ensure it through a tiny create-if-missing call.
            if pid == LIBRARY_PROJECT
                && api::get::<Value>(&format!("/api/projects/{LIBRARY_PROJECT}"))
                    .await
                    .is_err()
            {
                let _ = api::post::<_, Value>(
                    "/api/projects",
                    &json!({ "id": LIBRARY_PROJECT, "name": t(T::MediaLibraryProject) }),
                )
                .await;
            }
            api::post::<_, Value>(
                &format!("/api/projects/{}/media/tasks", api::seg(&pid)),
                &body,
            )
            .await
        };
        screen.spawn_then(work, move |res| {
            match res {
                Ok(_) => on_queued.run(()),
                Err(e) => error.set(Some(api::failure(T::MediaQueueFailed, &e))),
            }
            busy.set(false);
        });
    };

    view! {
        <div class="media-generate card padded" data-testid="media-generate">
            <div class="segmented" role="group" aria-label=t(T::Kind)>
                {[("image", T::Image, Glyph::Image), ("video", T::Video, Glyph::Video), ("audio", T::SurfaceAudio, Glyph::Audio)].into_iter().map(|(k, label, glyph)| view! {
                    <button class="seg" data-testid=format!("gen-surface-{k}") aria-pressed=move || (surface.get() == k).to_string() on:click=move |_| surface.set(k.to_owned())>{icon(glyph)}{t(label)}</button>
                }).collect_view()}
            </div>
            <label class="field">
                <span>{t(T::Prompt)}</span>
                <textarea class="input" rows="5" data-testid="gen-prompt" placeholder=t(T::MediaPromptPlaceholder)
                    prop:value=move || prompt.get() on:input=live(move |ev| prompt.set(event_target_value(&ev)))></textarea>
            </label>
            <div class="gen-options">
                <label class="field">
                    <span>{t(T::Model)}</span>
                    <select class="input" data-testid="gen-model" prop:value=move || model.get() on:change=live(move |ev| model.set(event_target_value(&ev)))>
                        {move || {
                            let sf = surface.get();
                            models.get().into_iter().filter(|m| m.surface == sf).map(|m| {
                                let ok = configured.with(|c| c.contains(&m.provider));
                                let label = if ok { format!("{} · {}", m.label, m.provider) } else { format!("{} · {} ({})", m.label, m.provider, t(T::NoKey)) };
                                view! { <option value=m.id.clone()>{label}</option> }
                            }).collect_view()
                        }}
                    </select>
                </label>
                <Show when=move || surface.get() != "audio">
                    <label class="field">
                        <span>{t(T::Ratio)}</span>
                        <select class="input" data-testid="gen-aspect" prop:value=move || aspect.get() on:change=live(move |ev| aspect.set(event_target_value(&ev)))>
                            {ASPECTS.into_iter().map(|a| view! { <option value=a>{a}</option> }).collect_view()}
                        </select>
                    </label>
                </Show>
                <Show when=move || surface.get() == "video">
                    <label class="field">
                        <span>{t(T::Duration)}</span>
                        <select class="input" prop:value=move || length.get().to_string() on:change=live(move |ev| length.set(event_target_value(&ev).parse().unwrap_or(5)))>
                            {VIDEO_LENGTHS.into_iter().map(|s| view! { <option value=s.to_string()>{tf(T::Seconds, &[&s.to_string()])}</option> }).collect_view()}
                        </select>
                    </label>
                </Show>
                <Show when=move || surface.get() == "audio">
                    <label class="field">
                        <span>{t(T::Duration)}</span>
                        <select class="input" prop:value=move || duration.get().to_string() on:change=live(move |ev| duration.set(event_target_value(&ev).parse().unwrap_or(10)))>
                            {AUDIO_DURATIONS.into_iter().map(|s| view! { <option value=s.to_string()>{tf(T::Seconds, &[&s.to_string()])}</option> }).collect_view()}
                        </select>
                    </label>
                    <label class="field">
                        <span>{t(T::Voice)}</span>
                        <input class="input" placeholder=t(T::VoicePlaceholder) prop:value=move || voice.get() on:input=live(move |ev| voice.set(event_target_value(&ev)))/>
                    </label>
                </Show>
                <label class="field">
                    <span>{t(T::SaveTo)}</span>
                    <select class="input" data-testid="gen-target" prop:value=move || target.get() on:change=live(move |ev| target.set(event_target_value(&ev)))>
                        <option value=LIBRARY_PROJECT>{t(T::MediaLibraryProject)}</option>
                        {move || projects.get().into_iter().filter(|p| p.id != LIBRARY_PROJECT).map(|p| view! { <option value=p.id.clone()>{p.name.clone()}</option> }).collect_view()}
                    </select>
                </label>
            </div>
            <Show when=move || !provider_ready() && !models.with(Vec::is_empty)>
                <p class="callout" data-testid="gen-no-key">{icon(Glyph::Info)}{t(T::ProviderNeedsKey)}
                    <button class="btn small" data-testid="gen-set-up-providers" on:click=move |_| on_providers.run(())>{icon(Glyph::Settings)}{t(T::SetUpProviders)}</button>
                </p>
            </Show>
            {move || error.get().map(|e| view! { <p class="error-text" role="alert" data-testid="gen-error">{e}</p> })}
            <div class="row end">
                <button class="btn primary" data-testid="gen-submit" disabled=move || busy.get() || prompt.with(|p| p.trim().is_empty()) || model.with(String::is_empty) on:click=submit>
                    {icon(Glyph::Sparkle)}{t(T::AddToQueue)}
                </button>
            </div>
        </div>
    }
}

#[component]
fn QueueView(
    tasks: RwSignal<Vec<Task>>,
    projects: RwSignal<Vec<Project>>,
    on_change: Callback<()>,
    on_providers: Callback<()>,
) -> impl IntoView {
    let screen = Tasks::here();
    // A cancel the daemon refused (#442); kept here, as the rows are
    // rebuilt on every refresh.
    let failure = RwSignal::new(None::<String>);
    let project_name = move |id: &str| {
        projects.with(|l| {
            l.iter()
                .find(|p| p.id == id)
                .map_or_else(|| id.to_owned(), |p| p.name.clone())
        })
    };
    view! {
        {move || failure.get().map(|e| view! { <p class="error-text" role="alert" data-testid="media-queue-error">{e}</p> })}
        <ul class="task-list" data-testid="media-queue">
            {move || {
                let list = tasks.get();
                if list.is_empty() {
                    return view! {
                        <li class="empty-state compact">
                            <span class="empty-icon">{icon(Glyph::Queue)}</span>
                            <p>{t(T::QueueEmpty)}</p>
                        </li>
                    }.into_any();
                }
                list.into_iter().map(|task| {
                    let id = task.id.clone();
                    let open = matches!(task.status.as_str(), "queued" | "running");
                    let file = task.result.as_ref().and_then(|r| r["name"].as_str()).map(str::to_owned);
                    let surface = task.request["surface"].as_str().unwrap_or("image").to_owned();
                    let state = format!("badge run-state {}", match task.status.as_str() { "done" => "succeeded", "queued" => "running", s => s });
                    let raw = file.as_ref().map(|f| format!("/api/projects/{}/raw/{}", api::seg(&task.project_id), api::file_path(f)));
                    view! {
                        <li class="card task-row" data-testid="media-task" data-status=task.status.clone()>
                            <span class="routine-icon">{icon(kind_glyph(&surface))}</span>
                            <div class="grow">
                                <p class="task-prompt">{task.request["prompt"].as_str().unwrap_or_default().to_owned()}</p>
                                <p class="subtle small">{task.request["model"].as_str().unwrap_or_default().to_owned()}" · "{project_name(&task.project_id)}" · "{ago(task.created_at)}</p>
                                {task.error.as_deref().map(|e| task_error(e, on_providers))}
                                {raw.filter(|_| surface == "audio").map(|src| view! { <audio src=src controls=true class="media-audio"></audio> })}
                            </div>
                            <span class=state>{status_label(&task.status)}</span>
                            {open.then(|| view! {
                                <button class="btn small ghost" data-testid="media-task-cancel" on:click=move |_| {
                                    let id = id.clone();
                                    screen.spawn(async move {
                                        // A refused cancel says so: the task still runs (#442).
                                        if let Err(e) = api::post::<_, Value>(&format!("/api/media/tasks/{}/cancel", api::seg(&id)), &json!({})).await {
                                            failure.set(Some(api::failure(T::StopFailed, &e)));
                                        } else {
                                            failure.set(None);
                                        }
                                        on_change.run(());
                                    });
                                }>{icon(Glyph::Stop)}{t(T::Cancel)}</button>
                            })}
                        </li>
                    }
                }).collect_view().into_any()
            }}
        </ul>
    }
}

/// Provider display names and default base URLs, as the daemon's
/// `od_media::Provider::ALL` (a save sends every one: `PUT
/// /api/media/config` replaces the stored map of these; a retired
/// provider's stored entry is kept by the daemon).
pub const PROVIDERS: [(&str, &str, &str); 4] = [
    ("openai", "OpenAI", "https://api.openai.com/v1"),
    ("fal", "fal.ai", "https://queue.fal.run"),
    ("elevenlabs", "ElevenLabs", "https://api.elevenlabs.io"),
    ("minimax", "MiniMax", "https://api.minimaxi.chat/v1"),
];

/// `keyDropped` of a `PUT /api/media/config` response: providers whose
/// saved key the daemon dropped because their base URL changed (QA-069).
#[must_use]
pub fn key_dropped(v: &Value) -> Vec<String> {
    v["keyDropped"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Display names of provider ids, in [`PROVIDERS`] order.
#[must_use]
pub fn provider_names(ids: &[String]) -> String {
    PROVIDERS
        .iter()
        .filter(|(id, _, _)| ids.iter().any(|i| i == id))
        .map(|(_, name, _)| *name)
        .collect::<Vec<_>>()
        .join(", ")
}

#[component]
fn ProvidersView() -> impl IntoView {
    let screen = Tasks::here();
    let config = RwSignal::new(None::<Value>);
    let keys = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let urls = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let models = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let status = RwSignal::new(None::<Result<(), String>>);
    // Providers whose saved key the daemon dropped on the last save.
    let dropped = RwSignal::new(Vec::<String>::new());
    let load = move || {
        screen.spawn(async move {
            if let Ok(v) = api::get::<Value>("/api/media/config").await {
                // Keep what was typed before the config arrived.
                for (field, key) in [(urls, "baseUrl"), (models, "model")] {
                    field.update(|u| {
                        for (id, _, _) in PROVIDERS {
                            u.entry(id.to_owned()).or_insert_with(|| {
                                v["providers"][id][key]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_owned()
                            });
                        }
                    });
                }
                config.set(Some(v));
            }
        });
    };
    load();
    // `clear`: a provider left out of the map (Clear): its key, URL and
    // model go.
    let save = move |clear: Option<&'static str>| {
        let mut providers = serde_json::Map::new();
        for (id, _, _) in PROVIDERS {
            if clear == Some(id) {
                continue;
            }
            let key = keys.with_untracked(|k| k.get(id).cloned().unwrap_or_default());
            let url = urls.with_untracked(|u| u.get(id).cloned().unwrap_or_default());
            let model = models.with_untracked(|m| m.get(id).cloned().unwrap_or_default());
            providers.insert(id.to_owned(), json!({ "apiKey": key, "preserveApiKey": key.is_empty(), "baseUrl": url, "model": model }));
        }
        let body = json!({ "providers": providers });
        screen.spawn(async move {
            match api::put::<_, Value>("/api/media/config", &body).await {
                Ok(v) => {
                    keys.set(Default::default());
                    if let Some(id) = clear {
                        urls.update(|u| {
                            u.insert(id.to_owned(), String::new());
                        });
                        models.update(|m| {
                            m.insert(id.to_owned(), String::new());
                        });
                    }
                    dropped.set(key_dropped(&v));
                    config.set(Some(v));
                    status.set(Some(Ok(())));
                }
                Err(e) => status.set(Some(Err(api::failure(T::MdSaveFailed, &e)))),
            }
        });
    };
    view! {
        <div class="providers" data-testid="media-providers">
            <p class="muted">{t(T::ProvidersHint)}</p>
            {PROVIDERS.into_iter().map(|(id, name, default_url)| {
                let configured = move || config.with(|c| c.as_ref().is_some_and(|c| c["providers"][id]["configured"] == true));
                let tail = move || config.with(|c| c.as_ref().and_then(|c| c["providers"][id]["apiKeyTail"].as_str().map(str::to_owned)).unwrap_or_default());
                let from_env = move || config.with(|c| c.as_ref().is_some_and(|c| c["providers"][id]["source"] == "env"));
                view! {
                    <section class="card padded provider-card" data-testid=format!("provider-{id}")>
                        <div class="row">
                            <h2 class="grow">{name}</h2>
                            {move || if configured() {
                                view! { <span class="badge success" data-testid=format!("provider-configured-{id}")>{if from_env() { t(T::KeyFromEnv).to_owned() } else { tf(T::KeySaved, &[&tail()]) }}</span> }.into_any()
                            } else {
                                view! { <span class="badge outline">{t(T::NoKey)}</span> }.into_any()
                            }}
                            <button class="btn small ghost danger" data-testid=format!("provider-clear-{id}") on:click=move |_| save(Some(id))>{t(T::ClearConfiguration)}</button>
                        </div>
                        <div class="gen-options">
                            <label class="field">
                                <span>{t(T::ApiKey)}</span>
                                <input class="input mono" type="password" autocomplete="off" data-testid=format!("provider-key-{id}") placeholder=t(T::ApiKeyPlaceholder)
                                    prop:value=move || keys.with(|k| k.get(id).cloned().unwrap_or_default())
                                    on:input=live(move |ev| { let v = event_target_value(&ev); keys.update(|k| { k.insert(id.to_owned(), v); }); })/>
                                {move || dropped.with(|d| d.iter().any(|d| d == id)).then(|| view! {
                                    <span class="error-text small" role="alert" data-testid=format!("provider-key-dropped-{id}")>{t(T::KeyDroppedNewUrl)}</span>
                                })}
                            </label>
                            <label class="field">
                                <span>{t(T::BaseUrl)}</span>
                                <input class="input mono" data-testid=format!("provider-url-{id}") placeholder=default_url
                                    prop:value=move || urls.with(|u| u.get(id).cloned().unwrap_or_default())
                                    on:input=live(move |ev| { let v = event_target_value(&ev); urls.update(|u| { u.insert(id.to_owned(), v); }); })/>
                            </label>
                            <label class="field">
                                <span>{t(T::Model)}</span>
                                <input class="input mono" data-testid=format!("provider-model-{id}") placeholder=t(T::ProviderDefault)
                                    prop:value=move || models.with(|m| m.get(id).cloned().unwrap_or_default())
                                    on:input=live(move |ev| { let v = event_target_value(&ev); models.update(|m| { m.insert(id.to_owned(), v); }); })/>
                            </label>
                        </div>
                    </section>
                }
            }).collect_view()}
            <div class="save-bar">
                {move || match status.get() {
                    Some(Ok(())) if dropped.with(|d| !d.is_empty()) => view! {
                        <span class="error-text save-status" role="alert" data-testid="providers-key-dropped">{icon(Glyph::Warning)}{tf(T::SavedKeyDropped, &[&dropped.with(|d| provider_names(d))])}</span>
                    }.into_any(),
                    Some(Ok(())) => view! { <span class="ok-text save-status" data-testid="providers-saved">{icon(Glyph::Check)}{t(T::Saved)}</span> }.into_any(),
                    Some(Err(e)) => view! { <span class="error-text">{e}</span> }.into_any(),
                    None => ().into_any(),
                }}
                <button class="btn primary" data-testid="providers-save" on:click=move |_| save(None)>{t(T::Save)}</button>
            </div>
        </div>
    }
}

/// A project Media ▸ MP4 can render, and the composition it renders
/// (`GET /api/media/motion-projects`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MotionProject {
    id: String,
    name: String,
    file_name: String,
}

#[derive(Debug, Deserialize)]
struct MotionProjects {
    projects: Vec<MotionProject>,
}

#[component]
fn Mp4View(on_saved: Callback<()>) -> impl IntoView {
    let screen = Tasks::here();
    // Only motion projects: a plain page has no film to render. `None`
    // while loading.
    let films = RwSignal::new(None::<Result<Vec<MotionProject>, String>>);
    screen.spawn_then(
        api::get::<MotionProjects>("/api/media/motion-projects"),
        move |res| {
            films.set(Some(
                res.map(|r| r.projects)
                    .map_err(|e| api::failure(T::Mp4ProjectsFailed, &e)),
            ));
        },
    );
    let project = RwSignal::new(String::new());
    let fps = RwSignal::new(30u32);
    let busy = RwSignal::new(false);
    let status = RwSignal::new(None::<Result<String, String>>);
    let render = move |_| {
        let pid = project.get_untracked();
        let Some(file) = films.with_untracked(|f| {
            f.as_ref()
                .and_then(|l| l.as_ref().ok())
                .and_then(|l| l.iter().find(|p| p.id == pid))
                .map(|p| p.file_name.clone())
        }) else {
            return;
        };
        busy.set(true);
        status.set(None);
        let body = json!({ "fileName": file, "fps": fps.get_untracked(), "output": "media/hyperframes.mp4" });
        // The export is counted even if Media is left during the render.
        let work = async move {
            let base = format!("/api/projects/{}", api::seg(&pid));
            let res = api::post::<_, Value>(&format!("{base}/export/mp4"), &body).await;
            if res.is_ok() {
                super::downloads::mark_exported(&base).await;
            }
            res
        };
        screen.spawn_then(work, move |res| {
            match res {
                Ok(v) => {
                    let saved = tf(
                        T::Mp4Saved,
                        &[v["file"]["name"]
                            .as_str()
                            .unwrap_or("media/hyperframes.mp4")],
                    );
                    let note = super::downloads::audio_note(v["audioTracks"].as_u64());
                    // "Saved media/x.mp4 · 1 audio track."
                    // Keep the locale's own full stop ("." or "。").
                    let (head, stop) = match saved.chars().last() {
                        Some(c @ ('.' | '。')) => {
                            (&saved[..saved.len() - c.len_utf8()], c.to_string())
                        }
                        _ => (saved.as_str(), String::new()),
                    };
                    status.set(Some(Ok(format!("{head}{note}{stop}"))));
                    on_saved.run(());
                }
                Err(e) => status.set(Some(Err(api::failure_with_ref(T::ExportFailed, &e)))),
            }
            busy.set(false);
        });
    };
    view! {
        <div class="card padded media-generate" data-testid="media-mp4">
            <p class="muted">{t(T::Mp4Hint)}</p>
            {move || films.with(|f| match f {
                None => view! { <span class="spinner"></span> }.into_any(),
                Some(Err(e)) => view! { <p class="error-text" role="alert">{e.clone()}</p> }.into_any(),
                Some(Ok(l)) if l.is_empty() => view! { <p data-testid="mp4-empty">{t(T::Mp4NoMotionProjects)}</p> }.into_any(),
                Some(Ok(_)) => ().into_any(),
            })}
            <Show when=move || films.with(|f| matches!(f, Some(Ok(l)) if !l.is_empty()))>
            <div class="gen-options">
                <label class="field">
                    <span>{t(T::ProjectLabel)}</span>
                    <select class="input" data-testid="mp4-project" prop:value=move || project.get() on:change=live(move |ev| project.set(event_target_value(&ev)))>
                        <option value="">{t(T::ChooseProject)}</option>
                        {move || films.with(|f| match f {
                            Some(Ok(l)) => l.iter().map(|p| view! { <option value=p.id.clone()>{p.name.clone()}</option> }).collect_view().into_any(),
                            _ => ().into_any(),
                        })}
                    </select>
                </label>
                <label class="field">
                    <span>{t(T::FramesPerSecond)}</span>
                    <select class="input" prop:value=move || fps.get().to_string() on:change=live(move |ev| fps.set(event_target_value(&ev).parse().unwrap_or(30)))>
                        {[24u32, 30, 60].into_iter().map(|f| view! { <option value=f.to_string()>{f}</option> }).collect_view()}
                    </select>
                </label>
            </div>
            {move || status.get().map(|s| match s {
                Ok(m) => view! { <p class="ok-text" role="status" data-testid="mp4-status">{icon(Glyph::Check)}{m}</p> }.into_any(),
                Err(e) => view! { <p class="error-text" role="alert" data-testid="mp4-status">{e}</p> }.into_any(),
            })}
            <div class="row end">
                <button class="btn primary" data-testid="mp4-render" disabled=move || busy.get() || project.with(String::is_empty) on:click=render>
                    {move || if busy.get() { view! { <span class="spinner on-accent"></span> }.into_any() } else { icon(Glyph::Video).into_any() }}
                    {t(T::RenderMp4)}
                </button>
            </div>
            </Show>
        </div>
    }
}
