//! The strip of edit mode under the page (#696): the picked element's kind,
//! Undo, Redo, "All properties", Delete, Discard, Save and Close; below them
//! the four controls of that kind. "All properties" holds all 14 style
//! properties, the layers, the attributes, the HTML and the CSS of the styles
//! tried.
//!
//! The strip keeps one height, with and without an element picked. Only a line
//! that says something (a Save refused, the AI at work) makes it higher, on
//! top: the buttons below it stay where they are under a press.

use super::bridge;
use super::edit_cards::{cards_switch, show_cards};
use super::edit_colors::{self, color_field, has_image};
use super::edit_font::font_field;
use super::edit_handles::follow_section;
use super::edit_preview::{Look, guard_preview, look, value_styles};
use super::edit_ruler::{reading, ruler, size_words};
use super::focus::{focus_while_open, roving};
use super::icons::{Glyph, icon};
use super::manual_edit::{Problem, Unread, View, ask_for_element};
use super::preview_tools::ToolStatus;
use super::studio::StudioCtx;
use super::tasks::live;
use crate::element_name::ElementName;
use crate::i18n::{T, t, tf};
use crate::manual_model::Drafts;
use crate::preview_bridge::{self as pb, Inspected, Override};
use crate::strip::{self, Control, ElementKind};
use leptos::prelude::*;

/// The style properties of "All properties", in order (the bridge's inspect
/// reports each), with their plain names.
const STYLE_PROPS: [(&str, T); 14] = [
    ("color", T::PropColor),
    ("background-color", T::PropBackground),
    ("opacity", T::PropOpacity),
    ("font-family", T::PropFont),
    ("font-size", T::PropFontSize),
    ("font-weight", T::PropWeight),
    ("line-height", T::PropLineHeight),
    ("letter-spacing", T::PropLetterSpacing),
    ("text-align", T::PropAlign),
    ("padding", T::PropPadding),
    ("margin", T::PropMargin),
    ("border-radius", T::PropRadius),
    ("width", T::PropWidth),
    ("height", T::PropHeight),
];

/// What the strip shows.
#[derive(Clone, PartialEq)]
enum What {
    Nothing,
    Reading,
    /// It could not be read, in the user's words.
    Failed(String),
    /// Nothing of it can be written by hand (#692).
    NotByHand(Box<Inspected>),
    Element(Picked),
}

/// The element the controls are for. Drawn again only when one of these is
/// another: a read of the same element after a write keeps the field typed in.
#[derive(Clone, PartialEq)]
struct Picked {
    el: ElementName,
    tag: String,
    kind: ElementKind,
    controls: &'static [Control],
    text_only: bool,
    /// A script of the page changes its text (#705).
    text_by_script: bool,
    /// `Manual::anew`.
    anew: u32,
}

fn what_now(ctx: StudioCtx, before: Option<&What>) -> What {
    let m = ctx.tools.manual;
    let Some(el) = m.selected.get() else {
        return What::Nothing;
    };
    let (tag, text_only, text_by_script) = match m.element.get() {
        None => return What::Reading,
        Some(Err(Unread::Failed(why))) => return What::Failed(why),
        Some(Err(Unread::NotInSource(i))) => return What::NotByHand(i),
        Some(Ok(read)) => (read.tag, read.text_only, read.text_by_script),
    };
    ctx.tools.inspected.with(|i| {
        let Some(i) = i.as_ref().filter(|i| i.el == el && !i.missing) else {
            return What::Reading;
        };
        // A link that gets a background stays the link it was picked as.
        let was = match before {
            Some(What::Element(p)) if p.el == el && p.tag == tag => Some(p.kind),
            _ => None,
        };
        let kind = was.unwrap_or_else(|| ElementKind::of(&tag, i.text_only || text_only, &i.facts));
        What::Element(Picked {
            controls: kind.controls(i.facts.paints, tag == "a"),
            el,
            tag,
            kind,
            text_only,
            text_by_script,
            anew: m.anew.get(),
        })
    })
}

#[component]
pub fn EditStrip(ctx: StudioCtx) -> impl IntoView {
    let tools = ctx.tools;
    let m = tools.manual;
    let node = NodeRef::<leptos::html::Aside>::new();
    focus_while_open(node, |_| None);
    edit_colors::read_design(ctx);
    guard_preview(ctx);
    let what = Memo::new(move |before| what_now(ctx, before));
    show_cards(ctx);
    follow_section(
        ctx,
        Memo::new(move |_| match what.get() {
            What::Element(p) => p.controls.contains(&Control::SpaceAbove).then_some(p.el),
            _ => None,
        }),
    );
    let typing = Memo::new(move |_| tools.typing_now());
    // The controls come in a turn of their own, before the next paint. After a
    // presentation the element is read already: drawn with the strip in one
    // call, they overflow the stack of the wasm, and the app stops.
    let drawn = RwSignal::new(false);
    Effect::new(move |_| drawn.set(true));
    // Not taken out while a text is typed: the fields stay as they are. But
    // why it cannot be changed is said in the line of the typing then.
    let main = Memo::new(move |_| {
        let what = drawn.get().then(|| what.get())?;
        (!typing.get() || matches!(what, What::Element(_))).then_some(what)
    });
    view! {
        <aside class="edit-strip" class:all=move || m.all_open.get() data-testid="tool-panel" tabindex="-1"
            aria-label=t(T::Edit) node_ref=node>
            <StripLines ctx=ctx/>
            <StripHead ctx=ctx what=what/>
            <div class="strip-body" data-testid="manual-edit-panel">
                {move || typing.get().then(|| view! {
                    <div class="strip-message" data-testid="edit-typing">
                        <span>{t(T::EditTyping)}</span>
                        {move || match what.get() {
                            What::NotByHand(i) => Some(by_hand_not(ctx, *i, "")),
                            _ => None,
                        }}
                        <button class="btn small" data-testid="edit-typing-done" on:click=move |_| ctx.end_typing()>{t(T::EditDone)}</button>
                    </div>
                })}
                <div class="strip-main" class:away=move || typing.get()>
                    {move || main.get().map(|what| body(ctx, what, ""))}
                </div>
                <Show when=move || m.all_open.get()>
                    <AllProperties ctx=ctx what=main/>
                </Show>
            </div>
        </aside>
    }
}

