//! Deck viewer (spec 1.2): navigation bar, thumbnail rail, present mode and
//! speaker notes, all driven through the preview bridge.

use super::api;
use super::icons::{Glyph, icon};
use super::lazy_frame::Near;
use super::lib_ui::menu_item;
use super::menu_scrim::MenuScrim;
use super::presenter::{DeckChannel, channel_name};
use super::studio::StudioCtx;
use super::tasks::{Tasks, live};
use crate::i18n::{T, t, tf};
use crate::preview_bridge::Slide;
use crate::speaker_notes;
use leptos::prelude::*;
use od_contracts::{FileResponse, MoveSlideRequest, MoveSlideResponse, SlidesResponse};
use send_wrapper::SendWrapper;
use wasm_bindgen::JsCast;

/// Reads the deck source and extracts its speaker notes.
pub fn load_notes(ctx: StudioCtx, count: u32) {
    let Some(path) = ctx.active_untracked() else {
        return;
    };
    ctx.tasks.spawn(async move {
        let url = format!("{}/raw/{}", ctx.base(), api::file_path(&path));
        if let Ok(html) = api::get_text(&url).await
            && ctx.active_untracked().as_deref() == Some(path.as_str())
        {
            ctx.notes.set(speaker_notes::extract(&html, count as usize));
        }
    });
}

/// The deck's source as a slide move goes over it (`GET …/slides/<path>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlideSource {
    pub path: String,
    /// The `ETag` of the source read: the move's `If-Match`.
    pub tag: String,
    pub count: u32,
}

impl SlideSource {
    /// The tag of the page read, as a comment's `pageTag` names it (the
    /// `ETag` without its quotes).
    #[must_use]
    pub fn page_tag(&self) -> String {
        self.tag.trim_matches('"').to_owned()
    }
}

/// Reads the shown deck's slide count and tag for a move. Only when the
/// source has the slides the preview shows (no slides a script makes):
/// else no move is offered.
pub fn load_slide_source(ctx: StudioCtx, count: u32) {
    ctx.slide_source.set(None);
    let Some(path) = ctx.active_untracked() else {
        return;
    };
    let rev = ctx.preview_rev.get_untracked();
    ctx.tasks.spawn(async move {
        let url = format!("{}/slides/{}", ctx.base(), api::file_path(&path));
        let Ok(read) = api::get_tagged::<SlidesResponse>(&url).await else {
            return;
        };
        // A newer load (the file written again, another file) reads its own.
        let same = ctx.preview_rev.get_untracked() == rev
            && ctx.active_untracked().as_deref() == Some(path.as_str());
        if let (true, Some(tag)) = (same && read.value.count == count, read.tag) {
            ctx.slide_source.set(Some(SlideSource { path, tag, count }));
        }
    });
}

/// Where slide `from` lands when moved one place `up` or down, if it can.
#[must_use]
pub(super) fn step_to(from: u32, count: u32, up: bool) -> Option<u32> {
    if up {
        from.checked_sub(1)
    } else {
        (from + 1 < count).then_some(from + 1)
    }
}

