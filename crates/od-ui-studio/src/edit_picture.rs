//! The pictures of the project in the Edit strip (#696), for the `<img>` picked:
//! one row, the newest first. One rested on shows in the page as a colour does;
//! one pressed is a change, written by Save. "Other" uploads one.

use super::edit_preview::{Look, PICTURE, look};
use super::files_panel::raw_url;
use super::focus::roving;
use super::icons::{Glyph, icon};
use super::lazy_frame::Near;
use super::studio::StudioCtx;
use super::tasks::live;
use crate::element_name::ElementName;
use crate::i18n::{T, t};
use crate::manual_model as mm;
use leptos::html::Div;
use leptos::prelude::*;

/// The same letters may be written in two ways (`ả` in one sign or in two): a
/// file name on a Mac in the other one than the page.
fn same_name(a: &str, b: &str) -> bool {
    let one = |s: &str| String::from(js_sys::JsString::from(s).normalize("NFC"));
    a == b || one(a) == one(b)
}

/// The pictures of the project that a browser shows, with their times.
fn pictures(ctx: StudioCtx) -> Vec<(String, f64)> {
    ctx.files.with(|files| {
        // By the type: an SVG is a sketch among the kinds.
        let shown = |f: &&od_contracts::ProjectFile| f.mime.starts_with("image/");
        let one = |f: &od_contracts::ProjectFile| (f.path.clone(), f.mtime);
        files.iter().filter(shown).map(one).collect()
    })
}

pub(super) fn picture_field(ctx: StudioCtx, el: &ElementName) -> impl IntoView + use<> {
    let m = ctx.tools.manual;
    let el = StoredValue::new(el.clone());
    let page = StoredValue::new(ctx.active_untracked().unwrap_or_default());
    let files = Memo::new(move |_| pictures(ctx));
    let now = Memo::new(move |_| {
        let named = page.with_value(|page| m.src.with(|src| mm::project_path(page, src)))?;
        files.with(|f| {
            f.iter()
                .find(|(p, _)| same_name(p, &named))
                .map(|(p, _)| p.clone())
        })
    });
    // They stay in their places while the element is picked: a press lands on
    // the one seen.
    let order = Memo::new(move |before: Option<&Vec<String>>| {
        let now = now.get_untracked();
        files.with(|f| mm::picture_order(before.map(Vec::as_slice), f, now.as_deref()))
    });
    let row = NodeRef::<Div>::new();
    let one = move |path: String| {
        let on = {
            let path = path.clone();
            Memo::new(move |_| now.with(|n| n.as_ref() == Some(&path)))
        };
        // With none chosen, Tab goes to the first.
        let stop = {
            let path = path.clone();
            move || {
                on.get() || (now.with(Option::is_none) && order.with(|o| o.first() == Some(&path)))
            }
        };
        let time =
            files.with_untracked(|f| f.iter().find(|(p, _)| *p == path).map_or(0.0, |(_, t)| *t));
        let picture = format!("{}?v={time:.0}", raw_url(ctx, &path));
        // Asked at each press: a Save changes what the source has.
        let url = {
            let path = path.clone();
            move || {
                page.with_value(|page| mm::picture_url(page, &path, &m.picture_before(), same_name))
            }
        };
        let look = {
            let url = url.clone();
            el.with_value(|el| {
                let shows = el.clone();
                look(
                    ctx,
                    el,
                    move || on.get(),
                    move |_| vec![(shows.clone(), vec![(PICTURE, url())])],
                )
            })
        };
        let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
        view! {
            <button class="strip-picture" role="radio" aria-label=name title=path.clone() data-testid="manual-picture" data-path=path
                aria-checked=move || on.get().to_string() tabindex=move || roving(stop())
                on:mouseenter=move |_| look.run(Look::Enter) on:mousemove=move |_| look.run(Look::Move) on:mouseleave=move |_| look.run(Look::Leave)
                on:focus=move |_| look.run(Look::Focus) on:blur=live(move |_| look.run(Look::Blur))
                on:click=move |_| {
                    if !on.get_untracked() {
                        ctx.choose_picture(url());
                    } else {
                        m.preview.end();
                    }
                }>
                <Near><img src=picture.clone() alt="" decoding="async" draggable="false"/></Near>
            </button>
        }
    };
    // One uploaded comes at the end: the row goes there.
    Effect::new(move |_| {
        now.with(|_| ());
        order.with(|_| ());
        let on = |row: &web_sys::HtmlDivElement| row.query_selector("[aria-checked=true]");
        if let Some(row) = row.get()
            && let Ok(Some(on)) = on(&row)
        {
            let (on, all) = (
                on.get_bounding_client_rect(),
                row.get_bounding_client_rect(),
            );
            let out = on.right() < all.left() + 8.0 || on.left() > all.right() - 8.0;
            if out {
                #[allow(clippy::cast_possible_truncation)] // some pixels
                row.set_scroll_left(row.scroll_left() + (on.left() - all.left()) as i32);
            }
        }
    });
    // A wheel that turns one way only goes along the row.
    let wheel = move |ev: web_sys::WheelEvent| {
        if let Some(row) = row.get_untracked()
            && ev.delta_x() == 0.0
            && row.scroll_width() > row.client_width()
        {
            ev.prevent_default();
            #[allow(clippy::cast_possible_truncation)] // some pixels
            row.set_scroll_left(row.scroll_left() + ev.delta_y() as i32);
        }
    };
    view! {
        <div class="strip-pictures" role="radiogroup" aria-label=t(T::EditPictures) data-testid="manual-pictures" data-src=move || m.src.get()
            node_ref=row on:keydown=move |ev| m.preview.arrows(&ev) on:wheel=wheel>
            <For each=move || order.get() key=Clone::clone let:path>{one(path)}</For>
        </div>
        {other(ctx)}
    }
}

/// A picture of the computer, written at once.
fn other(ctx: StudioCtx) -> impl IntoView {
    let m = ctx.tools.manual;
    let upload = NodeRef::<leptos::html::Input>::new();
    let picked = move |_| {
        let Some(input) = upload.get() else { return };
        let file = input.files().and_then(|l| l.get(0));
        input.set_value("");
        if let Some(f) = file {
            ctx.manual_upload(f);
        }
    };
    view! {
        <input type="file" accept="image/*" hidden node_ref=upload data-testid="manual-image-input" on:change=live(picked)/>
        <button class="btn small strip-other" data-testid="manual-upload" data-tip=t(T::EditOtherPicture) disabled=move || m.busy.get()
            on:click=move |_| { if let Some(i) = upload.get() { i.click(); } }>
            {icon(Glyph::Upload)}<span class="strip-other-words">{t(T::EditOtherPicture)}</span>
        </button>
    }
}
