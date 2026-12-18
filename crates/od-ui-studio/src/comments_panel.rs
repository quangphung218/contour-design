//! The Comments tab (spec 1.2, upstream comment side list): the shown
//! file's comments as a numbered list beside the preview, with their
//! status, whether their anchor still holds (moved or lost since), the
//! images attached to them, and actions to send, resolve or remove. A
//! click outlines the comment's element in the preview.

use super::api;
use super::bridge;
use super::icons::{Glyph, icon};
use super::preview_comments::CommentDraft;
use super::preview_tools::{Tool, panel_head};
use super::studio::StudioCtx;
use super::tasks::{Tasks, live};
use crate::comment_board::{self as cb, AnchorState, LoadTicket, Marker};
use crate::i18n::{T, t};
use crate::preview_bridge::{self as pb, Located};
use leptos::prelude::*;
use od_contracts::{CommentStatus, CommentsResponse, PreviewComment};
use std::sync::atomic::{AtomicU32, Ordering};

impl StudioCtx {
    /// The list a comment load would be for now (`None`: no conversation,
    /// a local change on its way, or the Studio is gone).
    fn comment_ticket(self) -> Option<LoadTicket> {
        Some(LoadTicket {
            project: self.project_id.try_get_value()?,
            conversation: self.conversation_id.try_get_untracked()??,
            seq: self.comments_sync.try_get_value()?.ticket()?,
        })
    }

    /// Loads the open conversation's comments. The answer applies only if
    /// it is still for the project and conversation shown and no newer load
    /// nor local change came since; a failure keeps the comments shown and
    /// the Comments tab offers a retry. None while a local change is on its
    /// way: its end loads them ([`Self::end_comment_write`]).
    pub(super) async fn load_comments(self) {
        if self
            .comments_sync
            .try_update_value(cb::CommentSync::load)
            .is_none()
        {
            return;
        }
        let Some(asked) = self.comment_ticket() else {
            return;
        };
        let path = format!("{}/comments", self.conversation_base(&asked.conversation));
        let outcome = api::get::<CommentsResponse>(&path)
            .await
            .map(|r| r.comments)
            .map_err(|e| self.failed(&e));
        if !cb::is_current(&asked, self.comment_ticket().as_ref()) {
            return;
        }
        let mut list = self.comments.get_untracked();
        let mut feed = self.comment_feed.get_untracked();
        feed.apply(&mut list, &asked.conversation, outcome);
        self.comments.set(list);
        self.comment_feed.set(feed);
    }

    /// Changes the comments shown before the daemon has the change (its
    /// write on its way: end it with [`Self::end_comment_write`]): a load
    /// read before it, or while the write goes, would put the old list
    /// back over it (an agent's write reloads them at any time).
    pub(super) fn begin_comment_write(self, change: impl FnOnce(&mut Vec<PreviewComment>)) {
        self.comments_sync
            .update_value(cb::CommentSync::begin_write);
        self.comments.update(change);
    }

    /// A comment write began with [`Self::begin_comment_write`] landed or
    /// failed: the last one reads the list again, as stored after them.
    pub(super) fn end_comment_write(self) {
        if self
            .comments_sync
            .try_update_value(cb::CommentSync::end_write)
            == Some(true)
        {
            self.reload_comments();
        }
    }

    /// A change to the comments the daemon made already (statuses a send
    /// set, a rename or delete it followed): loads asked before it are
    /// dropped, and the list is read again.
    pub(super) fn comments_changed(self, change: impl FnOnce(&mut Vec<PreviewComment>)) {
        self.begin_comment_write(change);
        self.end_comment_write();
    }

    /// The frame located the pinned comments: record their anchor state.
    pub(super) fn on_located(self, items: &[Located]) {
        let found = self.comments.with_untracked(|list| {
            items
                .iter()
                .filter_map(|l| {
                    let c = list.iter().find(|c| c.id == l.id)?;
                    Some((l.id.clone(), cb::anchor_state(&c.text, l)))
                })
                .collect()
        });
        self.anchors.set(found);
    }
}

