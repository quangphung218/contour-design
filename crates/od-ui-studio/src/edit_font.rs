//! The Font control of the Edit strip (#696): a menu that shows each font in
//! its own letters, those of the page first, and the three weights. A
//! `<select>` would not say which line the pointer rests on.

use super::edit_colors::{close_and_keep, focus_pressed, leaves};
use super::edit_preview::{Look, look, value_styles};
use super::edit_strip::{ONE_FAMILY, ONE_WEIGHT, try_value, value_of};
use super::focus::roving;
use super::icons::{Glyph, icon};
use super::menu_scrim::MenuFocus;
use super::studio::StudioCtx;
use super::tasks::live;
use crate::element_name::ElementName;
use crate::i18n::{T, t};
use leptos::html::Div;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

/// Fonts to choose beside those of the page: every computer has them, or one
/// like them.
const OTHER_FONTS: [&str; 6] = [
    "system-ui, sans-serif",
    "Arial, sans-serif",
    "Verdana, sans-serif",
    "Georgia, serif",
    "\"Times New Roman\", serif",
    "\"Courier New\", monospace",
];

const WEIGHTS: [(&str, T); 3] = [
    ("400", T::EditRegular),
    ("500", T::EditMedium),
    ("700", T::EditBold),
];

/// The first family of `stack`, with no quotes.
fn family_name(stack: &str) -> String {
    let first = stack.split(',').next().unwrap_or(stack).trim();
    first.trim_matches(['"', '\'']).to_owned()
}

fn weight_name(weight: &str) -> String {
    let known = WEIGHTS.iter().find(|(w, _)| *w == weight);
    known.map_or_else(|| weight.to_owned(), |(_, name)| t(*name).to_owned())
}

pub(super) fn font_field(
    ctx: StudioCtx,
    el: &ElementName,
    refused: RwSignal<bool>,
) -> impl IntoView + use<> {
    let of = |prop: &'static str| {
        let el = el.clone();
        Memo::new(move |_| value_of(ctx, &el, prop))
    };
    let now = of("font-family");
    let weight = of("font-weight");
    let el = StoredValue::new(el.clone());
    let wrap = NodeRef::<Div>::new();
    let open = RwSignal::new(false);
    close_and_keep(open, wrap);
    view! {
        <div class="strip-fonts" node_ref=wrap on:focusout=live(move |ev| leaves(&ev, open, wrap))>
            <button class="input small strip-font" data-testid="manual-style-font-family" data-value=move || now.get()
                aria-haspopup="dialog" aria-expanded=move || open.get().to_string()
                on:click=move |ev| {
                    focus_pressed(&ev);
                    open.update(|o| *o = !*o);
                }>
                <span class="visually-hidden">{t(T::PropFont)}": "</span>
                <span class="strip-font-name" style:font-family=move || now.get()>{move || family_name(&now.get())}</span>
                <span class="strip-font-weight" data-testid="manual-style-font-weight" data-value=move || weight.get()>{move || weight_name(&weight.get())}</span>
                {icon(Glyph::ChevronDown)}
            </button>
            <Show when=move || open.get()>
                {font_menu(ctx, el, now, weight, open, refused)}
            </Show>
        </div>
    }
}

fn font_menu(
    ctx: StudioCtx,
    el: StoredValue<ElementName>,
    now: Memo<String>,
    weight: Memo<String>,
    open: RwSignal<bool>,
    refused: RwSignal<bool>,
) -> impl IntoView {
    let m = ctx.tools.manual;
    let menu = NodeRef::<Div>::new();
    let choose = move |props: &'static [&'static str], value: &str| {
        refused.set(!try_value(ctx, &el.get_value(), props, value));
        m.preview.end();
        open.set(false);
    };
    let choice = move |props: &'static [&'static str],
                       value: String,
                       name: String,
                       now: Memo<String>,
                       stop: bool| {
        let value = StoredValue::new(value);
        let on = move || now.with(|n| value.with_value(|v| v == n));
        let look = el.with_value(|el| {
            look(ctx, el, on, move |el| {
                value.with_value(|v| value_styles(ctx, el, props, v))
            })
        });
        let family = props[0] == "font-family";
        view! {
            <button class=if family { "menu-item strip-font-item" } else { "seg" } role="radio" aria-checked=move || on().to_string()
                class:active=on tabindex=move || roving(on() || stop)
                data-testid=if family { "manual-font" } else { "manual-weight" } data-value=value.get_value()
                style:font-family=family.then(|| value.get_value())
                on:mouseenter=move |_| look.run(Look::Enter) on:mousemove=move |_| look.run(Look::Move) on:mouseleave=move |_| look.run(Look::Leave)
                on:focus=move |_| look.run(Look::Focus) on:blur=live(move |_| look.run(Look::Blur)) on:click=move |_| value.with_value(|v| choose(props, v))>
                <span class="truncate">{name}</span>
            </button>
        }
    };
    let current = now.get_untracked();
    let mut here = m.fonts.get_untracked();
    if !here.contains(&current) && !OTHER_FONTS.contains(&current.as_str()) {
        here.insert(0, current);
    }
    let others: Vec<String> = OTHER_FONTS
        .iter()
        .filter(|f| !here.iter().any(|h| family_name(h) == family_name(f)))
        .map(|f| (*f).to_owned())
        .collect();
    let family = move |f: String| {
        let name = family_name(&f);
        choice(ONE_FAMILY, f, name, now, false)
    };
    let known = move || weight.with_untracked(|w| WEIGHTS.iter().any(|(k, _)| k == w));
    // Opened, the focus is on the font that the element has.
    Effect::new(move |_| {
        let Some(menu) = menu.get() else { return };
        request_animation_frame(move || {
            let chosen = menu
                .query_selector("[aria-checked=true]")
                .ok()
                .flatten()
                .and_then(|c| c.dyn_into::<web_sys::HtmlElement>().ok());
            if let Some(chosen) = chosen {
                let _ = chosen.focus();
            }
        });
    });
    view! {
        <MenuFocus menu=menu on_close=move || open.set(false)/>
        <div class="popover up left strip-fonts-pop" role="dialog" aria-label=t(T::PropFont) data-testid="manual-fonts-pop" node_ref=menu>
            <div class="strip-fonts-list" role="radiogroup" aria-label=t(T::PropFont) on:keydown=move |ev| m.preview.arrows(&ev)>
                <span class="strip-fonts-title">{t(T::EditFontHere)}</span>
                {here.into_iter().map(family).collect_view()}
                <span class="strip-fonts-title">{t(T::EditFontOthers)}</span>
                {others.into_iter().map(family).collect_view()}
            </div>
            <div class="segmented small strip-weights" role="radiogroup" aria-label=t(T::PropWeight) data-testid="manual-weights"
                on:keydown=move |ev| m.preview.arrows(&ev)>
                {WEIGHTS.iter().enumerate().map(|(i, (w, name))| {
                    choice(ONE_WEIGHT, (*w).to_owned(), t(*name).to_owned(), weight, i == 0 && !known())
                }).collect_view()}
            </div>
        </div>
    }
}