/// Moves slide `from` to place `to` in the source, as one manual version.
/// The deck comes back on the slide moved, at its new place.
/// `refocus`: moved from the menu (the keyboard), so the thumbnail of the
/// slide moved takes the focus again once the rail is built again; the
/// one it came from when the move did not happen.
pub fn move_slide(ctx: StudioCtx, from: u32, to: u32, refocus: bool) {
    let Some(source) = ctx.slide_source.get_untracked() else {
        return;
    };
    if from == to
        || from >= source.count
        || to >= source.count
        || ctx.slide_moving.get_untracked()
        || ctx.active_untracked().as_deref() != Some(source.path.as_str())
    {
        return;
    }
    ctx.slide_moving.set(true);
    let path = source.path.clone();
    // The draft being typed on a slide goes with it: the daemon answers
    // where its element is once the slides moved. Only a place on the page
    // the move reads: one picked on another page goes when it is sent.
    let before = source.page_tag();
    let draft = ctx
        .comment_drafts
        .with_untracked(|d| super::preview_comments::draft_anchors(d, &path, &before));
    let req = MoveSlideRequest {
        file: path.clone(),
        from,
        to,
        count: source.count,
        label: Some(tf(
            T::MoveSlideLabel,
            &[&(from + 1).to_string(), &(to + 1).to_string()],
        )),
        anchors: draft.as_ref().map(|(_, a)| a.clone()).unwrap_or_default(),
    };
    let url = format!("{}/slides/move", ctx.base());
    let tag = source.tag;
    // The move lands even if the Studio is left meanwhile.
    let work = async move { api::post_if_match::<_, MoveSlideResponse>(&url, &req, &tag).await };
    let focus_after = move |path: &str, at: u32| {
        if refocus {
            let until = js_sys::Date::now() + THUMB_FOCUS_MS;
            ctx.thumb_focus
                .set_value(Some((path.to_owned(), at, until)));
        }
    };
    ctx.tasks.spawn_then(work, move |res| {
        ctx.slide_moving.set(false);
        match &res {
            Ok(r) => focus_after(&r.file.path, to),
            Err(_) => focus_after(&path, from),
        }
        match res {
            Ok(r) => {
                // The reload the write sets off comes back on the slide
                // moved (as a live reload keeps the slide).
                ctx.keep_slide(&r.file.path, to);
                ctx.tools.saved(&r.file.path, r.version.version);
                // A warning, not a failure: it goes with "Saved to …".
                if r.numbering_stale {
                    ctx.tools.add_to_status(t(T::SlideNumbersStale));
                }
                ctx.slide_source.update(|s| {
                    if let Some(s) = s.as_mut().filter(|s| s.path == r.file.path) {
                        s.tag = format!("\"{}\"", r.tag);
                    }
                });
                // The daemon moved the comments of the slides moved: their
                // pins show on the slides they were made on. The draft goes
                // by id: the file may have been renamed meanwhile.
                if let Some((id, sent)) = &draft {
                    ctx.comment_drafts.update(|d| {
                        super::preview_comments::follow_moved_draft(
                            d, *id, sent, &r.anchors, &before, &r.tag,
                        );
                    });
                }
                ctx.reload_comments();
                ctx.reload_preview();
            }
            Err(e) if e.changed_since() => {
                ctx.notice.set(Some(t(T::SlidesChangedSince).to_owned()));
                ctx.reload_preview();
            }
            Err(e) => ctx.notice.set(Some(ctx.failed_to(T::MoveSlideFailed, &e))),
        }
    });
}

/// How long after a move the rail gives the focus back to a thumbnail: the
/// reloads it sets off (the save's, the watcher's) land within it.
const THUMB_FOCUS_MS: f64 = 5000.0;

/// Gives the focus to the thumbnail [`StudioCtx::thumb_focus`] names when
/// nothing has it (the one that had it was built again). Focus somewhere
/// else, or the time up, drops the wish.
fn refocus_thumb(ctx: StudioCtx) {
    let Some((path, at, until)) = ctx.thumb_focus.get_value() else {
        return;
    };
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let lost = doc
        .active_element()
        .is_none_or(|a| doc.body().is_some_and(|b| *b == a));
    if js_sys::Date::now() > until || ctx.active_untracked().as_deref() != Some(path.as_str()) {
        ctx.thumb_focus.set_value(None);
        return;
    }
    if !lost {
        // Focus on a thumbnail (this or a rail built before) keeps the wish
        // for the next build; on anything else the user moved on.
        let on_thumb = doc
            .active_element()
            .is_some_and(|a| a.get_attribute("data-testid").as_deref() == Some("deck-thumb"));
        if !on_thumb {
            ctx.thumb_focus.set_value(None);
        }
        return;
    }
    let thumb = doc
        .query_selector_all("[data-testid=deck-thumb]")
        .ok()
        .and_then(|l| l.item(at))
        .and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok());
    if let Some(el) = thumb {
        let _ = el.focus();
    }
}

/// `position: fixed` beside `el` (a thumbnail), for its menu.
fn beside(el: &web_sys::Element) -> String {
    let r = el.get_bounding_client_rect();
    format!(
        "position:fixed;top:{}px;left:{}px",
        r.top(),
        r.right() + 6.0
    )
}