fn status_label(status: CommentStatus) -> &'static str {
    match status {
        CommentStatus::Open => t(T::CommentStatusOpen),
        CommentStatus::Attached => t(T::CommentStatusAttached),
        CommentStatus::Applying => t(T::CommentStatusApplying),
        CommentStatus::Resolved => t(T::CommentStatusResolved),
    }
}

/// The toolbar button that opens the tab, with the count of open comments.
#[component]
pub fn CommentsToggle(ctx: StudioCtx, #[prop(into)] on_pick: Callback<()>) -> impl IntoView {
    let tools = ctx.tools;
    let open = move || {
        let file = ctx.active().unwrap_or_default();
        ctx.comments.with(|l| cb::board(l, &file, false).len())
    };
    let unread = move || {
        let file = ctx.active().unwrap_or_default();
        ctx.comments
            .with(|l| ctx.comment_feed.with(|f| f.has_unread(l, &file)))
    };
    // An item of the preview's `⋯`: the name is its visible text and
    // count (WCAG 2.5.3), not an `aria-label` the count is missing from.
    view! {
        <button
            class="menu-item comments-toggle"
            class:active=move || tools.tool.get() == Some(Tool::Comments)
            data-testid="comments-tab"
            aria-pressed=move || (tools.tool.get() == Some(Tool::Comments)).to_string()
            on:click=move |_| {
                on_pick.run(());
                ctx.toggle_tool(Tool::Comments);
            }
        >
            {icon(Glyph::Board)}
            <span class="grow">{t(T::CommentsTab)}</span>
            {move || match open() {
                0 => None,
                n => Some(view! { <span class="count-badge" data-testid="comments-count">{n}</span> }),
            }}
            {move || unread().then(|| view! {
                <span class="unread-dot" data-testid="comments-unread">
                    <span class="visually-hidden">{t(T::CommentsNew)}</span>
                </span>
            })}
        </button>
    }
}

