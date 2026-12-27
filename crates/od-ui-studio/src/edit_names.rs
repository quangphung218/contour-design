//! The name of the element picked at the left of the Edit strip, and the boxes
//! around it (#696): a press picks one, the pointer or the focus on it outlines
//! it in the page. What each is called is in [`crate::names`].

use super::bridge;
use super::edit_colors::{close_and_keep, focus_pressed, leaves};
use super::focus::menu_keys;
use super::icons::{Glyph, icon};
use super::menu_scrim::MenuFocus;
use super::studio::StudioCtx;
use super::tasks::live;
use crate::element_name::ElementName;
use crate::i18n::{T, t};
use crate::names::{Around, Named, Outer};
use crate::preview_bridge as pb;
use crate::strip::ElementKind;
use leptos::html::Div;
use leptos::prelude::*;

/// The word of the kind, which is never cut, and the name, which is. A text of
/// the page: it goes in as text.
fn words(named: &Named) -> impl IntoView + use<> {
    let name = (!named.name.is_empty()).then(|| {
        view! { <span class="strip-own-name">": "<bdi>{named.name.clone()}</bdi></span> }
    });
    view! { <span class="strip-word">{named.word()}</span>{name} }
}

/// Outlines `el` in the page while the pointer or the focus is on its name. A
/// name drawn under a pointer that nobody moves outlines nothing.
fn outlined(el: &ElementName) -> (Callback<()>, Callback<()>) {
    let el = el.clone();
    let on = StoredValue::new(false);
    let show = Callback::new(move |()| {
        if !on.get_value() {
            on.set_value(true);
            bridge::post_main(&pb::outline(Some(&el)));
        }
    });
    let hide = move || {
        if on.try_update_value(std::mem::take) == Some(true) {
            bridge::post_main(&pb::outline(None));
        }
    };
    on_cleanup(hide);
    (show, Callback::new(move |()| hide()))
}

/// `menu`: in the menu of the others.
fn outer(ctx: StudioCtx, one: Outer, menu: bool, class: &'static str) -> impl IntoView {
    let (show, hide) = outlined(&one.el);
    let full = one.named.full();
    let el = one.el;
    let selector = el.shown().to_owned();
    view! {
        <button class=class role=menu.then_some("menuitem") title=full data-selector=selector
            data-testid=if menu { "manual-other-parent" } else { "manual-parent" }
            on:mousemove=move |_| show.run(()) on:mouseleave=move |_| hide.run(())
            on:focus=move |_| show.run(()) on:blur=live(move |_| hide.run(()))
            on:click=move |_| {
                hide.run(());
                ctx.manual_outer(&el, false);
            }>
            {words(&one.named)}
        </button>
    }
}

/// The name of `el`, and the names of the boxes around it.
pub(super) fn names(
    ctx: StudioCtx,
    el: &ElementName,
    kind: ElementKind,
    tag: &str,
) -> impl IntoView + use<> {
    let around = {
        let el = el.clone();
        // While the page is read again for another one, they stay.
        Memo::new(move |before: Option<&Option<Around>>| {
            ctx.tools.inspected.with(|i| {
                let i = i.as_ref().filter(|i| i.el == el && !i.missing);
                i.map(|i| Around::of(kind, i))
                    .or_else(|| before.cloned().flatten())
            })
        })
    };
    let own = Memo::new(move |_| around.with(|a| a.as_ref().map(|a| a.own.clone())));
    let outers =
        Memo::new(move |_| around.with(|a| a.as_ref().map(|a| (a.shown.clone(), a.more.clone()))));
    let selector = el.shown().to_owned();
    view! {
        <span class="strip-kind" data-testid="manual-element" data-tag=tag.to_owned() data-selector=selector
            title=move || own.get().map(|o| o.full())>
            {move || own.get().map(|o| words(&o))}
        </span>
        {move || outers.get().map(|(shown, more)| parents(ctx, own, shown, more))}
    }
}

fn parents(
    ctx: StudioCtx,
    own: Memo<Option<Named>>,
    shown: Vec<Outer>,
    more: Vec<Outer>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let wrap = NodeRef::<Div>::new();
    let menu = NodeRef::<Div>::new();
    close_and_keep(open, wrap);
    // A narrow strip has room for one, a tiny one for none: the menu has them.
    let hidden = shown.clone();
    let class = match (more.is_empty(), hidden.len()) {
        (true, 0) => None,
        (true, 1) => Some("menu-wrap strip-parents strip-tiny"),
        (true, _) => Some("menu-wrap strip-parents strip-narrow"),
        _ => Some("menu-wrap strip-parents"),
    };
    let shown = shown.into_iter().enumerate().map(|(i, one)| {
        let (word, class) = if i == 0 {
            ("strip-in", "strip-parent")
        } else {
            ("strip-in strip-wide", "strip-parent strip-wide")
        };
        view! {
            <span class=word>{t(T::EditIn)}</span>
            {outer(ctx, one, false, class)}
        }
    });
    let items = StoredValue::new((hidden, more));
    let list = move || {
        let (hidden, more) = items.get_value();
        let classes = ["menu-item strip-tiny", "menu-item strip-narrow"];
        let hidden = hidden.into_iter().zip(classes);
        let hidden = hidden.map(|(one, class)| outer(ctx, one, true, class));
        view! {
            // The button is on the name there, which has no tip then.
            <div class="strip-parents-own strip-tiny" aria-hidden="true">{move || own.get().map(|o| o.full())}</div>
            {hidden.collect_view()}
            {more.into_iter().map(|one| outer(ctx, one, true, "menu-item")).collect_view()}
        }
    };
    let others = class.map(|class| view! {
        <div class=class node_ref=wrap on:focusout=live(move |ev| leaves(&ev, open, wrap))>
            <button class="icon-btn small" aria-label=t(T::EditOtherBoxes) data-tip=t(T::EditOtherBoxes) aria-haspopup="menu"
                aria-expanded=move || open.get().to_string() data-testid="manual-parents"
                on:click=move |ev| {
                    focus_pressed(&ev);
                    open.update(|o| *o = !*o);
                }>
                {icon(Glyph::More)}
            </button>
            <Show when=move || open.get()>
                <MenuFocus menu=menu on_close=move || open.set(false)/>
                // WebKit on a Mac gives a button no focus at a press: the menu
                // takes it, or it goes to the strip and `leaves` closes this.
                <div class="menu up left strip-parents-menu" role="menu" tabindex="-1" aria-label=t(T::EditOtherBoxes) data-testid="manual-parents-menu" node_ref=menu
                    on:keydown=move |ev| if !ev.alt_key() { menu_keys(&ev, ".menu-item") }>
                    {list()}
                </div>
            </Show>
        </div>
    });
    view! {
        {shown.collect_view()}
        {others}
    }
}