#[component]
pub fn DeckBar(ctx: StudioCtx) -> impl IntoView {
    let button = move |cmd: Slide, label: T, glyph: Glyph, testid: &'static str| {
        view! {
            <button
                class="icon-btn"
                aria-label=t(label)
                data-tip=t(label)
                data-tip-pos="top"
                data-testid=testid
                on:click=move |_| ctx.slide(cmd)
            >
                {icon(glyph)}
            </button>
        }
    };
    // Built once per deck: only the counter and the present button follow
    // the slide and the mode (an open menu survives slide changes).
    let has_deck = Memo::new(move |_| ctx.deck.with(Option::is_some));
    move || {
        has_deck.get().then(|| view! {
            <div class="deck-bar" data-testid="deck-bar">
                {button(Slide::First, T::FirstSlide, Glyph::SkipFirst, "deck-first")}
                {button(Slide::Prev, T::PrevSlide, Glyph::ChevronLeft, "deck-prev")}
                <span class="deck-counter mono" data-testid="deck-counter">
                    {move || ctx.deck.get().map(|deck| tf(T::SlideOf, &[&(deck.active + 1).to_string(), &deck.count.to_string()]))}
                </span>
                {button(Slide::Next, T::NextSlide, Glyph::ChevronRight, "deck-next")}
                {button(Slide::Last, T::LastSlide, Glyph::SkipLast, "deck-last")}
                <span class="spacer"></span>
                <button
                    class="btn small ghost"
                    class:active=move || ctx.show_notes.get()
                    aria-pressed=move || ctx.show_notes.get().to_string()
                    data-testid="deck-notes"
                    on:click=move |_| ctx.show_notes.update(|s| *s = !*s)
                >
                    {icon(Glyph::Notes)}
                    {t(T::SpeakerNotes)}
                </button>
                {move || if ctx.presenting.get() {
                    view! {
                        <button class="btn small" data-testid="deck-exit" on:click=move |_| exit_present(ctx)>
                            {icon(Glyph::Close)}
                            {t(T::ExitPresent)}
                        </button>
                    }
                        .into_any()
                } else {
                    view! { <PresentMenu ctx=ctx/> }.into_any()
                }}
            </div>
        })
    }
}

/// Whether slide `active` (of `count`) is news for the other window, and
/// what stays pending: nothing is sent while a slide the other window
/// asked for (`remote`) is on its way; reaching it (or it being out of
/// range) clears it, still without sending it back.
#[must_use]
pub(super) fn should_announce(remote: Option<u32>, active: u32, count: u32) -> (bool, Option<u32>) {
    match remote {
        Some(target) if target < count && target != active => (false, remote),
        Some(_) => (false, None),
        None => (true, None),
    }
}

/// Leaves present mode, and the browser's fullscreen with it.
fn exit_present(ctx: StudioCtx) {
    if let Some(doc) = web_sys::window().and_then(|w| w.document())
        && doc.fullscreen_element().is_some()
    {
        doc.exit_fullscreen();
    }
    ctx.presenting.set(false);
}

/// Starts present mode in the tab: keys go to the host, which drives the
/// deck, so the focused control lets go of them.
fn present_in_tab(ctx: StudioCtx) {
    ctx.set_comment_mode(false);
    ctx.presenting.set(true);
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.active_element())
        && let Ok(el) = el.dyn_into::<web_sys::HtmlElement>()
    {
        let _ = el.blur();
    }
}