#[component]
pub fn CommentsPanel(ctx: StudioCtx) -> impl IntoView {
    let resolved = RwSignal::new(false);
    let selected = RwSignal::new(None::<String>);
    // Every click on an item, so picking the same comment again scrolls
    // back to it after the page moved.
    let clicks = RwSignal::new(0u32);
    // Leaving the tab takes the outline off the page.
    on_cleanup(|| bridge::post_main(&pb::mark(None, false)));
    let items = Memo::new(move |_| {
        let file = ctx.active().unwrap_or_default();
        let show_resolved = resolved.get();
        ctx.comments.with(|list| {
            cb::board(list, &file, show_resolved)
                .into_iter()
                .map(|c| (cb::number(list, c), c.clone()))
                .collect::<Vec<_>>()
        })
    });
    // What the tab lists now has been seen; nothing else (another file's
    // comments, or ones that come in later) is marked read.
    Effect::new(move |_| {
        items.with(|list| {
            let shown = || list.iter().map(|(_, c)| c.id.as_str());
            if ctx
                .comment_feed
                .with_untracked(|f| shown().any(|id| f.unread.contains(id)))
            {
                ctx.comment_feed.update(|f| {
                    f.mark_read(shown());
                });
            }
        });
    });
    // The outline follows the picked comment: its current selector, again
    // on a new document, off when it is no longer listed, and none when its
    // element is gone (the item says so instead). Scrolls on every click.
    let posted = StoredValue::new(None::<(Option<String>, Marker, u32, u32)>);
    Effect::new(move |_| {
        let rev = ctx.frame_ready.get();
        let pick = selected.get();
        let click = clicks.get();
        let mark = items.with(|list| {
            let shown: Vec<_> = list.iter().map(|(_, c)| c).collect();
            ctx.anchors.with(|a| cb::marker(&shown, pick.as_deref(), a))
        });
        if pick.is_some() && mark == Marker::Off {
            selected.set(None);
            return;
        }
        let key = (pick.clone(), mark.clone(), rev, click);
        let before = posted.get_value();
        if before.as_ref() == Some(&key) {
            return;
        }
        let scroll = before.is_none_or(|(was, _, _, by)| was != pick || by != click);
        bridge::post_main(&pb::mark(mark.selector(), scroll));
        posted.set_value(Some(key));
    });
    let load_error = move || ctx.comment_feed.with(|f| f.error.clone());
    let filter = move |value: bool, label: T, testid: &'static str| {
        view! {
            <button
                class="seg"
                role="radio"
                data-testid=testid
                aria-checked=move || (resolved.get() == value).to_string() tabindex=move || super::focus::roving(resolved.get() == value)
                class:active=move || resolved.get() == value
                on:click=move |_| resolved.set(value)
            >
                {t(label)}
            </button>
        }
    };
    view! {
        {panel_head(ctx, t(T::CommentsTab).to_owned())}
        <div class="tool-body comments-board" data-testid="comments-panel">
            <div class="segmented small" role="radiogroup" on:keydown=move |ev| super::focus::group_keys(&ev, true) aria-label=t(T::CommentsTab)>
                {filter(false, T::CommentsFilterOpen, "comments-filter-open")}
                {filter(true, T::CommentsFilterResolved, "comments-filter-resolved")}
            </div>
            {move || load_error().map(|e| {
                let text = if ctx.comments.with(Vec::is_empty) { t(T::CommentsLoadFailed) } else { t(T::CommentsRefreshFailed) };
                view! {
                    <div class="comments-error row tight" role="alert" data-testid="comments-refresh-error">
                        <span class="error-text small" title=e>{icon(Glyph::Warning)}{text}</span>
                        <button class="btn small" data-testid="comments-retry" on:click=move |_| ctx.reload_comments()>
                            {icon(Glyph::Restore)}{t(T::NextRetry)}
                        </button>
                    </div>
                }
            })}
            {move || {
                let list = items.get();
                if list.is_empty() {
                    if load_error().is_some() {
                        return ().into_any();
                    }
                    let text = if resolved.get() { t(T::CommentsNoneResolved) } else { t(T::CommentsNone) };
                    return view! {
                        <div class="empty-state compact" data-testid="comments-empty">
                            <span class="empty-icon">{icon(Glyph::Comment)}</span>
                            <p>{text}</p>
                        </div>
                    }
                    .into_any();
                }
                view! {
                    <ul class="comment-list">
                        {list
                            .into_iter()
                            .map(|(n, c)| view! { <CommentItem ctx=ctx number=n comment=c selected=selected clicks=clicks/> })
                            .collect_view()}
                    </ul>
                }
                .into_any()
            }}
        </div>
    }
}