/// What needs a word: a write refused, a change of doubtful place, the AI at
/// work, a text not written.
#[component]
fn StripLines(ctx: StudioCtx) -> impl IntoView {
    let m = ctx.tools.manual;
    let problem = move |p: Problem| {
        let of = p.of.map(|(el, tag)| {
            let (title, gone) = (el.shown().to_owned(), el.clone());
            let name = format!("<{tag}>");
            view! {
                <button class="btn small mono" data-testid="manual-other" title=title
                    on:click=move |_| ctx.manual_select(&el, true)>{name.clone()}</button>
                <button class="btn small ghost" data-testid="manual-other-discard"
                    aria-label=format!("{}: {name}", t(T::Discard))
                    on:click=move |_| ctx.discard_element(&gone)>{t(T::Discard)}</button>
            }
        });
        view! {
            <p class="strip-line danger" role="alert" data-testid="manual-error">
                {icon(Glyph::Warning)}
                <span class="grow" title=p.text.clone()>{p.text.clone()}</span>
                {of}
                {p.retry.then(|| view! {
                    <button class="btn small" data-testid="manual-retry" disabled=move || !can_save(ctx)
                        on:click=move |_| ctx.manual_save()>{t(T::TryAgain)}</button>
                })}
            </p>
        }
    };
    view! {
        <div class="strip-lines">
            {move || m.error.get().map(problem)}
            {move || (working(ctx) && ctx.edit_changes() > 0).then(|| view! {
                <p class="strip-line" role="status" data-testid="manual-ai-works">
                    {icon(Glyph::Info)}<span class="grow">{t(T::EditAiWorks)}</span>
                </p>
            })}
            {move || m.doubt.get().then(|| view! {
                <p class="strip-line" role="alert" data-testid="manual-doubt">
                    {icon(Glyph::Warning)}
                    <span class="grow" title=t(T::ManualDoubt)>{t(T::ManualDoubt)}</span>
                    <button class="btn small" data-testid="manual-doubt-keep" on:click=move |_| m.settle(true)>{t(T::ManualDoubtKeep)}</button>
                    <button class="btn small ghost" data-testid="manual-doubt-discard" on:click=move |_| m.settle(false)>{t(T::Discard)}</button>
                </p>
            })}
            <ToolStatus ctx=ctx/>
        </div>
    }
}

/// The AI is changing files of the project: a Save now would write to a page
/// that is on its way to another one.
fn working(ctx: StudioCtx) -> bool {
    ctx.live_run.with(Option::is_some)
}

fn can_save(ctx: StudioCtx) -> bool {
    let m = ctx.tools.manual;
    !m.busy.get() && !working(ctx) && ctx.edit_changes() > m.doubted()
}

/// The kind of the element picked, what is said of it, and which cards change
/// with it. Drawn in a frame of its own: the head is a large view, and in one
/// call with this it overflows the stack of the wasm.
#[inline(never)]
fn strip_name(ctx: StudioCtx, what: Memo<What>) -> AnyView {
    let tools = ctx.tools;
    let name = move || match what.get() {
        What::Element(p) => {
            let notice = p.text_by_script.then(|| {
                let words = if p.text_only {
                    T::NotByHandText
                } else {
                    T::NotByHandElement
                };
                let el = p.el.clone();
                // As the page shows it, not as the source has it.
                let shown = move || {
                    let i = tools.inspected.get_untracked().filter(|i| i.el == el)?;
                    Some(Inspected {
                        text_only: i.text_only || p.text_only,
                        ..i
                    })
                };
                not_by_hand(ctx, words, "", shown)
            });
            view! {
                <span class="strip-kind" data-testid="manual-element" data-tag=p.tag.clone() title=p.el.shown().to_owned()>{t(p.kind.label())}</span>
                {notice}
            }
            .into_any()
        }
        _ => view! { <span class="strip-kind">{t(T::Edit)}</span> }.into_any(),
    };
    let card = Memo::new(move |_| match what.get() {
        What::Element(p) if p.kind == ElementKind::Card => Some(p.el),
        _ => None,
    });
    view! {
        <div class="strip-name">
            {name}
            {move || card.get().map(|el| cards_switch(ctx, el).into_any())}
        </div>
    }
    .into_any()
}