/// Present: in this tab, fullscreen, the deck alone in a new tab, or the
/// presenter view (notes, next slide, timer) in its own window.
#[component]
fn PresentMenu(ctx: StudioCtx) -> impl IntoView {
    let open = RwSignal::new(false);
    let fullscreen = move || {
        present_in_tab(ctx);
        let stage = web_sys::window().and_then(|w| w.document()).and_then(|d| {
            d.query_selector("[data-testid=preview-pane]")
                .ok()
                .flatten()
        });
        if let Some(el) = stage {
            let _ = el.request_fullscreen();
        }
    };
    let new_tab = move || {
        if let Some(path) = ctx.active_untracked() {
            super::files_panel::open_in_new_tab(ctx, &path);
        }
    };
    let presenter = move || {
        let Some(path) = ctx.active_untracked() else {
            return;
        };
        let slide = ctx.deck.get_untracked().map_or(0, |d| d.active);
        super::presenter::open_window(&ctx.project_id.get_value(), &path, slide);
        present_in_tab(ctx);
    };
    view! {
        <div class="menu-wrap split-btn">
            <button class="btn small primary" data-testid="deck-present" on:click=move |_| present_in_tab(ctx)>
                {icon(Glyph::Present)}
                {t(T::Present)}
            </button>
            <button class="btn small primary split-caret" aria-label=t(T::PresentOptions) aria-haspopup="menu"
                aria-expanded=move || open.get().to_string() data-testid="deck-present-menu"
                on:click=move |_| open.update(|o| *o = !*o)>
                {icon(Glyph::ChevronUp)}
            </button>
            <Show when=move || open.get()>
                <MenuScrim on_close=move || open.set(false)/>
                // Above the caret: the deck bar sits under the slide, and a
                // fixed menu would be placed against `.preview`, a size
                // container, not the window.
                <div class="menu up" role="menu" data-testid="present-menu" aria-label=t(T::PresentOptions)
                    on:keydown=move |ev| super::focus::menu_keys(&ev, ".menu-item")>
                    {menu_item(Glyph::Present, t(T::PresentInTab), "present-tab", move |_| { open.set(false); present_in_tab(ctx); })}
                    {menu_item(Glyph::Fullscreen, t(T::PresentFullscreen), "present-fullscreen", move |_| { open.set(false); fullscreen(); })}
                    {menu_item(Glyph::ExternalLink, t(T::PresentNewTab), "present-new-tab", move |_| { open.set(false); new_tab(); })}
                    {menu_item(Glyph::Presenter, t(T::PresenterView), "present-presenter", move |_| { open.set(false); presenter(); })}
                </div>
            </Show>
        </div>
    }
}

/// Keeps the Studio deck and a presenter window on the same slide, and
/// ends present mode when the browser leaves fullscreen (Esc).
pub fn sync_deck(ctx: StudioCtx) {
    let channel = StoredValue::new(None::<SendWrapper<DeckChannel>>);
    // A slide asked for by the other window: its state is not sent back.
    let remote = StoredValue::new(None::<u32>);
    let key = Memo::new(move |_| {
        ctx.deck
            .with(Option::is_some)
            .then(|| ctx.active())
            .flatten()
    });
    Effect::new(move |_| {
        remote.set_value(None);
        channel.set_value(key.get().and_then(|path| {
            DeckChannel::open(
                &channel_name(&ctx.project_id.get_value(), &path),
                move |i| {
                    let shown = ctx.deck.try_get_untracked().flatten().map(|d| d.active);
                    if shown.is_some_and(|a| a != i) {
                        remote.set_value(Some(i));
                        ctx.slide(Slide::Go(i));
                    }
                },
            )
            .map(SendWrapper::new)
        }));
    });
    Effect::new(move |_| {
        let Some(d) = ctx.deck.get() else {
            return;
        };
        let (send, pending) = should_announce(remote.get_value(), d.active, d.count);
        remote.set_value(pending);
        if !send {
            return;
        }
        channel.with_value(|c| {
            if let Some(c) = c {
                c.announce(d.active);
            }
        });
    });
    // `fullscreenchange` fires on the document, not the window.
    let on_change = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || {
        let full = web_sys::window()
            .and_then(|w| w.document())
            .is_some_and(|d| d.fullscreen_element().is_some());
        if !full {
            ctx.presenting.set(false);
        }
    });
    let doc = web_sys::window().and_then(|w| w.document());
    if let Some(doc) = &doc {
        let _ = doc.add_event_listener_with_callback(
            "fullscreenchange",
            on_change.as_ref().unchecked_ref(),
        );
    }
    let on_change = SendWrapper::new(on_change);
    on_cleanup(move || {
        if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
            let _ = doc.remove_event_listener_with_callback(
                "fullscreenchange",
                on_change.as_ref().unchecked_ref(),
            );
        }
        channel.set_value(None);
    });
}