#[component]
fn CommentItem(
    ctx: StudioCtx,
    number: usize,
    comment: PreviewComment,
    selected: RwSignal<Option<String>>,
    clicks: RwSignal<u32>,
) -> impl IntoView {
    let id = comment.id.clone();
    let anchor_id = StoredValue::new(id.clone());
    let anchor = move || {
        ctx.anchors
            .with(|a| anchor_id.with_value(|id| a.get(id).copied()))
    };
    let is_selected = {
        let id = id.clone();
        move || selected.with(|s| s.as_deref() == Some(id.as_str()))
    };
    let pick = {
        let id = id.clone();
        move |_| {
            clicks.update(|n| *n = n.wrapping_add(1));
            selected.set(Some(id.clone()));
        }
    };
    let missing = {
        let is_selected = is_selected.clone();
        move || is_selected() && anchor() == Some(AnchorState::Lost)
    };
    let status = comment.status;
    let (id_send, id_resolve, id_remove) = (id.clone(), id.clone(), id.clone());
    let images = comment.attachments.clone();
    let base = ctx.base();
    view! {
        <li
            class="comment-item"
            class:selected=is_selected
            data-testid="comment-item"
            data-status=status.as_str()
            data-anchor=move || anchor().map_or("unknown", AnchorState::as_str)
        >
            <button class="comment-item-main" on:click=pick>
                <span class="comment-item-head">
                    <span class="pin-number">{number}</span>
                    <strong class="mono small">{super::preview_comments::comment_label(&comment)}</strong>
                    <span class="badge" class:accent=status == CommentStatus::Attached>{status_label(status)}</span>
                    {move || match anchor() {
                        Some(AnchorState::Stale) => Some(view! {
                            <span class="badge warning" data-testid="anchor-stale">{icon(Glyph::Warning)}{t(T::AnchorStale)}</span>
                        }.into_any()),
                        Some(AnchorState::Lost) => Some(view! {
                            <span class="badge danger" data-testid="anchor-lost">{icon(Glyph::Warning)}{t(T::AnchorLost)}</span>
                        }.into_any()),
                        _ => None,
                    }}
                    <span class="spacer"></span>
                    <span class="subtle small">{super::ago(comment.created_at)}</span>
                </span>
                <span class="comment-item-note">{comment.note.clone()}</span>
            </button>
            {move || missing().then(|| view! {
                <p class="error-text small" role="status" data-testid="comment-target-missing">
                    {icon(Glyph::Warning)}{t(T::CommentTargetMissing)}
                </p>
            })}
            {(!images.is_empty()).then(|| view! {
                <div class="comment-images">
                    {images
                        .into_iter()
                        .map(|img| {
                            let url = format!("{base}/raw/{}", api::file_path(&img.path));
                            let href = url.clone();
                            view! {
                                <a class="comment-image" href=href target="_blank" rel="noopener" title=img.name.clone() data-testid="comment-image">
                                    <img src=url alt=img.name.clone()/>
                                </a>
                            }
                        })
                        .collect_view()}
                </div>
            })}
            <div class="row wrap tight">
                {(status != CommentStatus::Resolved && status != CommentStatus::Applying).then(|| {
                    let attached = status == CommentStatus::Attached;
                    view! {
                        <button
                            class="btn small"
                            data-testid="comment-send-toggle"
                            on:click=move |_| ctx.set_comment_status(
                                &id_send,
                                if attached { CommentStatus::Open } else { CommentStatus::Attached },
                            )
                        >
                            {if attached { t(T::Detach) } else { t(T::AttachToNext) }}
                        </button>
                    }
                })}
                <button
                    class="btn small ghost"
                    data-testid="comment-resolve"
                    on:click=move |_| ctx.set_comment_status(
                        &id_resolve,
                        if status == CommentStatus::Resolved { CommentStatus::Open } else { CommentStatus::Resolved },
                    )
                >
                    {icon(if status == CommentStatus::Resolved { Glyph::Restore } else { Glyph::Check })}
                    {if status == CommentStatus::Resolved { t(T::CommentReopen) } else { t(T::CommentResolve) }}
                </button>
                <button class="btn small ghost" data-testid="comment-remove" on:click=move |_| ctx.remove_comment(&id_remove)>
                    {icon(Glyph::Delete)}{t(T::RemoveComment)}
                </button>
            </div>
        </li>
    }
}