#[component]
fn StripHead(ctx: StudioCtx, what: Memo<What>) -> impl IntoView {
    let tools = ctx.tools;
    let m = tools.manual;
    let changes = Memo::new(move |_| ctx.edit_changes());
    let can_undo = move || m.history.with(|h| h.to_undo().is_some()) || tools.text_pending();
    let can_redo = move || m.history.with(|h| h.to_redo().is_some());
    let saved = move || {
        let text = tools.saved_status.get()?;
        let here = tools.status_for.with(|p| *p == ctx.active())
            && tools.status.with(|s| s.as_ref() == Some(&text));
        (here && changes.get() == 0).then(|| view! {
            <span class="strip-saved" title=text data-testid="manual-saved">{icon(Glyph::Check)}{t(T::EditSaved)}</span>
        })
    };
    let count = move || changes.get().to_string();
    let save_words = move || match changes.get() {
        0 | 1 => t(T::EditSaveOne).to_owned(),
        n => tf(T::EditSaveMany, &[&n.to_string()]),
    };
    let none = move || changes.get() == 0;
    view! {
        <div class="strip-head">
            {strip_name(ctx, what)}
            <button class="icon-btn" aria-label=t(T::ManualUndo) data-tip=t(T::ManualUndo) data-testid="manual-undo"
                disabled=move || m.busy.get() || !can_undo() on:click=move |_| ctx.manual_history(true)>
                {icon(Glyph::Restore)}
            </button>
            <button class="icon-btn" aria-label=t(T::ManualRedo) data-tip=t(T::ManualRedo) data-testid="manual-redo"
                disabled=move || m.busy.get() || !can_redo() on:click=move |_| ctx.manual_history(false)>
                {icon(Glyph::Redo)}
            </button>
            <span class="head-divider"></span>
            <button class="btn small ghost strip-all" data-testid="manual-all" aria-label=t(T::EditAllProperties) data-tip=t(T::EditAllProperties)
                aria-expanded=move || m.all_open.get().to_string()
                on:click=move |_| {
                    // With no element there are no properties: the layers.
                    if !m.all_open.get_untracked() && m.selected.with_untracked(Option::is_none) {
                        m.view.set(View::Layers);
                    }
                    m.all_open.update(|o| *o = !*o);
                }>
                {icon(Glyph::Tweaks)}<span class="strip-wide">{t(T::EditAllProperties)}</span>
            </button>
            <span class="strip-wide head-divider"></span>
            <button class="icon-btn strip-wide" aria-label=t(T::Delete) data-tip=t(T::Delete) data-testid="manual-delete"
                disabled=move || m.busy.get() || !m.whole() on:click=move |_| ctx.manual_delete()>
                {icon(Glyph::Delete)}
            </button>
            <span class="head-divider"></span>
            // The room of both buttons is kept: they come as a value is typed,
            // and would move Undo from under a press.
            <div class="strip-save">
                <span class="strip-saved-slot" role="status">{saved}</span>
                <span class="strip-changes" class:unseen=none>
                    <button class="btn small ghost" data-testid="manual-discard" disabled=move || m.busy.get() || none()
                        aria-label=t(T::EditDiscard) data-tip=t(T::EditDiscard) on:click=move |_| ctx.manual_discard()>
                        <span class="strip-wide">{t(T::EditDiscard)}</span><span class="strip-narrow">{icon(Glyph::Reset)}</span>
                    </button>
                    <button class="btn small primary" data-testid="manual-save" data-count=count
                        disabled=move || !can_save(ctx) on:click=move |_| ctx.manual_save()>
                        <span class="strip-wide strip-sized">
                            <span class="unseen" aria-hidden="true">{tf(T::EditSaveMany, &["88"])}</span>
                            <span>{save_words}</span>
                        </span>
                        <span class="strip-narrow strip-sized">
                            <span class="unseen" aria-hidden="true">{tf(T::EditSaveShort, &["88"])}</span>
                            <span>{move || tf(T::EditSaveShort, &[&count()])}</span>
                        </span>
                    </button>
                </span>
            </div>
            <button class="icon-btn" aria-label=t(T::Close) data-tip=t(T::Close) data-tip-pos="left" data-testid="tool-close" on:click=move |_| ctx.leave_edit()>
                {icon(Glyph::Close)}
            </button>
        </div>
    }
}

/// `words`: why the `element` cannot be changed by hand (#692, #705), and a
/// button that asks the AI for it, as the page shows it at the press. `at`:
/// put into the test ids of the copy in "All properties".
fn not_by_hand(
    ctx: StudioCtx,
    words: T,
    at: &'static str,
    element: impl Fn() -> Option<Inspected> + 'static,
) -> impl IntoView {
    view! {
        <span class="strip-by-ai" role="alert" data-testid=format!("manual{at}-not-in-source")>
            <span class="strip-why" title=t(words)>{t(words)}</span>
            <button class="btn small" data-testid=format!("manual{at}-ask-ai") on:click=move |_| {
                if let (Some(file), Some(i)) = (ctx.active_untracked(), element()) {
                    ctx.ask_ai(&ask_for_element(&file, &i));
                }
            }>
                {t(T::AskTheAi)}
            </button>
        </span>
    }
}

/// [`not_by_hand`] of an element that the source does not have.
fn by_hand_not(ctx: StudioCtx, i: Inspected, at: &'static str) -> impl IntoView + use<> {
    let words = if i.text_only {
        T::NotByHandText
    } else {
        T::NotByHandElement
    };
    not_by_hand(ctx, words, at, move || Some(i.clone()))
}

/// What the strip shows of the element picked, or why nothing. `at`: see
/// [`not_by_hand`].
fn body(ctx: StudioCtx, what: What, at: &'static str) -> AnyView {
    match what {
        What::Nothing => view! { <p class="strip-message" data-testid=format!("edit{at}-hint")>{t(T::EditHint)}</p> }.into_any(),
        What::Reading => view! { <div class="skeleton strip-skeleton"></div> }.into_any(),
        What::Failed(why) => view! {
            <p class="strip-message error-text" role="alert" data-testid=format!("manual{at}-read-error")>{why}</p>
        }
        .into_any(),
        What::NotByHand(i) => {
            view! { <div class="strip-message">{by_hand_not(ctx, *i, at)}</div> }.into_any()
        }
        What::Element(p) => view! {
            <div class="strip-controls" data-testid="manual-controls">
                {p.controls.iter().map(|c| control(ctx, &p.el, *c, p.controls)).collect_view()}
            </div>
        }
        .into_any(),
    }
}

/// The style tried for `prop` of `el`, if any.
pub(super) fn tried(ctx: StudioCtx, el: &ElementName, prop: &str) -> Option<Override> {
    ctx.tools
        .overrides
        .with(|l| l.iter().find(|o| o.el == *el && o.prop == prop).cloned())
}

/// The value of `prop` that `el` has: the one tried, else the page's.
fn own_value(ctx: StudioCtx, el: &ElementName, prop: &str) -> String {
    if let Some(o) = tried(ctx, el, prop) {
        return strip::plain_value(&o.value).to_owned();
    }
    ctx.tools.inspected.with(|i| {
        i.as_ref()
            .and_then(|i| i.seen(el))
            .and_then(|s| s.styles.get(prop))
            .map(|v| strip::rounded(v))
            .unwrap_or_default()
    })
}

/// The value of `prop` that `el`, the element picked, has, and the cards that
/// change with it: empty where they have several.
pub(super) fn value_of(ctx: StudioCtx, el: &ElementName, prop: &str) -> String {
    let mut all = values_of(ctx, el, prop);
    if all.len() > 1 {
        return String::new();
    }
    all.pop().unwrap_or_default()
}

