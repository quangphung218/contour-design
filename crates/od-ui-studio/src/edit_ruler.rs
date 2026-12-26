//! The ruler of the Edit strip (#696), for a size or a space. Its marks and
//! where it stops are in [`crate::ruler`].

use super::edit_preview::value_styles;
use super::edit_strip::{tried, try_value};
use super::studio::StudioCtx;
use super::tasks::live;
use crate::element_name::ElementName;
use crate::i18n::{T, t};
use crate::ruler::{Reading, Scale, short};
use crate::strip;
use leptos::html::Div;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

/// The handle as it was pressed.
#[derive(Clone, Copy)]
struct Grab {
    /// Where the pointer was, and how far from the middle of the handle.
    x: f64,
    off: f64,
    /// The size that it was at.
    from: f64,
}

/// A press moves the pointer less than this, in pixels: it is no drag.
const STILL: f64 = 3.0;

/// What `el` has for `prop`: the size of the ruler while it is dragged, then
/// the one tried, then what the page shows.
pub(super) fn reading(ctx: StudioCtx, el: &ElementName, prop: &'static str) -> Memo<Reading> {
    let el = el.clone();
    Memo::new(move |_| {
        if let Some((_, at)) = ctx.tools.manual.preview.drag.get().filter(|d| d.0 == prop) {
            return Reading::One(at);
        }
        size_now(ctx, &el, prop)
    })
}

/// What `el`, the element picked, has for `prop`, with the cards that change
/// with it: the size tried, else what the page shows.
pub(super) fn size_now(ctx: StudioCtx, el: &ElementName, prop: &str) -> Reading {
    let of = |el: ElementName| {
        let one = tried(ctx, &el, prop).map(|o| Reading::of(strip::plain_value(&o.value)));
        // Typed in another unit (`3em`): the page says how many pixels.
        one.filter(|r| !matches!(r, Reading::Other(_)))
            .unwrap_or_else(|| shown(ctx, &el, prop))
    };
    Reading::all(ctx.targets(el).into_iter().map(of).collect())
}

/// What the page shows for `prop` of `el`.
fn shown(ctx: StudioCtx, el: &ElementName, prop: &str) -> Reading {
    let value = ctx.tools.inspected.with(|i| {
        let seen = i.as_ref()?.seen(el)?;
        seen.styles.get(prop).map(|v| strip::rounded(v))
    });
    Reading::of(&value.unwrap_or_default())
}

/// The size in words, beside the name of the control.
pub(super) fn size_words(prop: &'static str, now: Memo<Reading>) -> impl IntoView {
    let words = move || match now.get() {
        Reading::Mixed(_) => t(T::EditMixed).to_owned(),
        now => now.words(""),
    };
    let mixed = move || now.with(|n| matches!(n, Reading::Mixed(_)));
    view! { <span class="strip-size" class:strip-mixed=mixed data-testid=format!("manual-size-{prop}")>{words}</span> }
}