/// The images picked for a comment draft: upload buttons and chips.
#[component]
pub fn DraftImages(
    ctx: StudioCtx,
    /// The draft whose images these are (its file may be renamed).
    id: u64,
    error: RwSignal<Option<String>>,
) -> impl IntoView {
    use super::preview_comments::draft_by_id;
    let input = NodeRef::<leptos::html::Input>::new();
    let here = Tasks::here();
    let flag = move |f: fn(&CommentDraft) -> bool| {
        ctx.comment_drafts
            .with(|d| draft_by_id(d, id).is_some_and(|(_, d)| f(d)))
    };
    let sending = move || flag(|d| d.sending);
    // Kept in the draft: Add waits for it, and a box shown again knows.
    let busy = move || flag(|d| !d.uploads.is_empty());
    let images = move || {
        ctx.comment_drafts.with(|d| {
            draft_by_id(d, id)
                .map(|(_, d)| d.images.clone())
                .unwrap_or_default()
        })
    };
    let file = move || {
        ctx.comment_drafts
            .with_untracked(|d| draft_by_id(d, id).map(|(f, _)| f.clone()))
    };
    let picked = move |_| {
        let Some(el) = input.get() else { return };
        let files: Vec<web_sys::File> = el
            .files()
            .map(|l| (0..l.length()).filter_map(|i| l.get(i)).collect())
            .unwrap_or_default();
        el.set_value("");
        let room = od_contracts::MAX_COMMENT_IMAGES.saturating_sub(untrack(images).len());
        let files: Vec<_> = files.into_iter().take(room).collect();
        if files.is_empty() {
            return;
        }
        let token = NEXT_UPLOAD.fetch_add(1, Ordering::Relaxed);
        ctx.comment_drafts.update(|d| {
            if let Some(d) = d.values_mut().find(|d| d.id == id) {
                d.uploads.push(token);
            }
        });
        // Sent as this page's draft session's: the server deletes them if
        // the page goes before a comment takes them, even if they land
        // after it went.
        let session = ctx.draft_session.get_value();
        // The Studio's task: the images land in the draft even if its box
        // went meanwhile (another file shown).
        ctx.tasks.spawn(async move {
            let res = super::files_panel::upload(
                ctx,
                T::CommentImageFailed,
                files,
                COMMENT_IMAGES_DIR,
                Some(&session),
            )
            .await;
            // The draft waiting for this upload, whatever its file is now
            // (renamed meanwhile); none if it was cancelled or given up.
            let landed = res.as_deref().unwrap_or_default();
            let mut mine = false;
            ctx.comment_drafts
                .update(|d| mine = super::preview_comments::land_upload(d, token, landed));
            match res {
                Ok(paths) => {
                    if !mine {
                        // Cancelled meanwhile: nothing holds them.
                        ctx.drop_draft_images(&paths);
                    }
                    ctx.refresh_files();
                }
                Err(e) if here.alive() => error.set(Some(e)),
                Err(e) => ctx.notice.set(Some(e)),
            }
        });
    };
    let base = ctx.base();
    view! {
        <div class="draft-images">
            {move || images().into_iter().map(|path| {
                let url = format!("{base}/raw/{}", api::file_path(&path));
                let gone = path.clone();
                view! {
                    <span class="draft-image" data-testid="draft-image">
                        <img src=url alt=""/>
                        <button class="chip-x" aria-label=t(T::Remove) disabled=sending
                            on:click=move |_| if let Some(f) = file() { ctx.remove_draft_image(&f, &gone) }>
                            {icon(Glyph::Close)}
                        </button>
                    </span>
                }
            }).collect_view()}
            <input
                type="file"
                accept="image/*"
                multiple
                hidden
                node_ref=input
                data-testid="comment-image-input"
                on:change=live(picked)
            />
            <button
                class="btn small ghost"
                data-testid="comment-attach-image"
                disabled=move || { let full = images().len() >= od_contracts::MAX_COMMENT_IMAGES; busy() || sending() || full }
                on:click=move |_| { if let Some(el) = input.get() { el.click(); } }
            >
                {icon(Glyph::Image)}{t(T::CommentAttachImage)}
            </button>
        </div>
    }
}

/// Tells one image upload of a comment draft from another.
static NEXT_UPLOAD: AtomicU32 = AtomicU32::new(0);

/// Project folder of images attached to comments.
const COMMENT_IMAGES_DIR: &str = "comments";