/// Each value of [`value_of`] once.
fn values_of(ctx: StudioCtx, el: &ElementName, prop: &str) -> Vec<String> {
    let mut all = Vec::new();
    for el in ctx.targets(el) {
        let value = own_value(ctx, &el, prop);
        if !all.contains(&value) {
            all.push(value);
        }
    }
    all
}

/// Tries `value` for each of `props` of `el`, the element picked, and of the
/// cards that change with it. One that was made to win over the page's
/// own (`!important`) goes on so. `false`: it is no value. A background's
/// colour takes the place of its gradient or picture, which would hide it.
pub(super) fn try_value(
    ctx: StudioCtx,
    el: &ElementName,
    props: &[&'static str],
    value: &str,
) -> bool {
    let mut all = Vec::new();
    for el in untrack(|| ctx.targets(el)) {
        for (prop, value) in styles_for(ctx, &el, props, value) {
            let strong = untrack(|| tried(ctx, &el, prop))
                .is_some_and(|o| !o.unfollowed && strip::plain_value(&o.value) != o.value);
            let value = if strong {
                format!("{value} !important")
            } else {
                value.to_owned()
            };
            all.push((el.clone(), prop, value));
        }
    }
    let known = ctx.set_overrides(&all);
    // After it: the page goes from the preview to the value in one step.
    ctx.tools.manual.preview.end();
    known
}

/// The styles that `value` for `props` of `el` is.
pub(super) fn styles_for<'a>(
    ctx: StudioCtx,
    el: &ElementName,
    props: &[&'static str],
    value: &'a str,
) -> Vec<(&'static str, &'a str)> {
    let [color, image] = strip::BACKGROUND;
    let own = props.iter().filter(|p| **p != image).map(|p| (*p, value));
    let mut all: Vec<_> = own.collect();
    if props.contains(&color) && untrack(|| has_image(ctx, el)) {
        all.push((image, "none"));
    }
    all
}

/// Puts `props` of `el`, the element picked, back to what the page has, and of
/// each card that changes with it; the parts of a background go together.
pub(super) fn put_back(ctx: StudioCtx, el: &ElementName, props: &[&'static str]) {
    let [color, image] = strip::BACKGROUND;
    let more = props.contains(&color) && !props.contains(&image);
    let mut gone = Vec::new();
    for el in untrack(|| ctx.targets(el)) {
        for prop in props.iter().copied().chain(more.then_some(image)) {
            if untrack(|| tried(ctx, &el, prop)).is_some() {
                gone.push((el.clone(), prop.to_owned()));
            }
        }
    }
    ctx.reset_overrides(&gone);
    ctx.tools.manual.preview.end();
}

/// A property whose value is a length, or up to four.
fn is_length(prop: &str) -> bool {
    matches!(
        prop,
        "font-size" | "letter-spacing" | "margin" | "border-radius" | "width" | "height"
    ) || prop.starts_with("padding")
}

/// How far one step of the arrow keys goes; none for a property of words.
fn step_of(prop: &str) -> Option<f64> {
    match prop {
        "opacity" | "letter-spacing" => Some(0.1),
        "font-weight" => Some(100.0),
        "line-height" => Some(1.0),
        _ => is_length(prop).then_some(1.0),
    }
}

/// The button pressed goes with what it did: the focus stays at its control,
/// on the field of `prop`. Not where the user went on to another field before
/// the next frame: the keys typed there would go to this one.
fn focus_field_of(ev: &web_sys::MouseEvent, prop: &'static str) {
    use wasm_bindgen::JsCast;
    let control = ev
        .target()
        .and_then(|el| el.dyn_into::<web_sys::Element>().ok())
        .and_then(|el| el.closest(".strip-control, .strip-prop").ok().flatten());
    let Some(control) = control else { return };
    let focused = document().active_element();
    request_animation_frame(move || {
        let now = document().active_element();
        if now != focused && now.is_some_and(|el| el.tag_name() != "BODY") {
            return;
        }
        let find = |css: &str| control.query_selector(css).ok().flatten();
        // A size of two properties has one field, a choice its checked one.
        let field = find(&format!(
            "input[data-testid$=\"-{prop}\"], .strip-font[data-testid$=\"-{prop}\"], [role=slider]"
        ))
        .or_else(|| find("[role=radio][tabindex=\"0\"], input:not([type=color])"))
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok());
        if let Some(field) = field {
            let _ = field.focus();
        }
    });
}

/// A changed control: what it was, on a button that puts it back.
#[derive(Clone, PartialEq)]
enum Before {
    /// `transparent` for none.
    Color(String),
    Image(String),
    /// A length, with no `px`.
    Size(String),
    Words,
}

/// [`before_of_one`] of the element picked and of the cards that change with
/// it: in words where they had several.
fn before_of(ctx: StudioCtx, el: &ElementName, props: &[&'static str]) -> Option<Before> {
    let of = |el: ElementName| before_of_one(ctx, &el, props);
    let all: Vec<Before> = ctx.targets(el).into_iter().filter_map(of).collect();
    if all.windows(2).any(|w| w[0] != w[1]) {
        return Some(Before::Words);
    }
    all.into_iter().next()
}

fn before_of_one(ctx: StudioCtx, el: &ElementName, props: &[&'static str]) -> Option<Before> {
    let changed = props
        .iter()
        .any(|p| tried(ctx, el, p).is_some_and(|o| !o.unfollowed));
    if !changed {
        return None;
    }
    ctx.tools.inspected.with(|i| {
        let was = i.as_ref()?.seen(el)?.before;
        let [color, image] = strip::BACKGROUND;
        if let Some(image) = was.get(image).filter(|v| *v != "none") {
            return Some(Before::Image(image.clone()));
        }
        // Not told yet: nothing, for a moment.
        let (prop, value) = props.iter().find_map(|p| Some((*p, was.get(*p)?)))?;
        Some(match prop {
            "color" => Before::Color(value.clone()),
            p if p == color => Before::Color(value.clone()),
            p if is_length(p) => strip::even(&strip::rounded(value)).map_or(Before::Words, |v| {
                Before::Size(v.trim_end_matches("px").to_owned())
            }),
            _ => Before::Words,
        })
    })
}

/// The button of a changed control named `name`, which `back` puts back.
fn before_button(
    name: T,
    was: Before,
    prop: &'static str,
    back: impl Fn() + 'static,
) -> impl IntoView {
    let (chip, words) = match was {
        Before::Color(color) => (edit_colors::chip(Some(&color), None), None),
        Before::Image(image) => (edit_colors::chip(None, Some(&image)), None),
        Before::Size(size) => (icon(Glyph::Restore).into_any(), Some(size)),
        Before::Words => (icon(Glyph::Restore).into_any(), None),
    };
    // A narrow control leaves the size out: it is here too.
    let tip = match &words {
        Some(size) => format!("{}: {size}", t(T::EditBackTo)),
        None => t(T::EditBackTo).to_owned(),
    };
    let words = words.unwrap_or_else(|| t(T::EditBefore).to_owned());
    // The words that show come first: a voice command names them.
    let said = format!("{words}: {} ({})", t(T::EditBackTo), t(name));
    view! {
        <button class="strip-note strip-before" data-testid="manual-before" data-tip=tip aria-label=said
            on:click=move |ev| {
                back();
                focus_field_of(&ev, prop);
            }>
            {chip}<span class="strip-before-words">{words}</span>
        </button>
    }
}

/// "before" of an attribute: `value` goes back to `field` as it was.
fn attribute_note(
    ctx: StudioCtx,
    value: RwSignal<String>,
    field: fn(&Drafts) -> &String,
    name: T,
) -> impl IntoView {
    let m = ctx.tools.manual;
    let was = Memo::new(move |_| value.with(|now| m.attribute_before(now, field)));
    let changed = Memo::new(move |_| was.with(Option::is_some));
    let back = move || {
        if let Some(was) = was.get_untracked() {
            value.set(was);
        }
    };
    move || {
        changed
            .get()
            .then(|| before_button(name, Before::Words, "", back))
    }
}

/// What a control says of its value, beside its name.
fn note(
    ctx: StudioCtx,
    el: &ElementName,
    props: &'static [&'static str],
    refused: RwSignal<bool>,
) -> impl IntoView + use<> {
    let unfollowed = {
        let el = el.clone();
        Memo::new(move |_| {
            let kept = |el: &ElementName| {
                let one = |p: &&str| tried(ctx, el, p).is_some_and(|o| o.unfollowed);
                props.iter().any(one)
            };
            ctx.targets(&el).iter().any(kept)
        })
    };
    let mobile = {
        let el = el.clone();
        Memo::new(move |_| {
            props.iter().any(|p| {
                tried(ctx, &el, p).is_some_and(|o| !o.unfollowed)
                    && ctx.tools.inspected.with(|i| {
                        i.as_ref()
                            .is_some_and(|i| i.el == el && i.mobile.iter().any(|m| m == p))
                    })
            })
        })
    };
    let el = StoredValue::new(el.clone());
    let force = move |ev: web_sys::MouseEvent| {
        let el = el.get_value();
        let mut first = props[0];
        // A background goes with its gradient or picture, as in `put_back`.
        let props = if props.contains(&strip::BACKGROUND[0]) {
            &strip::BACKGROUND
        } else {
            props
        };
        let mut all = Vec::new();
        for el in untrack(|| ctx.targets(&el)) {
            for prop in props.iter().rev() {
                if let Some(o) = untrack(|| tried(ctx, &el, prop)).filter(|o| o.unfollowed) {
                    all.push((el.clone(), *prop, format!("{} !important", o.value)));
                    first = prop;
                }
            }
        }
        ctx.set_overrides(&all);
        ctx.tools.manual.error.set(None);
        focus_field_of(&ev, first);
    };
    view! {
        {move || (unfollowed.get() || refused.get()).then(|| view! {
            <span class="strip-note warn" role="alert" data-testid="manual-not-changed" title=t(T::EditNotChanged)>
                {icon(Glyph::Warning)}<span class="strip-note-words">{t(T::EditNotChanged)}</span>
            </span>
        })}
        {move || unfollowed.get().then(|| view! {
            <button class="strip-note strip-force" data-testid="manual-change-it" title=t(T::EditKeepsOld) on:click=force>{t(T::EditChangeIt)}</button>
        })}
        {move || (mobile.get() && !unfollowed.get()).then(|| view! {
            <span class="strip-note strip-mobile" title=t(T::EditMobileTip) data-testid="manual-mobile-too">
                {icon(Glyph::Phone)}<span class="strip-mobile-words">{t(T::EditMobileToo)}</span>
            </span>
        })}
    }
}

/// The field of the style `props` (all set to one value) of `el`. `own` says
/// how its value is shown; what is typed is tried once the field is left, or
/// at Enter.
#[component]
pub(super) fn StyleField(
    ctx: StudioCtx,
    el: ElementName,
    props: &'static [&'static str],
    label: T,
    testid: String,
    refused: RwSignal<bool>,
    #[prop(into)] shown: Signal<String>,
    /// Runs after Enter.
    #[prop(optional, into)]
    entered: Option<Callback<()>>,
) -> impl IntoView {
    let m = ctx.tools.manual;
    let prop = props[0];
    let node = NodeRef::<leptos::html::Input>::new();
    let el = StoredValue::new(el);
    let commit = move || {
        let Some(input) = node.get_untracked() else {
            return;
        };
        let typed = input.value().trim().to_owned();
        let was = shown.get_untracked();
        if m.typed.get_untracked().is_some() {
            m.typed.set(None);
        }
        let value = if is_length(prop) {
            strip::sized(&typed)
        } else {
            typed
        };
        if value.is_empty() || value == was {
            refused.set(false);
            input.set_value(&was);
            return;
        }
        refused.set(!try_value(ctx, &el.get_value(), props, &value));
    };
    let step = move |by: f64| {
        let Some(input) = node.get_untracked() else {
            return;
        };
        // Four values step from the first.
        let from = Some(input.value()).filter(|v| !v.trim().is_empty());
        let from = from.unwrap_or_else(|| untrack(|| own_value(ctx, &el.get_value(), prop)));
        if let Some(next) = strip::stepped(&from, by) {
            m.typed.set(None);
            // Weight, opacity: a number with no unit.
            let next = if is_length(prop) {
                next
            } else {
                next.trim_end_matches("px").to_owned()
            };
            refused.set(!try_value(ctx, &el.get_value(), props, &next));
        }
    };
    let unit = step_of(prop);
    let number = move || {
        let v = shown.get();
        let end = v
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-')))
            .unwrap_or(v.len());
        v[..end].parse::<f64>().ok().map(|n| n.to_string())
    };
    let words = move || match shown.get() {
        v if v.is_empty() => t(T::EditMixed).to_owned(),
        v => v,
    };
    view! {
        <input class="input small" node_ref=node data-testid=testid aria-label=t(label) autocomplete="off" spellcheck="false"
            role=unit.map(|_| "spinbutton")
            aria-valuenow=move || unit.and_then(|_| number())
            aria-valuetext=move || unit.map(|_| words())
            placeholder=move || shown.with(String::is_empty).then(|| t(T::EditMixed))
            prop:value=move || shown.get()
            on:input=live(move |ev| {
                refused.set(false);
                let changed = event_target_value(&ev).trim() != shown.get_untracked();
                m.typed.set(changed.then(|| prop.to_owned()));
            })
            on:change=live(move |_| commit())
            on:keydown=move |ev| {
                let by = match ev.key().as_str() {
                    "ArrowUp" => 1.0,
                    "ArrowDown" => -1.0,
                    "Enter" if !ev.is_composing() => {
                        commit();
                        if let Some(entered) = entered {
                            entered.run(());
                        }
                        return;
                    }
                    _ => return,
                };
                if let Some(unit) = unit {
                    ev.prevent_default();
                    step(by * unit * if ev.shift_key() { 10.0 } else { 1.0 });
                }
            }/>
    }
}

/// The colour input beside a colour's field, with the colour the page shows
/// (#709): the field may say `var(--accent)`.
pub(super) fn color_input(
    ctx: StudioCtx,
    el: &ElementName,
    prop: &'static str,
    label: T,
    testid: String,
    refused: RwSignal<bool>,
) -> impl IntoView + use<> {
    let color = {
        let el = el.clone();
        Memo::new(move |_| {
            let page = ctx.tools.inspected.with(|i| {
                let i = i.as_ref().filter(|i| i.el == el)?;
                i.colors.get(prop).cloned()
            });
            super::preview_tools::swatch_of(&page.unwrap_or_else(|| own_value(ctx, &el, prop)))
        })
    };
    let el = el.clone();
    view! {
        <input type="color" class="swatch" class:transparent=move || color.get().1 data-testid=testid aria-label=t(label)
            prop:value=move || color.get().0
            on:input=live(move |ev| {
                refused.set(!try_value(ctx, &el, props_of(prop), &event_target_value(&ev)));
            })/>
    }
}

/// `[prop]`, for as long as the app lives.
fn props_of(prop: &'static str) -> &'static [&'static str] {
    STYLE_PROPS
        .iter()
        .position(|(p, _)| *p == prop)
        .map_or(&[], |at| ONE_PROP[at])
}

pub(super) const ONE_FAMILY: &[&str] = &["font-family"];
pub(super) const ONE_WEIGHT: &[&str] = &["font-weight"];
const ONE_ALIGN: &[&str] = &["text-align"];

/// Each of [`STYLE_PROPS`] alone.
const ONE_PROP: [&[&str]; 14] = [
    &["color"],
    &["background-color"],
    &["opacity"],
    &["font-family"],
    &["font-size"],
    &["font-weight"],
    &["line-height"],
    &["letter-spacing"],
    &["text-align"],
    &["padding"],
    &["margin"],
    &["border-radius"],
    &["width"],
    &["height"],
];

/// The properties `c` sets, all to one value (Font: and those it shows a note
/// for).
fn control_props(c: Control) -> &'static [&'static str] {
    match c {
        Control::IconSize => &["width", "height"],
        Control::Font => &["font-family", "font-weight"],
        Control::Background => &strip::BACKGROUND,
        Control::SpaceAbove => &["padding-top"],
        Control::SpaceBelow => &["padding-bottom"],
        c => c.prop().map_or(&[], props_of),
    }
}

/// One of the four controls, `all`, for `el`.
fn control(ctx: StudioCtx, el: &ElementName, c: Control, all: &[Control]) -> AnyView {
    let refused = RwSignal::new(false);
    let props = control_props(c);
    let label = c.label();
    let mut size = None;
    let field = match c {
        Control::TextColor | Control::Background | Control::IconColor => {
            color_field(ctx, el, props, label, refused).into_any()
        }
        Control::Font => font_field(ctx, el, refused).into_any(),
        Control::Align => align_field(ctx, el, refused).into_any(),
        Control::Opens => attribute_field(ctx.tools.manual.href, label, "manual-href").into_any(),
        Control::Description => {
            attribute_field(ctx.tools.manual.alt, label, "manual-alt").into_any()
        }
        Control::Picture => picture_field(ctx).into_any(),
        _ => {
            let now = reading(ctx, el, props[0]);
            size = Some(size_words(props[0], now));
            ruler(ctx, el, props, label, now, refused).into_any()
        }
    };
    let m = ctx.tools.manual;
    let before = match c {
        Control::Opens => attribute_note(ctx, m.href, |d| &d.href, label).into_any(),
        Control::Description => attribute_note(ctx, m.alt, |d| &d.alt, label).into_any(),
        Control::Picture => attribute_note(ctx, m.src, |d| &d.src, label).into_any(),
        _ => {
            let el = StoredValue::new(el.clone());
            let was = Memo::new(move |_| el.with_value(|el| before_of(ctx, el, props)));
            (move || {
                was.get().map(|was| {
                    before_button(label, was, props[0], move || {
                        refused.set(false);
                        put_back(ctx, &el.get_value(), props);
                    })
                })
            })
            .into_any()
        }
    };
    // What is said of the text goes to its colour, or to what is behind it.
    let colored = match c {
        Control::TextColor => true,
        Control::Background => !all.contains(&Control::TextColor),
        _ => false,
    };
    view! {
        <div class="strip-control" data-testid="manual-control" data-control=format!("{c:?}")>
            <div class="strip-label">
                <span class="strip-control-name">{t(label)}</span>
                {note(ctx, el, props, refused)}
                {colored.then(|| edit_colors::hard_to_read(ctx, el))}
                {matches!(c, Control::TextColor | Control::Background | Control::IconColor)
                    .then(|| edit_colors::color_name(ctx, el, props[0]))}
                {before}
                {size}
            </div>
            <div class="strip-field">{field}</div>
        </div>
    }
    .into_any()
}

fn align_field(ctx: StudioCtx, el: &ElementName, refused: RwSignal<bool>) -> impl IntoView + use<> {
    let m = ctx.tools.manual;
    // Each side that the element, and the cards that change with it, have.
    let used = {
        let el = el.clone();
        Memo::new(move |_| {
            let rtl = ctx.tools.inspected.with(|i| {
                i.as_ref()
                    .is_some_and(|i| i.styles.get("direction").is_some_and(|d| d == "rtl"))
            });
            let mut sides: Vec<String> = values_of(ctx, &el, "text-align")
                .iter()
                .map(|v| strip::side(v, rtl).to_owned())
                .collect();
            sides.dedup();
            sides
        })
    };
    let now = Memo::new(move |_| {
        used.with(|u| {
            if u.len() == 1 {
                u[0].clone()
            } else {
                String::new()
            }
        })
    });
    let sides = [
        ("left", T::EditLeft, Glyph::AlignLeft),
        ("center", T::EditCentre, Glyph::AlignCenter),
        ("right", T::EditRight, Glyph::AlignRight),
    ];
    // Justified text, or a value of another kind: none is checked, and Tab
    // goes to the first.
    let none = move || now.with(|n| !["left", "center", "right"].contains(&n.as_str()));
    view! {
        <div class="segmented small icons" role="radiogroup" aria-label=t(T::PropAlign) data-testid="manual-style-text-align"
            on:keydown=move |ev| m.preview.arrows(&ev)>
            {sides.into_iter().map(|(side, name, glyph)| {
                let on = move || now.with(|n| n == side);
                let el = el.clone();
                let dot = move || used.with(|u| u.len() > 1 && u.iter().any(|n| n == side));
                let look = look(ctx, &el, on, move |el| value_styles(ctx, el, ONE_ALIGN, side));
                view! {
                    <button class="seg" role="radio" aria-label=t(name) data-tip=t(name) data-testid=format!("manual-align-{side}")
                        aria-checked=move || on().to_string() tabindex=move || roving(on() || (none() && side == "left"))
                        class:active=on class:in-use=dot
                        on:mouseenter=move |_| look.run(Look::Enter) on:mousemove=move |_| look.run(Look::Move) on:mouseleave=move |_| look.run(Look::Leave)
                        on:focus=move |_| look.run(Look::Focus) on:blur=live(move |_| look.run(Look::Blur))
                        on:click=move |_| {
                            if !untrack(on) {
                                refused.set(!try_value(ctx, &el, ONE_ALIGN, side));
                            }
                            m.preview.end();
                        }>
                        {icon(glyph)}
                    </button>
                }
            }).collect_view()}
        </div>
    }
}

/// A field of an attribute: the address of a link, a picture's text.
fn attribute_field(value: RwSignal<String>, label: T, testid: &'static str) -> impl IntoView {
    view! {
        <input class="input small" data-testid=testid aria-label=t(label) autocomplete="off" prop:value=move || value.get()
            on:input=live(move |ev| value.set(event_target_value(&ev)))/>
    }
}

fn picture_field(ctx: StudioCtx) -> impl IntoView {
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
        {attribute_field(m.src, T::ElPicture, "manual-src")}
        <input type="file" accept="image/*" hidden node_ref=upload data-testid="manual-image-input" on:change=live(picked)/>
        <button class="btn small" data-testid="manual-upload" disabled=move || m.busy.get()
            on:click=move |_| { if let Some(i) = upload.get() { i.click(); } }>
            {icon(Glyph::Upload)}{t(T::EditOtherPicture)}
        </button>
    }
}

