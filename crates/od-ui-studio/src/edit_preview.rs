//! Preview in the Edit strip (#696): a colour, a font or an alignment shows on
//! the page while the pointer rests on it or the arrow keys went to it, and a
//! size while its ruler is dragged. Only the page knows of it: it is no
//! change, so Save, Undo and the source never see it. One at a time; what ends
//! it is [`Preview::end`].

use super::bridge;
use super::edit_strip::{styles_for, tried};
use super::focus::group_keys;
use super::menu_scrim::capture_escape;
use super::preview_tools::{Tool, css_takes};
use super::studio::StudioCtx;
use super::visible;
use crate::element_name::ElementName;
use crate::preview_bridge as pb;
use crate::strip;
use leptos::prelude::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;
use wasm_bindgen::JsCast;

/// How long the pointer rests on a choice before it shows: one that only
/// passes over the colours changes nothing.
const REST: Duration = Duration::from_millis(80);

/// In place of a style: the picture of an `<img>`.
pub(super) const PICTURE: &str = "src";

/// Styles to show: each property and its value.
type Styles = Vec<(&'static str, String)>;

/// What shows at once: the styles of the element picked, first, and those of
/// the cards that change with it.
pub(super) type Shown = Vec<(ElementName, Styles)>;

/// The preview's state, kept in `Manual`.
#[derive(Clone, Copy)]
pub struct Preview {
    /// The one that shows next, once the pointer has rested.
    next: StoredValue<Option<TimeoutHandle>>,
    /// The page shows one.
    on: StoredValue<bool>,
    /// Which choice asked last: a number for each time one did.
    asked: StoredValue<u32>,
    /// The arrow keys move the focus now.
    keys: StoredValue<bool>,
    /// A ruler is dragged: its property, and the size it is at.
    pub drag: RwSignal<Option<(&'static str, f64)>>,
}

impl Preview {
    pub fn new() -> Self {
        Self {
            next: StoredValue::new(None),
            on: StoredValue::new(false),
            asked: StoredValue::new(0),
            keys: StoredValue::new(false),
            drag: RwSignal::new(None),
        }
    }

    /// The page shows what it has; whether there was a preview, or one to
    /// come.
    pub fn end(self) -> bool {
        let next = self.next.try_update_value(Option::take).flatten();
        if let Some(next) = next {
            next.clear();
        }
        let dragged = self.drag.try_get_untracked().flatten().is_some();
        if dragged {
            self.drag.try_set(None);
        }
        let on = self.on.try_update_value(std::mem::take) == Some(true);
        if on {
            bridge::post_main(&pb::preview_clear());
        }
        on || dragged || next.is_some()
    }

    /// The arrow keys in a group of choices: they move the focus, and what
    /// they come to shows. Enter chooses it.
    pub fn arrows(self, ev: &web_sys::KeyboardEvent) {
        // To the box around the element (`StudioCtx::manual_step`).
        if ev.alt_key() {
            return;
        }
        self.keys.set_value(true);
        group_keys(ev, false);
        self.keys.set_value(false);
    }

    /// Whether the last choice to ask is the one with the number `asked`.
    fn is(self, asked: u32) -> bool {
        asked != 0 && self.asked.try_get_value() == Some(asked)
    }

    /// Whether the focus that comes now is that of [`Self::arrows`].
    pub fn by_keys(self) -> bool {
        self.keys.get_value()
    }
}

impl StudioCtx {
    /// Shows `shown` once the pointer, or the focus, has rested. Its
    /// number, as [`Preview::is`] asks for it.
    fn preview_soon(self, shown: Shown) -> u32 {
        let p = self.tools.manual.preview;
        p.end();
        p.asked.update_value(|n| *n = n.wrapping_add(1));
        let show = move || {
            if p.next.try_update_value(Option::take).is_some() {
                self.preview_now(&shown);
            }
        };
        p.next.set_value(set_timeout_with_handle(show, REST).ok());
        p.asked.get_value()
    }

    /// Shows `wanted` in place of any other preview.
    pub(super) fn preview_now(self, wanted: &Shown) {
        let m = self.tools.manual;
        let Some(((el, styles), others)) = wanted.split_first() else {
            return;
        };
        let shown = self.tools.inspected.get_untracked();
        // As the page names it now: a script may have drawn it again.
        let shown = shown.filter(|i| i.el == *el && !i.missing);
        let picked = m.selected.with_untracked(|s| s.as_ref() == Some(el));
        let editing = self.tools.tool.get_untracked() == Some(Tool::Edit)
            && untrack(|| !self.tools.typing_now());
        let mut all = wanted.iter().flat_map(|(_, styles)| styles).peekable();
        let some = all.peek().is_some();
        let known = all.all(|(prop, value)| *prop == PICTURE || css_takes(prop, value));
        if let Some(shown) = shown.filter(|_| picked && editing && known && some) {
            let also: Vec<_> = others
                .iter()
                .filter_map(|(el, styles)| Some((shown.seen(el)?.el.clone(), styles.clone())))
                .collect();
            bridge::post_main(&pb::preview_set(&shown.el, styles, &also));
            m.preview.on.set_value(true);
        }
    }
}

/// What the page has for `props` of `el`, the element picked, and of the cards
/// that change with it, with nothing tried, as styles to show; none where
/// nothing is tried.
pub(super) fn styles_before(ctx: StudioCtx, el: &ElementName, props: &[&'static str]) -> Shown {
    let of = |el: ElementName| {
        let changed = props
            .iter()
            .filter(|p| untrack(|| tried(ctx, &el, p)).is_some());
        let styles = ctx.tools.inspected.with_untracked(|i| {
            let was = i.as_ref().and_then(|i| i.seen(&el)).map(|s| s.before);
            let one = |p: &&'static str| Some((*p, was?.get(*p)?.clone()));
            changed.filter_map(one).collect()
        });
        (el, styles)
    };
    let all = untrack(|| ctx.targets(el));
    all.into_iter().map(of).collect()
}

/// What a choice tells its [`look`].
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Look {
    /// The pointer came onto it, or it came under a pointer that stays.
    Enter,
    /// The pointer moves over it.
    Move,
    Leave,
    /// It has the focus, which counts only as the arrow keys bring it.
    Focus,
    Blur,
}

/// Shows a choice while the pointer rests on it. One that is drawn under a
/// pointer nobody moves does not show: the first move over it is what counts.
/// The one chosen already (`on`) shows itself. It ends as the choice goes: a
/// menu closed takes the focus with it, and tells nobody.
pub(super) fn look(
    ctx: StudioCtx,
    el: &ElementName,
    on: impl Fn() -> bool + 'static,
    styles: impl Fn(&ElementName) -> Shown + 'static,
) -> Callback<Look> {
    let el = StoredValue::new(el.clone());
    let p = ctx.tools.manual.preview;
    let mine = Arc::new(AtomicU32::new(0));
    let asked = Arc::clone(&mine);
    on_cleanup(move || {
        if p.is(asked.load(Relaxed)) {
            p.end();
        }
    });
    let shows = Arc::clone(&mine);
    let show = send_wrapper::SendWrapper::new(move || {
        if untrack(&on) {
            p.end();
        } else {
            let asked = el.with_value(|el| ctx.preview_soon(styles(el)));
            shows.store(asked, Relaxed);
        }
    });
    let came = StoredValue::new(false);
    Callback::new(move |what: Look| match what {
        Look::Enter => came.set_value(true),
        Look::Move if came.get_value() => {
            came.set_value(false);
            show();
        }
        Look::Leave => {
            came.set_value(false);
            p.end();
        }
        Look::Focus if p.by_keys() => show(),
        Look::Blur if p.is(mine.load(Relaxed)) => {
            p.end();
        }
        Look::Move | Look::Focus | Look::Blur => {}
    })
}

/// The styles of `value` for `props` of `el`, the element picked, and of the
/// cards that change with it, as a press would try them.
pub(super) fn value_styles(
    ctx: StudioCtx,
    el: &ElementName,
    props: &[&'static str],
    value: &str,
) -> Shown {
    let plain = |(prop, value): (&'static str, &str)| (prop, strip::plain_value(value).to_owned());
    let of = |el: ElementName| {
        let styles = styles_for(ctx, &el, props, value);
        (el, styles.into_iter().map(plain).collect())
    };
    let all = untrack(|| ctx.targets(el));
    all.into_iter().map(of).collect()
}

/// While the calling strip is mounted: Esc ends the preview, one step before
/// it closes a menu or leaves the element, and so does a window nobody sees.
/// Call it before any menu of the strip mounts, or that one takes the key.
pub(super) fn guard_preview(ctx: StudioCtx) {
    let p = ctx.tools.manual.preview;
    capture_escape(move || {
        let active = document().active_element();
        // The focus on nothing, or in the strip; a palette or a dialog opened
        // meanwhile has its own Esc.
        let ours = active.as_ref().is_none_or(|a| {
            a.tag_name() == "BODY" || a.closest(".edit-strip").ok().flatten().is_some()
        });
        if !ours || !p.end() {
            return false;
        }
        // Back to the one that the element has.
        let chosen = active
            .and_then(|a| a.closest("[role=radiogroup]").ok().flatten())
            .and_then(|g| g.query_selector("[aria-checked=true]").ok().flatten())
            .and_then(|c| c.dyn_into::<web_sys::HtmlElement>().ok());
        if let Some(chosen) = chosen {
            let _ = chosen.focus();
        }
        true
    });
    visible::watch(move |shown| {
        if !shown {
            p.end();
        }
    })
    .until_cleanup();
    on_cleanup(move || {
        p.end();
    });
}
