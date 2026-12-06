//! File version history (spec 1.2): list the versions of the previewed HTML
//! file by source (AI, manual, restore), view one, restore it.

use super::compare::{Comparing, compare_pair, toggle_pick};
use super::file_state::ReadState;
use super::icons::{Glyph, icon};
use super::studio::{StudioCtx, ViewedVersion, is_html_path};
use super::tasks::{Tasks, live};
use super::{ago, api};
use crate::i18n::{T, t, tf};
use leptos::prelude::*;
use od_contracts::{
    FileVersion, FileVersionsResponse, RestoreVersionRequest, RestoreVersionResponse,
    VersionContentResponse, VersionSource,
};

fn source_label(s: VersionSource) -> &'static str {
    match s {
        VersionSource::Ai => t(T::SourceAi),
        VersionSource::Manual => t(T::SourceManual),
        VersionSource::Restore => t(T::SourceRestore),
        VersionSource::Sync => t(T::SourceSync),
    }
}

/// What a version did, under its number: a manual one's label (what it
/// changed, on which slide), a restore's "Restore v{n}" (`list` holds the
/// version it came from). `None` for a version its prompt tells.
fn version_note(v: &FileVersion, list: &[FileVersion]) -> Option<String> {
    match v.source {
        // The store's default ("Version 3") says nothing the number does not.
        VersionSource::Manual => Some(v.label.clone())
            .filter(|l| !l.trim().is_empty() && *l != format!("Version {}", v.version)),
        VersionSource::Restore => {
            let from = v.restore_from_version_id.as_deref()?;
            let n = list.iter().find(|o| o.id == from)?.version;
            Some(tf(T::RestoreOf, &[&n.to_string()]))
        }
        VersionSource::Ai | VersionSource::Sync => None,
    }
}

pub(super) fn versions_url(ctx: StudioCtx, path: &str) -> String {
    format!("{}/files/{}/versions", ctx.base(), api::file_path(path))
}

/// Restores version `id` of `path` (the file the version is of, never
/// another file picked since): the list, the bar over a version on view
/// and the compare view all go through here, so they write and answer
/// alike. The Studio's task: a restore asked for shows even if the panel
/// or the compare view closes.
pub(super) fn restore_version(ctx: StudioCtx, path: String, id: String) {
    ctx.tasks.spawn(async move {
        let url = format!("{}/{}/restore", versions_url(ctx, &path), api::seg(&id));
        match api::post::<_, RestoreVersionResponse>(&url, &RestoreVersionRequest::default()).await
        {
            Ok(r) => {
                // "Saved to … as v…" names the version the restore wrote.
                ctx.tools.saved(&r.file.path, r.version.version);
                ctx.back_to_live();
                ctx.reload_preview();
                // A restore of another slide order moved the comments.
                ctx.reload_comments();
            }
            Err(e) => ctx.notice.set(Some(ctx.failed_to(T::RestoreFailed, &e))),
        }
    });
}