/// "All properties": below the four controls, or in their place in a narrow
/// strip.
#[component]
fn AllProperties(ctx: StudioCtx, what: Memo<Option<What>>) -> impl IntoView {
    let m = ctx.tools.manual;
    let content = move || {
        let view = m.view.get();
        if view == View::Layers {
            return view! { <ul class="layer-list" data-testid="manual-layers">{move || layers(ctx)}</ul> }.into_any();
        }
        if view == View::Css {
            let css = move || ctx.tools.extracted.get().filter(|c| !c.is_empty());
            return view! {
                {move || match css() {
                    Some(css) => view! { <pre class="extracted" data-testid="style-css">{css}</pre> }.into_any(),
                    None => view! { <p class="empty small">{tf(T::UnsavedOverrides, &["0"])}</p> }.into_any(),
                }}
            }
            .into_any();
        }
        let p = match what.get() {
            Some(What::Element(p)) => p,
            // A narrow strip shows this in place of the controls: it says
            // why there are no properties, as the controls do.
            other => {
                let why = other.map(|what| body(ctx, what, "-all"));
                return view! { <div class="strip-narrow strip-why-none">{why}</div> }.into_any();
            }
        };
        match view {
            View::Attributes => code_field(m.attrs, T::ManualAttributesJson, "manual-attributes", false).into_any(),
            View::Html => code_field(m.html, T::ManualSelectedHtml, "manual-html", p.text_by_script).into_any(),
            _ => view! {
                <div class="strip-props">
                    {STYLE_PROPS.iter().map(|(prop, name)| prop_row(ctx, &p.el, prop, *name)).collect_view()}
                </div>
            }
            .into_any(),
        }
    };
    let choice = move |view: View, label: T, testid: &'static str| {
        let on = move || m.view.get() == view;
        view! {
            <button class="btn small ghost" data-testid=testid aria-pressed=move || on().to_string()
                on:click=move |_| {
                    let next = if untrack(on) { View::Props } else { view };
                    if next == View::Css {
                        bridge::post_main(&pb::inspect_extract());
                    }
                    m.view.set(next);
                }>
                {t(label)}
            </button>
        }
    };
    view! {
        <div class="strip-all-panel" data-testid="manual-all-panel" role="group" aria-label=t(T::EditAllProperties)>
            <div class="strip-all-scroll">{content}</div>
            <div class="strip-all-foot">
                {choice(View::Layers, T::ManualLayers, "manual-view-layers")}
                {choice(View::Attributes, T::ManualTabAttributes, "manual-view-attributes")}
                {choice(View::Html, T::ManualApplyHtml, "manual-view-html")}
                {choice(View::Css, T::ExtractCss, "style-extract")}
                <span class="spacer"></span>
                <button class="btn small ghost strip-narrow" data-testid="manual-delete-narrow"
                    disabled=move || m.busy.get() || !m.whole() on:click=move |_| ctx.manual_delete()>
                    {icon(Glyph::Delete)}{t(T::Delete)}
                </button>
            </div>
        </div>
    }
}