/// The ruler of `props`, which are all set to one size.
pub(super) fn ruler(
    ctx: StudioCtx,
    el: &ElementName,
    props: &'static [&'static str],
    label: T,
    now: Memo<Reading>,
    refused: RwSignal<bool>,
) -> impl IntoView + use<> {
    let m = ctx.tools.manual;
    let drag = m.preview.drag;
    let prop = props[0];
    let el = StoredValue::new(el.clone());
    let track = NodeRef::<Div>::new();
    let size = super::studio::observe_size(track);
    // None until the page told its sizes and the width is known: a mark that
    // moved would not be the one pressed.
    let scale = Memo::new(move |before: Option<&Option<Scale>>| {
        // Nor one that moved in a drag.
        if let Some(before) = before.filter(|b| b.is_some() && drag.get().is_some()) {
            return before.clone();
        }
        let width = size.get().0;
        m.sizes.with(|s| {
            let s = s.as_ref().filter(|_| width > 0.0)?;
            let icon = props.len() > 1;
            let had = s.first.get(prop).map_or("", String::as_str);
            let used = s.page.sizes.get(if icon { "icon" } else { prop });
            let used = used.map_or(&[][..], Vec::as_slice);
            let had = Reading::of(had);
            Some(Scale::new(prop, icon, s.page.deck, &had, used, width))
        })
    });
    Effect::new(move |_| m.handles.ruler(prop, scale.get()));
    on_cleanup(move || m.handles.ruler(prop, None));
    // What the page has with nothing tried, for the band between the two: after
    // a Save not what it had when it was picked. None where cards that change
    // together had other sizes.
    let was = Memo::new(move |_| {
        let of = |el: ElementName| {
            tried(ctx, &el, prop)?;
            ctx.tools.inspected.with(|i| {
                let seen = i.as_ref()?.seen(&el)?;
                Some(Reading::of(&strip::rounded(seen.before.get(prop)?)))
            })
        };
        let targets = el.with_value(|el| ctx.targets(el));
        let several = targets.len() > 1;
        let all: Option<Vec<Reading>> = targets.into_iter().map(of).collect();
        match Reading::all(all?) {
            Reading::Mixed(_) if several => None,
            was => was.from(),
        }
    });
    let grab = StoredValue::new(None::<Grab>);

    let set = move |to: f64| {
        refused.set(!try_value(
            ctx,
            &el.get_value(),
            props,
            &format!("{}px", short(to)),
        ));
    };
    // The value at the pointer; the handle goes along from where it was
    // pressed. With Shift, as with the arrow keys, by one pixel each.
    let at_pointer = move |ev: &web_sys::PointerEvent| {
        let x = f64::from(ev.client_x());
        let line = track.get_untracked()?.get_bounding_client_rect();
        let scale = scale.get_untracked()?;
        let held = grab.get_value();
        if let Some(g) = held.filter(|_| ev.shift_key()) {
            return Some((g.from + x - g.x).round().clamp(scale.low(), scale.high()));
        }
        let x = x - held.map_or(0.0, |g| g.off);
        Some(scale.stop((x - line.left()) / line.width().max(1.0), line.width()))
    };
    // Whether the press at `ev` is on the handle, and where on it.
    let on_handle = move |ev: &web_sys::PointerEvent| {
        let Reading::One(from) = now.get_untracked() else {
            return None;
        };
        let line = track.get_untracked()?.get_bounding_client_rect();
        let x = f64::from(ev.client_x());
        let off = scale
            .get_untracked()?
            .grip(from, x - line.left(), line.width())?;
        Some(Grab { x, off, from })
    };
    let drag_to = move |to: f64| {
        if drag.get_untracked() == Some((prop, to)) {
            return;
        }
        drag.set(Some((prop, to)));
        let size = format!("{}px", short(to));
        ctx.preview_now(&el.with_value(|el| value_styles(ctx, el, props, &size)));
    };
    let down = move |ev: web_sys::PointerEvent| {
        grab.set_value(None);
        let Some(to) = at_pointer(&ev).filter(|_| ev.button() == 0 && ev.is_primary()) else {
            return;
        };
        let ruler = ev
            .current_target()
            .and_then(|r| r.dyn_into::<web_sys::HtmlElement>().ok());
        if let Some(ruler) = ruler {
            // It goes on over the page, which is a frame of its own.
            let _ = ruler.set_pointer_capture(ev.pointer_id());
            let _ = ruler.focus();
        }
        refused.set(false);
        m.preview.end();
        let held = on_handle(&ev);
        grab.set_value(held);
        // The handle alone, pressed and let go, changes nothing.
        match held {
            Some(g) => drag.set(Some((prop, g.from))),
            None => drag_to(to),
        }
    };
    let moved = move |ev: web_sys::PointerEvent| {
        let still = |g: Grab| {
            drag.with_untracked(|d| d.is_some_and(|d| d.1 == g.from))
                && (f64::from(ev.client_x()) - g.x).abs() < STILL
        };
        if grab.get_value().is_some_and(still) {
            return;
        }
        if drag.with_untracked(|d| d.is_some_and(|d| d.0 == prop))
            && let Some(to) = at_pointer(&ev)
        {
            drag_to(to);
        }
    };
    let up = move |_| {
        // None: Esc, or the page loaded again.
        let Some((_, to)) = drag.get_untracked().filter(|d| d.0 == prop) else {
            return;
        };
        drag.set(None);
        if now.get_untracked() != Reading::One(to) {
            set(to);
        }
        m.preview.end();
    };
    let cancel = move |_| {
        if drag.get_untracked().is_some() {
            m.preview.end();
        }
    };
    let key = move |ev: web_sys::KeyboardEvent| {
        let Some(scale) = scale.get_untracked() else {
            return;
        };
        if ev.alt_key() || ev.ctrl_key() || ev.meta_key() {
            return;
        }
        let from = now.get_untracked().from().unwrap_or_else(|| scale.low());
        let step = |up: bool| match ev.shift_key() {
            true if up => from + 1.0,
            true => (from - 1.0).max(0.0),
            false => scale.next(from, up),
        };
        let to = match ev.key().as_str() {
            "ArrowRight" | "ArrowUp" => step(true),
            "ArrowLeft" | "ArrowDown" => step(false),
            "Home" => scale.low(),
            "End" => scale.high(),
            _ => return,
        };
        ev.prevent_default();
        if now.get_untracked() != Reading::One(to) {
            set(to);
        }
    };

    let percent = |at: f64| format!("{:.2}%", at * 100.0);
    let marks = move || {
        let scale = scale.get()?;
        let gaps = scale.marks.len().saturating_sub(1).max(1);
        let marks = scale.marks.iter().enumerate().map(|(i, mark)| {
            view! {
                <span class="ruler-mark" class:ruler-used=mark.page style:left=percent(scale.place(i)) data-value=short(mark.value)>
                    <span class="ruler-label">{mark.value.round().to_string()}</span>
                </span>
            }
        });
        Some(view! {
            <span class="ruler-ticks" style=format!("--gaps: {gaps}")></span>
            {marks.collect_view()}
        })
    };
    let band = move || {
        let scale = scale.get()?;
        let Reading::One(to) = now.get() else {
            return None;
        };
        let (a, b) = (scale.at(was.get()?), scale.at(to));
        let (left, width) = (a.min(b), (a - b).abs());
        Some(
            view! { <span class="ruler-band" style:left=percent(left) style:width=percent(width)></span> },
        )
    };
    let handle = move || {
        let scale = scale.get()?;
        Some(match now.get() {
            Reading::One(v) => {
                view! { <span class="ruler-handle" style:left=percent(scale.at(v))></span> }
                    .into_any()
            }
            Reading::Mixed(all) => all
                .into_iter()
                .map(|v| view! { <span class="ruler-dot" style:left=percent(scale.at(v))></span> })
                .collect_view()
                .into_any(),
            // `50%`: as round as it gets.
            Reading::Other(_) => {
                view! { <span class="ruler-handle" style:left="100%"></span> }.into_any()
            }
        })
    };
    let end = move |low: bool| {
        scale
            .get()
            .map(|s| short(if low { s.low() } else { s.high() }))
    };
    let value = move || {
        let scale = scale.get()?;
        now.get()
            .from()
            .map(|v| short(v.clamp(scale.low(), scale.high())))
    };
    view! {
        // Small to large from the left, in a language read from the right too.
        <div class="ruler" class:dragged=move || drag.get().is_some_and(|d| d.0 == prop) dir="ltr" role="slider" tabindex="0"
            data-testid=format!("manual-ruler-{prop}") aria-label=t(label)
            aria-valuemin=move || end(true) aria-valuemax=move || end(false) aria-valuenow=value
            aria-valuetext=move || now.with(|n| n.words(t(T::EditMixed)))
            on:pointerdown=down on:pointermove=moved on:pointerup=live(up) on:pointercancel=live(cancel)
            on:lostpointercapture=live(cancel) on:keydown=key>
            <div class="ruler-track" node_ref=track>
                {marks}
                {band}
                {handle}
            </div>
        </div>
    }
}