#[component]
pub fn VersionsPanel(ctx: StudioCtx) -> impl IntoView {
    let versions = RwSignal::new(ReadState::<Vec<FileVersion>>::default());
    let tasks = Tasks::here();
    // Each load's number: an answer that comes back after a newer load
    // started (another file picked, its content changed) is dropped.
    let seq = StoredValue::new(0u64);
    let reload = move || {
        seq.update_value(|n| *n += 1);
        let mine = seq.get_value();
        let Some(path) = ctx.active_untracked().filter(|p| is_html_path(p)) else {
            versions.update(|v| v.read(Ok(Vec::new())));
            return;
        };
        versions.update(ReadState::retry);
        tasks.spawn(async move {
            let res = api::get::<FileVersionsResponse>(&versions_url(ctx, &path))
                .await
                .map(|r| {
                    let mut list = r.versions;
                    list.sort_by_key(|a| std::cmp::Reverse(a.version));
                    list
                })
                .map_err(|e| ctx.failed(&e));
            if seq.try_get_value() == Some(mine) {
                versions.update(|v| v.read(res));
            }
        });
    };
    // The versions picked to compare, by id, in the order picked.
    let picked = RwSignal::new(Vec::<String>::new());
    // Refresh when the file or its content changes; another file's list
    // (and what was picked in it) is not kept.
    Effect::new(move |shown: Option<Option<String>>| {
        let active = ctx.active();
        ctx.preview_rev.track();
        if shown.is_some_and(|s| s != active) {
            versions.set(ReadState::default());
            picked.set(Vec::new());
        }
        reload();
        active
    });
    on_cleanup(move || ctx.back_to_live());

    // Each View's number: only the last one shows.
    let viewed = StoredValue::new(0u64);
    let view_version = move |v: FileVersion| {
        let Some(path) = ctx.active_untracked() else {
            return;
        };
        viewed.update_value(|n| *n += 1);
        let mine = (seq.get_value(), viewed.get_value());
        // The panel's: closed, it shows no version any more.
        tasks.spawn(async move {
            let url = format!("{}/{}", versions_url(ctx, &path), api::seg(&v.id));
            let res = api::get::<VersionContentResponse>(&url).await;
            // Another file picked (or its content changed) meanwhile: the
            // panel stays, so this version would show over the new file and
            // Restore would post it against that file (QA-089). Another View
            // since: that one shows.
            if (seq.get_value(), viewed.get_value()) != mine {
                return;
            }
            match res {
                Ok(r) => ctx.view(ViewedVersion {
                    path,
                    id: v.id,
                    version: v.version,
                    content: r.content,
                }),
                Err(e) => ctx
                    .notice
                    .set(Some(ctx.failed_to(T::VersionOpenFailed, &e))),
            }
        });
    };
    // `path`: the file the version is of, never another file picked since.
    let restore = move |path: String, id: String| restore_version(ctx, path, id);

    let pair = Memo::new(move |_| {
        versions.with(|v| {
            v.value()
                .and_then(|list| picked.with(|p| compare_pair(p, list)))
        })
    });
    let compare = move |_| {
        if let (Some((a, b)), Some(path)) = (pair.get_untracked(), ctx.active_untracked()) {
            ctx.comparing.set(Some(Comparing { path, a, b }));
        }
    };

    let panel = NodeRef::<leptos::html::Aside>::new();
    super::focus::focus_while_open(panel, |_| None);
    view! {
        <aside class="versions" data-testid="versions" tabindex="-1" node_ref=panel>
            <div class="pane-head">
                <span class="pane-ico">{icon(Glyph::History)}</span>
                <span class="pane-title" title=move || tf(T::VersionsTitle, &[&ctx.active().unwrap_or_default()])>
                    {move || tf(T::VersionsTitle, &[&ctx.active().unwrap_or_default()])}
                </span>
                <button class="icon-btn" aria-label=t(T::Close) on:click=move |_| ctx.history_open.set(false)>
                    {icon(Glyph::Close)}
                </button>
            </div>
            {move || ctx.viewed().map(|v| {
                let (path, id) = (v.path.clone(), v.id.clone());
                view! {
                    <div class="viewing">
                        <strong>{icon(Glyph::Eye)}{tf(T::ViewingVersion, &[&v.version.to_string()])}</strong>
                        <div class="row">
                            <button class="btn small" on:click=move |_| ctx.back_to_live()>{t(T::BackToLive)}</button>
                            <button class="btn small primary" on:click=move |_| restore(path.clone(), id.clone())>{icon(Glyph::Restore)}{t(T::Restore)}</button>
                        </div>
                    </div>
                }
            })}
            <div class="compare-pick">
                <button
                    class="btn small"
                    data-testid="compare-open"
                    disabled=move || pair.with(Option::is_none)
                    on:click=compare
                >
                    {icon(Glyph::Split)}
                    {move || if picked.with(Vec::len) == 1 { t(T::CompareWithCurrent) } else { t(T::Compare) }}
                </button>
            </div>
            <ul class="version-list">
                {move || match versions.with(|v| (v.value().cloned(), v.error().map(str::to_owned))) {
                    (None, None) => view! { <li class="empty small">{t(T::Loading)}</li> }.into_any(),
                    (None, Some(e)) => view! {
                        <li class="error-text small" role="alert" data-testid="versions-read-error">
                            {e}
                            <button class="btn small" data-testid="versions-retry" on:click=move |_| reload()>
                                {icon(Glyph::Restore)}{t(T::NextRetry)}
                            </button>
                        </li>
                    }.into_any(),
                    (Some(list), _) if list.is_empty() => {
                        let msg = if ctx.active().is_some_and(|p| is_html_path(&p)) {
                            t(T::NoVersions)
                        } else {
                            t(T::VersionsOnlyHtml)
                        };
                        view! { <li class="empty small">{msg}</li> }.into_any()
                    }
                    (Some(list), _) => list
                        .clone()
                        .into_iter()
                        .map(|v| {
                            let note = version_note(&v, &list);
                            let current = v.current;
                            let id = v.id.clone();
                            let shown = v.clone();
                            let pick_id = v.id.clone();
                            let is_picked = {
                                let id = v.id.clone();
                                move || picked.with(|p| p.contains(&id))
                            };
                            view! {
                                <li class="version" data-testid="version" data-version=v.version.to_string()>
                                    <div class="version-head">
                                        <strong class="version-n">{tf(T::VersionLabel, &[&v.version.to_string()])}</strong>
                                        <span class="badge outline">{source_label(v.source)}</span>
                                        {current.then(|| view! { <span class="badge accent">{t(T::Current)}</span> })}
                                        <span class="spacer"></span>
                                        <span class="subtle small">{ago(v.created_at)}</span>
                                    </div>
                                    {note.map(|n| view! { <p class="version-note" data-testid="version-note">{n}</p> })}
                                    {v.prompt.clone().map(|p| view! { <p class="version-prompt">{p}</p> })}
                                    <div class="row">
                                        <label class="version-pick small">
                                            <input
                                                type="checkbox"
                                                data-testid="version-compare"
                                                prop:checked=is_picked
                                                on:change=live(move |_| picked.update(|p| toggle_pick(p, &pick_id)))
                                            />
                                            {t(T::Compare)}
                                        </label>
                                        <span class="spacer"></span>
                                        <button class="btn small ghost" data-testid="version-view" on:click=move |_| view_version(shown.clone())>
                                            {icon(Glyph::Eye)}
                                            {t(T::View)}
                                        </button>
                                        <button
                                            class="btn small"
                                            data-testid="version-restore"
                                            disabled=current
                                            on:click=move |_| if let Some(path) = ctx.active_untracked() { restore(path, id.clone()) }
                                        >
                                            {icon(Glyph::Restore)}
                                            {t(T::Restore)}
                                        </button>
                                    </div>
                                </li>
                            }
                        })
                        .collect_view()
                        .into_any(),
                }}
            </ul>
        </aside>
    }
}