/// A property of "All properties": its plain name, its CSS name, its value.
fn prop_row(
    ctx: StudioCtx,
    el: &ElementName,
    prop: &'static str,
    name: T,
) -> impl IntoView + use<> {
    let refused = RwSignal::new(false);
    let shown = {
        let el = el.clone();
        Memo::new(move |_| value_of(ctx, &el, prop))
    };
    let set = {
        let el = el.clone();
        Memo::new(move |_| {
            let one = |el: &ElementName| tried(ctx, el, prop).is_some();
            ctx.targets(&el).iter().any(one)
        })
    };
    let picker = prop.ends_with("color").then(|| {
        color_input(
            ctx,
            el,
            prop,
            name,
            format!("manual-prop-{prop}-picker"),
            refused,
        )
    });
    let back = StoredValue::new(el.clone());
    view! {
        <div class="strip-prop" class:overridden=move || set.get()>
            <div class="strip-prop-name">
                <span>{t(name)}</span>
                <span class="mono subtle">{prop}</span>
            </div>
            <div class="strip-prop-value">
                {picker}
                <StyleField ctx=ctx el=el.clone() props=props_of(prop) label=name testid=format!("manual-prop-{prop}") refused=refused shown=shown/>
                {move || set.get().then(|| view! {
                    <button class="chip-x" title=t(T::ResetProp) aria-label=format!("{}: {}", t(T::ResetProp), t(name))
                        data-testid=format!("manual-style-reset-{prop}")
                        on:click=move |ev| {
                            put_back(ctx, &back.get_value(), props_of(prop));
                            focus_field_of(&ev, prop);
                        }>
                        {icon(Glyph::Reset)}
                    </button>
                })}
            </div>
            <div class="strip-prop-note">{note(ctx, el, props_of(prop), refused)}</div>
        </div>
    }
}