/// One small live copy of the deck per slide near the rail's view (see
/// `lazy_frame::Near`); each copy is moved to its slide once its bridge
/// reports the deck (see `StudioCtx::on_bridge`).
/// A thumbnail dragged onto another moves its slide there; its menu
/// (right click, the context menu key or Shift+F10) moves it up or down.
#[component]
pub fn ThumbRail(ctx: StudioCtx, src: Memo<Option<String>>) -> impl IntoView {
    // The slide being dragged, and the one it is over.
    let dragged = RwSignal::new(None::<u32>);
    let over = RwSignal::new(None::<u32>);
    // The slide whose menu is open, and where.
    let menu = RwSignal::new(None::<(u32, String)>);
    let movable = move || ctx.slide_source.with(Option::is_some) && !ctx.slide_moving.get();
    let open_menu = move |i: u32, ev: &web_sys::Event| {
        let Some(el) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        ev.prevent_default();
        menu.set(Some((i, beside(&el))));
    };
    let drop_on = move |to: u32| {
        let from = dragged.get_untracked();
        dragged.set(None);
        over.set(None);
        if let Some(from) = from {
            move_slide(ctx, from, to, false);
        }
    };
    // Built once per deck shown: a slide report (the deck set again) must
    // not build the thumbnails again under an open menu or a drag, nor
    // take the focus off the one that has it.
    let shown = Memo::new(move |_| {
        let count = ctx.deck.with(|d| d.map(|d| d.count))?;
        (count >= 2 && !ctx.presenting.get() && !ctx.is_viewing()).then_some(count)
    });
    move || {
        let count = shown.get()?;
        let url = src.get_untracked()?;
        // Built again after a move from the menu: the focus goes back to
        // the thumbnail moved, once it is in the page. An effect runs as a
        // microtask, right after the rail is in the page: a timeout ran a
        // task later, and in between the focus was on the body (#400 review,
        // preview.e2e "the focus stays on the thumbnail moved"). Disposed
        // with the rail, so nothing runs once the Studio is gone.
        Effect::new(move |_| refocus_thumb(ctx));
        Some(view! {
            <nav class="thumb-rail" aria-label=t(T::Slides) data-testid="thumb-rail">
                {(0..count)
                    .map(|i| {
                        let label = tf(T::SlideN, &[&(i + 1).to_string()]);
                        let thumb_src = format!("{url}&thumb={i}");
                        view! {
                            <button
                                class="thumb"
                                class:active=move || ctx.deck.with(|d| d.is_some_and(|d| d.active == i))
                                class:drop-before=move || over.get() == Some(i) && dragged.get().is_some_and(|f| f > i)
                                class:drop-after=move || over.get() == Some(i) && dragged.get().is_some_and(|f| f < i)
                                class:dragged=move || dragged.get() == Some(i)
                                title=label.clone()
                                aria-label=label
                                aria-haspopup="menu"
                                draggable=move || movable().to_string()
                                data-testid="deck-thumb"
                                on:click=move |_| ctx.slide(Slide::Go(i))
                                on:contextmenu=move |ev| open_menu(i, &ev)
                                on:keydown=move |ev: web_sys::KeyboardEvent| {
                                    if ev.shift_key() && ev.key() == "F10" {
                                        open_menu(i, &ev);
                                    }
                                }
                                on:dragstart=move |ev: web_sys::DragEvent| {
                                    if !movable() {
                                        ev.prevent_default();
                                        return;
                                    }
                                    if let Some(dt) = ev.data_transfer() {
                                        dt.set_effect_allowed("move");
                                        let _ = dt.set_data("text/plain", &tf(T::SlideN, &[&(i + 1).to_string()]));
                                    }
                                    dragged.set(Some(i));
                                }
                                on:dragover=move |ev: web_sys::DragEvent| {
                                    // Only a slide of this rail drops here.
                                    if dragged.get_untracked().is_some() {
                                        ev.prevent_default();
                                        if let Some(dt) = ev.data_transfer() {
                                            dt.set_drop_effect("move");
                                        }
                                        if over.get_untracked() != Some(i) {
                                            over.set(Some(i));
                                        }
                                    }
                                }
                                on:drop=move |ev: web_sys::DragEvent| {
                                    if dragged.get_untracked().is_some() {
                                        ev.prevent_default();
                                        drop_on(i);
                                    }
                                }
                                on:dragend=move |_| {
                                    dragged.set(None);
                                    over.set(None);
                                }
                            >
                                // Live near the rail's view only (a deck of
                                // 40 slides held 40 copies of itself). It
                                // keeps its script: the bridge in it moves
                                // the copy to its slide (`on_bridge`); a
                                // still page shows the first slide.
                                <Near>
                                    <iframe
                                        data-thumb=i.to_string()
                                        src=thumb_src.clone()
                                        sandbox="allow-scripts"
                                        tabindex="-1"
                                        aria-hidden="true"
                                    ></iframe>
                                </Near>
                                <span class="thumb-n">{i + 1}</span>
                            </button>
                        }
                    })
                    .collect_view()}
                <Show when=move || menu.with(Option::is_some)>
                    <div class="thumb-menu-wrap">
                        <MenuScrim on_close=move || menu.set(None)/>
                        {move || menu.get().map(|(i, pos)| {
                            let item = move |up: bool, label: T, glyph: Glyph, testid: &'static str| {
                                let to = step_to(i, count, up);
                                view! {
                                    <button class="menu-item" role="menuitem" data-testid=testid
                                        disabled=move || to.is_none() || !movable()
                                        on:click=move |_| {
                                            menu.set(None);
                                            if let Some(to) = to {
                                                move_slide(ctx, i, to, true);
                                            }
                                        }>
                                        {icon(glyph)}{t(label)}
                                    </button>
                                }
                            };
                            view! {
                                <div class="menu left" role="menu" aria-label=tf(T::SlideN, &[&(i + 1).to_string()])
                                    data-testid="thumb-menu" style=pos
                                    on:keydown=move |ev| super::focus::menu_keys(&ev, ".menu-item")>
                                    {item(true, T::MoveSlideUp, Glyph::ChevronUp, "thumb-move-up")}
                                    {item(false, T::MoveSlideDown, Glyph::ChevronDown, "thumb-move-down")}
                                </div>
                            }
                        })}
                    </div>
                </Show>
            </nav>
        })
    }
}

