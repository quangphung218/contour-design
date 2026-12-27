//! The handles of the space above and below a section, on the page (#696). The
//! bridge draws them and tells where the pointer is (`od:space-drag`). The
//! drag is that of the ruler of the same space: it stops at the same marks,
//! shows as a preview, and is a change once the handle is let go.

use super::bridge;
use super::edit_preview::value_styles;
use super::edit_ruler::size_now;
use super::edit_strip::try_value;
use super::studio::StudioCtx;
use crate::element_name::ElementName;
use crate::i18n::{T, t};
use crate::preview_bridge::{self as pb, SpaceDrag};
use crate::ruler::{NEAR, Reading, Scale, short};
use leptos::prelude::*;
use std::collections::BTreeMap;

const ABOVE: &[&str] = &["padding-top"];
const BELOW: &[&str] = &["padding-bottom"];

/// The handles, kept in `Manual`.
#[derive(Clone, Copy)]
pub struct Handles {
    /// The section that has them.
    on: StoredValue<Option<ElementName>>,
    /// The rulers of the strip as they are drawn, by property.
    scales: StoredValue<BTreeMap<&'static str, Scale>>,
    /// The property a handle is dragged for. The drag itself is
    /// `Preview::drag`, which Esc ends before the pointer is let go.
    dragged: StoredValue<Option<&'static str>>,
}

impl Handles {
    pub fn new() -> Self {
        Self {
            on: StoredValue::new(None),
            scales: StoredValue::default(),
            dragged: StoredValue::new(None),
        }
    }

    /// The ruler of `prop` is drawn with `scale`.
    pub(super) fn ruler(self, prop: &'static str, scale: Option<Scale>) {
        self.scales.try_update_value(|s| match scale {
            Some(scale) => s.insert(prop, scale),
            None => s.remove(prop),
        });
    }
}

/// The page has the handles of `section`, the element picked, while there is
/// one.
pub(super) fn follow_section(ctx: StudioCtx, section: Memo<Option<ElementName>>) {
    let handles = ctx.tools.manual.handles;
    Effect::new(move |before: Option<bool>| {
        ctx.frame_scale.track();
        let now = section.get();
        let some = now.is_some();
        handles.on.set_value(now);
        if some || before == Some(true) {
            ctx.show_spaces();
        }
        some
    });
    on_cleanup(move || {
        handles.on.try_set_value(None);
        bridge::post_main(&pb::no_spaces());
    });
}

impl StudioCtx {
    /// Tells the page which section has the handles. Again for each load.
    pub(super) fn show_spaces(self) {
        let handles = self.tools.manual.handles;
        handles.dragged.set_value(None);
        let scale = self.frame_scale.get_untracked();
        bridge::post_main(&handles.on.with_value(|on| match on {
            Some(el) => pb::spaces(el, t(T::EditAbove), t(T::EditBelow), scale),
            None => pb::no_spaces(),
        }));
    }

    /// The page tells of a drag of one of its handles.
    pub(super) fn space_dragged(self, d: &SpaceDrag) {
        let m = self.tools.manual;
        let handles = m.handles;
        let props = if d.side == "top" { ABOVE } else { BELOW };
        let prop = props[0];
        let here = handles.on.with_value(|on| on.as_ref() == Some(&d.el));
        if !here || !m.in_fields(true, &d.el) {
            return;
        }
        let at = || m.preview.drag.get_untracked().filter(|d| d.0 == prop);
        match d.state.as_str() {
            "move" => {
                if handles.dragged.get_value() != Some(prop) {
                    m.preview.end();
                    handles.dragged.set_value(Some(prop));
                } else if at().is_none() {
                    return; // Esc, or the page loaded again.
                }
                let near = NEAR / self.frame_scale.get_untracked().max(0.1);
                let to = handles.scales.with_value(|s| match s.get(prop) {
                    Some(scale) if d.fine => d.value.round().clamp(scale.low(), scale.high()),
                    Some(scale) => scale.snap(d.value, near),
                    None => d.value.round(),
                });
                if at() != Some((prop, to)) {
                    m.preview.drag.set(Some((prop, to)));
                    let shown = value_styles(self, &d.el, props, &format!("{}px", short(to)));
                    self.preview_now(&shown);
                }
            }
            state => {
                let to = at().filter(|_| state == "end" && handles.dragged.get_value().is_some());
                handles.dragged.set_value(None);
                if let Some((_, to)) = to
                    && untrack(|| size_now(self, &d.el, prop)) != Reading::One(to)
                {
                    m.preview.drag.set(None);
                    try_value(self, &d.el, props, &format!("{}px", short(to)));
                }
                m.preview.end();
            }
        }
    }
}