fn code_field(
    value: RwSignal<String>,
    label: T,
    testid: &'static str,
    fixed: bool,
) -> impl IntoView {
    view! {
        <label class="manual-field">
            <span class="small subtle">{t(label)}</span>
            <textarea class="input mono manual-code" rows="7" spellcheck="false" data-testid=testid readonly=fixed
                prop:value=move || value.get() on:input=live(move |ev| value.set(event_target_value(&ev)))></textarea>
        </label>
    }
}

fn kind_glyph(kind: &str) -> Glyph {
    match kind {
        "link" => Glyph::Link,
        "image" => Glyph::Image,
        "text" => Glyph::EditText,
        _ => Glyph::Board,
    }
}

fn layers(ctx: StudioCtx) -> AnyView {
    let m = ctx.tools.manual;
    let list = m.layers.get();
    if list.is_empty() {
        return view! { <li class="empty small">{t(T::ManualNoLayers)}</li> }.into_any();
    }
    list.into_iter()
        .map(|l| {
            let sel = l.el.clone();
            let (sel_type, sel_enter) = (sel.clone(), sel.clone());
            let is_selected = {
                let sel = sel.clone();
                move || m.selected.with(|s| s.as_ref() == Some(&sel))
            };
            let name = if l.label.trim().is_empty() {
                format!("<{}>", l.tag)
            } else {
                l.label.clone()
            };
            view! {
                <li>
                    <button
                        class="layer"
                        class:selected=is_selected
                        class:hidden-layer=l.hidden
                        data-testid="manual-layer"
                        data-kind=l.kind.clone()
                        title=l.el.shown().to_owned()
                        style=format!("padding-left:calc(var(--space-2) + {}px)", l.depth.min(12) * 12)
                        on:click=move |_| ctx.manual_select(&sel, true)
                        on:dblclick=move |_| ctx.type_in(&sel_type)
                        // Enter picks; on the one picked, it types in it.
                        on:keydown=move |ev| {
                            if ev.key() == "Enter" && !ev.repeat() && m.in_fields(true, &sel_enter) {
                                ev.prevent_default();
                                ctx.type_in(&sel_enter);
                            }
                        }
                    >
                        {icon(kind_glyph(&l.kind))}
                        <span class="layer-name">{name}</span>
                        <span class="mono subtle small">{l.tag.clone()}</span>
                        {l.hidden.then(|| view! { <span class="badge">{t(T::ManualHidden)}</span> })}
                    </button>
                </li>
            }
        })
        .collect_view()
        .into_any()
}