#[component]
pub fn NotesPanel(ctx: StudioCtx) -> impl IntoView {
    let tasks = Tasks::here();
    // The slide whose notes are being edited. A reload of the file (the
    // agent wrote it) drops the deck for a moment and comes back on slide
    // 1 before the slide the user was on: the editor only hides meanwhile,
    // with what was typed (QA-095). Another slide hides it too.
    let editing = RwSignal::new(None::<u32>);
    let draft = RwSignal::new(String::new());
    let saving = RwSignal::new(false);
    // Opened, and shown again after a reload: the letters go on into it.
    let input = NodeRef::<leptos::html::Textarea>::new();
    super::focus::focus_on_mount(input);
    // Another file: leave the editor.
    let shown = Memo::new(move |_| ctx.active());
    Effect::new(move |prev: Option<()>| {
        // Read, not `track()`: a memo never read has no sources and
        // never changes.
        shown.with(|_| ());
        if prev.is_some() {
            editing.set(None);
        }
    });
    let save = move || {
        let (Some(path), Some(deck)) = (ctx.active_untracked(), ctx.deck.get_untracked()) else {
            return;
        };
        let note = draft.get_untracked();
        saving.set(true);
        // The note is written even if the panel closes or the Studio is
        // left meanwhile; the Studio's notes follow, the panel while open.
        let base = ctx.base();
        let label = tf(
            T::VersionOnSlide,
            &[t(T::SpeakerNotes), &(deck.active + 1).to_string()],
        );
        let work = async move {
            // Over the page it was read from (#438): a page written between
            // the read and the save (an agent, a slide move) is a 412, and
            // the note stays in the panel; never put on the page by a place
            // that may hold another slide now.
            let url = format!("{base}/content/{}", api::file_path(&path));
            let html = api::get_text_tagged(&url).await?;
            let next = speaker_notes::set_note(
                &html.value,
                deck.active as usize,
                &note,
                deck.count as usize,
            );
            let tag = html.tag.unwrap_or_default();
            let url = format!("{url}?label={}", api::seg(&label));
            api::put_text::<FileResponse>(&url, &next, &tag).await?;
            Ok(note)
        };
        ctx.tasks
            .spawn_then(work, move |res: Result<String, api::HttpError>| {
                let open = tasks.alive();
                if open {
                    saving.set(false);
                }
                match res {
                    Ok(note) => {
                        ctx.notes.update(|n| {
                            let i = deck.active as usize;
                            if n.len() <= i {
                                n.resize(i + 1, String::new());
                            }
                            n[i] = note.trim().to_owned();
                        });
                        if open {
                            editing.set(None);
                        }
                    }
                    Err(e) if e.changed_since() => {
                        ctx.notice.set(Some(t(T::NotesChangedElsewhere).to_owned()));
                    }
                    Err(e) => ctx.notice.set(Some(ctx.failed_to(T::NotesSaveFailed, &e))),
                }
            });
    };
    move || {
        let deck = ctx.deck.get()?;
        if !ctx.show_notes.get() {
            return None;
        }
        let note = ctx
            .notes
            .with(|n| n.get(deck.active as usize).cloned())
            .filter(|n| !n.trim().is_empty());
        let current = note.clone().unwrap_or_default();
        let here = move || editing.get() == Some(deck.active);
        Some(view! {
            <aside class="notes-panel" data-testid="speaker-notes">
                <div class="notes-head">
                    <span class="notes-title">
                        {format!("{} · {}", t(T::SpeakerNotes), tf(T::SlideN, &[&(deck.active + 1).to_string()]))}
                    </span>
                    <span class="spacer"></span>
                    {move || (!here() && !ctx.presenting.get()).then(|| {
                        let current = current.clone();
                        view! {
                            <button class="btn small ghost" data-testid="notes-edit" on:click=move |_| { draft.set(current.clone()); editing.set(Some(deck.active)); }>
                                {icon(Glyph::Rename)}{t(T::EditNotes)}
                            </button>
                        }
                    })}
                </div>
                {move || if here() {
                    view! {
                        <textarea class="input notes-input" rows="3" data-testid="notes-input" node_ref=input
                            placeholder=t(T::NotesPlaceholder)
                            prop:value=move || draft.get()
                            on:input=live(move |ev| draft.set(event_target_value(&ev)))
                            on:keydown=move |ev: web_sys::KeyboardEvent| {
                                if (ev.meta_key() || ev.ctrl_key()) && ev.key() == "Enter" {
                                    ev.prevent_default();
                                    save();
                                } else if ev.key() == "Escape" {
                                    ev.stop_propagation();
                                    editing.set(None);
                                }
                            }></textarea>
                        <div class="row end tight">
                            <button class="btn small ghost" on:click=move |_| editing.set(None)>{t(T::Cancel)}</button>
                            <button class="btn small primary" data-testid="notes-save" disabled=move || saving.get() on:click=move |_| save()>
                                {move || saving.get().then(|| view! { <span class="spinner on-accent"></span> })}
                                {t(T::SaveNotes)}
                            </button>
                        </div>
                    }.into_any()
                } else {
                    match note.clone() {
                        Some(n) => view! { <p class="notes-text" data-testid="notes-text">{n}</p> }.into_any(),
                        None => view! { <p class="muted">{t(T::NoSpeakerNotes)}</p> }.into_any(),
                    }
                }}
            </aside>
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{SlideSource, should_announce, step_to};

    #[test]
    fn the_page_tag_is_the_etag_without_its_quotes() {
        let at = |tag: &str| SlideSource {
            path: "deck.html".into(),
            tag: tag.into(),
            count: 3,
        };
        // As `GET …/slides` answers it, and as a move sets it again.
        assert_eq!(at("\"ab12\"").page_tag(), "ab12");
        assert_eq!(at("ab12").page_tag(), "ab12");
    }

    #[test]
    fn a_slide_steps_up_or_down_within_the_deck() {
        assert_eq!(step_to(3, 5, true), Some(2));
        assert_eq!(step_to(3, 5, false), Some(4));
        assert_eq!(
            step_to(0, 5, true),
            None,
            "the first slide has no place above"
        );
        assert_eq!(
            step_to(4, 5, false),
            None,
            "the last slide has no place below"
        );
    }

    #[test]
    fn a_slide_asked_for_is_not_echoed() {
        // The user moved: tell the other window.
        assert_eq!(should_announce(None, 2, 3), (true, None));
        // On the way to slide 2 (the bridge reports 0 first): wait.
        assert_eq!(should_announce(Some(2), 0, 3), (false, Some(2)));
        // Arrived: nothing to send back, and the next move is news again.
        assert_eq!(should_announce(Some(2), 2, 3), (false, None));
        // A target the deck no longer has is dropped.
        assert_eq!(should_announce(Some(5), 0, 3), (false, None));
    }
}
