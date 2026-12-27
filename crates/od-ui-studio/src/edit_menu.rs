//! A menu of the Edit strip opens over the page (#696), and may cover the very
//! element whose colour or font it changes. The frame then goes up, as far as
//! needed, until the menu closes. The page is not scrolled: its last element
//! has nothing below it, and a scroll does not move a `fixed` one.

use super::bridge;
use super::studio::StudioCtx;
use crate::preview_bridge::{self as pb, Place};
use leptos::html::Div;
use leptos::prelude::*;

/// Kept in `Manual`: how far up the frame is.
#[derive(Clone, Copy)]
pub struct Clear {
    /// In pixels of the window.
    pub up: RwSignal<f64>,
    /// The menu that is open, and the number of times one opened.
    menu: StoredValue<Option<NodeRef<Div>>>,
    opened: StoredValue<u32>,
}

impl Clear {
    pub fn new() -> Self {
        Self {
            up: RwSignal::new(0.0),
            menu: StoredValue::new(None),
            opened: StoredValue::new(0),
        }
    }

    /// The page says where the element is that the menu is open for.
    pub(super) fn told(self, place: &Place) {
        let Some(menu) = self.menu.get_value().and_then(|m| m.get_untracked()) else {
            return;
        };
        // Not while it grows as it opens: its box is at its bottom edge then.
        let (Some(frame), Some(scale)) = (bridge::main_rect(), bridge::main_scale()) else {
            return;
        };
        let up = self.up.get_untracked();
        let m = menu.get_bounding_client_rect();
        let bottom = m.bottom();
        let top = bottom - f64::from(menu.offset_height());
        let x = |v: f64| (v - frame.left()) / scale;
        let y = |v: f64| (v - frame.top() - up) / scale;
        self.up
            .set(place.above([x(m.left()), y(top), x(m.right()), y(bottom)]) * scale);
    }
}

/// Call it where `menu`, of the element picked, is drawn.
pub(super) fn keep_clear(ctx: StudioCtx, menu: NodeRef<Div>) {
    let m = ctx.tools.manual;
    let clear = m.clear;
    clear.opened.update_value(|n| *n = n.wrapping_add(1));
    let mine = clear.opened.get_value();
    Effect::new(move |_| {
        if menu.get().is_none() {
            return;
        }
        clear.menu.set_value(Some(menu));
        if let Some(el) = m.selected.get_untracked() {
            bridge::post_main(&pb::place_request(&el));
        }
    });
    on_cleanup(move || {
        // The one opened in its place is there already.
        if clear.opened.try_get_value() == Some(mine) {
            clear.menu.set_value(None);
            clear.up.set(0.0);
        }
    });
}
